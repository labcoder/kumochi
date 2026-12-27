//! The Darwin system calls behind the shell's children: `posix_spawn`, an exact-pid
//! `waitpid(WNOHANG)`, a kqueue watch for its exit and a read of SIGCHLD's disposition. The custody rules are the
//! shared owner's (`platform::child`); this file only makes the calls and classifies their results.

use std::ffi::{CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{
    BRAIN_CHILD_QUIT_GRACE, DRAW_REPLAY_ARG, PARENT_BOUND, ParentBoundStart, StartMode,
    live_budget_arg,
};

use super::pair::{self, Action, ChildEnds, ShellEnds};
use crate::platform::child::{
    ChildOwner, Exit, ExitWatch, Observation, Os, Refusal, Report, SpawnWord,
};
use crate::platform::unix::brain_group::{OwnedGroup, RetirementError, SET_SESSION};

/// How long `start_brain` waits for the spawn report. A spawn takes milliseconds; this only
/// bounds one that stalls.
const SPAWN_REPORT: Duration = Duration::from_secs(5);

/// Why `start_brain` handed out no ends. All four are closed by the time it returns.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NotStarted {
    /// No child exists, and this attempt starts none.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The spawn didn't report, by its deadline or before its owner thread ended, so a child may
    /// exist or still start. Its owner is dropped, so it retires any child it makes, and the
    /// spawn claim stays taken until that child is reaped.
    #[error("the brain's spawn didn't report")]
    Pending,
}

/// Starts a parent-bound brain as the shell's child, with the control leg on its
/// descriptor 3 and the data leg on 4, and hands out the shell's ends only once the child exists.
/// Retirement waits the link's Quit timeout before the kill, and again after. Blocks until the
/// owner reports its one spawn attempt, until `by` or for `SPAWN_REPORT`, whichever ends first.
/// Call it off the UI thread.
///
/// # Errors
/// `Pending` when no report came in time or the owner thread ended without one. Otherwise the
/// owner's refusal, or `Spawn` when the sockets, the path or the owner thread can't be made.
pub(crate) fn start_brain(
    brain: &Path,
    word: Arc<SpawnWord>,
    start: ParentBoundStart,
    by: Instant,
) -> Result<(ChildOwner, ShellEnds), NotStarted> {
    let (shell, child) = pair::pairs().map_err(Refusal::Spawn)?;
    let budget = start.live_budget.map(live_budget_arg);
    let mut arguments = vec![OsStr::new(PARENT_BOUND)];
    if start.mode == StartMode::Draw {
        arguments.push(OsStr::new(DRAW_REPLAY_ARG));
    }
    arguments.extend(budget.as_deref().map(OsStr::new));
    let os = Darwin::new(brain, &arguments, child).map_err(Refusal::Spawn)?;
    Ok((reported(os, word, by)?, shell))
}

/// Starts the owner and waits for its spawn report, until `by` or for `SPAWN_REPORT` at most.
fn reported(os: impl Os, word: Arc<SpawnWord>, by: Instant) -> Result<ChildOwner, NotStarted> {
    let owner = ChildOwner::start(os, word, BRAIN_CHILD_QUIT_GRACE).map_err(Refusal::Spawn)?;
    started(owner.spawned(by.min(Instant::now() + SPAWN_REPORT))).map(|()| owner)
}

/// What the spawn report proves. Only a report says whether a child exists; a thread that ended
/// without one proves nothing, so it's `Pending` like a late report.
fn started(report: Result<Report, RecvTimeoutError>) -> Result<(), NotStarted> {
    match report {
        Ok(Report::Spawned) => Ok(()),
        Ok(Report::NotSpawned(refusal)) => Err(refusal.into()),
        Ok(Report::Settled(_))
        | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
            Err(NotStarted::Pending)
        }
    }
}

/// A child to start with `posix_spawn`: an absolute program, its arguments, an empty
/// environment, the two legs on descriptors 3 and 4, `/dev/null` on 0 to 2 and nothing else.
#[derive(Debug)]
pub(crate) struct Darwin {
    program: CString,
    argv: Vec<CString>,
    /// Taken by the spawn and closed when it returns, whether or not it made a child.
    ends: Option<ChildEnds>,
    group: Option<OwnedGroup>,
    stop_watch: Weak<OwnedFd>,
}

impl Darwin {
    /// # Errors
    /// `InvalidInput` when the program isn't absolute or any string holds a NUL.
    pub(crate) fn new(program: &Path, arguments: &[&OsStr], ends: ChildEnds) -> io::Result<Self> {
        if !program.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let c_string = |value: &OsStr| {
            CString::new(value.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
        };
        let program = c_string(program.as_os_str())?;
        let argv = std::iter::once(Ok(program.clone()))
            .chain(arguments.iter().map(|argument| c_string(argument)))
            .collect::<io::Result<_>>()?;
        Ok(Self {
            program,
            argv,
            ends: Some(ends),
            group: None,
            stop_watch: Weak::new(),
        })
    }

    fn reaps_children() -> bool {
        let mut action = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
        // SAFETY: a null new action only reads the current one into `action`, which is valid
        // for writes of one `sigaction`.
        let read = unsafe { libc::sigaction(libc::SIGCHLD, ptr::null(), action.as_mut_ptr()) };
        if read != 0 {
            return true;
        }
        // SAFETY: the zeroed value is a valid `sigaction`, and the call filled it.
        let action = unsafe { action.assume_init() };
        reaps_itself(action.sa_sigaction, action.sa_flags)
    }

    pub(super) fn spawn_picture(&mut self, lock: &std::fs::File) -> io::Result<libc::pid_t> {
        const LOCK_FD: libc::c_int = 4;
        let ends = self.ends.take().ok_or(io::ErrorKind::InvalidInput)?;
        let input = ends.control.as_raw_fd();
        let reply = ends.data.as_raw_fd();
        // A self-dup on Darwin can leave close-on-exec set and lose the child's lock.
        let spare = (lock.as_raw_fd() == LOCK_FD)
            .then(|| lock.try_clone())
            .transpose()?;
        let lock = spare.as_ref().unwrap_or(lock).as_raw_fd();
        if input < 3 || reply < 3 || lock < 3 || Self::reaps_children() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.launch(
            [
                Action::Dup2 { from: input, to: 0 },
                Action::Dup2 { from: reply, to: 1 },
                Action::Null { fd: 2, write: true },
                Action::Dup2 {
                    from: lock,
                    to: LOCK_FD,
                },
            ],
            &Attributes::picture()?,
        )
    }

    fn launch(
        &mut self,
        plan: impl IntoIterator<Item = Action>,
        attributes: &Attributes,
    ) -> io::Result<libc::pid_t> {
        let mut actions = FileActions::new()?;
        for action in plan {
            actions.add(action)?;
        }
        let argv = null_terminated(&self.argv);
        let envp = [ptr::null_mut()];
        let mut pid = 0;
        // SAFETY: `program` and every `argv` entry are NUL-terminated strings that outlive the
        // call; `argv` and `envp` end with a null pointer; the file actions and attributes were
        // initialized and stay alive until they drop after the call.
        let error = unsafe {
            libc::posix_spawn(
                &raw mut pid,
                self.program.as_ptr(),
                &raw const actions.0,
                &raw const attributes.0,
                argv.as_ptr(),
                envp.as_ptr(),
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        self.group = Some(OwnedGroup::from_spawn(pid)?);
        Ok(pid)
    }
}

impl Os for Darwin {
    fn auto_reaps(&self) -> bool {
        Self::reaps_children()
    }

    fn spawn(&mut self) -> io::Result<()> {
        let ends = self.ends.take().ok_or(io::ErrorKind::InvalidInput)?;
        self.launch(
            pair::plan(
                ends.control.as_raw_fd(),
                ends.data.as_raw_fd(),
                descriptor_limit()?,
            )?,
            &Attributes::close_by_default(0)?,
        )?;
        Ok(())
    }

    fn poll(&mut self) -> Observation {
        let Some(group) = &self.group else {
            return Observation::Lost;
        };
        let pid = group.leader();
        loop {
            let mut status = 0;
            // SAFETY: `status` is valid for one write; WNOHANG never blocks.
            let waited = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
            let errno = io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if let Some(observation) = classify(waited, status, errno) {
                if matches!(observation, Observation::Reaped(_) | Observation::Lost) {
                    self.group = None;
                }
                return observation;
            }
        }
    }

    fn exit_watch(&mut self) -> Option<ExitWatch> {
        let pid = libc::uintptr_t::try_from(self.group.as_ref()?.leader()).ok()?;
        // SAFETY: kqueue takes no arguments and returns a new descriptor or -1.
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return None;
        }
        // SAFETY: a successful kqueue opened the descriptor, and nothing else owns it.
        let queue = unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(raw) };
        let change = libc::kevent {
            ident: pid,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: ptr::null_mut(),
        };
        if let Err(error) = change_watch(&queue, &[stop_event(libc::EV_ADD, 0), change]) {
            // A child that already exited can't be watched: the owner's next poll reaps it.
            let gone: ExitWatch = Box::new(|| {});
            return (error.raw_os_error() == Some(libc::ESRCH)).then_some(gone);
        }
        let queue = Arc::new(queue);
        self.stop_watch = Arc::downgrade(&queue);
        Some(Box::new(move || {
            loop {
                let mut event = std::mem::MaybeUninit::<libc::kevent>::uninit();
                // SAFETY: the output slot is writable for one event; the queue lives in this
                // closure, and a null timeout waits for the exit or owner's stop event.
                let got = unsafe {
                    libc::kevent(
                        queue.as_raw_fd(),
                        ptr::null(),
                        0,
                        event.as_mut_ptr(),
                        1,
                        ptr::null(),
                    )
                };
                if got != -1 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    return;
                }
            }
        }))
    }

    fn kill(&mut self) -> io::Result<()> {
        let group = self.group.as_ref().ok_or(io::ErrorKind::NotFound)?;
        match group.retire() {
            Ok(()) => Ok(()),
            Err(RetirementError::Refused(error)) => Err(error),
            Err(RetirementError::Lost) => {
                self.group = None;
                Err(io::ErrorKind::NotFound.into())
            }
        }
    }
}

impl Drop for Darwin {
    fn drop(&mut self) {
        if let Some(queue) = self.stop_watch.upgrade()
            && let Err(error) = change_watch(&queue, &[stop_event(0, libc::NOTE_TRIGGER)])
        {
            tracing::error!(
                errno = error.raw_os_error(),
                "couldn't stop the brain child exit watch"
            );
        }
    }
}

fn stop_event(flags: u16, note: u32) -> libc::kevent {
    libc::kevent {
        ident: 0,
        filter: libc::EVFILT_USER,
        flags,
        fflags: note,
        data: 0,
        udata: ptr::null_mut(),
    }
}

fn change_watch(queue: &OwnedFd, changes: &[libc::kevent]) -> io::Result<()> {
    let count = i32::try_from(changes.len()).expect("at most two changes");
    loop {
        // SAFETY: the queue and changes live through the call, with no event output.
        if unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                changes.as_ptr(),
                count,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        } == 0
        {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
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

    fn add(&mut self, action: Action) -> io::Result<()> {
        let actions = &raw mut self.0;
        check(match action {
            // SAFETY: `actions` was initialized by `new`.
            Action::Dup2 { from, to } => unsafe {
                libc::posix_spawn_file_actions_adddup2(actions, from, to)
            },
            // SAFETY: as above.
            Action::Close(fd) => unsafe { libc::posix_spawn_file_actions_addclose(actions, fd) },
            Action::Null { fd, write } => {
                let flags = if write {
                    libc::O_WRONLY
                } else {
                    libc::O_RDONLY
                };
                // SAFETY: as above; the path is a static NUL-terminated string.
                unsafe {
                    libc::posix_spawn_file_actions_addopen(
                        actions,
                        fd,
                        c"/dev/null".as_ptr(),
                        flags,
                        0,
                    )
                }
            }
        })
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
    fn picture() -> io::Result<Self> {
        let mut attributes =
            Self::close_by_default(libc::POSIX_SPAWN_SETSIGDEF | libc::POSIX_SPAWN_SETSIGMASK)?;
        let mut mask = 0;
        // SAFETY: the null input only queries the calling thread's mask.
        check(unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, ptr::null(), &raw mut mask) })?;
        let mut cpu = 0;
        // SAFETY: both Darwin sets are initialized and SIGXCPU is a valid signal.
        if unsafe { libc::sigaddset(&raw mut cpu, libc::SIGXCPU) } != 0 {
            return Err(io::Error::last_os_error());
        }
        mask &= !cpu;
        // SAFETY: initialized attributes and a readable signal set, copied by the call.
        check(unsafe {
            libc::posix_spawnattr_setsigdefault(&raw mut attributes.0, &raw const cpu)
        })?;
        // SAFETY: initialized attributes and a readable mask, copied by the call.
        check(unsafe { libc::posix_spawnattr_setsigmask(&raw mut attributes.0, &raw const mask) })?;
        Ok(attributes)
    }

    /// Starts a new session with only descriptors named by a file action.
    fn close_by_default(extra: libc::c_int) -> io::Result<Self> {
        let mut attributes = ptr::null_mut();
        // SAFETY: `attributes` is valid for one write of the opaque handle.
        check(unsafe { libc::posix_spawnattr_init(&raw mut attributes) })?;
        let mut attributes = Self(attributes);
        let flags = libc::c_short::try_from(libc::POSIX_SPAWN_CLOEXEC_DEFAULT | extra)
            .expect("the spawn flag fits a c_short")
            | SET_SESSION;
        // SAFETY: initialized just above.
        check(unsafe { libc::posix_spawnattr_setflags(&raw mut attributes.0, flags) })?;
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialized by `close_by_default` and destroyed once.
        unsafe { libc::posix_spawnattr_destroy(&raw mut self.0) };
    }
}

fn check(code: libc::c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

/// The soft limit on open descriptors.
fn descriptor_limit() -> io::Result<u64> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is valid for one write.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(limit.rlim_cur)
}

/// Waits until `stream` is ready for `events` or reports an error or hang-up, for `left` at most
/// when bounded. An interrupted wait returns early.
pub(super) fn poll(
    stream: &std::os::unix::net::UnixStream,
    events: libc::c_short,
    left: Option<Duration>,
) -> io::Result<()> {
    let mut wait = libc::pollfd {
        fd: stream.as_raw_fd(),
        events,
        revents: 0,
    };
    let ms = left.map_or(-1, |left| {
        libc::c_int::try_from(left.as_millis() + 1).unwrap_or(libc::c_int::MAX)
    });
    // SAFETY: `wait` is one valid pollfd for the duration of the call.
    if unsafe { libc::poll(&raw mut wait, 1, ms) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

/// Classifies one `waitpid(pid, WNOHANG)` result; None means interrupted, so wait again.
/// Only an exit or a signal is a reap: Darwin can report a traced stop without `WUNTRACED`.
fn classify(waited: libc::pid_t, status: libc::c_int, errno: libc::c_int) -> Option<Observation> {
    Some(match waited {
        0 => Observation::Running,
        -1 if errno == libc::EINTR => return None,
        ..0 => Observation::Lost,
        _ if libc::WIFEXITED(status) => Observation::Reaped(Exit::Code(libc::WEXITSTATUS(status))),
        _ if libc::WIFSIGNALED(status) => Observation::Reaped(Exit::Signal(libc::WTERMSIG(status))),
        _ => Observation::Stopped,
    })
}

/// SIGCHLD set to ignore, or `SA_NOCLDWAIT`, makes the kernel reap children on its own.
fn reaps_itself(handler: libc::sighandler_t, flags: libc::c_int) -> bool {
    handler == libc::SIG_IGN || flags & libc::SA_NOCLDWAIT != 0
}

fn null_terminated(strings: &[CString]) -> Vec<*mut libc::c_char> {
    strings
        .iter()
        .map(|string| string.as_ptr().cast_mut())
        .chain(std::iter::once(ptr::null_mut()))
        .collect()
}

#[cfg(test)]
#[path = "brain_group_tests.rs"]
mod group_tests;

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::os::fd::{FromRawFd as _, OwnedFd};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::platform::child::Settled;

    const BOUND: Duration = Duration::from_secs(10);

    fn ends() -> ChildEnds {
        pair::pairs().expect("pairs").1
    }

    fn sh(script: &str) -> Darwin {
        Darwin::new(
            Path::new("/bin/sh"),
            &[OsStr::new("-c"), OsStr::new(script)],
            ends(),
        )
        .expect("launch")
    }

    fn read_to_eof(mut leg: &std::os::unix::net::UnixStream) -> Vec<u8> {
        match leg.set_read_timeout(Some(BOUND)) {
            // Darwin refuses the option once the peer has closed; then no read can block.
            Ok(()) | Err(_) if leg.peer_addr().is_err() => {}
            result => result.expect("timeout"),
        }
        let mut bytes = Vec::new();
        leg.read_to_end(&mut bytes).expect("EOF within the bound");
        bytes
    }

    fn next(owner: &ChildOwner) -> Report {
        owner
            .next(Instant::now() + BOUND)
            .expect("a report within the bound")
    }

    #[test]
    fn only_an_exit_or_a_signal_is_a_reap() {
        let pid = 42;
        let stop = (libc::SIGSTOP << 8) | 0o177;
        let continued = (0x13 << 8) | 0o177;
        let cases = [
            ((0, 0, 0), Some(Observation::Running)),
            ((pid, 0, 0), Some(Observation::Reaped(Exit::Code(0)))),
            ((pid, 3 << 8, 0), Some(Observation::Reaped(Exit::Code(3)))),
            (
                (pid, libc::SIGKILL, 0),
                Some(Observation::Reaped(Exit::Signal(9))),
            ),
            ((pid, stop, 0), Some(Observation::Stopped)),
            ((pid, continued, 0), Some(Observation::Stopped)),
            ((pid, 0o177, 0), Some(Observation::Stopped)),
            ((-1, 0, libc::EINTR), None),
            ((-1, 0, libc::ECHILD), Some(Observation::Lost)),
            ((-1, 0, libc::EINVAL), Some(Observation::Lost)),
        ];
        for ((waited, status, errno), expected) in cases {
            assert_eq!(
                classify(waited, status, errno),
                expected,
                "waitpid {waited}, status {status:#x}, errno {errno}"
            );
        }
    }

    #[test]
    fn an_ignored_sigchld_or_nocldwait_reaps_children_itself() {
        assert!(
            !reaps_itself(libc::SIG_DFL, 0),
            "the default keeps statuses"
        );
        assert!(reaps_itself(libc::SIG_IGN, 0), "SIG_IGN reaps");
        assert!(
            reaps_itself(libc::SIG_DFL, libc::SA_NOCLDWAIT),
            "SA_NOCLDWAIT reaps"
        );
        assert!(
            !reaps_itself(1234, libc::SA_RESTART),
            "a handler keeps statuses"
        );
        assert!(
            !sh("exit 0").auto_reaps(),
            "the test process keeps statuses"
        );
    }

    #[test]
    fn a_relative_program_or_a_nul_is_refused_before_any_spawn() {
        let relative = Darwin::new(Path::new("bin/sh"), &[], ends()).unwrap_err();
        assert_eq!(relative.kind(), io::ErrorKind::InvalidInput);
        let nul = Darwin::new(Path::new("/bin/sh"), &[OsStr::new("a\0b")], ends()).unwrap_err();
        assert_eq!(nul.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_missing_program_is_a_spawn_failure_and_frees_the_claim() {
        let word = Arc::new(SpawnWord::default());
        let missing = Darwin::new(Path::new("/nonexistent/kumochid"), &[], ends()).expect("launch");
        let owner = ChildOwner::start(missing, Arc::clone(&word), BOUND).expect("owner");
        assert!(matches!(
            next(&owner),
            Report::NotSpawned(Refusal::Spawn(error)) if error.kind() == io::ErrorKind::NotFound
        ));
        let owner = ChildOwner::start(sh("exit 0"), word, BOUND).expect("owner");
        assert!(matches!(next(&owner), Report::Spawned));
    }

    #[test]
    fn a_real_child_is_reaped_with_its_exit_code() {
        let owner =
            ChildOwner::start(sh("exit 3"), Arc::new(SpawnWord::default()), BOUND).expect("owner");
        assert!(matches!(next(&owner), Report::Spawned));
        assert!(matches!(
            next(&owner),
            Report::Settled(Settled::Reaped(Exit::Code(3)))
        ));
    }

    /// The exit watch returns once the real child exits, not before, and leaves its reap to the
    /// owner's poll, which may see the exit a moment after the watch does. Mutations: return at
    /// once; reap in the watch.
    #[test]
    fn the_exit_watch_returns_when_the_real_child_exits_and_reaps_nothing() {
        // The child waits for EOF on its control end, which the test's end gives when dropped,
        // so a failing test never leaves it running.
        let (release, ends) = pair::pairs().expect("pairs");
        let mut child = Darwin::new(
            Path::new("/bin/sh"),
            &[OsStr::new("-c"), OsStr::new("read -r _ <&3; exit 4")],
            ends,
        )
        .expect("launch");
        child.spawn().expect("spawn");
        let watch = child.exit_watch().expect("a watch");
        let (returned, seen) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            watch();
            let _seen = returned.send(());
        });
        assert!(
            seen.recv_timeout(Duration::from_millis(200)).is_err(),
            "not before the child is released"
        );
        drop(release);
        assert_eq!(
            seen.recv_timeout(BOUND),
            Ok(()),
            "the watch returned on the exit"
        );
        let by = Instant::now() + BOUND;
        let mut seen = child.poll();
        while seen == Observation::Running && Instant::now() < by {
            std::thread::sleep(Duration::from_millis(5));
            seen = child.poll();
        }
        assert_eq!(seen, Observation::Reaped(Exit::Code(4)));
    }

    #[test]
    fn a_lost_owner_releases_its_native_exit_watch_while_the_child_is_alive() {
        struct Lost {
            darwin: Darwin,
            returned: std::sync::mpsc::Sender<()>,
        }

        impl Os for Lost {
            fn auto_reaps(&self) -> bool {
                self.darwin.auto_reaps()
            }

            fn spawn(&mut self) -> io::Result<()> {
                Ok(())
            }

            fn poll(&mut self) -> Observation {
                Observation::Lost
            }

            fn exit_watch(&mut self) -> Option<ExitWatch> {
                let wait = self.darwin.exit_watch()?;
                let returned = self.returned.clone();
                Some(Box::new(move || {
                    wait();
                    let _seen = returned.send(());
                }))
            }

            fn kill(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::Unsupported.into())
            }
        }

        use std::process::{Command, Stdio};

        // A real, live target for kqueue, held by the fixture so it can release and reap it
        // even if the owner's simulated ECHILD leaves the watch stuck.
        #[expect(
            clippy::disallowed_methods,
            reason = "Rust opens descriptors close-on-exec, so this start inherits only its own stdio"
        )]
        let mut process = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("fixture child");
        let mut darwin = sh("exit 0");
        darwin.group = Some(OwnedGroup::from_spawn(process.id().try_into().unwrap()).unwrap());
        let (returned, seen) = std::sync::mpsc::channel();
        let owner = ChildOwner::start(Lost { darwin, returned }, Arc::default(), BOUND);
        let reports = owner.as_ref().ok().map(|owner| {
            (
                owner.next(Instant::now() + BOUND),
                owner.next(Instant::now() + BOUND),
            )
        });
        let watch = seen.recv_timeout(BOUND);
        let status = process.try_wait();
        drop(process.stdin.take());
        assert!(process.wait().expect("fixture child reaped").success());

        assert!(matches!(
            reports,
            Some((Some(Report::Spawned), Some(Report::Settled(Settled::Lost))))
        ));
        assert_eq!(status.expect("live status"), None);
        assert_eq!(watch, Ok(()), "the watch must end before the child exits");
    }

    #[test]
    fn a_child_inherits_no_environment() {
        // Exits 1 when it was given any variable, so nothing is printed.
        let count = Darwin::new(
            Path::new("/usr/bin/awk"),
            &[OsStr::new("BEGIN { for (name in ENVIRON) exit 1; exit 0 }")],
            ends(),
        )
        .expect("launch");
        let owner = ChildOwner::start(count, Arc::new(SpawnWord::default()), BOUND).expect("owner");
        assert!(matches!(next(&owner), Report::Spawned));
        assert!(matches!(
            next(&owner),
            Report::Settled(Settled::Reaped(Exit::Code(0)))
        ));
    }

    #[test]
    fn a_stopped_real_child_stays_alive_until_killed() {
        let mut child = sh("kill -STOP $$; exit 0");
        child.spawn().expect("spawn");
        let pid = child.group.as_ref().expect("group").leader();
        let stopped = stopped_within(pid, Instant::now() + BOUND);
        let before_kill = child.poll();
        let killed = child.kill();
        if killed.is_err() && stopped && child.poll() == Observation::Running {
            super::group_tests::clean_stopped_fixture(pid);
        }
        let by = Instant::now() + BOUND;
        let observed = loop {
            match child.poll() {
                Observation::Running if Instant::now() < by => {}
                observed => break observed,
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(stopped, "the child stopped within the bound");
        assert_eq!(before_kill, Observation::Running, "a stop isn't a reap");
        assert_eq!(observed, Observation::Reaped(Exit::Signal(9)));
        killed.expect("SIGKILL");
    }

    /// Watches for a stop without consuming it, so the adapter's own wait still sees the child.
    fn stopped_within(pid: libc::pid_t, by: Instant) -> bool {
        let id = libc::id_t::try_from(pid).expect("a child pid is positive");
        while Instant::now() < by {
            // SAFETY: an all-zero siginfo_t is a valid value for waitid to fill.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let options = libc::WSTOPPED | libc::WNOWAIT | libc::WNOHANG;
            // SAFETY: `info` is valid for one write; WNOWAIT leaves the status for the owner.
            let seen = unsafe { libc::waitid(libc::P_PID, id, &raw mut info, options) };
            if seen == 0 && info.si_pid == pid {
                return true;
            }
            if seen != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn a_child_reaped_by_someone_else_is_lost() {
        for retire_first in [false, true] {
            let mut child = sh("exit 0");
            child.spawn().expect("spawn");
            let pid = child.group.as_ref().expect("group").leader();
            let mut status = 0;
            // SAFETY: `status` is valid for one write; this test plays the foreign reaper.
            let reaped = unsafe { libc::waitpid(pid, &raw mut status, 0) };
            assert_eq!(reaped, pid, "the foreign wait reaped it");
            if retire_first {
                assert_eq!(
                    child
                        .kill()
                        .expect_err("pre-signal wait found no child")
                        .kind(),
                    io::ErrorKind::NotFound
                );
                assert!(child.group.is_none(), "no second wait on a lost PID");
            }
            assert_eq!(child.poll(), Observation::Lost);
            assert!(child.group.is_none(), "the lost PID is never reused");
            assert_eq!(
                child.kill().expect_err("no signal after loss").kind(),
                io::ErrorKind::NotFound
            );
        }
    }

    /// An inheritable descriptor above every slot the spawn uses for `ends`, so only
    /// `POSIX_SPAWN_CLOEXEC_DEFAULT` can keep it from the child.
    fn foreign_above(ends: &ChildEnds) -> OwnedFd {
        let above = ends.control.as_raw_fd().max(ends.data.as_raw_fd()).max(4) + 3;
        // SAFETY: duplicating standard error is a plain call; F_DUPFD leaves the copy inheritable.
        let raw = unsafe { libc::fcntl(2, libc::F_DUPFD, above) };
        assert!(raw >= above, "a foreign descriptor");
        // SAFETY: fcntl just returned this descriptor, and nothing else owns it.
        unsafe { OwnedFd::from_raw_fd(raw) }
    }

    fn reap(child: &mut Darwin) -> Observation {
        let by = Instant::now() + BOUND;
        loop {
            match child.poll() {
                Observation::Running if Instant::now() < by => {}
                observed => return observed,
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_child_gets_its_legs_on_3_and_4_and_nothing_else() {
        let (shell, child) = pair::pairs().expect("pairs");
        let staged = child.control.as_raw_fd().max(child.data.as_raw_fd()).max(4) + 1;
        let foreign = foreign_above(&child);
        let script = format!(
            "printf c >&3; printf d >&4; for fd in {staged} {} {}; do [ -e /dev/fd/$fd ] && exit 7; done; exit 0",
            staged + 1,
            foreign.as_raw_fd()
        );
        let mut os = Darwin::new(
            Path::new("/bin/sh"),
            &[OsStr::new("-c"), OsStr::new(&script)],
            child,
        )
        .expect("launch");
        os.spawn().expect("spawn");
        // The adapter is still alive here, so EOF shows it closed the child's ends at the spawn.
        assert_eq!(read_to_eof(&shell.control), b"c");
        assert_eq!(read_to_eof(&shell.data), b"d");
        assert_eq!(reap(&mut os), Observation::Reaped(Exit::Code(0)));
        drop(foreign);
    }

    #[test]
    fn a_failed_spawn_closes_the_childs_ends_at_once() {
        let (shell, child) = pair::pairs().expect("pairs");
        let mut missing =
            Darwin::new(Path::new("/nonexistent/kumochid"), &[], child).expect("launch");
        assert_eq!(missing.spawn().unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(read_to_eof(&shell.control), b"");
        assert_eq!(read_to_eof(&shell.data), b"");
        drop(missing);
    }

    /// The brain's exit code when `start_brain` runs a script that exits 0 for an argv of exactly
    /// `--parent-bound`, 2 for replay, 3 for the capped start, and 1 for anything else.
    fn argv_code(start: ParentBoundStart) -> Exit {
        let dir = crate::scratch::dir("brain-argv");
        let brain = dir.join("kumochid");
        std::fs::write(
            &brain,
            "#!/bin/sh\n[ \"$*\" = --parent-bound ] && [ $# -eq 1 ] && exit 0\n\
             [ \"$*\" = '--parent-bound --draw-replay' ] && [ $# -eq 2 ] && exit 2\n\
             [ \"$*\" = '--parent-bound --live-budget=2' ] && [ $# -eq 2 ] && exit 3\nexit 1\n",
        )
        .expect("fixture");
        std::fs::set_permissions(&brain, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .expect("executable");
        // macOS checks a new executable the first time it runs, and on a busy Mac that can outlast
        // `BOUND`.
        #[expect(
            clippy::disallowed_methods,
            reason = "Rust opens descriptors close-on-exec, so this start inherits only its own stdio"
        )]
        let first = std::process::Command::new(&brain)
            .status()
            .expect("the first run");
        assert_eq!(first.code(), Some(1));
        let (owner, shell) = start_brain(
            &brain,
            Arc::new(SpawnWord::default()),
            start,
            Instant::now() + BOUND,
        )
        .expect("start");
        let Report::Settled(Settled::Reaped(exit)) = next(&owner) else {
            panic!("the brain wasn't reaped");
        };
        assert_eq!(read_to_eof(&shell.control), b"");
        exit
    }

    #[test]
    fn start_brain_passes_only_the_parent_bound_argument() {
        assert_eq!(argv_code(StartMode::Normal.into()), Exit::Code(0));
    }

    #[test]
    fn start_brain_adds_the_draw_replay_argument_only_when_asked() {
        assert_eq!(argv_code(StartMode::Draw.into()), Exit::Code(2));
    }

    #[test]
    fn start_brain_passes_the_explicit_live_budget_in_argv() {
        assert_eq!(
            argv_code(ParentBoundStart {
                mode: StartMode::Normal,
                live_budget: Some(2)
            }),
            Exit::Code(3)
        );
    }

    #[test]
    fn start_brain_hands_out_no_ends_when_the_spawn_fails() {
        let refused = start_brain(
            Path::new("/nonexistent/kumochid"),
            Arc::new(SpawnWord::default()),
            StartMode::Normal.into(),
            Instant::now() + BOUND,
        );
        assert!(matches!(
            refused,
            Err(NotStarted::Refused(Refusal::Spawn(error))) if error.kind() == io::ErrorKind::NotFound
        ));
        let word = Arc::new(SpawnWord::default());
        word.quit();
        assert!(matches!(
            start_brain(
                Path::new("/bin/test"),
                word,
                StartMode::Normal.into(),
                Instant::now() + BOUND
            ),
            Err(NotStarted::Refused(Refusal::Quitting))
        ));
    }

    /// A spawn that doesn't return until the test lets it, and then makes no child.
    struct Stalled(std::sync::mpsc::Receiver<()>);

    impl Os for Stalled {
        fn auto_reaps(&self) -> bool {
            false
        }
        fn spawn(&mut self) -> io::Result<()> {
            let _released = self.0.recv();
            Err(io::ErrorKind::NotFound.into())
        }
        fn poll(&mut self) -> Observation {
            Observation::Lost
        }
        fn exit_watch(&mut self) -> Option<ExitWatch> {
            None
        }
        fn kill(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn only_a_report_proves_whether_a_child_exists() {
        for report in [
            Err(RecvTimeoutError::Disconnected),
            Err(RecvTimeoutError::Timeout),
            Ok(Report::Settled(Settled::Lost)),
        ] {
            let shown = format!("{report:?}");
            assert!(
                matches!(started(report), Err(NotStarted::Pending)),
                "{shown}"
            );
        }
        assert!(matches!(started(Ok(Report::Spawned)), Ok(())));
        assert!(matches!(
            started(Ok(Report::NotSpawned(Refusal::Claimed))),
            Err(NotStarted::Refused(Refusal::Claimed))
        ));
    }

    #[test]
    fn the_spawn_report_waits_no_longer_than_the_attempt() {
        let (release, held) = std::sync::mpsc::channel();
        let by = Instant::now() + Duration::from_millis(100);
        let started = reported(Stalled(held), Arc::new(SpawnWord::default()), by);
        assert!(matches!(started, Err(NotStarted::Pending)));
        assert!(Instant::now() >= by, "waited for the attempt");
        assert!(
            Instant::now() < by + Duration::from_secs(1),
            "and not for the whole spawn report"
        );
        drop(release);
    }
}
