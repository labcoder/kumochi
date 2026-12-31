//! The attachment reader's one data open, on its own short-lived thread.

use std::ffi::CString;
use std::fs::{File, Metadata};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd as _;
use std::os::macos::fs::MetadataExt as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use super::clip;
use crate::attach::{SealError, Unread};

unsafe extern "C" {
    fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
    fn getiopolicy_np(kind: i32, scope: i32) -> i32;
}

const THREAD: i32 = 1;
const MATERIALIZE_DATALESS: i32 = 3;

pub(super) fn disable_downloads() -> Result<(), Unread> {
    const OFF: i32 = 1;
    // SAFETY: sys/resource.h's policy takes only integers and this dedicated thread exits after read.
    if unsafe { setiopolicy_np(MATERIALIZE_DATALESS, THREAD, OFF) } != 0 {
        return Err(Unread::NotHere);
    }
    // SAFETY: the same thread and policy; the low two bits exclude the original setting.
    if unsafe { getiopolicy_np(MATERIALIZE_DATALESS, THREAD) } & 3 != OFF {
        return Err(Unread::NotHere);
    }
    Ok(())
}

pub(crate) fn read<T>(
    path: &Path,
    read: impl FnOnce(&File, u64) -> Result<T, SealError>,
) -> Result<T, SealError> {
    read_with_volume(path, volume_flags, read)
}

fn read_with_volume<T>(
    path: &Path,
    volume: impl FnOnce(&File) -> Result<u32, Unread>,
    read: impl FnOnce(&File, u64) -> Result<T, SealError>,
) -> Result<T, SealError> {
    disable_downloads().map_err(SealError::Unreadable)?;
    let (file, before) = clip::open_checked(path, Unread::Linked).map_err(SealError::Unreadable)?;
    if before.st_nlink() != 1 {
        return Err(SealError::Unreadable(Unread::Linked));
    }
    volume(&file)
        .and_then(clip::local)
        .map_err(SealError::Unreadable)?;
    let bytes = read(&file, before.len())?;
    // Unlike Windows' read-only share, a Mac open cannot exclude writers. Recheck both identities.
    if !same_name(path, &before)
        || !file.metadata().is_ok_and(|after| {
            after.st_dev() == before.st_dev()
                && after.st_ino() == before.st_ino()
                && after.len() == before.len()
                && after.st_mtime() == before.st_mtime()
                && after.st_mtime_nsec() == before.st_mtime_nsec()
                && after.st_ctime() == before.st_ctime()
                && after.st_ctime_nsec() == before.st_ctime_nsec()
                && after.st_flags() == before.st_flags()
                && after.st_nlink() == 1
        })
    {
        return Err(SealError::Unreadable(Unread::Changed));
    }
    Ok(bytes)
}

fn volume_flags(file: &File) -> Result<u32, Unread> {
    let mut volume = MaybeUninit::uninit();
    // SAFETY: the file owns this descriptor and the output lasts through the call.
    if unsafe { libc::fstatfs(file.as_raw_fd(), volume.as_mut_ptr()) } != 0 {
        return Err(Unread::Failed);
    }
    // SAFETY: a successful fstatfs initialized the volume.
    Ok(unsafe { volume.assume_init() }.f_flags)
}

pub(super) fn same_name(path: &Path, before: &Metadata) -> bool {
    const AT_SYMLINK_NOFOLLOW_ANY: i32 = 0x0800;
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut named = MaybeUninit::uninit();
    // SAFETY: the name is terminated and both name and writable stat outlive the call.
    let status = unsafe {
        libc::fstatat(
            libc::AT_FDCWD,
            path.as_ptr(),
            named.as_mut_ptr(),
            AT_SYMLINK_NOFOLLOW_ANY,
        )
    };
    if status != 0 {
        return false;
    }
    // SAFETY: a successful fstatat initialized the stat.
    let named = unsafe { named.assume_init() };
    u64::try_from(named.st_dev) == Ok(before.st_dev()) && named.st_ino == before.st_ino()
}

pub(crate) fn unread(error: &io::Error) -> SealError {
    SealError::Unreadable(crate::platform::clip::why(error))
}

/// No `CancelSynchronousIo` on Mac: intake stops waiting but keeps the reader slot until exit.
pub(crate) fn cancel<T>(_: &std::thread::JoinHandle<T>) {}

#[cfg(test)]
#[path = "picked_tests.rs"]
mod tests;
