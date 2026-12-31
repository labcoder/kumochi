//! The local, no-link open for named videos and picked images on the Mac.

use std::ffi::CString;
use std::fs::{File, Metadata, OpenOptions};
use std::mem::MaybeUninit;
use std::os::macos::fs::MetadataExt as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use crate::attach::Unread;
use crate::platform::clip::{check_folders, why};

mod preview;
pub(crate) use preview::{may_preview, thumbnail};

/// The SDK's `SF_DATALESS`, which libc doesn't declare: a cloud file or folder whose content isn't
/// here, and which reading or looking into would fetch.
const DATALESS: u32 = 0x4000_0000;

/// Opens `path` for reading.
pub(crate) fn open(path: &Path) -> Result<(std::path::PathBuf, File, ()), Unread> {
    let (file, metadata) = open_checked(path, Unread::NotAFile)?;
    if !super::picked::same_name(path, &metadata) {
        return Err(Unread::Changed);
    }
    Ok((path.to_owned(), file, ()))
}

/// shortcut: the folders are looked at by path, so one swapped for a link meanwhile could be looked
/// into, though the open refuses it. Hold each open, as Windows does, if a look alone could do harm.
pub(super) fn open_checked(path: &Path, linked: Unread) -> Result<(File, Metadata), Unread> {
    check_folders(path, linked, |folder, listed| {
        downloaded(listed.st_flags())?;
        on_this_device(folder)
    })?;
    let listed = std::fs::symlink_metadata(path).map_err(|error| why(&error))?;
    if listed.is_symlink() {
        return Err(linked);
    }
    playable(&listed)?;
    // `O_NOFOLLOW_ANY` (macOS 11) fails on a link anywhere on the path, so a folder swapped for one after the
    // check above isn't followed. `O_NONBLOCK` keeps a pipe swapped in from blocking the open.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => linked,
            _ => why(&error),
        })?;
    let opened = file.metadata().map_err(|error| why(&error))?;
    playable(&opened)?;
    Ok((file, opened))
}

fn playable(file: &Metadata) -> Result<(), Unread> {
    if !file.is_file() {
        return Err(Unread::NotAFile);
    }
    downloaded(file.st_flags())
}

pub(super) fn downloaded(flags: u32) -> Result<(), Unread> {
    if flags & DATALESS != 0 {
        return Err(Unread::NotHere);
    }
    Ok(())
}

/// Refuses a folder on a network volume, or one that mounts them as they are looked into.
fn on_this_device(folder: &Path) -> Result<(), Unread> {
    let name = CString::new(folder.as_os_str().as_bytes()).map_err(|_| Unread::Failed)?;
    let mut volume = MaybeUninit::uninit();
    // SAFETY: `name` is terminated and `volume` is writable statfs storage; both outlive the call.
    if unsafe { libc::statfs(name.as_ptr(), volume.as_mut_ptr()) } != 0 {
        return Err(why(&std::io::Error::last_os_error()));
    }
    // SAFETY: a successful statfs initialized it.
    let volume: libc::statfs = unsafe { volume.assume_init() };
    local(volume.f_flags)
}

pub(super) fn local(flags: u32) -> Result<(), Unread> {
    if i64::from(flags) & i64::from(libc::MNT_LOCAL) == 0 {
        return Err(Unread::NotHere);
    }
    Ok(())
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
