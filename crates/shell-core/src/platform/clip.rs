//! Opening a video file a message names: one read-only handle on a regular file of this device, whose
//! content is here, reached through no link. Each system adds what makes a place local there.

use std::fs::Metadata;
use std::io;
use std::path::Path;

use crate::attach::Unread;

#[cfg(target_os = "macos")]
pub(crate) use super::macos::clip::{may_preview, open, thumbnail};
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use super::unsupported::{open_clip as open, thumbnail};
#[cfg(windows)]
pub(crate) use super::windows::clip::{open, thumbnail};

#[cfg(not(target_os = "macos"))]
pub(crate) fn may_preview(_: &Path) -> bool {
    true
}

#[cfg(any(windows, target_os = "macos"))]
pub(super) const SIDE: u32 = 512;

#[cfg(any(windows, target_os = "macos"))]
pub(super) fn pixels(width: u32, height: u32) -> Option<Vec<u8>> {
    if !(1..=SIDE).contains(&width) || !(1..=SIDE).contains(&height) {
        return None;
    }
    Some(vec![0; usize::try_from(width * height * 4).ok()?])
}

/// Where a full path starts.
#[derive(Clone, Copy)]
pub(crate) enum Root {
    /// At a lettered drive.
    Drive,
    /// At `/`.
    Slash,
}

/// Where one starts here.
pub(crate) const ROOT: Root = if cfg!(windows) {
    Root::Drive
} else {
    Root::Slash
};

#[cfg_attr(
    not(any(test, windows)),
    expect(dead_code, reason = "Windows video adapter and folder tests")
)]
pub(super) fn real_folders(
    file: &Path,
    also: impl FnMut(&Path, &Metadata) -> Result<(), Unread>,
) -> Result<(), Unread> {
    check_folders(file, Unread::NotAFile, also)
}

/// Checks each folder on the way to `file`, from the root down, so none is looked into before the
/// one that holds it passed `also`, which is told what it was listed as. A linked folder is refused, a
/// junction too. A synced folder's own mark isn't a link.
#[cfg_attr(
    not(any(test, windows, target_os = "macos")),
    expect(dead_code, reason = "no clip opens on this system")
)]
pub(super) fn check_folders(
    file: &Path,
    linked: Unread,
    mut also: impl FnMut(&Path, &Metadata) -> Result<(), Unread>,
) -> Result<(), Unread> {
    let folders: Vec<_> = file.ancestors().skip(1).collect();
    for folder in folders.into_iter().rev() {
        let listed = std::fs::symlink_metadata(folder).map_err(|error| why(&error))?;
        if listed.is_symlink() {
            return Err(linked);
        }
        if !listed.is_dir() {
            return Err(Unread::NotAFile);
        }
        also(folder, &listed)?;
    }
    Ok(())
}

#[cfg_attr(
    not(any(test, windows, target_os = "macos")),
    expect(dead_code, reason = "no clip opens on this system")
)]
pub(super) fn why(error: &io::Error) -> Unread {
    match error.kind() {
        io::ErrorKind::NotFound => Unread::Missing,
        io::ErrorKind::PermissionDenied => Unread::Denied,
        _ => Unread::Failed,
    }
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
