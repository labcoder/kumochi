//! The one place `claude` starts. One run at a time, under this brain's Claude Code lock,
//! after its folder and version checks; a job admitted
//! under an older generation does nothing, and a newer generation ends the call running. While a
//! Disconnect's marker stands, the folder is deleted before anything starts, or nothing does.
//! Questions run here too, one at a time like every other call ([`supervisor`](super::supervisor)).

use std::borrow::Borrow;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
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
use zeroize::Zeroize as _;

use super::auth;
use super::auth::StatusFailure;
use super::install;
use super::install::FindError;
use super::launch::Clock;
use super::policy::{self, EntryPoint, LaunchData, OwnedFolders};
use super::supervisor::Start;
use super::supervisor::{self, Ready, Teardown};
use crate::bridge::LaunchId;
use crate::platform;
use crate::platform::claude::Run;
use crate::platform::{FoldersFor, Job, Launch, Stdio, UserFolders, claude};
use crate::recall::{Error as ControlError, control::Control};

/// Jobs the lane holds before it refuses more; the core keeps one discovery out at a time.
pub(crate) const LANE_QUEUE: usize = 4;
/// `--version`'s output cap.
pub(crate) const VERSION_CAP: usize = 4 * 1024;
/// `auth status --json`'s output cap.
pub(crate) const STATUS_CAP: usize = 64 * 1024;
/// stderr is read and none of it kept; a call that prints more than this fails.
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
    pub(crate) exe: claude::Executable,
    pub(crate) prefix: Vec<OsString>,
}

impl Program {
    pub(super) fn prepare(
        &self,
        folders: &OwnedFolders,
        user: Option<&UserFolders>,
        entry: &EntryPoint<'_>,
    ) -> Result<LaunchData, Failure> {
        let system = platform::system_env().map_err(|_| Failure::Spawn)?;
        let mut data = policy::launch_data(folders, &system, user, entry);
        if !self.prefix.is_empty() {
            data.args.splice(..0, self.prefix.iter().cloned());
        }
        Ok(data)
    }
}

/// Everything the lane reads from outside it.
pub(crate) struct Host {
    pub(crate) find: Box<dyn Fn() -> Result<Program, FindError> + Send>,
    /// A trusted, existing folder: Kumochi's Claude Code folder and the lock go in it.
    pub(crate) base: PathBuf,
    /// Whether this brain holds the vault's session lock.
    pub(crate) vault_held: Arc<AtomicBool>,
    /// The enclosing Windows job or the Mac's held profile.
    pub(crate) parent: claude::Parent,
    /// How `auth login` starts: on Windows it opens a console the user answers, and on the Mac
    /// it gets pipes like every other call.
    pub(crate) console: Stdio,
    /// Where Claude Code keeps a sign-in outside Kumochi's folder, if it does: the brain's is
    /// [`claude::keychain`].
    pub(crate) keychain: Option<Arc<dyn claude::Keychain>>,
    /// The person's own folders a launch is told of: the brain's is [`platform::user_folders`].
    pub(crate) user_folders: Box<dyn Fn(FoldersFor) -> io::Result<Option<UserFolders>> + Send>,
    /// Ends a call's job and confirms it empty: the brain's is [`Job::terminate`].
    pub(crate) terminate: fn(&Job) -> io::Result<()>,
    /// The brain's executable, which a question's `mcp.json` starts as its bridge.
    pub(crate) brain_exe: PathBuf,
    /// Where a question's bridge pipe is served.
    pub(crate) runtime: tokio::runtime::Handle,
}

impl Host {
    fn hold_profile(&self) -> Result<Vec<File>, Failure> {
        let chain = platform::hold_chain(&self.base).map_err(|_| Failure::Spawn)?;
        if !claude::intact(&self.parent) {
            return Err(Failure::Spawn);
        }
        Ok(chain)
    }

    /// The person's own folders `entry` is told of, read from the OS.
    pub(super) fn user_folders(
        &self,
        entry: &EntryPoint<'_>,
    ) -> Result<Option<UserFolders>, Failure> {
        let launch = match entry {
            EntryPoint::Login => FoldersFor::SignIn,
            _ => FoldersFor::Other,
        };
        (self.user_folders)(launch).map_err(|_| Failure::Spawn)
    }

    /// The real home every launch is told of, under which Claude Code leaves each question's
    /// log; none where every folder a question is told of is Kumochi's.
    pub(super) fn real_home(&self) -> Result<Option<PathBuf>, Failure> {
        let folders = (self.user_folders)(FoldersFor::Other).map_err(|_| Failure::Spawn)?;
        Ok(folders.and_then(UserFolders::home))
    }

    pub(super) fn check(&self) -> Result<(), Failure> {
        if !claude::intact(&self.parent) {
            return Err(Failure::Spawn);
        }
        if !self.vault_held.load(Ordering::Acquire) {
            return Err(Failure::Busy);
        }
        Ok(())
    }
}

/// Deletes the folder at `path` and what's in it, only when a real folder is there: a link or a
/// file at its name isn't Claude Code's log folder, and is left as it is.
pub(super) fn remove_folder(path: &Path) -> Result<(), platform::Untrusted> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => platform::remove_tree(path),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(platform::Untrusted::Io),
    }
}

/// Deletes the log Claude Code left under `home` for the launch folder at `launch`. It goes
/// before that folder does: the folder's name is the only key to its log's, and the log is
/// never looked for by listing. A folder no log is named for had no question asked from it.
fn remove_log(home: &Path, launch: &Path) -> Result<(), platform::Untrusted> {
    policy::question_log(home, &launch.join("work")).map_or(Ok(()), |log| remove_folder(&log))
}

/// Claude Code's config folder under `base`, which its sign-in's keychain names are made from.
fn config_folder(base: &Path) -> PathBuf {
    base.join(CLAUDE_CODE_DIR).join("config")
}

/// Deletes both entries Claude Code may keep a sign-in under for `base`'s config folder, each by
/// its exact derived name. Where no name can be derived, no sign-in was ever offered.
pub(crate) fn remove_entries(
    keychain: &dyn claude::Keychain,
    base: &Path,
) -> Result<(), claude::KeychainRefused> {
    let Some(names) = policy::keychain_names(&config_folder(base)) else {
        return Ok(());
    };
    names.iter().try_for_each(|name| keychain.delete(name))
}

/// Deletes the log Claude Code left under `home` for each launch folder `names` lists in
/// `base`'s engine folder. Whoever deletes Kumochi's Claude Code folder whole calls this first,
/// since a launch folder's name is the only key to its log. `held` is asked before each. A name
/// that couldn't be listed fails it: its log would be left with nothing to find it by.
pub(crate) fn remove_logs<E>(
    base: &Path,
    home: &Path,
    names: impl IntoIterator<Item = Result<std::ffi::OsString, E>>,
    held: impl Fn() -> bool,
) -> Result<(), platform::Untrusted> {
    let engine = base.join(CLAUDE_CODE_DIR).join(ENGINE_DIR);
    for name in names {
        let name = name.map_err(|_| platform::Untrusted::Io)?;
        if !held() {
            return Err(platform::Untrusted::Unsafe);
        }
        remove_log(home, &engine.join(name))?;
    }
    Ok(())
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
    /// The pinned executable changed or disappeared after discovery.
    Changed,
    /// The privacy check refused Kumochi's Claude Code folder.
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
    /// Claude Code says it's signed in, and the sign-in is nowhere Kumochi could remove it from.
    SignInStore,
}

impl Failure {
    pub(super) fn folder(base: &Path, error: platform::Untrusted) -> Self {
        match error {
            platform::Untrusted::Unsafe | platform::Untrusted::Reparse
                if claude::hold_chain(base).is_ok() =>
            {
                Self::Folders
            }
            _ => Self::Spawn,
        }
    }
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

impl LaunchData {
    pub(crate) fn launch<'a, E: ?Sized>(
        &'a self,
        exe: &'a E,
        cwd: &'a Path,
        stdio: Stdio,
    ) -> Launch<'a, E> {
        Launch {
            exe,
            args: &self.args,
            cwd,
            env: &self.env,
            stdio,
            jobs: &[],
        }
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
            run: Run::new,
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
                let signed_in = self.signed_in(&stdout, exit, &folders.paths.config, version)?;
                Ok(Outcome::Status { version, signed_in })
            }
            Work::Login => {
                self.settle(current)?;
                let (program, _) = self.found()?;
                let folders = self.preflight()?;
                let login = Call {
                    generation,
                    run: Run::sign_in,
                    stdio: self.host.console,
                    cap: 0,
                    deadline: LOGIN_DEADLINE,
                    recheck: None,
                };
                // An entry already at this folder's names is its own leftover, and goes first:
                // the one found after a sign-in is then the one that sign-in made.
                if let Some(keychain) = self.host.keychain.as_deref() {
                    remove_entries(keychain, &self.host.base).map_err(|_| Failure::Spawn)?;
                }
                // Folders that can't be read start nothing, so that isn't a sign-in that ended.
                let user = self.host.user_folders(&EntryPoint::Login)?;
                let paths = &folders.paths;
                match self.call_with(&program, paths, user.as_ref(), &EntryPoint::Login, login) {
                    Err(error @ (Failure::Refused | Failure::Deadline | Failure::Changed)) => {
                        Err(error)
                    }
                    _ => Ok(Outcome::LoginEnded),
                }
            }
            Work::Disconnect => {
                let _base = self.host.hold_profile()?;
                self.hold(current)?;
                platform::mark(&self.host.base.join(CLAUDE_CODE_DELETING))
                    .map_err(|_| Failure::Cleanup)?;
                self.found = None;
                self.settle(current)?;
                Ok(Outcome::Removed)
            }
            Work::Cleanup => {
                let _base = self.host.hold_profile()?;
                if platform::marker(&self.host.base.join(CLAUDE_CODE_DELETING))
                    .map_err(|_| Failure::Cleanup)?
                    .is_some()
                {
                    self.hold(current)?;
                    self.remove_marked()?;
                }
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
        let _held = platform::hold_chain(&self.host.base).map_err(|_| Failure::Spawn)?;
        self.hold(check)?;
        if !self.remove_marked()? {
            self.sweep()?;
        }
        Ok(())
    }

    fn remove_marked(&self) -> Result<bool, Failure> {
        // Something at the marker's name that isn't a valid marker asks for no deletion.
        let Some(marker) = platform::marker(&self.host.base.join(CLAUDE_CODE_DELETING))
            .map_err(|_| Failure::Cleanup)?
        else {
            return Ok(false);
        };
        self.host.check()?;
        if let Some(keychain) = self.host.keychain.as_deref() {
            remove_entries(keychain, &self.host.base).map_err(|_| Failure::Cleanup)?;
        }
        self.remove_logs()?;
        platform::remove_tree(&self.host.base.join(CLAUDE_CODE_DIR))
            .map_err(|_| Failure::Cleanup)?;
        platform::unmark(marker).map_err(|_| Failure::Cleanup)?;
        Ok(true)
    }

    /// Whether the status Claude Code printed says signed in. Where it keeps its sign-in in a
    /// keychain, that sign-in must be one Kumochi can find and so remove: the entry at this
    /// folder's first name, or Claude Code's own file in Kumochi's folder, which it falls back
    /// to. A sign-in anywhere else isn't used.
    fn signed_in(
        &self,
        stdout: &[u8],
        exit: u32,
        config: &Path,
        version: ClaudeVersion,
    ) -> Result<bool, Failure> {
        let signed_in =
            auth::parse_status(stdout, exit, config, version).map_err(Failure::Status)?;
        let Some(keychain) = self.host.keychain.as_deref().filter(|_| signed_in) else {
            return Ok(signed_in);
        };
        let [first, _] = policy::keychain_names(config).ok_or(Failure::Folders)?;
        if keychain.present(&first).map_err(|_| Failure::Spawn)? {
            return Ok(true);
        }
        match std::fs::symlink_metadata(config.join(".credentials.json")) {
            Ok(found) if found.is_file() => Ok(true),
            _ => Err(Failure::SignInStore),
        }
    }

    /// Before Kumochi's folder is deleted whole, deletes the log of each launch folder still in
    /// it. One that won't go keeps the folder, and so its name, for the next try.
    fn remove_logs(&self) -> Result<(), Failure> {
        let Some(home) = self.host.real_home().map_err(|_| Failure::Cleanup)? else {
            return Ok(());
        };
        let engine = self.host.base.join(CLAUDE_CODE_DIR).join(ENGINE_DIR);
        let entries = match std::fs::read_dir(engine) {
            Ok(entries) => entries,
            // Nothing there, or something that isn't a folder, holds no launch.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(());
            }
            Err(_) => return Err(Failure::Cleanup),
        };
        let names = entries.map(|entry| entry.map(|entry| entry.file_name()));
        remove_logs(&self.host.base, &home, names, || self.host.check().is_ok())
            .map_err(|_| self.host.check().err().unwrap_or(Failure::Cleanup))
    }

    /// Deletes what launches leave: every launch folder, and the session records and MCP logs
    /// Claude Code writes under its own config and cache. Only this lane runs launches, one at a
    /// time and never during a call, so each one here is left over. A missing or untrusted folder
    /// is left alone, and an entry that won't go yet stays for the next call.
    fn sweep(&self) -> Result<(), Failure> {
        let root = self.host.base.join(CLAUDE_CODE_DIR);
        let home = self.host.real_home()?;
        let engine = root.join(ENGINE_DIR);
        for folder in [
            engine.clone(),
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
                self.host.check()?;
                let path = entry.path();
                // A launch folder's log under the real home goes first, and keeps it if it can't.
                let log = match &home {
                    Some(home) if folder == engine => remove_log(home, &path),
                    _ => Ok(()),
                };
                if log.and_then(|()| platform::remove_tree(&path)).is_err() {
                    tracing::debug!("a launch's leftover stays for the next sweep");
                }
            }
        }
        Ok(())
    }

    /// The lane open and not stuck, and this brain's lock, taken on first use only while this
    /// brain holds the vault's.
    fn hold(&mut self, check: impl Fn(&Self) -> Result<(), Failure>) -> Result<(), Failure> {
        if self.stuck || self.closing.load(Ordering::Acquire) {
            return Err(Failure::Refused);
        }
        self.host.check()?;
        if self.guard.is_none() {
            let lock = claude::lane_lock(&self.host.base.join(CLAUDE_CODE_LOCK), &|| {
                check(self).is_ok() && self.host.check().is_ok()
            });
            check(self)?;
            self.host.check()?;
            self.guard = Some(Arc::new(lock.ok_or(Failure::Busy)?));
        }
        Ok(())
    }

    /// Everything that must hold before a start: the lane open and not stuck, this brain's
    /// lock, and Kumochi's folders made and held.
    fn preflight(&mut self) -> Result<Folders, Failure> {
        self.hold(|_| Ok(()))?;
        // No question is asked where its log under the real home couldn't be named, and so
        // removed. Every launch id is as long, so one stands for all.
        if let Some(home) = self.host.real_home()? {
            let work = supervisor::launch_folder(&self.host.base, LaunchId(0)).join("work");
            let log = policy::question_log(&home, &work).ok_or(Failure::Folders)?;
            // Nor where the deletion couldn't hold the folder the logs go in: every launch
            // folder would stay, and a Disconnect stay owed. One not there yet is Claude Code's
            // to make.
            let logs = log.parent().ok_or(Failure::Folders)?;
            if !matches!(
                platform::hold_chain(logs),
                Ok(_) | Err(platform::Untrusted::Missing)
            ) {
                return Err(Failure::Folders);
            }
        }
        // Nor where the names its sign-in would be kept under couldn't be told.
        if self.host.keychain.is_some() {
            policy::keychain_names(&config_folder(&self.host.base)).ok_or(Failure::Folders)?;
        }
        let folders = owned_folders(&self.host.base);
        self.host.check()?;
        folders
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
        let user = self.host.user_folders(entry)?;
        self.call_with(program, folders, user.as_ref(), entry, how)
    }

    /// [`Worker::call`] with the person's folders already read.
    fn call_with(
        &mut self,
        program: &Program,
        folders: &OwnedFolders,
        user: Option<&UserFolders>,
        entry: &EntryPoint<'_>,
        how: Call<'_>,
    ) -> Result<Option<CallOutput>, Failure> {
        let data = program.prepare(folders, user, entry)?;
        let work = match user {
            Some(UserFolders::SignIn { work, .. }) => work,
            _ => &folders.work,
        };
        self.run_call(&program.exe, work, &data, how)
    }

    fn run_call(
        &mut self,
        exe: &claude::Executable,
        work: &Path,
        data: &LaunchData,
        how: Call<'_>,
    ) -> Result<Option<CallOutput>, Failure> {
        let mut run =
            (how.run)(self.guard.clone().ok_or(Failure::Busy)?).map_err(|_| Failure::Spawn)?;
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
        let launch = data.launch(Borrow::borrow(exe), work, how.stdio);
        let (stdin, stdout, stderr) =
            match run.start(&self.host.parent, &launch, &|| remaining().ok()) {
                Ok(pipes) => pipes,
                Err(error) => {
                    let failure = remaining().err().unwrap_or(if error.changed {
                        Failure::Changed
                    } else {
                        Failure::Spawn
                    });
                    if error.needs_end && run.end(self.host.terminate, PIPE_GRACE).is_err() {
                        self.stuck = true;
                        return Err(Failure::Refused);
                    }
                    return Err(failure);
                }
            };
        drop(stdin);
        let stdout = stdout.map(|pipe| drain(pipe, how.cap, how.cap));
        let stderr = stderr.map(|pipe| drain(pipe, 0, STDERR_CAP));
        let exited = loop {
            let Ok(left) = remaining() else { break false };
            match run.exits_within(POLL.min(left)) {
                Ok(true) => break true,
                Ok(false) => {}
                Err(_) => break false,
            }
        };
        let exit = exited.then(|| run.exit_code()).flatten();
        // Whatever the root left running ends here, and nothing else starts until it has.
        if run.end(self.host.terminate, PIPE_GRACE).is_err() {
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

type CallOutput = (u32, Vec<u8>);

/// How one call runs.
#[derive(Clone, Copy)]
struct Call<'a> {
    /// The generation it runs for; a newer one ends it.
    generation: u64,
    /// What holds its processes.
    run: fn(Arc<claude::Lock>) -> io::Result<Run>,
    stdio: Stdio,
    /// stdout's cap.
    cap: usize,
    deadline: Duration,
    recheck: Option<&'a Recheck>,
}

/// Kumochi's Claude Code folder and the folders in it, each owner-only and private, made if
/// missing and held, under `base` held from the volume root.
fn owned_folders(base: &Path) -> Result<Folders, Failure> {
    let profile = claude::hold_chain(base).map_err(|_| Failure::Spawn)?;
    let root = base.join(CLAUDE_CODE_DIR);
    let paths = OwnedFolders {
        config: config_folder(base),
        profile: root.join("profile"),
        appdata: root.join("appdata"),
        local_appdata: root.join("local"),
        tmp: root.join("tmp"),
        work: root.join("work"),
    };
    let held = claude::hold_folders(
        profile,
        &root,
        &[
            &paths.config,
            &paths.profile,
            &paths.appdata,
            &paths.local_appdata,
            &paths.tmp,
            &paths.work,
        ],
    )
    .map_err(|error| Failure::folder(base, error))?;
    Ok(Folders { paths, held })
}

/// A pipe read to its end: the bytes kept, whether it gave more than its cap, and whether a read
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

/// Reads `pipe` to its end on a thread, keeping its first `keep` bytes and no others; the
/// receiver gets them once it has ended, and whether the pipe gave more than `cap`. A sign-in
/// keeps none of either pipe, and no call keeps any of stderr: the link and the code Claude Code
/// prints there are the person's.
fn drain(
    mut pipe: impl Read + Send + 'static,
    keep: usize,
    cap: usize,
) -> std_mpsc::Receiver<Drained> {
    let (done, drained) = std_mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("claude-code-pipe".to_owned())
        .spawn(move || {
            let mut bytes = Vec::new();
            let mut read_so_far = 0_usize;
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
                        let room = keep.saturating_sub(bytes.len()).min(read);
                        bytes.extend_from_slice(&chunk[..room]);
                        read_so_far = read_so_far.saturating_add(read);
                        // The next read can wait as long as a sign-in does.
                        chunk[..read].zeroize();
                    }
                }
            }
            done.send(Drained {
                bytes,
                over: read_so_far > cap,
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
pub(crate) mod macos_tests;

#[cfg(test)]
pub(crate) mod tests;
