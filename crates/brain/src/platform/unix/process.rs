//! POSIX custody of leaf workers. A `Job` holds every child it starts by exact pid until a
//! terminal `waitpid`, and its reaper thread, running from its creation, kills and reaps any child
//! still alive once the last `Job` handle drops. Outside tests only the job whose brain holds the
//! edition's helpers lock (`Job::admitted`) starts anything, and only the brain's own image in a
//! [`LeafRole`]; `Job::own` holds one such worker beside it.

use std::ffi::CString;
use std::fs::{File, TryLockError};
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::platform::macos::leaf::channel::{ADMISSION_FD, ADMIT_WAIT, Channel, LOCK_FD};
use crate::platform::process::{ChildPipes, Container, LeafLaunch};

/// How often a wait looks at a child again.
pub(in crate::platform) const POLL: Duration = Duration::from_millis(10);
/// How long [`Job::terminate`] and [`Job::shut_down`] wait for their children to be reaped.
pub(in crate::platform) const EMPTY_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(test)]
pub(in crate::platform) mod claude;

/// A worker the Group tier may start: the brain's own image with the one argument naming its role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeafRole {
    /// The speech worker.
    Speech,
    /// The screen worker.
    Screen,
}

impl LeafRole {
    /// The one argument that starts this role.
    #[must_use]
    pub(crate) const fn arg(self) -> &'static str {
        match self {
            Self::Speech => crate::SPEECH_WORKER,
            Self::Screen => crate::SCREEN_WORKER,
        }
    }

    /// The role `arg` names, if any.
    #[must_use]
    pub(crate) fn named(arg: &str) -> Option<Self> {
        [Self::Speech, Self::Screen]
            .into_iter()
            .find(|role| role.arg() == arg)
    }
}

/// The edition's helpers lock, held with `flock`. Every leaf inherits it, and nothing ever unlocks
/// it: an unlock by any holder would release it for all of them, so it goes only when its last
/// holder closes it.
#[derive(Debug)]
pub(crate) struct HelpersLock(OwnedFd);

impl HelpersLock {
    /// Takes `file`'s exclusive lock without waiting. The held descriptor sits above the leaf's
    /// five, so no spawn action overwrites it.
    ///
    /// # Errors
    /// `file` back only while another holder has the lock. Any other failure, the lock's or the
    /// duplicate's, comes inside `Ok` and closes `file`, which frees a lock it took.
    pub(crate) fn try_hold(file: File) -> Result<io::Result<Self>, File> {
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(file),
            Err(TryLockError::Error(error)) => return Ok(Err(error)),
        }
        let held = rustix::io::fcntl_dupfd_cloexec(&file, LOCK_FD + 1);
        #[cfg(test)]
        let held = held.and_then(|held| {
            if faults::DUP_FAILS.with(std::cell::Cell::get) {
                Err(rustix::io::Errno::MFILE)
            } else {
                Ok(held)
            }
        });
        match held {
            Ok(held) => Ok(Ok(Self(held))),
            Err(error) => Ok(Err(error.into())),
        }
    }
}

/// The brain's custody of the workers it starts. Children stay registered until reaped; the last
/// handle's drop hands those still alive to the reaper thread started with the job.
#[derive(Debug)]
pub struct Job {
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    /// One lock for registration, shutdown and the drop hand-off; never taken under a child's.
    state: Mutex<JobState>,
    /// Set without any lock by [`Job::refuse`]; a spawn reads it under `state`.
    refusing: AtomicBool,
    /// Wakes the reaper once the last handle drops.
    dropped: Condvar,
    /// The helpers lock and the brain's image, for a job made by [`Job::admitted`]; a test's
    /// [`Job::new`] has none.
    admitted: Option<(HelpersLock, PathBuf, LeafLaunch)>,
}

#[derive(Debug)]
struct JobState {
    dropped: bool,
    /// Spawns between their check and their registration, made with this lock free.
    launching: usize,
    /// Strong until reaped, so no handle's drop gives up a reap.
    children: Vec<Arc<Child>>,
}

/// A worker the brain started; its custody stays with the job.
#[derive(Debug)]
pub struct Helper {
    pid: u32,
    child: Arc<Child>,
    admission: Admission,
}

type PendingAdmission = (Channel, LeafRole, LeafLaunch);

#[derive(Debug)]
enum Admission {
    Fixture,
    Pending(PendingAdmission),
    Spent,
}

#[derive(Debug)]
struct Child {
    pid: libc::pid_t,
    /// Serializes every wait and signal for this pid.
    status: Mutex<Custody>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Custody {
    Running,
    /// The raw `waitpid` status of an exit or a fatal signal.
    Reaped(libc::c_int),
    /// The pid can't be waited for; latched, and never signalled again.
    Lost,
}

impl Job {
    /// Creates a job and starts its reaper.
    ///
    /// # Errors
    /// `Unsupported` outside test builds; otherwise fails if the reaper thread can't start.
    pub fn new() -> io::Result<Self> {
        if cfg!(not(any(test, feature = "test-support"))) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Self::start(None, reaper_thread)
    }

    /// The one production job that starts workers: it holds the edition's helpers lock, which every
    /// child inherits, and starts only `image`, the brain's own, with one argument naming a
    /// [`LeafRole`].
    ///
    /// # Errors
    /// Fails if the reaper thread can't start; no child ever runs without one.
    pub(crate) fn admitted(
        lock: HelpersLock,
        image: PathBuf,
        launch: LeafLaunch,
    ) -> io::Result<Self> {
        Self::start(Some((lock, image, launch)), reaper_thread)
    }

    /// The image an admitted job starts its workers from; none for a test's job.
    pub(crate) fn image(&self) -> Option<&Path> {
        let (_, image, _) = self.shared.admitted.as_ref()?;
        Some(image)
    }

    /// A job of one worker's own beside the helpers' job, which starts it: the worker can be ended
    /// and seen to exit without touching another's. It starts nothing itself and caps nothing.
    ///
    /// # Errors
    /// Fails if the reaper thread can't start.
    pub(crate) fn own() -> io::Result<Self> {
        Self::start(None, reaper_thread)
    }

    /// A job that caps how many processes run at once. Nothing here can enforce one, so a worker
    /// that needs it doesn't start.
    ///
    /// # Errors
    /// Always `Unsupported`.
    pub fn limited(_: u32) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Starts the reaper before the job exists, so no child can outlive a missing one.
    fn start(
        admitted: Option<(HelpersLock, PathBuf, LeafLaunch)>,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<()>,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(JobState {
                dropped: false,
                launching: 0,
                children: Vec::new(),
            }),
            dropped: Condvar::new(),
            refusing: AtomicBool::new(false),
            admitted,
        });
        let reaper = Arc::clone(&shared);
        spawn(Box::new(move || reaper.reap_after_drop()))?;
        Ok(Self { shared })
    }

    /// Whether the job refuses new workers: [`Job::refuse`], [`Job::terminate`] or
    /// [`Job::shut_down`] has begun.
    pub(crate) fn is_shut_down(&self) -> bool {
        self.shared.refusing.load(Ordering::SeqCst)
    }

    /// [`Job::terminate`], but a start under way settles first, so no worker it makes is missed.
    ///
    /// # Errors
    /// As [`Job::terminate`], or `WouldBlock` when that start takes longer than five seconds.
    pub(crate) fn shut_down(&self) -> io::Result<()> {
        self.refuse();
        let by = Instant::now() + EMPTY_TIMEOUT;
        while lock(&self.shared.state).launching > 0 && Instant::now() < by {
            std::thread::sleep(POLL);
        }
        self.retire_by(by)?;
        self.all_reaped()
    }

    /// Refuses new workers from now on, waiting for no lock, so teardown can call it on the
    /// dispatcher. A spawn reads the refusal under the job's state lock before it makes the
    /// process and again when it registers the child: one refused before is never made, and one
    /// made across the refusal is ended at its registration.
    pub(crate) fn refuse(&self) {
        self.shared.refusing.store(true, Ordering::SeqCst);
    }

    /// Kills every registered child that's still running, then waits for their reaps until `by`.
    /// It waits on no spawn: one still being made is ended at its registration if the job refuses
    /// workers by then.
    ///
    /// # Errors
    /// Fails when a child can't be signalled or its custody is lost, or a killed child isn't
    /// reaped by `by`.
    pub(crate) fn retire_by(&self, by: Instant) -> io::Result<()> {
        let children = lock(&self.shared.state).children.clone();
        let mut refused = None;
        let mut killed = Vec::with_capacity(children.len());
        for child in &children {
            match child.kill() {
                Ok(()) => killed.push(child),
                Err(error) => {
                    refused.get_or_insert(error);
                }
            }
        }
        let settled = settle(killed, Some(by), |child| child.observe());
        refused.map_or(settled, Err)
    }

    /// One look at every registered child: `Ok` once each has been seen reaped, a reap seen only
    /// now included.
    ///
    /// # Errors
    /// `WouldBlock` while a worker is still being made, `TimedOut` while one still runs,
    /// `NotFound` when one's custody is lost.
    pub(crate) fn all_reaped(&self) -> io::Result<()> {
        let state = lock(&self.shared.state);
        if state.launching > 0 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "a worker is still being made",
            ));
        }
        let children = state.children.clone();
        drop(state);
        settle(children, Some(Instant::now()), |child| child.observe())
    }

    /// [`Job::refuse`]s new workers from now on, then [`Job::retire_by`] five seconds from now, which
    /// ends every child a start registered before the refusal.
    ///
    /// # Errors
    /// As [`Job::retire_by`].
    pub fn terminate(&self) -> io::Result<()> {
        self.refuse();
        self.retire_by(Instant::now() + EMPTY_TIMEOUT)
    }

    /// Starts a worker in a container, which the macOS adapter doesn't have yet.
    ///
    /// # Errors
    /// None: no container exists.
    pub fn spawn_contained(
        _: &Path,
        _: &str,
        _: &[&Self],
        container: &Container,
    ) -> io::Result<(Helper, ChildPipes)> {
        match *container {}
    }

    /// Starts a worker with piped stdin and stdout, `/dev/null` on stderr, an empty environment
    /// and `/` as its folder, in the brain's process group. Only descriptors 0 to 2 reach it, and
    /// from an admitted job also the admission socket on 3 and the helpers lock on 4. With
    /// [`Job::own`] beside an admitted job, both hold the worker and either ends it.
    ///
    /// # Errors
    /// `Unsupported`, before any pipe exists, from an admitted job for anything but its image
    /// with a [`LeafRole`]'s argument, and outside test builds from any other job;
    /// `InvalidInput` for any other set of jobs, a relative path or a NUL. Fails when a job was
    /// shut down, SIGCHLD wouldn't keep the child's status, or the pipes or the process can't be
    /// made.
    pub fn spawn_piped(exe: &Path, arg: &str, jobs: &[&Self]) -> io::Result<(Helper, ChildPipes)> {
        let job = match jobs {
            [job] => job,
            [helpers, own]
                if helpers.shared.admitted.is_some() && own.shared.admitted.is_none() =>
            {
                helpers
            }
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        // The helpers' job is always locked first.
        let states = || -> Vec<_> { jobs.iter().map(|job| lock(&job.shared.state)).collect() };
        let shut_down = || jobs.iter().any(|job| job.is_shut_down());
        let admitted = match &job.shared.admitted {
            Some((held, image, launch)) if exe == image => {
                let role = LeafRole::named(arg).ok_or(io::ErrorKind::Unsupported)?;
                Some((&held.0, role, *launch))
            }
            Some(_) => return Err(io::ErrorKind::Unsupported.into()),
            None if cfg!(not(any(test, feature = "test-support"))) => {
                return Err(io::ErrorKind::Unsupported.into());
            }
            None => None,
        };
        if !exe.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let program = CString::new(exe.as_os_str().as_bytes())?;
        let argument = CString::new(arg)?;
        let _spawning = crate::platform::spawn_lock();
        {
            let mut states = states();
            if shut_down() {
                return Err(io::Error::other("the job was shut down"));
            }
            if auto_reaps() {
                return Err(io::ErrorKind::Unsupported.into());
            }
            for state in &mut states {
                // Before the spawn, so zombies of dropped helpers can't keep a retry from a free
                // slot.
                state
                    .children
                    .retain(|child| !matches!(child.observe(), Custody::Reaped(_)));
                state.launching += 1;
            }
        }
        // Made with the jobs' locks free, so no retirement or join waits on a slow spawn.
        let made = launch(&program, &argument, admitted);
        let mut states = states();
        for state in &mut states {
            state.launching -= 1;
        }
        let (pid, pipes, admission) = made?;
        let child = Arc::new(Child {
            pid,
            status: Mutex::new(Custody::Running),
        });
        for state in &mut states {
            state.children.push(Arc::clone(&child));
        }
        let refused = shut_down();
        drop(states);
        if refused {
            // A retirement may have listed the children before this one: it ends here, and stays
            // registered for the join and the reaper.
            child.kill().ok();
            return Err(io::Error::other("the job was shut down"));
        }
        let helper = Helper {
            pid: u32::try_from(pid).map_err(|_| io::ErrorKind::InvalidData)?,
            child,
            admission: admission.map_or(Admission::Fixture, Admission::Pending),
        };
        Ok((helper, pipes))
    }
}

/// Makes the two pipes and the process for one worker.
fn launch(
    program: &CString,
    argument: &CString,
    inherited: Option<(&OwnedFd, LeafRole, LeafLaunch)>,
) -> io::Result<(libc::pid_t, ChildPipes, Option<PendingAdmission>)> {
    #[cfg(test)]
    faults::pause_spawn();
    let (stdin, child_stdin) = {
        let (read, write) = io::pipe()?;
        (OwnedFd::from(write), OwnedFd::from(read))
    };
    let (stdout, child_stdout) = {
        let (read, write) = io::pipe()?;
        (OwnedFd::from(read), OwnedFd::from(write))
    };
    let admission = inherited
        .map(|(lock, role, launch)| {
            let (mine, theirs) = UnixStream::pair()?;
            rustix::net::sockopt::set_socket_nosigpipe(&mine, true)?;
            rustix::net::sockopt::set_socket_nosigpipe(&theirs, true)?;
            let theirs = rustix::io::fcntl_dupfd_cloexec(&theirs, LOCK_FD + 1)?;
            Ok::<_, io::Error>((
                (
                    Channel::new(mine, Instant::now() + ADMIT_WAIT),
                    role,
                    launch,
                ),
                theirs,
                lock,
            ))
        })
        .transpose()?;
    let pid = spawn(
        program,
        argument,
        &child_stdin,
        &child_stdout,
        admission.as_ref().map(|(_, socket, lock)| (socket, *lock)),
    )?;
    let pipes = ChildPipes {
        stdin: File::from(stdin),
        stdout: File::from(stdout),
    };
    Ok((pid, pipes, admission.map(|(channel, ..)| channel)))
}

fn reaper_thread(reaper: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    std::thread::Builder::new()
        .name("worker-reaper".into())
        .spawn(reaper)
        .map(drop)
}

/// The helpers' job if `file`'s helpers lock is free, starting only `image`.
///
/// # Errors
/// `file` back only while another holder has the lock; inside `Ok`, as
/// [`HelpersLock::try_hold`] and [`Job::admitted`].
pub(crate) fn admit_helpers(
    file: File,
    image: PathBuf,
    launch: LeafLaunch,
) -> Result<io::Result<Job>, File> {
    HelpersLock::try_hold(file).map(|held| held.and_then(|lock| Job::admitted(lock, image, launch)))
}

impl Drop for Job {
    fn drop(&mut self) {
        lock(&self.shared.state).dropped = true;
        self.shared.dropped.notify_one();
    }
}

impl Shared {
    /// The reaper's whole life: wait for the last handle's drop, then kill every child still
    /// running once and wait on each exact pid until it's reaped or lost.
    fn reap_after_drop(&self) {
        let mut state = lock(&self.state);
        while !state.dropped {
            state = self
                .dropped
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let children = std::mem::take(&mut state.children);
        drop(state);
        for child in &children {
            if child.kill().is_err() {
                tracing::warn!(target: env!("CARGO_CRATE_NAME"), "a worker couldn't be ended after its job closed");
            }
        }
        if settle(children, None, |child| child.observe()).is_err() {
            tracing::warn!(target: env!("CARGO_CRATE_NAME"), "a worker's custody was lost after its job closed");
        }
    }
}

/// Watches every pending child each pass until none runs or `by` passes. A lost child fails the
/// result without ending the waits on the others.
fn settle<T>(
    mut pending: Vec<T>,
    by: Option<Instant>,
    observe: impl Fn(&T) -> Custody,
) -> io::Result<()> {
    let mut lost = false;
    loop {
        pending.retain(|child| match observe(child) {
            Custody::Running => true,
            Custody::Reaped(_) => false,
            Custody::Lost => {
                lost = true;
                false
            }
        });
        if pending.is_empty() {
            return if lost {
                Err(io::ErrorKind::NotFound.into())
            } else {
                Ok(())
            };
        }
        if by.is_some_and(|by| Instant::now() >= by) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(POLL);
    }
}

impl Helper {
    pub(crate) fn admit(&mut self) -> io::Result<()> {
        match std::mem::replace(&mut self.admission, Admission::Spent) {
            Admission::Fixture => Ok(()),
            Admission::Pending((channel, role, launch)) => channel.admit(role, launch.id()),
            Admission::Spent => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    #[cfg(all(speech_leaf_fixture, feature = "test-support"))]
    pub(in crate::platform) fn refuses_after_grant(&mut self) -> io::Result<bool> {
        match std::mem::replace(&mut self.admission, Admission::Spent) {
            Admission::Pending((channel, role, launch)) => {
                channel.refuses_after_grant(role, launch.id())
            }
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    /// The worker's process id.
    #[must_use]
    pub const fn pid(&self) -> u32 {
        self.pid
    }

    /// Kills the worker unless it's already reaped. Only [`Helper::exits_within`] shows that it
    /// ended.
    ///
    /// # Errors
    /// Fails when its custody is lost, SIGCHLD wouldn't keep its status, or the signal fails.
    pub fn terminate(&self) -> io::Result<()> {
        self.child.kill()
    }

    /// The exit code of a reaped worker; a fatal signal reads as 128 plus its number.
    ///
    /// # Errors
    /// `WouldBlock` while it runs, `NotFound` when its custody is lost.
    pub fn exit_code(&self) -> io::Result<u32> {
        let status = match self.child.observe() {
            Custody::Reaped(status) => status,
            Custody::Running => return Err(io::ErrorKind::WouldBlock.into()),
            Custody::Lost => return Err(io::ErrorKind::NotFound.into()),
        };
        let code = if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            128 + libc::WTERMSIG(status)
        };
        u32::try_from(code).map_err(|_| io::ErrorKind::InvalidData.into())
    }

    /// Whether the worker is reaped within `timeout`.
    ///
    /// # Errors
    /// `NotFound` when its custody is lost.
    pub fn exits_within(&self, timeout: Duration) -> io::Result<bool> {
        let start = Instant::now();
        loop {
            match self.child.observe() {
                Custody::Reaped(_) => return Ok(true),
                Custody::Lost => return Err(io::ErrorKind::NotFound.into()),
                Custody::Running => {}
            }
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(left.min(POLL));
        }
    }
}

impl Child {
    /// Reaps the child if it has ended, and reports its custody.
    fn observe(&self) -> Custody {
        let mut status = lock(&self.status);
        if *status == Custody::Running {
            *status = wait(self.pid);
        }
        *status
    }

    /// SIGKILLs the child while it runs, after a fresh wait and a check that the kernel won't
    /// reap it behind the job's back. A reaped child is never signalled.
    fn kill(&self) -> io::Result<()> {
        let mut status = lock(&self.status);
        if *status == Custody::Running {
            *status = wait(self.pid);
        }
        match *status {
            Custody::Reaped(_) => Ok(()),
            Custody::Lost => Err(io::ErrorKind::NotFound.into()),
            Custody::Running if auto_reaps() => Err(io::ErrorKind::Unsupported.into()),
            Custody::Running => signal(self.pid),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One `waitpid(pid, WNOHANG)`, retried while interrupted.
fn wait(pid: libc::pid_t) -> Custody {
    loop {
        let mut status = 0;
        // SAFETY: `status` is valid for one write; WNOHANG never blocks.
        let waited = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
        let errno = io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if let Some(custody) = classify(waited, status, errno) {
            return custody;
        }
    }
}

/// Classifies one `waitpid(pid, WNOHANG)` result; None means interrupted, so wait again. Only an
/// exit or a fatal signal is a reap: a stopped or continued child still runs.
fn classify(waited: libc::pid_t, status: libc::c_int, errno: libc::c_int) -> Option<Custody> {
    Some(match waited {
        -1 if errno == libc::EINTR => return None,
        ..0 => Custody::Lost,
        0 => Custody::Running,
        _ if libc::WIFEXITED(status) || libc::WIFSIGNALED(status) => Custody::Reaped(status),
        _ => Custody::Running,
    })
}

/// Whether anything but this job could reap its children: SIGCHLD ignored or handled,
/// `SA_NOCLDWAIT`, or a disposition that can't be read.
pub(in crate::platform) fn auto_reaps() -> bool {
    #[cfg(test)]
    if faults::REAPS_ITSELF.get() {
        return true;
    }
    let mut action = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
    // SAFETY: a null new action only reads the current one into `action`, valid for one write.
    if unsafe { libc::sigaction(libc::SIGCHLD, ptr::null(), action.as_mut_ptr()) } != 0 {
        return true;
    }
    // SAFETY: the zeroed value is a valid `sigaction`, and the call filled it.
    let action = unsafe { action.assume_init() };
    reaps_itself(action.sa_sigaction, action.sa_flags)
}

/// Only the default disposition leaves every status for the job's exact-pid waits.
fn reaps_itself(handler: libc::sighandler_t, flags: libc::c_int) -> bool {
    handler != libc::SIG_DFL || flags & libc::SA_NOCLDWAIT != 0
}

fn signal(pid: libc::pid_t) -> io::Result<()> {
    #[cfg(test)]
    if lock(&faults::REFUSED).contains(&pid) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // SAFETY: a plain signal to a pid this job still holds unreaped, so it can't be reused.
    if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `posix_spawn`s `[program, argument]` with the two pipe ends on 0 and 1.
fn spawn(
    program: &CString,
    argument: &CString,
    stdin: &OwnedFd,
    stdout: &OwnedFd,
    admission: Option<(&OwnedFd, &OwnedFd)>,
) -> io::Result<libc::pid_t> {
    let (stdin, stdout) = (stdin.as_raw_fd(), stdout.as_raw_fd());
    // A pipe end on 0 to 2 would be overwritten or kept close-on-exec by the moves below, and a
    // lock on 0 to 4 by those or by its own.
    if stdin <= 2
        || stdout <= 2
        || admission.is_some_and(|(socket, lock)| {
            socket.as_raw_fd() <= LOCK_FD || lock.as_raw_fd() <= LOCK_FD
        })
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut actions = FileActions::new()?;
    let raw = &raw mut actions.0;
    // SAFETY: `raw` points to file actions initialized by `new`.
    check(unsafe { libc::posix_spawn_file_actions_adddup2(raw, stdin, 0) })?;
    // SAFETY: as above.
    check(unsafe { libc::posix_spawn_file_actions_adddup2(raw, stdout, 1) })?;
    // SAFETY: as above; the path is a static NUL-terminated string.
    check(unsafe {
        libc::posix_spawn_file_actions_addopen(raw, 2, c"/dev/null".as_ptr(), libc::O_WRONLY, 0)
    })?;
    if let Some((socket, lock)) = admission {
        // SAFETY: as above; the socket is open for this call and sits above 4.
        check(unsafe {
            libc::posix_spawn_file_actions_adddup2(raw, socket.as_raw_fd(), ADMISSION_FD)
        })?;
        // SAFETY: as above; the lock is open for this call and sits above 4.
        check(unsafe { libc::posix_spawn_file_actions_adddup2(raw, lock.as_raw_fd(), LOCK_FD) })?;
    }
    // SAFETY: as above.
    check(unsafe { libc::posix_spawn_file_actions_addchdir_np(raw, c"/".as_ptr()) })?;
    let mut attributes = Attributes::new()?;
    let flags = libc::c_short::try_from(libc::POSIX_SPAWN_CLOEXEC_DEFAULT)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    // SAFETY: the attributes were initialized by `new`.
    check(unsafe { libc::posix_spawnattr_setflags(&raw mut attributes.0, flags) })?;
    let argv = [
        program.as_ptr().cast_mut(),
        argument.as_ptr().cast_mut(),
        ptr::null_mut(),
    ];
    let envp = [ptr::null_mut()];
    let mut pid = 0;
    // SAFETY: `program` and `argument` are NUL-terminated and outlive the call; `argv` and
    // `envp` end with a null pointer; the file actions and attributes are initialized and live
    // until they drop after the call.
    check(unsafe {
        libc::posix_spawn(
            &raw mut pid,
            program.as_ptr(),
            &raw const actions.0,
            &raw const attributes.0,
            argv.as_ptr(),
            envp.as_ptr(),
        )
    })?;
    Ok(pid)
}

fn check(code: libc::c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

/// Spawn file actions, destroyed on drop.
struct FileActions(libc::posix_spawn_file_actions_t);

impl FileActions {
    fn new() -> io::Result<Self> {
        let mut actions = ptr::null_mut();
        // SAFETY: `actions` is valid for one write of the opaque handle.
        check(unsafe { libc::posix_spawn_file_actions_init(&raw mut actions) })?;
        Ok(Self(actions))
    }
}

impl Drop for FileActions {
    fn drop(&mut self) {
        // SAFETY: initialized by `new` and destroyed once.
        unsafe { libc::posix_spawn_file_actions_destroy(&raw mut self.0) };
    }
}

/// Spawn attributes, destroyed on drop.
struct Attributes(libc::posix_spawnattr_t);

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut attributes = ptr::null_mut();
        // SAFETY: `attributes` is valid for one write of the opaque handle.
        check(unsafe { libc::posix_spawnattr_init(&raw mut attributes) })?;
        Ok(Self(attributes))
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialized by `new` and destroyed once.
        unsafe { libc::posix_spawnattr_destroy(&raw mut self.0) };
    }
}

/// Refuses every kill of one pid, on every thread, until it drops.
#[cfg(test)]
#[must_use]
pub(crate) struct KillRefused(libc::pid_t);

#[cfg(test)]
impl KillRefused {
    pub(crate) fn new(pid: u32) -> Self {
        let pid = libc::pid_t::try_from(pid).expect("a pid fits");
        lock(&faults::REFUSED).push(pid);
        Self(pid)
    }
}

#[cfg(test)]
impl Drop for KillRefused {
    fn drop(&mut self) {
        lock(&faults::REFUSED).retain(|&other| other != self.0);
    }
}

#[cfg(test)]
mod faults {
    use std::cell::{Cell, RefCell};
    use std::sync::{Mutex, mpsc};

    thread_local! {
        /// Seen only on the thread that sets it; the reaper never sees it.
        pub(super) static REAPS_ITSELF: Cell<bool> = const { Cell::new(false) };
        /// A held helpers lock's duplicate fails, on the thread that sets it.
        pub(super) static DUP_FAILS: Cell<bool> = const { Cell::new(false) };
        /// The next spawn on this thread says it entered, then waits for its release.
        pub(super) static SPAWN_PAUSE: RefCell<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>> =
            const { RefCell::new(None) };
    }

    /// Pauses this thread's spawn once, if a test asked for it, before anything is made.
    pub(super) fn pause_spawn() {
        if let Some((entered, release)) = SPAWN_PAUSE.with(RefCell::take) {
            entered.send(()).ok();
            release.recv().ok();
        }
    }

    /// Pids whose kill is refused on every thread, the reaper's included.
    pub(super) static REFUSED: Mutex<Vec<libc::pid_t>> = Mutex::new(Vec::new());
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "helpers_tests.rs"]
pub(in crate::platform) mod helpers_tests;
