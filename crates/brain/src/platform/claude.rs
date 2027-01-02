use std::fs::File;
use std::io::{self, PipeReader, PipeWriter};
use std::path::Path;

use super::Untrusted;

/// Why no usable install was found. It carries no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FindError {
    /// None of the paths holds a file.
    NotFound,
    /// A path isn't an admitted native install.
    #[cfg_attr(
        not(any(test, windows, target_os = "macos")),
        expect(dead_code, reason = "no native Claude Code discovery")
    )]
    Shim,
    /// The native image couldn't be verified against the vendor.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only Mac discovery verifies a vendor signature")
    )]
    Untrusted,
}

#[cfg(windows)]
mod job;
#[cfg(windows)]
pub(crate) use super::Job as Membership;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) struct Membership;

#[cfg(all(test, target_os = "macos"))]
pub(crate) use super::macos::claude_group::tests::{ROOT, wait_for};
#[cfg(target_os = "macos")]
pub(crate) use super::macos::claude_group::{Image as Executable, Run, bridge, bridge::Membership};
#[cfg(not(target_os = "macos"))]
pub(crate) type Executable = std::path::PathBuf;
#[cfg(not(target_os = "macos"))]
pub(crate) mod bridge;
#[cfg(windows)]
pub(crate) use job::Run;
#[cfg(all(windows, test))]
pub(crate) use job::end_call;
#[cfg(not(any(windows, target_os = "macos")))]
mod unsupported;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use unsupported::Run;

#[cfg(target_os = "macos")]
pub(crate) fn discover() -> Result<Executable, FindError> {
    let home = kumochi_storage::account_home().map_err(|_| FindError::NotFound)?;
    Executable::installed(&home)
}

#[cfg(not(target_os = "macos"))]
pub(crate) type Parent = std::sync::Arc<super::Job>;

#[cfg(not(target_os = "macos"))]
pub(crate) fn intact(_: &Parent) -> bool {
    true
}

#[cfg(target_os = "macos")]
pub(crate) enum Parent {
    Bound(std::sync::Arc<super::InstanceLock>),
    /// A stand-in a test can take custody from while a call runs.
    #[cfg(test)]
    Fixture(std::sync::Arc<std::sync::atomic::AtomicBool>),
}

#[cfg(target_os = "macos")]
pub(crate) fn intact(parent: &Parent) -> bool {
    match parent {
        Parent::Bound(lock) => lock.intact(),
        #[cfg(test)]
        Parent::Fixture(intact) => intact.load(std::sync::atomic::Ordering::Acquire),
    }
}

pub(crate) type StandardPipes = (Option<PipeWriter>, Option<PipeReader>, Option<PipeReader>);

#[derive(Debug, Default)]
pub(crate) struct StartFailed {
    pub(crate) needs_end: bool,
    pub(crate) changed: bool,
}

#[cfg(not(target_os = "macos"))]
pub(crate) use super::{SessionLock as Lock, hold_chain};
#[cfg(target_os = "macos")]
pub(crate) use kumochi_storage::hold_local_chain as hold_chain;

#[cfg(not(target_os = "macos"))]
pub(crate) fn lane_lock(path: &Path, _: &dyn Fn() -> bool) -> Option<Lock> {
    Lock::try_acquire(path).ok()
}

#[cfg(target_os = "macos")]
pub(crate) type Lock = File;

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn lock(path: &Path) -> Option<Lock> {
    let file = super::hold_or_create_plain(path).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

#[cfg(target_os = "macos")]
pub(crate) fn lane_lock(path: &Path, live: &dyn Fn() -> bool) -> Option<Lock> {
    use super::unix::process::{EMPTY_TIMEOUT, POLL};
    use std::time::Instant;

    let by = Instant::now() + EMPTY_TIMEOUT;
    while live() && Instant::now() < by {
        let file = super::hold_or_create_plain(path).ok()?;
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
        std::thread::sleep(POLL.min(by.checked_duration_since(Instant::now())?));
    }
    None
}

pub(crate) fn hold_folders(
    mut held: Vec<File>,
    root: &Path,
    children: &[&Path],
) -> Result<Vec<File>, Untrusted> {
    #[cfg(not(target_os = "macos"))]
    let chain = held.len();
    held.push(super::owner_only_dir(root)?);
    #[cfg(target_os = "macos")]
    kumochi_storage::private_tree(root)?;
    for dir in children {
        held.push(super::owner_only_dir(dir)?);
    }
    #[cfg(not(target_os = "macos"))]
    held[chain..].iter().try_for_each(super::private_dir)?;
    Ok(held)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn write_config(path: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::write(path, bytes)
}

#[cfg(target_os = "macos")]
pub(crate) fn write_config(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // The tree walk checks sync flags from the work folder down, not on its ancestors.
    let _held = hold_chain(parent).map_err(|_| io::ErrorKind::PermissionDenied)?;
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW_ANY)
        .mode(0o600)
        .open(path)?;
    kumochi_storage::private_tree(parent).map_err(|_| io::ErrorKind::PermissionDenied)?;
    file.write_all(bytes)
}
