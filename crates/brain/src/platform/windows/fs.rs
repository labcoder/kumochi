//! File operations the store needs with guarantees std doesn't give.

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_FUNCTION, ERROR_LOCK_VIOLATION, ERROR_NOT_SUPPORTED, ERROR_SHARING_VIOLATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

/// Moves `from` over `to` and returns only once the move is on disk. Unlike `std::fs::rename`,
/// it never falls back to replacing a file another process still has open.
///
/// # Errors
/// Fails when either file is held or the move fails.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    move_file(from, to, MOVEFILE_REPLACE_EXISTING)
}

/// Moves a flushed sibling into an empty destination without replacement or a copy fallback. A
/// scanner or indexer that opens the new file blocks the move while it reads, so that is waited
/// out for about a second.
pub(crate) fn publish_file(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 1..PUBLISH_ATTEMPTS {
        match move_file(from, to, 0) {
            Err(error) if held(&error) => thread::sleep(PUBLISH_PAUSE),
            moved => return moved,
        }
    }
    move_file(from, to, 0)
}

const PUBLISH_ATTEMPTS: u32 = 20;
const PUBLISH_PAUSE: Duration = Duration::from_millis(50);

/// Whether another handle on the file briefly blocks a move.
fn held(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION]
            .iter()
            .any(|held| held.cast_signed() == code)
    })
}

/// Flushes a published file and its metadata to disk.
pub(crate) fn confirm_file(path: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()
}

fn move_file(from: &Path, to: &Path, flags: u32) -> io::Result<()> {
    let from = wide(from);
    let to = wide(to);
    // SAFETY: both paths are NUL-terminated and outlive the call.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags | MOVEFILE_WRITE_THROUGH) };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Bytes this user may still write on the volume holding `dir`.
///
/// # Errors
/// Fails when the volume can't be queried.
pub fn free_space(dir: &Path) -> io::Result<u64> {
    let dir = wide(dir);
    let mut free = 0;
    // SAFETY: `dir` is NUL-terminated and outlives the call; `free` is a writable u64 and the
    // totals aren't asked for.
    let queried = unsafe {
        GetDiskFreeSpaceExW(
            dir.as_ptr(),
            &raw mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if queried == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}

/// [`free_space`] of `dir`, the held model folder's path: Windows' held handles already deny
/// renaming it.
///
/// # Errors
/// As [`free_space`].
pub fn model_free_space(dir: &Path, _: &File) -> io::Result<u64> {
    free_space(dir)
}

/// Whether a hard link failed because the volume has none, as on FAT and some network shares.
#[must_use]
pub fn links_unsupported(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        [ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED]
            .iter()
            .any(|unsupported| unsupported.cast_signed() == code)
    })
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::path::Path;
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    use super::publish_file;

    /// Opens `path` the way a scanner does, so it can't be moved until the handle drops.
    fn hold(path: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .expect("held")
    }

    #[test]
    fn a_publication_waits_out_a_brief_hold_on_the_new_file() {
        let scratch = crate::scratch::dir("publish-brief-hold");
        let (from, to) = (scratch.join("next"), scratch.join("current"));
        fs::write(&from, b"copy").expect("staged");
        let held = hold(&from);
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let published = publish_file(&from, &to);
        release.join().expect("released");
        published.expect("published once the hold ended");
        assert_eq!(fs::read(&to).expect("published"), b"copy");
        assert!(!from.exists(), "moved, not copied");
    }

    #[test]
    fn a_publication_held_past_its_retries_moves_nothing() {
        let scratch = crate::scratch::dir("publish-held");
        let (from, to) = (scratch.join("next"), scratch.join("current"));
        fs::write(&from, b"copy").expect("staged");
        let held = hold(&from);
        let error = publish_file(&from, &to).expect_err("still held");
        drop(held);
        assert_eq!(
            error.raw_os_error(),
            Some(ERROR_SHARING_VIOLATION.cast_signed())
        );
        assert_eq!(fs::read(&from).expect("staged copy kept"), b"copy");
        assert!(!to.exists(), "nothing published");
    }
}
