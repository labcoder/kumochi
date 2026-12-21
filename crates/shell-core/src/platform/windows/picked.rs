//! Opening a picked image on Windows: one read-only handle on a local regular file, its length
//! read from that handle. Nothing it refuses has a byte read from it.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::thread::JoinHandle;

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

/// A directory, a link or other reparse point, a device, or a file whose content isn't here:
/// reading one would follow it, reach a device, or fetch the content from elsewhere.
/// `RECALL_ON_OPEN` is documented to show only in a directory listing, so neither check below may
/// ever see it; `RECALL_ON_DATA_ACCESS` and `OFFLINE` are the ones that refuse a placeholder.
const REFUSED: u32 = FILE_ATTRIBUTE_DIRECTORY.0
    | FILE_ATTRIBUTE_REPARSE_POINT.0
    | FILE_ATTRIBUTE_DEVICE.0
    | FILE_ATTRIBUTE_OFFLINE.0
    | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;

/// Opens `path` for reading, sharing only reading, so no one writes it while it's open, and never
/// following a link at its end. The file must be a local regular file on a disk, with its content
/// present. `InvalidInput` for anything else.
pub(crate) fn open(path: &Path) -> io::Result<(File, u64)> {
    // Read through a handle with no data access, so a placeholder is refused before an open for
    // reading could fetch its content. The handle's own checks below are the ones that hold.
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_attributes() & REFUSED != 0 || !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = options().open(path)?;
    let len = check(&file)?;
    Ok((file, len))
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
/// content present. `InvalidInput` otherwise.
fn check(file: &File) -> io::Result<u64> {
    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: `handle` is the open file's, borrowed for the call.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let metadata = file.metadata()?;
    if metadata.file_attributes() & REFUSED != 0 || !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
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
    if asked != STATUS_SUCCESS || device.Characteristics & FILE_REMOTE_DEVICE != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(metadata.len())
}

#[cfg(test)]
#[path = "picked_tests.rs"]
mod tests;
