//! No launch can produce a contained process without a native adapter.

#[cfg(not(target_os = "macos"))]
use std::convert::Infallible;
#[cfg(not(target_os = "macos"))]
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Child;
#[cfg(not(target_os = "macos"))]
use std::time::Duration;

#[cfg(not(target_os = "macos"))]
use super::ChildPipes;
use super::{Launch, Spawned};

/// Owns native process containment. No value exists without a containment adapter.
#[cfg(not(target_os = "macos"))]
#[derive(Debug)]
pub struct Job(Infallible);

#[cfg(not(target_os = "macos"))]
impl Job {
    /// Creates process containment.
    ///
    /// # Errors
    /// Returns `Unsupported` without starting anything.
    pub fn new() -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Creates process containment with a process limit.
    ///
    /// # Errors
    /// Returns `Unsupported` without starting anything.
    pub fn limited(_: u32) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn is_shut_down(&self) -> bool {
        match self.0 {}
    }

    pub(crate) fn shut_down(&self) -> io::Result<()> {
        match self.0 {}
    }

    /// Refuses new processes from now on, then ends the contained ones and waits for them to exit.
    ///
    /// # Errors
    /// On platforms where a job exists, returns an error if termination can't be confirmed.
    pub fn terminate(&self) -> io::Result<()> {
        match self.0 {}
    }

    /// Starts a helper with piped input and output in the supplied jobs.
    ///
    /// # Errors
    /// Returns `Unsupported` before creating a process or pipe.
    pub fn spawn_piped(_: &Path, _: &str, _: &[&Self]) -> io::Result<(Helper, ChildPipes)> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Starts a helper in a container, which can't exist here.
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
}

/// A network-less worker container. Only Windows has one, an `AppContainer`; the macOS adapter
/// isn't written, so the GPU voice, its only user, doesn't start here.
#[derive(Debug)]
pub enum Container {}

impl Container {
    /// Opens the container `name`.
    ///
    /// # Errors
    /// Returns `Unsupported`.
    pub fn open(_: &str) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Whether this process runs in a container with no capabilities; none does here.
    #[must_use]
    pub const fn holds_this_process() -> bool {
        false
    }

    /// Deletes the container `name`; none exists here.
    ///
    /// # Errors
    /// None.
    pub fn delete(_: &str) -> io::Result<()> {
        Ok(())
    }

    /// Lets the container read and run the file `path`.
    ///
    /// # Errors
    /// None: no container exists.
    pub fn grant_file(&self, _: &Path) -> io::Result<()> {
        match *self {}
    }

    /// Lets the container read and run the folder `path` and what it holds.
    ///
    /// # Errors
    /// None: no container exists.
    pub fn grant_folder(&self, _: &Path) -> io::Result<()> {
        match *self {}
    }
}

/// A handle to a contained process; it cannot exist without a containment adapter.
#[cfg(not(target_os = "macos"))]
#[derive(Debug)]
pub struct Helper(Infallible);

#[cfg(not(target_os = "macos"))]
impl Helper {
    pub(crate) const fn admit(&mut self) -> io::Result<()> {
        match self.0 {}
    }

    /// The helper's process id.
    #[must_use]
    pub const fn pid(&self) -> u32 {
        match self.0 {}
    }

    /// Requests termination.
    ///
    /// # Errors
    /// On platforms with a helper adapter, fails if termination can't be requested.
    pub fn terminate(&self) -> io::Result<()> {
        match self.0 {}
    }

    /// The exit code of a process that has exited.
    ///
    /// # Errors
    /// On platforms with a helper adapter, fails if the OS can't report the code.
    pub fn exit_code(&self) -> io::Result<u32> {
        match self.0 {}
    }

    /// Whether the process exits within the deadline.
    ///
    /// # Errors
    /// On platforms with a helper adapter, fails if the wait itself fails.
    pub fn exits_within(&self, _: Duration) -> io::Result<bool> {
        match self.0 {}
    }
}

/// Starts an explicitly configured, contained process.
///
/// # Errors
/// Returns `Unsupported` before creating a process or pipe.
pub fn spawn(_: &Launch<'_>) -> io::Result<Spawned> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Starts the shell outside the brain's process group.
///
/// # Errors
/// Returns `Unsupported` without creating a process.
pub fn launch_detached(_: &Path, _: &[&str], _: &[(&str, &str)]) -> io::Result<Child> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Installs a newer version. Windows starts its installer and the Mac's brain installs itself.
///
/// # Errors
/// Returns `Unsupported` without creating a process.
#[cfg(not(target_os = "macos"))]
pub fn run_installer(_: &Path, _: &std::fs::File, _: std::fs::File) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Returns the OS-supplied values an explicitly configured helper can inherit.
///
/// # Errors
/// Returns `Unsupported` rather than inheriting or guessing values.
#[cfg(not(target_os = "macos"))]
pub fn system_env() -> io::Result<Vec<(OsString, OsString)>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Nothing to quiet: no contained worker serves here.
pub const fn quiet_failures() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Stdio;

    #[test]
    fn native_starts_refuse_without_containment() {
        let path = Path::new("");
        let launch = Launch {
            exe: path,
            args: &[],
            cwd: path,
            env: &[],
            stdio: Stdio::Piped,
            jobs: &[],
        };

        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            Job::new().expect_err("no containment").kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            spawn(&launch).expect_err("no child").kind(),
            io::ErrorKind::Unsupported
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            Job::spawn_piped(path, "", &[])
                .expect_err("no helper or pipes")
                .kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            launch_detached(path, &[], &[])
                .expect_err("no shell")
                .kind(),
            io::ErrorKind::Unsupported
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            system_env().expect_err("no inherited environment").kind(),
            io::ErrorKind::Unsupported
        );
    }
}
