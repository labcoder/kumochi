//! The launch contract shared by the native and unavailable process adapters.

use std::ffi::OsString;
use std::fmt;
#[cfg(not(target_os = "macos"))]
use std::fs::File;
use std::io::{PipeReader, PipeWriter};
use std::path::Path;

use super::Mode;

#[cfg(not(windows))]
mod unsupported;

#[cfg(target_os = "macos")]
pub use super::unix::process::claude::system_env;
#[cfg(target_os = "macos")]
pub use super::unix::process::{Helper, Job};
#[cfg(windows)]
pub(crate) use super::windows::spawn_if;
#[cfg(windows)]
pub use super::windows::{
    Container, Helper, Job, launch_detached, run_installer, spawn, system_env,
};
#[cfg(not(windows))]
pub use unsupported::{Container, launch_detached, quiet_failures, spawn};
#[cfg(not(any(windows, target_os = "macos")))]
pub use unsupported::{Helper, Job};
#[cfg(not(any(windows, target_os = "macos")))]
pub use unsupported::{run_installer, system_env};

/// The helpers' job, which only macOS makes under the edition's helpers lock.
#[cfg(target_os = "macos")]
pub(crate) type HelpersJob = Job;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use super::unix::process::KillRefused;
#[cfg(target_os = "macos")]
pub(crate) use super::unix::process::admit_helpers;

/// The incarnation that won the parent-bound commit, available to its helper launcher.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LeafLaunch(
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only the Mac exchanges leaf launch records")
    )]
    u64,
);

impl LeafLaunch {
    pub(crate) const fn committed(
        _: crate::shell_process::Committed,
        incarnation: kumochi_protocol::message::Incarnation,
    ) -> Self {
        Self(incarnation.0)
    }

    #[cfg(target_os = "macos")]
    pub(super) const fn id(self) -> u64 {
        self.0
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(in crate::platform) const fn fixture() -> Self {
        Self(42)
    }
}

/// The image the helpers' job admitted and the job itself, as a supervisor starts its worker.
///
/// # Errors
/// `Unsupported` for a job that admitted no image, which only a test makes.
#[cfg(target_os = "macos")]
pub(crate) fn helpers_start(
    job: std::sync::Arc<HelpersJob>,
) -> std::io::Result<(std::path::PathBuf, std::sync::Arc<Job>)> {
    let image = job
        .image()
        .ok_or(std::io::ErrorKind::Unsupported)?
        .to_owned();
    Ok((image, job))
}

/// A job of one voice worker's own, beside the brain's, so the voice can be ended and seen to exit
/// alone. macOS can't cap how many processes run in it.
///
/// # Errors
/// As [`Job`]'s constructors.
#[cfg(target_os = "macos")]
pub(crate) fn voice_job() -> std::io::Result<Job> {
    Job::own()
}

/// A job of one voice worker's own, nested in the brain's, which refuses a second process.
///
/// # Errors
/// As [`Job::limited`].
#[cfg(not(target_os = "macos"))]
pub(crate) fn voice_job() -> std::io::Result<Job> {
    Job::limited(1)
}

/// The helpers' job, which only macOS makes.
#[cfg(not(target_os = "macos"))]
pub(crate) enum HelpersJob {}

/// No helpers' job exists here to start a worker in.
#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::needless_pass_by_value,
    reason = "the macOS helpers_start's signature, which hands the job on"
)]
pub(crate) fn helpers_start(
    job: std::sync::Arc<HelpersJob>,
) -> std::io::Result<(std::path::PathBuf, std::sync::Arc<Job>)> {
    match *job {}
}

#[cfg(not(target_os = "macos"))]
impl HelpersJob {
    pub(crate) fn refuse(&self) {
        match *self {}
    }

    pub(crate) fn retire_by(&self, _: std::time::Instant) -> std::io::Result<()> {
        match *self {}
    }

    pub(crate) fn all_reaped(&self) -> std::io::Result<()> {
        match *self {}
    }
}

/// No helpers lock is admitted here, so no helpers' job is made.
///
/// # Errors
/// Always `Unsupported`.
#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the macOS admit_helpers' signature, which gives a busy lock's file back"
)]
pub(crate) fn admit_helpers(
    _: File,
    _: std::path::PathBuf,
    _: LeafLaunch,
) -> Result<std::io::Result<HelpersJob>, File> {
    Ok(Err(std::io::ErrorKind::Unsupported.into()))
}

/// The containment guarantees of a configured process adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainmentTier {
    /// Windows Job membership and kill on close.
    Kernel,
    /// A private process group and the brain's original-parent watch.
    Group,
}

impl ContainmentTier {
    /// Whether this tier meets a feature that needs `need`: Kernel holds Group, Group only Group.
    #[must_use]
    pub const fn holds(self, need: Self) -> bool {
        matches!((self, need), (Self::Kernel, _) | (Self::Group, Self::Group))
    }
}

/// Availability is not permission to launch or proof of custody of a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Containment {
    /// There is no adapter for this launch mode.
    Unsupported,
    /// This mode can attempt to acquire the tier's native custody.
    RuntimeEnabled(ContainmentTier),
}

/// Reports the adapter for a launch mode, without changing runtime admission.
#[must_use]
pub const fn containment(mode: Mode) -> Containment {
    super::launch_containment(mode)
}

/// Exercises the real parent watch in the shell's isolated headless child fixture.
///
/// # Errors
/// Returns an error if the watch cannot arm, the ready notice fails, or confirmed parent loss
/// fails to close the admission gate before the deadline.
#[cfg(all(target_os = "macos", debug_assertions, feature = "test-support"))]
pub fn group_parent_fixture(
    by: std::time::Instant,
    ready: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::io;

    use crate::shell_process::{ShellProcess, Verdict};

    let shell = ShellProcess::arm_parent().map_err(io::Error::other)?;
    shell
        .fence()
        .map_err(|_| io::Error::other("watch not armed"))?;
    let mut loss = shell
        .loss()
        .ok_or_else(|| io::Error::other("missing parent watch"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    ready()?;
    let verdict = runtime
        .block_on(async { tokio::time::timeout_at(by.into(), Verdict::wait(&mut loss)).await })?;
    if verdict != Verdict::Exited
        || shell.fence() != Err(Verdict::Exited)
        || shell.claim_commit().is_some()
    {
        return Err(io::Error::other("parent loss did not close admission"));
    }
    Ok(())
}

pub use kumochi_process::ChildPipes;

/// What to start and how.
pub struct Launch<'a, E: ?Sized = Path> {
    /// The absolute path of the executable; it's also `argv[0]`.
    pub exe: &'a E,
    /// The arguments after `argv[0]`, quoted so `CommandLineToArgvW` gives them back exactly.
    pub args: &'a [OsString],
    /// The child's working folder.
    pub cwd: &'a Path,
    /// The child's whole environment; nothing is inherited.
    pub env: &'a [(OsString, OsString)],
    /// Its standard handles.
    pub stdio: Stdio,
    /// The jobs it starts in; later jobs nest in earlier ones.
    pub jobs: &'a [&'a Job],
}

impl fmt::Debug for Launch<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Counts only: argument and environment values stay out of logs.
        f.debug_struct("Launch")
            .field("exe", &self.exe)
            .field("args", &self.args.len())
            .field("env", &self.env.len())
            .field("stdio", &self.stdio)
            .field("jobs", &self.jobs.len())
            .finish_non_exhaustive()
    }
}

/// A child's standard handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stdio {
    /// Three anonymous pipes to the brain; no window.
    Piped,
    /// The `NUL` device for all three; no window.
    Null,
    /// A new visible console with its own handles, for `claude auth login` only, so a prompt or
    /// a fallback URL is answerable. The brain sees none of it.
    Console,
}

/// A started child and the brain's ends of its pipes, for [`Stdio::Piped`].
pub struct Spawned {
    /// The process.
    pub process: Helper,
    /// Writes to its stdin.
    pub stdin: Option<PipeWriter>,
    /// Reads its stdout.
    pub stdout: Option<PipeReader>,
    /// Reads its stderr.
    pub stderr: Option<PipeReader>,
}

impl fmt::Debug for Spawned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spawned")
            .field("pid", &self.process.pid())
            .field("stdin", &self.stdin.is_some())
            .field("stdout", &self.stdout.is_some())
            .field("stderr", &self.stderr.is_some())
            .finish()
    }
}
