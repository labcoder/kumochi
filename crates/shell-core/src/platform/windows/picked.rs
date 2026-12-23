//! Opening a picked image on Windows: one read-only handle on a local regular file, its length
//! read from that handle. Nothing it refuses has a byte read from it.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::thread::JoinHandle;

use crate::attach::{SealError, Unread};

use windows::Wdk::Storage::FileSystem::{FileFsDeviceInformation, NtQueryVolumeInformationFile};
use windows::Wdk::System::SystemServices::{FILE_FS_DEVICE_INFORMATION, FILE_REMOTE_DEVICE};
use windows::Win32::Foundation::{HANDLE, STATUS_SUCCESS};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_SEQUENTIAL_SCAN,
    FILE_SHARE_READ, FILE_TYPE_DISK, GetFileType,
};
use windows::Win32::System::IO::{CancelSynchronousIo, IO_STATUS_BLOCK};

/// A directory, a link or other reparse point, or a device: reading one would follow it or reach
/// a device.
const NOT_A_FILE: u32 =
    FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DEVICE.0;
/// A file whose content isn't here: reading it would fetch the content from elsewhere.
/// `RECALL_ON_OPEN` is documented to show only in a directory listing, so neither check below may
/// ever see it; `RECALL_ON_DATA_ACCESS` and `OFFLINE` are the ones that refuse a placeholder.
const NOT_HERE: u32 = FILE_ATTRIBUTE_OFFLINE.0
    | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
/// `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION`: another app holds the file for writing.
/// An open only meets the first; the second comes from reading a range another app has locked.
const IN_USE: [i32; 2] = [32, 33];
/// `ERROR_BAD_NETPATH` and `ERROR_BAD_NET_NAME`: the server or the share can't be reached, so the
/// file isn't on this device, whether or not it still exists there.
const UNREACHABLE: [i32; 2] = [53, 67];

/// Opens `path` for reading, sharing only reading, so no one writes it while it's open, and never
/// following a link at its end. The file must be a local regular file on a disk, with its content
/// present; anything else is `Unreadable`, with why.
pub(crate) fn open(path: &Path) -> Result<(File, u64), SealError> {
    // Read through a handle with no data access, so a placeholder is refused before an open for
    // reading could fetch its content. The handle's own checks below are the ones that hold.
    let listed = std::fs::symlink_metadata(path).map_err(|error| unread(&error))?;
    refuse(listed.file_attributes())?;
    let file = options().open(path).map_err(|error| unread(&error))?;
    let len = check(&file)?;
    Ok((file, len))
}

/// Why a failed open, query or read left the file unread.
pub(crate) fn unread(error: &io::Error) -> SealError {
    let code = error.raw_os_error();
    SealError::Unreadable(match error.kind() {
        _ if code.is_some_and(|code| UNREACHABLE.contains(&code)) => Unread::NotHere,
        io::ErrorKind::NotFound => Unread::Missing,
        io::ErrorKind::PermissionDenied => Unread::Denied,
        _ if code.is_some_and(|code| IN_USE.contains(&code)) => Unread::InUse,
        _ => Unread::Failed,
    })
}

/// Refuses a file whose `attributes` show that its content isn't here, or that it isn't a
/// regular file. A placeholder can also carry the reparse bit, so its content is checked first.
fn refuse(attributes: u32) -> Result<(), SealError> {
    if attributes & NOT_HERE != 0 {
        return Err(SealError::Unreadable(Unread::NotHere));
    }
    if attributes & NOT_A_FILE != 0 {
        return Err(SealError::Unreadable(Unread::NotAFile));
    }
    Ok(())
}

/// Cancels the blocking open or read `reader` is in, which then fails; one it isn't in is left
/// alone.
pub(crate) fn cancel<T>(reader: &JoinHandle<T>) {
    // SAFETY: the thread's handle is borrowed from `reader`, which keeps it open for the call.
    // An error means nothing was in progress, or the open or read can't be cancelled; either way
    // the caller has stopped waiting.
    drop(unsafe { CancelSynchronousIo(HANDLE(reader.as_raw_handle())) });
}

/// How [`open`] opens: reading, sharing only reading, and a link at the path's end as itself.
fn options() -> OpenOptions {
    let mut options = File::options();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_SEQUENTIAL_SCAN.0);
    options
}

/// The open `file`'s length, once its handle shows a local regular file on a disk with its
/// content present. `Unreadable` otherwise, with why.
fn check(file: &File) -> Result<u64, SealError> {
    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: `handle` is the open file's, borrowed for the call.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(SealError::Unreadable(Unread::NotAFile));
    }
    let metadata = file.metadata().map_err(|error| unread(&error))?;
    refuse(metadata.file_attributes())?;
    if !metadata.is_file() {
        return Err(SealError::Unreadable(Unread::NotAFile));
    }
    let mut device = FILE_FS_DEVICE_INFORMATION::default();
    let mut status = IO_STATUS_BLOCK::default();
    let size = u32::try_from(size_of::<FILE_FS_DEVICE_INFORMATION>()).expect("a small struct");
    // SAFETY: `device` is the struct this class fills, with its true size, and `status` the block
    // the call writes; `handle` is borrowed.
    let asked = unsafe {
        NtQueryVolumeInformationFile(
            handle,
            &raw mut status,
            (&raw mut device).cast(),
            size,
            FileFsDeviceInformation,
        )
    };
    // The device under the handle marks itself remote, so a share or a mapped drive is refused
    // however it was named; any answer but success, a warning included, is refused too.
    if asked != STATUS_SUCCESS {
        return Err(SealError::Unreadable(Unread::Failed));
    }
    if device.Characteristics & FILE_REMOTE_DEVICE != 0 {
        return Err(SealError::Unreadable(Unread::NotHere));
    }
    Ok(metadata.len())
}

#[cfg(test)]
#[path = "picked_tests.rs"]
pub(super) mod tests;
