//! File operations the store needs with guarantees std doesn't give.

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_SHARING_VIOLATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_REPARSE_POINT, GetDiskFreeSpaceExW, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

/// Moves `from` over `to` and returns only once the move is on disk. Unlike `std::fs::rename`,
/// it never falls back to replacing a file another process still has open.
///
/// # Errors
/// Fails when either file is held or the move fails.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    move_file(from, to, MOVEFILE_REPLACE_EXISTING)
}

/// Whether this host can replace the store's file, which a purge's swap needs.
pub const STORE_SWAP: bool = true;

/// Moves a flushed sibling into an empty destination without replacement or a copy fallback. A
/// scanner or indexer that opens the new file blocks the move while it reads, so that is waited
/// out for about a second.
pub(crate) fn publish_file(from: &Path, to: &Path) -> io::Result<()> {
    waiting_out_holds(|| move_file(from, to, 0), || thread::sleep(HOLD_PAUSE))
}

/// Whether the entry named `path` is a regular file, not following a link there.
///
/// # Errors
/// Fails as `std::fs::symlink_metadata` does: `NotFound` only when nothing is named `path`.
pub(crate) fn entry_is_file(path: &Path) -> io::Result<bool> {
    std::fs::symlink_metadata(path).map(|metadata| metadata.is_file())
}

/// The length of the file at `path`, through a link at it.
///
/// # Errors
/// Fails as `std::fs::metadata` does, with `NotFound` when nothing is there.
pub(crate) fn len(path: &Path) -> io::Result<u64> {
    std::fs::metadata(path).map(|metadata| metadata.len())
}

/// Creates an empty file at `path`, never over anything already there.
///
/// # Errors
/// Fails with `AlreadyExists` when something is named `path`, or as the create fails.
pub(crate) fn create_new_file(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;

    // A link at the name, even a dangling one, is a name already there: never its target made.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map(drop)
}

/// Gives the file at `from` the second name `to`, never over a name already there.
///
/// # Errors
/// Fails as `std::fs::hard_link` does, with `AlreadyExists` when `to` is there.
pub(crate) fn link_file(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to)
}

/// Removes the file at `path`, or the link there.
///
/// # Errors
/// Fails as `std::fs::remove_file` does, with `NotFound` when nothing is there.
pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
    std::fs::remove_file(path)
}

/// Flushes a just-written file's contents and metadata to disk, waiting out a scanner's hold as
/// [`publish_file`] does.
pub(crate) fn flush_file(path: &Path) -> io::Result<()> {
    waiting_out_holds(
        || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)?
                .sync_all()
        },
        || thread::sleep(HOLD_PAUSE),
    )
}

const HOLD_ATTEMPTS: u32 = 20;
const HOLD_PAUSE: Duration = Duration::from_millis(50);

/// Runs `op` until it ends other than by another handle's hold on its file, at most
/// [`HOLD_ATTEMPTS`] times, pausing between runs.
fn waiting_out_holds<T>(
    mut op: impl FnMut() -> io::Result<T>,
    mut pause: impl FnMut(),
) -> io::Result<T> {
    for _ in 1..HOLD_ATTEMPTS {
        match op() {
            Err(error) if is_held(&error) => pause(),
            done => return done,
        }
    }
    op()
}

/// Whether another handle on the file, opened without the sharing this one needs, blocks it.
pub(crate) fn is_held(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.cast_signed())
}

/// Makes a published file's name durable by flushing the file itself, waiting out a scanner's hold
/// as [`flush_file`] does. Win32 documents a file's flush as what stores its metadata changes, and
/// no folder flush. Unlike on Unix, closing this handle releases nothing SQLite holds: its
/// `LockFileEx` locks belong to its own handle.
pub(crate) fn confirm_file(path: &Path) -> io::Result<()> {
    flush_file(path)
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
    use std::io;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::path::Path;
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
        ERROR_SHARING_VIOLATION,
    };
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    use super::{confirm_file, create_new_file, flush_file, publish_file, waiting_out_holds};

    /// Opens `path` the way a scanner does, so it can't be moved or opened for writing until the
    /// handle drops.
    fn hold(path: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .expect("held")
    }

    /// A link at the name, even one whose target is missing, is a name already there: the
    /// exclusive create neither follows it nor makes its target.
    #[test]
    fn an_exclusive_create_refuses_a_dangling_link_and_makes_no_target() {
        let scratch = crate::scratch::dir("create-new-link");
        let (target, link) = (scratch.join("target"), scratch.join("kumochi.db"));
        crate::platform::test_symlink_file(&target, &link).expect("a dangling link");
        assert_eq!(
            create_new_file(&link).map_err(|error| error.kind()),
            Err(io::ErrorKind::AlreadyExists)
        );
        assert!(!target.exists(), "the link's target wasn't made");
        create_new_file(&target).expect("a free name is made");
        assert_eq!(
            create_new_file(&target).map_err(|error| error.kind()),
            Err(io::ErrorKind::AlreadyExists)
        );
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
    fn only_a_sharing_violation_is_waited_out_and_only_twenty_times() {
        for (code, runs) in [
            (ERROR_SHARING_VIOLATION, 20),
            (ERROR_LOCK_VIOLATION, 1),
            (ERROR_ACCESS_DENIED, 1),
            (ERROR_FILE_NOT_FOUND, 1),
            (ERROR_ALREADY_EXISTS, 1),
        ] {
            let code = code.cast_signed();
            let (mut ran, mut paused) = (0, 0);
            let error = waiting_out_holds(
                || -> io::Result<()> {
                    ran += 1;
                    Err(io::Error::from_raw_os_error(code))
                },
                || paused += 1,
            )
            .expect_err("never succeeds");
            assert_eq!(
                (error.raw_os_error(), ran, paused),
                (Some(code), runs, runs - 1),
                "error {code}"
            );
        }
    }

    #[test]
    fn a_hold_that_ends_gives_the_operation_s_own_result() {
        let mut ran = 0;
        let done = waiting_out_holds(
            || {
                ran += 1;
                if ran < 3 {
                    Err(io::Error::from_raw_os_error(
                        ERROR_SHARING_VIOLATION.cast_signed(),
                    ))
                } else {
                    Ok(7)
                }
            },
            || {},
        );
        assert_eq!((done.expect("the hold ended"), ran), (7, 3));
    }

    #[test]
    fn a_flush_waits_out_a_brief_hold_on_the_new_file() {
        let scratch = crate::scratch::dir("flush-brief-hold");
        let staged = scratch.join("next");
        fs::write(&staged, b"copy").expect("staged");
        let held = hold(&staged);
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let flushed = flush_file(&staged);
        release.join().expect("released");
        flushed.expect("flushed once the hold ended");
        assert_eq!(fs::read(&staged).expect("staged"), b"copy");
    }

    #[test]
    fn confirming_flushes_the_published_file_itself() {
        let scratch = crate::scratch::dir("confirm-missing");
        assert_eq!(
            confirm_file(&scratch.join("history.db"))
                .expect_err("nothing to flush")
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn confirming_waits_out_a_brief_hold_on_the_published_file() {
        let scratch = crate::scratch::dir("confirm-brief-hold");
        let db = scratch.join("history.db");
        fs::write(&db, b"copy").expect("published");
        let held = hold(&db);
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let confirmed = confirm_file(&db);
        release.join().expect("released");
        confirmed.expect("confirmed once the hold ended");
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
