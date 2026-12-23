//! The named video's open on Windows.

use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_TRAVERSE, QueryDosDeviceW,
};
use windows::core::HSTRING;

use super::picked;
use crate::attach::{SealError, Unread};
use crate::platform::clip::real_folders;

/// What every form [`crate::clip`] writes starts with.
const VERBATIM: &str = r"\\?\";
/// What a letter of a volume on this device stands for. A mapped drive stands for a redirector, and
/// one made by `subst` for another path.
const LOCAL: &str = r"\Device\HarddiskVolume";

/// Opens `path`, which starts with [`VERBATIM`] and a drive, for reading.
pub(crate) fn open(path: &Path) -> Result<File, Unread> {
    let plain = path
        .to_str()
        .and_then(|path| path.strip_prefix(VERBATIM))
        .ok_or(Unread::Failed)?;
    // Asked of the letter alone: looking at a mapped drive could already reach its server.
    if !stands_for(plain.get(..2).ok_or(Unread::Failed)?)?.starts_with(LOCAL) {
        return Err(Unread::NotHere);
    }
    hold_folders(path, || in_place(path, plain))
}

/// Checks each folder on the way to `file` and keeps it open while `then` runs, so no one can rename
/// or remove it to put a link in its place. An empty one could still be made a link where it is:
/// [`in_place`] refuses what is found through that.
fn hold_folders<T>(file: &Path, then: impl FnOnce() -> Result<T, Unread>) -> Result<T, Unread> {
    let mut held = Vec::new();
    real_folders(file, |folder, _| {
        let failed = |error: io::Error| unread(picked::unread(&error));
        // The right to pass through is what makes the open count when someone asks to rename it.
        let open = File::options()
            .access_mode(FILE_TRAVERSE.0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(folder)
            .map_err(failed)?;
        // It can have become a link since it was listed.
        if !open.metadata().map_err(failed)?.is_dir() {
            return Err(Unread::NotAFile);
        }
        held.push(open);
        Ok(())
    })?;
    then()
}

/// Opens `path`, and refuses a file that isn't where `plain` says.
fn in_place(path: &Path, plain: &str) -> Result<File, Unread> {
    let (file, _) = picked::open(path).map_err(unread)?;
    // shortcut: a short name such as `PROGRA~1` never matches, so it is refused; compare long names
    // if people paste those.
    match kumochi_storage::checked::same_final_path(&file, Path::new(plain)) {
        Ok(true) => Ok(file),
        Ok(false) => Err(Unread::NotAFile),
        Err(_) => Err(Unread::Failed),
    }
}

fn unread(error: SealError) -> Unread {
    match error {
        SealError::Unreadable(why) => why,
        _ => Unread::Failed,
    }
}

/// The device or path the drive letter `drive`, such as `C:`, stands for. `Missing` with none.
fn stands_for(drive: &str) -> Result<String, Unread> {
    let mut found = [0_u16; 1024];
    // SAFETY: the name is a NUL-terminated wide string that outlives the call, which writes at most
    // the buffer it is given.
    let len = unsafe { QueryDosDeviceW(&HSTRING::from(drive), Some(&mut found)) };
    if len == 0 {
        return Err(Unread::Missing);
    }
    // The first string is the one in use; any after it are what it replaced.
    let first = found.split(|&unit| unit == 0).next().unwrap_or_default();
    Ok(String::from_utf16_lossy(first))
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
