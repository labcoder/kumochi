//! The spawn lock, Mac signing information and Windows process primitives.

use std::fs::File;
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

static SPAWN: Mutex<()> = Mutex::new(());

/// Serializes every process start that can inherit handles. A handle made inheritable for one
/// child leaks into any other child created while it is, so std `Command` and dependencies that
/// spawn (the browser launch) take this guard too.
pub fn spawn_lock() -> MutexGuard<'static, ()> {
    SPAWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`spawn_lock`], waiting only while `remaining` gives time left.
///
/// # Errors
/// `Interrupted` once `remaining` gives none before the lock is free.
pub fn spawn_lock_until(
    remaining: &dyn Fn() -> Option<Duration>,
) -> std::io::Result<MutexGuard<'static, ()>> {
    lock_until(&SPAWN, remaining)
}

/// Takes `lock`, waiting only while `remaining` gives time left; a poisoned lock is taken too.
///
/// # Errors
/// `Interrupted` once `remaining` gives none, even when the lock is free.
pub fn lock_until<'a, T>(
    lock: &'a Mutex<T>,
    remaining: &dyn Fn() -> Option<Duration>,
) -> std::io::Result<MutexGuard<'a, T>> {
    loop {
        let guard = match lock.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        let left = remaining().ok_or(std::io::ErrorKind::Interrupted)?;
        if let Some(guard) = guard {
            return Ok(guard);
        }
        std::thread::sleep(left.min(Duration::from_millis(5)));
    }
}

/// Waits at most `within` for `child` to end and gives its exit code. One still running then is
/// ended first and gives none, so nothing it would have done comes later.
///
/// # Errors
/// Fails when the child can't be asked, ended or waited for.
pub fn ended_within(
    mut child: std::process::Child,
    within: Duration,
) -> std::io::Result<Option<i32>> {
    let by = std::time::Instant::now() + within;
    loop {
        if let Some(ended) = child.try_wait()? {
            return Ok(ended.code());
        }
        if std::time::Instant::now() >= by {
            child.kill()?;
            return child.wait().map(|_| None);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The parent's non-inheritable ends of a helper's stdin and stdout pipes.
#[derive(Debug)]
pub struct ChildPipes {
    /// Writes to the child's stdin.
    pub stdin: File,
    /// Reads the child's stdout.
    pub stdout: File,
}

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "reads Security's retained signing dictionary")]
mod signing;
#[cfg(target_os = "macos")]
pub use signing::{APP_SANDBOX, APPLE_DEVELOPMENT, AppleSigner, SigningInfo, sandbox_only};

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Win32 process, job and security APIs stay in platform"
)]
mod windows;

#[cfg(windows)]
pub use windows::*;

/// A buffer kept out of crash dumps. Only Windows Error Reporting lets a process exclude its own
/// blocks, so elsewhere no registration is ever made and this can't exist.
#[cfg(not(windows))]
#[derive(Debug)]
pub enum DumpExclusion {}

#[cfg(not(windows))]
impl DumpExclusion {
    /// Never registers anything here.
    #[must_use]
    pub fn new(_start: *const u8, _len: usize) -> Option<Self> {
        None
    }

    /// Never called: nothing is registered here.
    pub fn end(self, _wiped: &[u8]) {
        match self {}
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::ended_within;

    /// The child a test starts to wait on: this test binary, running this test alone. Told to
    /// by `KUMOCHI_TEST_WAITS`, it goes on long past any limit that test sets.
    #[test]
    fn a_child_that_waits() {
        if std::env::var_os("KUMOCHI_TEST_WAITS").is_some() {
            std::thread::sleep(Duration::from_secs(120));
        }
    }

    /// A one-shot that ends gives its exit code, and one that doesn't is ended at the limit
    /// and gives none. Without the limit a brain that hangs would keep Kumochi from opening.
    #[test]
    fn a_child_is_waited_for_until_it_ends_or_its_limit_passes() {
        let child = |waits: bool| {
            let mut child = std::process::Command::new(std::env::current_exe().expect("this"));
            child.args(["--exact", "platform::tests::a_child_that_waits"]);
            child.stdout(std::process::Stdio::null());
            if waits {
                child.env("KUMOCHI_TEST_WAITS", "1");
            }
            child.spawn().expect("started")
        };
        let ended = ended_within(child(false), Duration::from_secs(60));
        assert_eq!(ended.expect("waited"), Some(0), "it ended by itself");
        let started = std::time::Instant::now();
        let ended = ended_within(child(true), Duration::from_millis(300));
        assert_eq!(ended.expect("waited"), None, "it went on past the limit");
        assert!(started.elapsed() < Duration::from_secs(60), "the limit");
    }
}
