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
