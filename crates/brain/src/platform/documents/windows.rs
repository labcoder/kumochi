use std::fs::File;
use std::io;
use std::mem::offset_of;
use std::ops::ControlFlow;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
use std::path::{Component, Path, Prefix};
use std::ptr;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL,
    FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_NO_MORE_FILES, OBJ_DONT_REPARSE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_ID_BOTH_DIR_INFO, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, FileIdBothDirectoryInfo,
    FileIdBothDirectoryRestartInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetFileType, QueryDosDeviceW,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use super::{Entry, Listed, Skip, Visitor};

pub(crate) fn anchor(path: &Path) -> Result<File, Skip> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(Skip::InvalidName);
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(Skip::InvalidName);
    };
    let drive = [u16::from(letter), u16::from(b':'), 0];
    let mut target = [0_u16; 512];
    // SAFETY: terminated DOS drive name, writable buffer measured in WCHARs.
    if unsafe { QueryDosDeviceW(drive.as_ptr(), target.as_mut_ptr(), 512) } == 0 {
        return Err(Skip::Io);
    }
    let target = String::from_utf16_lossy(target.split(|&c| c == 0).next().ok_or(Skip::Io)?);
    let number = target
        .strip_prefix(r"\Device\HarddiskVolume")
        .ok_or(Skip::Special)?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Skip::Special);
    }
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(format!(r"\\?\GLOBALROOT{target}\"))?;
    if !identify(&file)?.directory {
        return Err(Skip::Special);
    }
    Ok(file)
}

pub(crate) fn descend(parent: &File, name: &str) -> Result<File, Skip> {
    let entry = super::lookup(parent, name, &std::sync::atomic::AtomicBool::new(false))?;
    if !entry.directory {
        return Err(Skip::Special);
    }
    open(parent, name, entry)
}

fn entry(id: u64, flags: u32) -> Result<Entry, Skip> {
    if flags
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
    {
        return Err(Skip::Offline);
    }
    if flags & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Skip::Link);
    }
    if id == 0 || flags & FILE_ATTRIBUTE_DEVICE != 0 {
        return Err(Skip::Special);
    }
    Ok(Entry {
        id,
        directory: flags & FILE_ATTRIBUTE_DIRECTORY != 0,
    })
}

fn identify(file: &File) -> Result<Entry, Skip> {
    let handle = file.as_raw_handle();
    // SAFETY: file owns the handle throughout.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(Skip::Special);
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: live handle and a writable information record.
    if unsafe { GetFileInformationByHandle(handle, &raw mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let id = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    let current = entry(id, info.dwFileAttributes)?;
    if !current.directory && info.nNumberOfLinks != 1 {
        return Err(Skip::Link);
    }
    Ok(current)
}

pub(crate) fn open(parent: &File, name: &str, expected: Entry) -> Result<File, Skip> {
    let mut wide: Vec<_> = name.encode_utf16().collect();
    let length = u16::try_from(wide.len() * 2).map_err(|_| Skip::InvalidName)?;
    let component = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: u32::try_from(size_of::<OBJECT_ATTRIBUTES>()).expect("fixed size"),
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &raw const component,
        Attributes: OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let kind = if expected.directory {
        FILE_DIRECTORY_FILE
    } else {
        FILE_NON_DIRECTORY_FILE
    };
    let options =
        kind | FILE_OPEN_NO_RECALL | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT;
    let mut handle = ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: parent and counted name live until this synchronous open returns. Both outputs are writable.
    let result = unsafe {
        NtCreateFile(
            &raw mut handle,
            FILE_GENERIC_READ,
            &raw const attributes,
            &raw mut status,
            ptr::null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            options,
            ptr::null(),
            0,
        )
    };
    if result != 0 {
        // SAFETY: converts the returned NTSTATUS by value.
        let code = unsafe { RtlNtStatusToDosError(result) };
        return Err(io::Error::from_raw_os_error(code.cast_signed()).into());
    }
    // SAFETY: STATUS_SUCCESS transfers one new, owned file handle.
    let file = unsafe { File::from_raw_handle(handle) };
    if identify(&file)? != expected {
        return Err(Skip::Changed);
    }
    Ok(file)
}

pub(crate) fn list(parent: &File, visit: &mut Visitor<'_>) -> Result<(), Skip> {
    const SIZE: u32 = 32 * 1024;
    let mut buffer = vec![0_u8; usize::try_from(SIZE).expect("fixed size")];
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        // SAFETY: parent stays open and buffer has SIZE writable bytes.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                parent.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                SIZE,
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == i32::try_from(ERROR_NO_MORE_FILES).ok() {
                return Ok(());
            }
            return Err(error.into());
        }
        class = FileIdBothDirectoryInfo;
        let mut rest = &buffer[..];
        loop {
            if rest.len() < size_of::<FILE_ID_BOTH_DIR_INFO>() {
                return Err(Skip::Io);
            }
            // SAFETY: checked record size; all fields are integers and the flexible tail is read separately.
            let row = unsafe {
                rest.as_ptr()
                    .cast::<FILE_ID_BOTH_DIR_INFO>()
                    .read_unaligned()
            };
            let length = usize::try_from(row.FileNameLength).map_err(|_| Skip::Io)?;
            if !length.is_multiple_of(2) {
                return Err(Skip::Io);
            }
            let start = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
            let raw = rest.get(start..start + length).ok_or(Skip::Io)?;
            let wide = raw
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes);
            let name = char::decode_utf16(wide).collect::<Result<String, _>>();
            let name = name.as_deref().map_err(|_| Skip::InvalidName);
            if !matches!(name, Ok("." | "..")) {
                let info = entry(row.FileId.cast_unsigned(), row.FileAttributes);
                let listed = Listed {
                    name,
                    regular: row.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0,
                    inspect: &|| info,
                };
                if let ControlFlow::Break(()) = visit(listed) {
                    return Ok(());
                }
            }
            if row.NextEntryOffset == 0 {
                break;
            }
            rest = rest
                .get(usize::try_from(row.NextEntryOffset).map_err(|_| Skip::Io)?..)
                .ok_or(Skip::Io)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_offline_and_reparse_entries_before_opening() {
        for bit in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
        ] {
            assert_eq!(entry(7, bit).err(), Some(Skip::Offline));
        }
        assert_eq!(
            entry(7, FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).err(),
            Some(Skip::Link)
        );
        assert_eq!(entry(7, FILE_ATTRIBUTE_DEVICE).err(), Some(Skip::Special));
    }
}
