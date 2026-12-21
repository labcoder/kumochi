//! Opening a picked image on Windows: one read-only handle on a local regular file, its length
//! read from that handle. Nothing it refuses has a byte read from it.

use std::fs::File;
use std::io;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_SEQUENTIAL_SCAN,
    FILE_REMOTE_PROTOCOL_INFO, FILE_SHARE_READ, FILE_TYPE_DISK, FileRemoteProtocolInfo,
    GetFileInformationByHandleEx, GetFileType,
};

/// A directory, a link or other reparse point, a device, or a file whose content isn't here:
/// reading one would follow it, reach a device, or fetch the content from elsewhere.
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
    // The attributes are read without opening the content, so a placeholder is refused before an
    // open could fetch it; the handle's own attributes are checked again below.
    if std::fs::symlink_metadata(path)?.file_attributes() & REFUSED != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_SEQUENTIAL_SCAN.0)
        .open(path)?;
    let metadata = file.metadata()?;
    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: `handle` is the open file's, borrowed for the call.
    let kind = unsafe { GetFileType(handle) };
    let mut remote = FILE_REMOTE_PROTOCOL_INFO::default();
    let size = u32::try_from(size_of::<FILE_REMOTE_PROTOCOL_INFO>()).expect("a small struct");
    // SAFETY: `remote` is the struct this class fills, with its true size; `handle` is borrowed.
    let on_a_share = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileRemoteProtocolInfo,
            (&raw mut remote).cast(),
            size,
        )
    }
    .is_ok();
    if metadata.file_attributes() & REFUSED != 0
        || !metadata.is_file()
        || kind != FILE_TYPE_DISK
        || on_a_share
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((file, metadata.len()))
}

#[cfg(test)]
#[path = "picked_tests.rs"]
mod tests;
