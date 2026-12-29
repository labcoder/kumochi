//! Marker files, private folders and deletion on a held chain, built from the chain check in
//! [`super::protected`], which documents the threat model.
#![expect(
    clippy::missing_errors_doc,
    reason = "every error is an Untrusted, which names the check that refused"
)]

use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, ERROR_NOT_SUPPORTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO,
    FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
    FILE_READ_EA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, FILE_WRITE_EA, FileDispositionInfo, FileDispositionInfoEx,
    FileFullDirectoryInfo, FileFullDirectoryRestartInfo, FileIdInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, READ_CONTROL, SYNCHRONIZE, SetFileInformationByHandle, WRITE_DAC,
    WRITE_OWNER,
};

#[cfg(any(test, doc))]
use super::protected::owner_only_dir;
use super::protected::{
    Aces, Kind, Security, Trusted, attributes, check, open, open_checked, same_final_path,
};
use crate::platform::Untrusted;

/// The rights that read what's in a file or folder.
const READS: u32 = FILE_READ_DATA | FILE_READ_EA;

/// Appends one blank line to each matching private panic record. Returns whether any flushed.
///
/// # Errors
/// Refuses an unavailable or unsafe directory chain. Skips individual files it can't claim.
pub fn claim_panics(
    product: &Path,
    valid: impl Fn(crate::PanicFile, &str) -> bool,
) -> Result<bool, Untrusted> {
    use super::protected::existing_product_folder;
    use crate::PanicFile;

    let _chain = super::protected::hold_chain(product)?;
    let _product = existing_product_folder(product)?;
    let logs = product.join("logs");
    let folder = existing_product_folder(&logs)?;
    private_dir(&folder)?;
    let readers = Trusted::readers()?;
    let open = |role: PanicFile| {
        let path = logs.join(role.name());
        let file = plain(FILE_GENERIC_WRITE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&path)
            .map_err(|_| Untrusted::Io)?;
        check_marker(&file, &path)?;
        if Security::read(&file)?.others_may(READS, &readers, Aces::Effective)? {
            return Err(Untrusted::Unsafe);
        }
        Ok(file)
    };
    Ok(crate::platform::mark_panics(open, valid))
}

/// Publishes a complete record only inside the original private logs directory.
pub fn save_panic(
    logs: &Path,
    identity: (u64, [u8; 16]),
    role: crate::PanicFile,
    bytes: &[u8],
) -> Result<(), Untrusted> {
    use super::protected::existing_product_folder;
    use std::io::Write as _;

    let product = logs.parent().ok_or(Untrusted::Unsafe)?;
    let _chain = super::protected::hold_chain(product)?;
    let _product = existing_product_folder(product)?;
    let folder = existing_product_folder(logs)?;
    private_dir(&folder)?;
    if file_id(&folder)? != identity || bytes.len() > crate::PanicFile::MAX_BYTES {
        return Err(Untrusted::Unsafe);
    }
    let target = logs.join(role.name());
    let temp = target.with_extension("tmp");
    let mut file = plain(FILE_GENERIC_WRITE)
        .share_mode(FILE_SHARE_READ)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&temp)
        .map_err(|_| Untrusted::Io)?;
    check_marker(&file, &temp)?;
    if Security::read(&file)?.others_may(READS, &Trusted::readers()?, Aces::Effective)? {
        return Err(Untrusted::Unsafe);
    }
    file.set_len(0)
        .and_then(|()| file.write_all(bytes))
        .map_err(|_| Untrusted::Io)?;
    drop(file);
    drop(hold_plain(&target)?);
    std::fs::rename(temp, target).map_err(|_| Untrusted::Io)
}

/// Opens the file at `path` for reading, refusing writers and deleters while it's open, and
/// checks it like a held folder, and also against anyone untrusted appending. Its parent must be
/// held.
pub(super) fn hold_file(path: &Path) -> Result<File, Untrusted> {
    open_checked(path, Kind::File, &Trusted::new()?)
}

/// Checks the folder `held` is open on, which [`owner_only_dir`] checked: no one but this user
/// and SYSTEM may read it, and through an inheritable entry no one untrusted may read, change,
/// delete or change the security of what's made in it. What's already in it isn't looked at, so files a browser
/// shared with its sandbox there don't matter. Nothing is re-secured.
pub fn private_dir(held: &File) -> Result<(), Untrusted> {
    let security = Security::read(held)?;
    let trusted = Trusted::new()?;
    let changes = DELETE
        | FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD;
    if security.others_may(WRITE_DAC | WRITE_OWNER, &trusted, Aces::Inheritable)?
        || security.others_may(READS, &Trusted::readers()?, Aces::Inheritable)?
        || security.others_may(changes, &trusted, Aces::Inheritable)?
    {
        return Err(Untrusted::Unsafe);
    }
    Ok(())
}

/// Makes the empty marker file at `path` and flushes it, or takes the one an earlier deletion
/// left there. Nothing at `path` is truncated or followed: an existing one must be a plain file
/// with no other name, trusted like a held file. Its parent must be held.
pub fn mark(path: &Path) -> Result<(), Untrusted> {
    mark_len(path, 0)
}

/// [`mark`], then sets the marker's length to `len`, an empty one an earlier stop left included:
/// a length is read through the handle [`marker`] opens, which has no access to the bytes. The
/// name exists before the length does, so a reader must give an empty marker no meaning. A marker
/// this call makes and its check refuses is deleted through the handle that made it.
pub fn mark_len(path: &Path, len: u64) -> Result<(), Untrusted> {
    let options = |create: bool| {
        let mut options = File::options();
        options
            .write(create)
            .create_new(create)
            .access_mode(
                FILE_GENERIC_WRITE
                    | READ_CONTROL
                    | FILE_READ_ATTRIBUTES
                    | if create { DELETE } else { 0 },
            )
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        options
    };
    let (marker, created) = match options(true).open(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            (options(false).open(path), false)
        }
        opened => (opened, true),
    };
    let marker = marker.map_err(|_| Untrusted::Io)?;
    if let Err(refused) = check_marker(&marker, path) {
        return if created {
            delete_on_close(&marker).and(Err(refused))
        } else {
            Err(refused)
        };
    }
    if len > 0 {
        marker.set_len(len).map_err(|_| Untrusted::Io)?;
    }
    marker.sync_all().map_err(|_| Untrusted::Io)
}

/// A marker [`marker`] found and checked, held open for [`unmark`], which deletes through it.
pub struct Marker(File);

impl fmt::Debug for Marker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Marker")
    }
}

impl Marker {
    /// The marker's length, read through the handle it was checked on.
    pub fn len(&self) -> Result<u64, Untrusted> {
        Ok(self.0.metadata().map_err(|_| Untrusted::Io)?.len())
    }

    /// Whether the marker is empty, as one an interrupted [`mark_len`] left is.
    pub fn is_empty(&self) -> Result<bool, Untrusted> {
        self.len().map(|len| len == 0)
    }
}

/// The marker at `path` open for deleting, or `None` when nothing is there. Something there
/// that isn't a marker [`mark`] would take is refused, so no deletion follows it. Its parent
/// must be held.
pub fn marker(path: &Path) -> Result<Option<Marker>, Untrusted> {
    let marker = match File::options()
        .access_mode(DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        opened => opened.map_err(|_| Untrusted::Io)?,
    };
    check_marker(&marker, path)?;
    Ok(Some(Marker(marker)))
}

/// The plain file at `path` with no other name, checked like a marker and open for reading, or
/// `None` when nothing is there. It shares reading and writing but never deleting, so while it's
/// open no one can rename or delete the file, and a later open by path, SQLite's included, reaches
/// the file this checked. Its parent must be held.
pub fn hold_plain(path: &Path) -> Result<Option<File>, Untrusted> {
    let file = match plain(0).open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        opened => opened.map_err(|_| Untrusted::Io)?,
    };
    check_marker(&file, path)?;
    Ok(Some(file))
}

/// [`hold_plain`], making an empty file when nothing is there. The handle that makes it checks it
/// and deletes it if the check refuses; the file is then held as [`hold_plain`] holds it, by a
/// handle without delete access, which a later opener that never shares deleting can open beside.
pub fn hold_or_create_plain(path: &Path) -> Result<File, Untrusted> {
    match plain(DELETE).write(true).create_new(true).open(path) {
        Ok(created) => {
            if let Err(refused) = check_marker(&created, path) {
                return delete_on_close(&created).and(Err(refused));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(Untrusted::Io),
    }
    hold_plain(path)?.ok_or(Untrusted::Io)
}

/// Opens a path itself, never a link's target, for reading and `extra`, sharing reading and
/// writing but never deleting. Asking to write only lets it create; the access stays as given.
fn plain(extra: u32) -> std::fs::OpenOptions {
    let mut options = File::options();
    options
        .access_mode(FILE_READ_DATA | SYNCHRONIZE | READ_CONTROL | FILE_READ_ATTRIBUTES | extra)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    options
}

/// Deletes the marker [`marker`] opened, through its handle.
pub fn unmark(marker: Marker) -> Result<(), Untrusted> {
    delete_on_close(&marker.0)?;
    drop(marker);
    Ok(())
}

/// A marker must be a plain file with no other name, trusted like a held file.
pub fn check_marker(marker: &File, path: &Path) -> Result<(), Untrusted> {
    check(marker, path, Kind::File, &Trusted::new()?)?;
    let info = file_info(marker)?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 || info.nNumberOfLinks != 1 {
        return Err(Untrusted::Unsafe);
    }
    Ok(())
}

/// Whether both spellings reach the same entry in a held folder, without following links.
/// A multiply linked file can't prove that both spellings are the same directory entry.
pub fn same_entry(listed: &Path, canonical: &Path) -> Result<bool, Untrusted> {
    let canonical = match open(canonical, Kind::Folder, 0) {
        Ok(file) => file,
        Err(Untrusted::Missing) => return Ok(false),
        Err(error) => return Err(error),
    };
    let listed = open(listed, Kind::Folder, 0)?;
    if file_id(&listed)? != file_id(&canonical)? {
        return Ok(false);
    }
    let info = file_info(&listed)?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 && info.nNumberOfLinks != 1 {
        return Err(Untrusted::Unsafe);
    }
    Ok(true)
}

fn file_info(opened: &File) -> Result<BY_HANDLE_FILE_INFORMATION, Untrusted> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `info` is writable and the handle is open for the call.
    if unsafe { GetFileInformationByHandle(opened.as_raw_handle(), &raw mut info) } == 0 {
        return Err(Untrusted::Io);
    }
    Ok(info)
}

/// Deletes `path` and everything in it, a missing one included. Each entry is opened without
/// following a reparse point, must be the object its path names, and is deleted through that
/// handle; who else may change it doesn't matter, as deleting it reaches nothing outside the tree.
/// A reparse point (a junction, a symbolic link or a placeholder) is deleted as the link itself and
/// never followed. A folder stays open, so no one can rename it, while what's in it is listed
/// through a second handle shown to be the same folder, and deleted. An entry whose path now
/// resolves elsewhere, because a folder above it became a junction, stops the deletion. Its parent
/// must be held.
pub fn remove_tree(path: &Path) -> Result<(), Untrusted> {
    match remove_entry(path) {
        Err(Untrusted::Missing) => Ok(()),
        removed => removed,
    }
}

fn remove_entry(path: &Path) -> Result<(), Untrusted> {
    let entry = open(path, Kind::Folder, DELETE)?;
    #[cfg(test)]
    opened(path, &entry);
    let attributes = attributes(&entry)?;
    if !same_final_path(&entry, path)? {
        return Err(Untrusted::Reparse);
    }
    // A reparse point is deleted as the link itself, through this handle; its target is never listed.
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 && attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    {
        #[cfg(any(test, feature = "test-support"))]
        crate::pause::paused(path);
        // It shares delete with `entry` alone, which shares it with no one.
        let listing = listing(
            &entry,
            path,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )?;
        #[cfg(test)]
        opened(path, &listing);
        for name in names(&listing)? {
            match remove_entry(&path.join(name)) {
                Ok(()) | Err(Untrusted::Missing) => {}
                Err(error) => return Err(error),
            }
        }
    }
    delete_on_close(&entry)
}

/// Deletes what `entry` is open on, with DELETE, once its last handle closes.
fn delete_on_close(entry: &File) -> Result<(), Untrusted> {
    set_disposition(entry, Disposition::Legacy).map_err(|_| Untrusted::Io)
}

/// Deletes what `entry` is open on, with DELETE, once `entry` closes. With POSIX semantics its name
/// leaves the folder then even while another process, such as a virus scan, still has it open, so
/// the folder above can be deleted next. Only a volume or driver that refuses them gets the legacy
/// delete, whose name stays until the last handle closes. Model storage only: elsewhere a delete
/// stays unfinished while anyone still holds the file.
pub(super) fn unlink_on_close(entry: &File) -> Result<(), Untrusted> {
    match set_disposition(entry, Disposition::Posix) {
        Err(error)
            if matches!(
                error.raw_os_error().map(i32::cast_unsigned),
                Some(ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
            ) =>
        {
            set_disposition(entry, Disposition::Legacy)
        }
        set => set,
    }
    .map_err(|_| Untrusted::Io)
}

#[derive(Clone, Copy)]
enum Disposition {
    Posix,
    Legacy,
}

/// Marks what `entry` is open on for deletion, the way `disposition` names.
fn set_disposition(entry: &File, disposition: Disposition) -> io::Result<()> {
    let posix = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    };
    let legacy = FILE_DISPOSITION_INFO { DeleteFile: true };
    let (class, info, size) = match disposition {
        Disposition::Posix => (
            FileDispositionInfoEx,
            (&raw const posix).cast::<std::ffi::c_void>(),
            size_of_val(&posix),
        ),
        Disposition::Legacy => (
            FileDispositionInfo,
            (&raw const legacy).cast::<std::ffi::c_void>(),
            size_of_val(&legacy),
        ),
    };
    let size = u32::try_from(size).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: `info` points to the initialized record `class` takes, readable for `size` bytes,
    // and the handle is open for the call.
    let set = unsafe { SetFileInformationByHandle(entry.as_raw_handle(), class, info, size) };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The folder at `path`, which `entry` holds, opened again to list it. The trailing separator
/// opens only a folder, and it must be the object `entry` holds, so nothing put at the name since
/// is listed.
fn listing(entry: &File, path: &Path, share: u32) -> Result<File, Untrusted> {
    let mut folder = path.as_os_str().to_owned();
    folder.push(r"\");
    let listing = File::options()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)
        .map_err(|_| Untrusted::Io)?;
    if file_id(&listing)? != file_id(entry)? {
        return Err(Untrusted::Reparse);
    }
    Ok(listing)
}

/// The volume and file ID of what `opened` is open on.
pub fn file_id(opened: &File) -> Result<(u64, [u8; 16]), Untrusted> {
    let mut info = FILE_ID_INFO::default();
    let size = u32::try_from(size_of::<FILE_ID_INFO>()).map_err(|_| Untrusted::Io)?;
    // SAFETY: `info` is writable for `size` bytes and the handle is open for the call.
    let read = unsafe {
        GetFileInformationByHandleEx(
            opened.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size,
        )
    };
    if read == 0 {
        return Err(Untrusted::Io);
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

/// The names in the folder open as `folder`, read through its handle.
pub(super) fn names(folder: &File) -> Result<Vec<OsString>, Untrusted> {
    let mut buffer = vec![0_u64; 8 * 1024];
    let size = u32::try_from(buffer.len() * size_of::<u64>()).map_err(|_| Untrusted::Io)?;
    let mut names = Vec::new();
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        // SAFETY: `buffer` is writable for `size` bytes and aligned for the records, and the
        // handle is open for the call.
        let read = unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                size,
            )
        };
        if read == 0 {
            return match io::Error::last_os_error().raw_os_error() {
                Some(code) if code == ERROR_NO_MORE_FILES.cast_signed() => Ok(names),
                _ => Err(Untrusted::Io),
            };
        }
        class = FileFullDirectoryInfo;
        let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_ne_bytes()).collect();
        let mut at = 0;
        loop {
            let field = |offset: usize| {
                bytes
                    .get(at + offset..at + offset + 4)
                    .and_then(|field| <[u8; 4]>::try_from(field).ok())
                    .and_then(|field| usize::try_from(u32::from_ne_bytes(field)).ok())
                    .ok_or(Untrusted::Io)
            };
            let next = field(0)?;
            let len = field(std::mem::offset_of!(FILE_FULL_DIR_INFO, FileNameLength))?;
            let start = at + std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
            let units = bytes
                .get(start..start + len)
                .ok_or(Untrusted::Io)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_ne_bytes(*unit))
                .collect::<Vec<u16>>();
            let name = OsString::from_wide(&units);
            if name != "." && name != ".." {
                names.push(name);
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// Each handle the walks opened, with the access it was granted.
#[cfg(test)]
static OPENED: std::sync::Mutex<Vec<(PathBuf, u32)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn opened(path: &Path, handle: &File) {
    use windows_sys::Wdk::Foundation::{NtQueryObject, ObjectBasicInformation};
    use windows_sys::Win32::System::WindowsProgramming::PUBLIC_OBJECT_BASIC_INFORMATION;
    let mut info = PUBLIC_OBJECT_BASIC_INFORMATION::default();
    let size = u32::try_from(size_of::<PUBLIC_OBJECT_BASIC_INFORMATION>()).expect("a small struct");
    // SAFETY: `info` is writable for `size` bytes and the handle is open for the call.
    let status = unsafe {
        NtQueryObject(
            handle.as_raw_handle(),
            ObjectBasicInformation,
            (&raw mut info).cast(),
            size,
            std::ptr::null_mut(),
        )
    };
    assert!(status >= 0, "the handle's access reads");
    OPENED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((path.to_owned(), info.GrantedAccess));
}

/// The access each handle the walks opened on `path` was granted, in order.
#[cfg(test)]
fn granted(path: &Path) -> Vec<u32> {
    OPENED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|(opened, _)| opened == path)
        .map(|&(_, access)| access)
        .collect()
}

#[cfg(test)]
mod tests;
