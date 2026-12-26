//! The one place `claude` starts. One process at a time, each in its own job nested in the brain
//! job, under this brain's Claude Code lock, after its folder and version checks; a job admitted
//! under an older generation does nothing, and a newer generation ends the call running. While a
//! Disconnect's marker stands, the folder is deleted before anything starts, or nothing does.
//! Questions run here too, one at a time like every other call ([`supervisor`](super::supervisor)).

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc as std_mpsc};
use std::time::Duration;
use std::time::Instant;

use kumochi_protocol::constants::{
    CLAUDE_CODE_DELETING, CLAUDE_CODE_DIR, CLAUDE_CODE_LOCK, ENGINE_DIR,
};
use kumochi_protocol::message::ClaudeVersion;
use tokio::sync::{Notify, mpsc, oneshot};

use super::auth;
use super::auth::StatusFailure;
use super::install;
use super::install::FindError;
use super::launch::Clock;
use super::policy::{self, EntryPoint, LaunchData, OwnedFolders};
use super::supervisor::Start;
use super::supervisor::{self, Ready, Teardown};
use crate::platform;
use crate::platform::{Job, Launch, Stdio, claude};
use crate::recall::{Error as ControlError, control::Control};

/// Jobs the lane holds before it refuses more; the core keeps one discovery out at a time.
pub(crate) const LANE_QUEUE: usize = 4;
/// `--version`'s output cap.
pub(crate) const VERSION_CAP: usize = 4 * 1024;
/// `auth status --json`'s output cap.
pub(crate) const STATUS_CAP: usize = 64 * 1024;
/// stderr is read and dropped, up to this.
pub(crate) const STDERR_CAP: usize = 64 * 1024;
/// How long a call gets to start and exit [guess]. Ending it then takes up to the job's own
/// bound to confirm empty, up to [`PIPE_GRACE`] for the root to finish exiting, and up to
/// [`PIPE_GRACE`] for each pipe.
pub(crate) const DEADLINE: Duration = Duration::from_secs(10);
/// How long Claude Code's own sign-in may hold the lane.
pub(crate) const LOGIN_DEADLINE: Duration = Duration::from_mins(5);
/// How often a running call looks at its deadline and at closing.
pub(super) const POLL: Duration = Duration::from_millis(20);
/// How long the pipes, and the root's own exit, get once the call's job is empty.
pub(super) const PIPE_GRACE: Duration = Duration::from_secs(1);
/// What the lane starts. `prefix` comes before the entry point's own arguments; only the tests'
/// fake has one.
#[derive(Clone)]
pub(crate) struct Program {
    pub(crate) exe: PathBuf,
    pub(crate) prefix: Vec<OsString>,
}

impl Program {
    pub(super) fn prepare(
        &self,
        folders: &OwnedFolders,
        entry: &EntryPoint<'_>,
    ) -> Result<LaunchData, Failure> {
        let system = platform::system_env().map_err(|_| Failure::Spawn)?;
        let mut data = policy::launch_data(folders, &system, entry);
        if !self.prefix.is_empty() {
            data.args.splice(..0, self.prefix.iter().cloned());
        }
        Ok(data)
    }
}

/// Everything the lane reads from outside it.
pub(crate) struct Host {
    /// Finds the install; the brain's looks only in `CLAUDE_CODE_PATHS`.
    pub(crate) find: Box<dyn Fn() -> Result<Program, FindError> + Send>,
    /// A trusted, existing folder: Kumochi's Claude Code folder and the lock go in it.
    pub(crate) base: PathBuf,
    /// Whether this brain holds the vault's session lock.
    pub(crate) vault_held: Arc<AtomicBool>,
    /// Every call's job nests in this one.
    pub(crate) brain_job: Arc<Job>,
    /// How `auth login` starts: the brain's opens a console the user answers.
    pub(crate) console: Stdio,
    /// Ends a call's job and confirms it empty: the brain's is [`Job::terminate`].
    pub(crate) terminate: fn(&Job) -> io::Result<()>,
    /// The brain's executable, which a question's `mcp.json` starts as its bridge.
    pub(crate) brain_exe: PathBuf,
    /// Where a question's bridge pipe is served.
    pub(crate) runtime: tokio::runtime::Handle,
}

/// A call the core asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Work {
    /// Find the install and read its version.
    Version,
    /// Ask the version found last whether it's signed in.
    Status,
    /// Claude Code's own sign-in, for up to [`LOGIN_DEADLINE`].
    Login,
    /// Mark and delete Kumochi's local folder. A copied config cannot authorize remote logout.
    Disconnect,
    /// Finish a deletion already marked, and nothing else.
    Cleanup,
}

/// What a call found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Version(ClaudeVersion),
    Status {
        version: ClaudeVersion,
        signed_in: bool,
    },
    /// The sign-in ended, however it went; a Status tells.
    LoginEnded,
    /// Kumochi's local deletion finished, or there was no marker to finish.
    Removed,
}

/// Why a call gave nothing. It carries nothing Claude Code printed and no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The call was withdrawn or the lane is stuck or closing.
    Refused,
    /// Nothing started: another brain holds Claude Code's lock, or this one doesn't hold the
    /// vault's.
    Busy,
    Find(FindError),
    /// Kumochi's folders couldn't be made or trusted.
    Folders,
    /// Kumochi's folder is marked for deletion and isn't deleted yet.
    Cleanup,
    /// It couldn't be started.
    Spawn,
    /// It didn't start, exit and close its pipes in time.
    Deadline,
    /// It printed more than its cap.
    TooLong,
    /// A pipe failed before its end.
    Pipe,
    /// `--version` failed or printed no version.
    Version,
    Status(StatusFailure),
}

/// A call's result, for the generation it was admitted under.
#[derive(Debug)]
pub(crate) struct Done {
    pub(crate) generation: u64,
    pub(crate) result: Result<Outcome, Failure>,
}

#[derive(Clone, Debug)]
pub(crate) struct Recheck {
    pub(crate) control: Control,
    pub(crate) clock: Clock,
}

impl Recheck {
    pub(crate) fn check(&self) -> Result<(), Failure> {
        if self.clock.now() >= self.control.end {
            return Err(Failure::Deadline);
        }
        self.control.check().map_err(|error| match error {
            ControlError::Timeout => Failure::Deadline,
            _ => Failure::Refused,
        })
    }
}

/// What the lane's queue holds.
enum Queued {
    Call(u64, Work, Option<Recheck>),
    Launch(Box<Start>),
}

/// The lane's handle on the core loop.
pub(crate) struct Lane {
    jobs: Option<std_mpsc::SyncSender<Queued>>,
    current: Arc<AtomicU64>,
    closing: Arc<AtomicBool>,
    done: mpsc::UnboundedReceiver<Done>,
    /// Woken each time the worker takes a job off the queue, which frees a slot.
    room: Arc<Notify>,
    ended: Option<oneshot::Receiver<bool>>,
}

impl Lane {
    /// Starts the lane's thread.
    ///
    /// # Errors
    /// Fails when the thread can't start.
    pub(crate) fn start(host: Host) -> io::Result<Self> {
        let (jobs, queued) = std_mpsc::sync_channel(LANE_QUEUE);
        let (done_tx, done) = mpsc::unbounded_channel();
        let (ended_tx, ended) = oneshot::channel();
        let current = Arc::new(AtomicU64::new(0));
        let closing = Arc::new(AtomicBool::new(false));
        let room = Arc::new(Notify::new());
        let taken = Arc::clone(&room);
        let mut worker = Worker {
            host,
            guard: None,
            stuck: false,
            found: None,
            current: Arc::clone(&current),
            closing: Arc::clone(&closing),
        };
        std::thread::Builder::new()
            .name("claude-code".to_owned())
            .spawn(move || {
                let mut left = None;
                for item in &queued {
                    taken.notify_one();
                    if worker.closing.load(Ordering::Acquire) {
                        left = Some(item);
                        break;
                    }
                    let (generation, work, recheck) = match item {
                        Queued::Call(generation, work, recheck) => (generation, work, recheck),
                        Queued::Launch(start) => {
                            worker.launch(*start);
                            continue;
                        }
                    };
                    // The fence, before anything happens.
                    if generation != worker.current.load(Ordering::Acquire) {
                        continue;
                    }
                    let result = worker.run(generation, work, recheck.as_ref());
                    // A call a newer generation ended, or one that finished as it came, says
                    // nothing.
                    if generation != worker.current.load(Ordering::Acquire) {
                        continue;
                    }
                    if done_tx.send(Done { generation, result }).is_err() {
                        break;
                    }
                }
                // Queued questions never start once the lane closes, the one taken as it closed
                // included.
                for item in left.into_iter().chain(queued.try_iter()) {
                    if let Queued::Launch(start) = item {
                        start.refuse(supervisor::LaunchFailed::Lane(Failure::Refused));
                    }
                }
                let emptied = !worker.stuck;
                if !emptied {
                    // A process may still use the folder, so no other brain may take it over.
                    std::mem::forget(worker.guard.take());
                }
                drop(worker);
                ended_tx.send(emptied).ok();
            })?;
        Ok(Self {
            jobs: Some(jobs),
            current,
            closing,
            done,
            room,
            ended: Some(ended),
        })
    }

    /// What wakes once the worker takes a job, so a caller the full queue refused can try again.
    pub(crate) fn room(&self) -> Arc<Notify> {
        Arc::clone(&self.room)
    }

    /// Makes `generation` the only one whose queued jobs still run.
    pub(crate) fn fence(&self, generation: u64) {
        self.current.store(generation, Ordering::Release);
    }

    /// Queues `work` without waiting; false when the lane is full or closed.
    pub(crate) fn submit(&self, generation: u64, work: Work) -> bool {
        self.jobs
            .as_ref()
            .is_some_and(|jobs| jobs.try_send(Queued::Call(generation, work, None)).is_ok())
    }

    pub(crate) fn recheck(&self, generation: u64, recheck: Recheck) -> bool {
        self.jobs.as_ref().is_some_and(|jobs| {
            jobs.try_send(Queued::Call(generation, Work::Status, Some(recheck)))
                .is_ok()
        })
    }

    /// Queues a question without waiting, behind the calls already queued; false when the lane
    /// is full or closed.
    pub(crate) fn launch(&self, start: Start) -> bool {
        self.jobs
            .as_ref()
            .is_some_and(|jobs| jobs.try_send(Queued::Launch(Box::new(start))).is_ok())
    }

    /// The next result; never ready once the lane has closed.
    pub(crate) async fn next(&mut self) -> Done {
        match self.done.recv().await {
            Some(done) => done,
            None => std::future::pending().await,
        }
    }

    /// Takes no more work and ends the call running.
    pub(crate) fn stop(&mut self) {
        self.closing.store(true, Ordering::Release);
        self.jobs = None;
    }

    /// Waits for the stopped thread by `deadline`. True only when every call's processes ended.
    pub(crate) async fn close(&mut self, deadline: tokio::time::Instant) -> bool {
        self.stop();
        let Some(ended) = self.ended.take() else {
            return false;
        };
        matches!(tokio::time::timeout_at(deadline, ended).await, Ok(Ok(true)))
    }
}

impl std::fmt::Debug for Lane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lane")
            .field("generation", &self.current.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

struct Worker {
    host: Host,
    /// Held from the first call until the lane ends, and never let go while a call's processes
    /// may still run.
    guard: Option<Arc<claude::Lock>>,
    /// A call's processes weren't confirmed ended: nothing else starts.
    stuck: bool,
    /// The last install `Version` found, for the calls after it.
    found: Option<(Program, ClaudeVersion)>,
    current: Arc<AtomicU64>,
    closing: Arc<AtomicBool>,
}

/// The owned folders and their held objects. Only Windows pins the names.
pub(super) struct Folders {
    pub(super) paths: OwnedFolders,
    pub(super) held: Vec<File>,
}

pub(crate) type StandardPipes = (Option<PipeWriter>, Option<PipeReader>, Option<PipeReader>);

pub(super) struct Run {
    pub(super) job: Arc<Job>,
    child: Option<claude::Child>,
    lock: Arc<claude::Lock>,
}

impl Run {
    pub(super) fn new(lock: Arc<claude::Lock>) -> Result<Self, Failure> {
        Ok(Self {
            job: Arc::new(Job::new().map_err(|_| Failure::Spawn)?),
            child: None,
            lock,
        })
    }

    pub(super) fn start(
        &mut self,
        host: &Host,
        exe: &Path,
        cwd: &Path,
        data: &LaunchData,
        stdio: Stdio,
        remaining: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<StandardPipes> {
        let launch = Launch {
            exe,
            args: &data.args,
            cwd,
            env: &data.env,
            stdio,
            jobs: &[&host.brain_job, &self.job],
        };
        claude::spawn(&mut self.child, &launch, &self.lock, remaining)
    }

    pub(super) fn exits_within(&self, wait: Duration) -> io::Result<bool> {
        self.child
            .as_ref()
            .map_or(Ok(true), |child| child.exits_within(wait))
    }

    pub(super) fn end(&self, host: &Host) -> io::Result<()> {
        #[cfg(all(test, target_os = "macos"))]
        if let Some(guard) = &self.child {
            return guard.end().map(drop);
        }
        end_call(host, &self.job, |wait| self.exits_within(wait))
    }
}

impl Worker {
    fn current(&self, generation: u64, recheck: Option<&Recheck>) -> Result<(), Failure> {
        if self.closing.load(Ordering::Acquire)
            || self.current.load(Ordering::Acquire) != generation
        {
            return Err(Failure::Refused);
        }
        recheck.map_or(Ok(()), Recheck::check)
    }

    fn run(
        &mut self,
        generation: u64,
        work: Work,
        recheck: Option<&Recheck>,
    ) -> Result<Outcome, Failure> {
        let current = |worker: &Self| worker.current(generation, recheck);
        current(self)?;
        let piped = |cap| Call {
            generation,
            stdio: Stdio::Piped,
            cap,
            deadline: DEADLINE,
            recheck,
        };
        match work {
            Work::Version => {
                self.found = None;
                self.settle(current)?;
                let program = (self.host.find)().map_err(Failure::Find)?;
                let folders = self.preflight()?;
                let (exit, stdout) = self
                    .call(
                        &program,
                        &folders.paths,
                        &EntryPoint::Version,
                        piped(VERSION_CAP),
                    )?
                    .ok_or(Failure::Deadline)?;
                let version = (exit == 0)
                    .then(|| install::parse_version(&stdout))
                    .flatten()
                    .ok_or(Failure::Version)?;
                self.found = Some((program, version));
                Ok(Outcome::Version(version))
            }
            Work::Status => {
                self.settle(current)?;
                let (program, version) = self.found()?;
                let folders = self.preflight()?;
                let (exit, stdout) = self
                    .call(
                        &program,
                        &folders.paths,
                        &EntryPoint::Status,
                        piped(STATUS_CAP),
                    )?
                    .ok_or(Failure::Deadline)?;
                let signed_in = auth::parse_status(&stdout, exit, &folders.paths.config, version)
                    .map_err(Failure::Status)?;
                Ok(Outcome::Status { version, signed_in })
            }
            Work::Login => {
                self.settle(current)?;
                let (program, _) = self.found()?;
                let folders = self.preflight()?;
                let login = Call {
                    generation,
                    stdio: self.host.console,
                    cap: 0,
                    deadline: LOGIN_DEADLINE,
                    recheck: None,
                };
                let user = platform::user_folders().map_err(|_| Failure::Spawn)?;
                let entry = EntryPoint::Login { user: &user };
                match self.call(&program, &folders.paths, &entry, login) {
                    Err(error @ (Failure::Refused | Failure::Deadline)) => Err(error),
                    _ => Ok(Outcome::LoginEnded),
                }
            }
            Work::Disconnect => {
                let _base = platform::hold_chain(&self.host.base).map_err(|_| Failure::Cleanup)?;
                self.hold(current)?;
                platform::mark(&self.host.base.join(CLAUDE_CODE_DELETING))
                    .map_err(|_| Failure::Cleanup)?;
                self.found = None;
                self.settle(current)?;
                Ok(Outcome::Removed)
            }
            Work::Cleanup => {
                self.settle(current)?;
                Ok(Outcome::Removed)
            }
        }
    }

    /// Runs one question from its turn to its teardown, unless it's revoked, expired or the lane
    /// is closing as it comes up. A teardown that couldn't confirm its processes ended leaves the
    /// lane stuck.
    fn launch(&mut self, start: Start) {
        if let Err(refused) = start.due(&self.closing) {
            start.refuse(refused);
            return;
        }
        let ready = self.ready(&start);
        if let Err(refused) = start.due(&self.closing) {
            start.refuse(refused);
            return;
        }
        if supervisor::run(start, ready, &self.host, &self.closing) == Teardown::Stuck {
            self.stuck = true;
        }
    }

    /// What a question needs before its own folder: everything a Status call needs.
    fn ready(&mut self, start: &Start) -> Result<Ready, Failure> {
        self.settle(|worker| start.due(&worker.closing).map_err(|_| Failure::Refused))?;
        let (program, _) = self.found()?;
        let folders = self.preflight()?;
        let lock = self.guard.clone().ok_or(Failure::Busy)?;
        Ok(Ready {
            program,
            folders,
            lock,
        })
    }

    fn found(&self) -> Result<(Program, ClaudeVersion), Failure> {
        self.found.clone().ok_or(Failure::Find(FindError::NotFound))
    }

    /// Under this brain's lock, deletes Kumochi's folder and then the marker when a Disconnect
    /// left one, and until both are gone nothing else starts; otherwise sweeps what launches a
    /// stopped brain left. The lock comes first, so no other brain's live launch is touched.
    fn settle(&mut self, check: impl Fn(&Self) -> Result<(), Failure>) -> Result<(), Failure> {
        let _held = platform::hold_chain(&self.host.base).map_err(|_| Failure::Folders)?;
        self.hold(check)?;
        // Something at the marker's name that isn't a valid marker asks for no deletion.
        let Some(marker) = platform::marker(&self.host.base.join(CLAUDE_CODE_DELETING))
            .map_err(|_| Failure::Cleanup)?
        else {
            self.sweep();
            return Ok(());
        };
        platform::remove_tree(&self.host.base.join(CLAUDE_CODE_DIR))
            .map_err(|_| Failure::Cleanup)?;
        platform::unmark(marker).map_err(|_| Failure::Cleanup)
    }

    /// Deletes what launches leave: every launch folder, and the session records and MCP logs
    /// Claude Code writes under its own config and cache. Only this lane runs launches, one at a
    /// time and never during a call, so each one here is left over. A missing or untrusted folder
    /// is left alone, and an entry that won't go yet stays for the next call.
    fn sweep(&self) {
        let root = self.host.base.join(CLAUDE_CODE_DIR);
        for folder in [
            root.join(ENGINE_DIR),
            root.join("config").join("sessions"),
            root.join("local").join("claude-cli-nodejs").join("Cache"),
        ] {
            let Ok(_chain) = claude::hold_chain(&folder) else {
                continue;
            };
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                if platform::remove_tree(&entry.path()).is_err() {
                    tracing::debug!("a launch's leftover stays for the next sweep");
                }
            }
        }
    }

    /// The lane open and not stuck, and this brain's lock, taken on first use only while this
    /// brain holds the vault's.
    fn hold(&mut self, check: impl Fn(&Self) -> Result<(), Failure>) -> Result<(), Failure> {
        if self.stuck || self.closing.load(Ordering::Acquire) {
            return Err(Failure::Refused);
        }
        if self.guard.is_none() {
            if !self.host.vault_held.load(Ordering::Acquire) {
                return Err(Failure::Busy);
            }
            let lock = claude::lane_lock(&self.host.base.join(CLAUDE_CODE_LOCK), &|| {
                check(self).is_ok()
            });
            check(self)?;
            self.guard = Some(Arc::new(lock.ok_or(Failure::Busy)?));
        }
        Ok(())
    }

    /// Everything that must hold before a start: the lane open and not stuck, this brain's
    /// lock, and Kumochi's folders made and held.
    fn preflight(&mut self) -> Result<Folders, Failure> {
        self.hold(|_| Ok(()))?;
        owned_folders(&self.host.base).map_err(|_| Failure::Folders)
    }

    /// Runs one call to its end: its exit within its deadline, or sooner once a newer generation
    /// or closing ends it, then its job emptied and both pipes ended, each within its own bound.
    /// No exit after a successful start still needs a Status check for Login.
    fn call(
        &mut self,
        program: &Program,
        folders: &OwnedFolders,
        entry: &EntryPoint<'_>,
        how: Call<'_>,
    ) -> Result<Option<CallOutput>, Failure> {
        let data = program.prepare(folders, entry)?;
        self.run_call(&program.exe, &folders.work, &data, how)
    }

    fn run_call(
        &mut self,
        exe: &Path,
        work: &Path,
        data: &LaunchData,
        how: Call<'_>,
    ) -> Result<Option<CallOutput>, Failure> {
        let mut run = Run::new(self.guard.clone().ok_or(Failure::Busy)?)?;
        let deadline = Instant::now() + how.deadline;
        let deadline = how
            .recheck
            .map_or(deadline, |r| deadline.min(r.control.end));
        let remaining = || {
            self.current(how.generation, how.recheck)?;
            deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .ok_or(Failure::Deadline)
        };
        remaining()?;
        let Ok((stdin, stdout, stderr)) =
            run.start(&self.host, exe, work, data, how.stdio, &|| remaining().ok())
        else {
            let failure = remaining().err().unwrap_or(Failure::Spawn);
            if run.child.is_some() && run.end(&self.host).is_err() {
                self.stuck = true;
                return Err(Failure::Refused);
            }
            return Err(failure);
        };
        drop(stdin);
        let stdout = stdout.map(|pipe| drain(pipe, how.cap));
        let stderr = stderr.map(|pipe| drain(pipe, STDERR_CAP));
        let exited = loop {
            let Ok(left) = remaining() else { break false };
            match run.exits_within(POLL.min(left)) {
                Ok(true) => break true,
                Ok(false) => {}
                Err(_) => break false,
            }
        };
        let exit = exited
            .then(|| run.child.as_ref()?.exit_code().ok())
            .flatten();
        // Whatever the root left running ends here, and nothing else starts until it has.
        if run.end(&self.host).is_err() {
            self.stuck = true;
            tracing::warn!("a claude call's processes didn't end; Claude Code stays closed");
            return Err(Failure::Refused);
        }
        let remaining = if exited || how.recheck.is_none() {
            deadline
                .saturating_duration_since(Instant::now())
                .max(PIPE_GRACE)
        } else {
            PIPE_GRACE
        };
        // A console call has no pipes to wait for.
        let ended = |pipe: Option<std_mpsc::Receiver<Drained>>, wait| match pipe {
            Some(pipe) => pipe.recv_timeout(wait).ok(),
            None => Some(Drained::default()),
        };
        let stdout = ended(stdout, remaining);
        let stderr = ended(stderr, PIPE_GRACE);
        let Some(exit) = exit else { return Ok(None) };
        Ok(Some((exit, output(stdout, stderr)?)))
    }
}

/// Ends a call or launch: terminates its job and confirms it empty, then waits up to
/// [`PIPE_GRACE`] for the root's own exit. An empty job runs nothing, so a root still closing its
/// handles is no reason to stick the lane; the wait only lets those handles, its working folder
/// among them, close before the next job deletes the folder.
pub(super) fn end_call(
    host: &Host,
    job: &Job,
    root_exits: impl FnOnce(Duration) -> io::Result<bool>,
) -> io::Result<()> {
    (host.terminate)(job)?;
    root_exits(PIPE_GRACE).ok();
    Ok(())
}

type CallOutput = (u32, Vec<u8>);

/// How one call runs.
#[derive(Clone, Copy)]
struct Call<'a> {
    /// The generation it runs for; a newer one ends it.
    generation: u64,
    stdio: Stdio,
    /// stdout's cap.
    cap: usize,
    deadline: Duration,
    recheck: Option<&'a Recheck>,
}

/// Kumochi's Claude Code folder and the folders in it, each owner-only and private, made if
/// missing and held, under `base` held from the volume root.
fn owned_folders(base: &Path) -> Result<Folders, platform::Untrusted> {
    let root = base.join(CLAUDE_CODE_DIR);
    let paths = OwnedFolders {
        config: root.join("config"),
        profile: root.join("profile"),
        appdata: root.join("appdata"),
        local_appdata: root.join("local"),
        tmp: root.join("tmp"),
        work: root.join("work"),
    };
    let held = claude::hold_folders(
        base,
        &root,
        &[
            &paths.config,
            &paths.profile,
            &paths.appdata,
            &paths.local_appdata,
            &paths.tmp,
            &paths.work,
        ],
    )?;
    Ok(Folders { paths, held })
}

/// A pipe read to its end: the first `cap` bytes, whether there were more, and whether a read
/// failed before the end.
#[derive(Default)]
struct Drained {
    bytes: Vec<u8>,
    over: bool,
    broken: bool,
}

/// stdout's bytes, when both pipes reached their end, unbroken and within their caps.
fn output(stdout: Option<Drained>, stderr: Option<Drained>) -> Result<Vec<u8>, Failure> {
    let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
        return Err(Failure::Deadline);
    };
    if stdout.broken || stderr.broken {
        return Err(Failure::Pipe);
    }
    if stdout.over || stderr.over {
        return Err(Failure::TooLong);
    }
    Ok(stdout.bytes)
}

/// Reads `pipe` to its end on a thread, keeping at most `cap` bytes; the receiver gets them once
/// it has ended.
fn drain(mut pipe: impl Read + Send + 'static, cap: usize) -> std_mpsc::Receiver<Drained> {
    let (done, drained) = std_mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("claude-code-pipe".to_owned())
        .spawn(move || {
            let mut bytes = Vec::new();
            let mut over = false;
            let mut broken = false;
            let mut chunk = [0; 4096];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        broken = true;
                        break;
                    }
                    Ok(read) => {
                        let room = (cap + 1).saturating_sub(bytes.len()).min(read);
                        bytes.extend_from_slice(&chunk[..room]);
                        over |= bytes.len() > cap;
                    }
                }
            }
            bytes.truncate(cap);
            done.send(Drained {
                bytes,
                over,
                broken,
            })
            .ok();
        });
    // With no reader thread the receiver gets nothing, which ends the call as `Deadline`.
    drop(spawned);
    drained
}

#[cfg(test)]
pub(crate) const TEST_VERSION: ClaudeVersion = ClaudeVersion {
    major: 2,
    minor: 1,
    patch: 306,
};

#[cfg(test)]
mod drain_tests;

#[cfg(all(test, target_os = "macos"))]
mod macos_tests;

#[cfg(test)]
pub(crate) mod tests;
