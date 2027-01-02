//! Markers, plain holds and tree deletion: the macOS side of the brain's file operations, held
//! to the same contracts as the Windows ones.
//!
//! Every call holds the chain to its path's folder, then works through that folder's descriptor
//! without following links. A sample under cooperating writers, as in the rest of this adapter:
//! POSIX has no share modes, so a held file can still be renamed or deleted, and the steps that
//! act by name (an unlink after its check) leave a window a process of this user could use
//! inside the held folder. What's deleted is still inside it.

use std::ffi::{CStr, CString};
use std::fmt;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd as _;
use std::path::Path;

use super::private::{
    DATALESS, LIMITS, Limits, held_parent, kind, list, look, sync, unlink, vanished,
};
use super::protected::{ObjectKind, inspect_object};
use crate::Untrusted;
use crate::platform::unix::{
    AcquisitionError, FILE_FLAGS, entry_stat, named, open_at, open_directory, same_entry,
    same_object, stat,
};

const WRITE_FLAGS: libc::c_int =
    libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC;
const CREATE: libc::c_int = libc::O_CREAT | libc::O_EXCL;
const CREATE_MODE: libc::mode_t = 0o600;

/// A marker [`marker`] found and checked, held for [`unmark`]: deleting needs its folder and
/// name, since a descriptor alone can't delete on macOS.
pub struct Marker {
    parent: File,
    name: CString,
    seen: libc::stat,
    file: File,
}

impl fmt::Debug for Marker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Marker")
    }
}

impl Marker {
    /// The marker's length, read through the descriptor it was checked on.
    ///
    /// # Errors
    /// `Io` when the descriptor can't be read.
    pub fn len(&self) -> Result<u64, Untrusted> {
        u64::try_from(stat(self.file.as_raw_fd())?.st_size).map_err(|_| Untrusted::Io)
    }

    /// Whether the marker is empty, as one an interrupted [`mark_len`] left is.
    ///
    /// # Errors
    /// As [`Marker::len`].
    pub fn is_empty(&self) -> Result<bool, Untrusted> {
        self.len().map(|len| len == 0)
    }
}

/// Makes the empty marker at `path` and flushes it, or takes the one an earlier deletion left.
///
/// # Errors
/// As [`mark_len`].
pub fn mark(path: &Path) -> Result<(), Untrusted> {
    mark_len(path, 0)
}

/// [`mark`], then sets the marker's length to `len`. Nothing there is truncated or followed: an
/// existing marker must be a plain file with one name that only this user may change. Every call
/// flushes the folder and then the file to stable storage, so a retry finishes what an
/// interrupted call left. The name exists before the length, so a reader gives an empty marker
/// no meaning.
///
/// # Errors
/// `Reparse` for a link, `Unsafe` for anything else that isn't such a file or for an unsafe
/// folder chain, `Io` when a write, flush or check fails or the entry changes under the call.
pub fn mark_len(path: &Path, len: u64) -> Result<(), Untrusted> {
    let (parent, name, user) = held_parent(path)?;
    mark_at(&parent, &name, user, len)
}

pub(super) fn mark_at(
    parent: &File,
    name: &CStr,
    user: libc::uid_t,
    len: u64,
) -> Result<(), Untrusted> {
    let file = take_or_create(parent, name, WRITE_FLAGS, user)?;
    if len > 0 {
        file.set_len(len).map_err(|_| Untrusted::Io)?;
    }
    sync(parent)?;
    file.sync_all().map_err(|_| Untrusted::Io)
}

/// The marker at `path` held for deleting, or `None` when nothing is there, its folder included.
/// Anything there that [`mark`] wouldn't take is refused, so no deletion follows it. An absent
/// marker's folder is flushed first, so `None` after an [`unmark`] whose flush failed is durable.
///
/// # Errors
/// As [`mark_len`], for what's at `path`.
pub fn marker(path: &Path) -> Result<Option<Marker>, Untrusted> {
    let Some((parent, name, user)) = present(held_parent(path))? else {
        return Ok(None);
    };
    marker_at(parent, name, user)
}

pub(super) fn marker_at(
    parent: File,
    name: CString,
    user: libc::uid_t,
) -> Result<Option<Marker>, Untrusted> {
    let Some((file, seen)) = present(existing(&parent, &name, FILE_FLAGS, user))? else {
        return full_sync(&parent).map(|()| None);
    };
    Ok(Some(Marker {
        parent,
        name,
        seen,
        file,
    }))
}

/// The length of the marker `name` in the held folder `parent`, admitted as [`marker`] admits one,
/// or `None` when nothing is there, after flushing `parent` as [`marker`] does.
pub(super) fn held_marker_len(
    parent: &File,
    name: &CStr,
    user: libc::uid_t,
) -> Result<Option<u64>, Untrusted> {
    let Some((file, _)) = present(existing(parent, name, FILE_FLAGS, user))? else {
        return full_sync(parent).map(|()| None);
    };
    u64::try_from(stat(file.as_raw_fd())?.st_size)
        .map(Some)
        .map_err(|_| Untrusted::Io)
}

/// Deletes the marker [`marker`] held, once its name still gives what was checked, and flushes
/// its folder to stable storage.
///
/// # Errors
/// `Unsafe` when the name now gives something else, `Io` when the unlink or flush fails.
pub fn unmark(marker: Marker) -> Result<(), Untrusted> {
    named(&marker.parent, &marker.name, &marker.seen)?;
    unlink(&marker.parent, &marker.name, 0)?;
    drop(marker.file);
    full_sync(&marker.parent)
}

/// The plain file at `path` open for reading, or `None` when nothing is there: one name, this
/// user's, and no one else may write it. Unlike Windows, holding it doesn't stop a rename or a
/// deletion, so a later open by path is only as safe as the cooperating writers.
///
/// Never call it on a file this process has open in SQLite or holds any `fcntl` lock on: closing
/// the descriptor it returns drops every record lock the process holds on that file.
///
/// # Errors
/// As [`marker`].
pub fn hold_plain(path: &Path) -> Result<Option<File>, Untrusted> {
    let Some((parent, name, user)) = present(held_parent(path))? else {
        return Ok(None);
    };
    Ok(present(existing(&parent, &name, FILE_FLAGS, user))?.map(|(file, _)| file))
}

/// [`hold_plain`], making an empty file at mode 0600 when nothing is there. It isn't flushed.
/// The same SQLite caution applies.
///
/// # Errors
/// As [`mark_len`].
pub fn hold_or_create_plain(path: &Path) -> Result<File, Untrusted> {
    let (parent, name, user) = held_parent(path)?;
    take_or_create(&parent, &name, FILE_FLAGS, user)
}

/// Deletes `path` and everything in it; a missing one, or a missing folder above it, is done.
/// Nothing is followed: a link, a placeholder file or any other entry that isn't a folder is
/// unlinked as itself, and a folder is opened only once its descriptor shows it's what the look
/// saw. Who may change an entry doesn't matter, since every step works inside the tree. It stops
/// at the first refusal or failure, leaving the rest for a retry, and flushes the folder `path`
/// was in to stable storage once it's gone, on every call: a retry after a failed flush flushes
/// again before it reports the tree gone.
///
/// # Errors
/// `Reparse` when a folder changes between its look and its open; `Unsafe` for a folder on another
/// volume, a placeholder folder, one deeper than the walk's bound, or an unsafe folder chain; `Io`
/// for a folder that can't be listed or emptied, or a failed unlink or flush. Nothing is re-secured.
pub fn remove_tree(path: &Path) -> Result<(), Untrusted> {
    let Some((parent, name, _)) = present(held_parent(path))? else {
        return Ok(());
    };
    #[cfg(any(test, feature = "test-support"))]
    crate::pause::paused(path);
    remove_tree_at(&parent, &name)
}

pub(super) fn remove_tree_at(parent: &File, name: &CStr) -> Result<(), Untrusted> {
    let seen = match entry_stat(parent, name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return full_sync(parent),
        seen => seen.map_err(|_| Untrusted::Io)?,
    };
    let device = stat(parent.as_raw_fd())?.st_dev;
    match remove_at(parent, name, &seen, device, 0) {
        Ok(()) | Err(Untrusted::Missing) => full_sync(parent),
        Err(error) => Err(error),
    }
}

/// Deletes `name` in `dir`, which the look found as `seen`, and everything in it.
fn remove_at(
    dir: &File,
    name: &CStr,
    seen: &libc::stat,
    device: libc::dev_t,
    depth: usize,
) -> Result<(), Untrusted> {
    if seen.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return gone(dir, name, 0);
    }
    if seen.st_dev != device || seen.st_flags & DATALESS != 0 || depth >= LIMITS.depth {
        return Err(Untrusted::Unsafe);
    }
    #[cfg(test)]
    tests::step(name);
    let folder = open_directory(dir.as_raw_fd(), name)?;
    if !same_object(&stat(folder.as_raw_fd())?, seen) {
        return Err(Untrusted::Reparse);
    }
    let unbounded = Limits {
        depth: LIMITS.depth,
        entries: usize::MAX,
    };
    for child in list(&folder, unbounded, &mut 0)? {
        let found = match entry_stat(&folder, &child) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            found => found.map_err(|_| Untrusted::Io)?,
        };
        match remove_at(&folder, &child, &found, device, depth + 1) {
            Ok(()) | Err(Untrusted::Missing) => {}
            Err(error) => return Err(error),
        }
    }
    gone(dir, name, libc::AT_REMOVEDIR)
}

/// `unlinkat`, where an entry already gone is `Missing`.
fn gone(dir: &File, name: &CStr, flags: libc::c_int) -> Result<(), Untrusted> {
    // SAFETY: dir is held and name is one component it listed or the caller validated; unlinkat
    // never follows the final component.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) } != 0 {
        return Err(match io::Error::last_os_error().raw_os_error() {
            Some(libc::ENOENT) => Untrusted::Missing,
            _ => Untrusted::Io,
        });
    }
    Ok(())
}

/// `F_FULLFSYNC` of a held folder: its entries reach stable storage, not just the drive's cache.
pub(super) fn full_sync(folder: &File) -> Result<(), Untrusted> {
    #[cfg(test)]
    tests::flushed();
    loop {
        // SAFETY: folder is a held descriptor this call doesn't consume; F_FULLFSYNC takes no
        // argument.
        if unsafe { libc::fcntl(folder.as_raw_fd(), libc::F_FULLFSYNC) } != -1 {
            return Ok(());
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return Err(Untrusted::Io);
        }
    }
}

/// Makes `name` in `parent` at mode 0600 with `flags`, or takes the plain file already there.
pub(super) fn take_or_create(
    parent: &File,
    name: &CStr,
    flags: libc::c_int,
    user: libc::uid_t,
) -> Result<File, Untrusted> {
    match open_at(parent.as_raw_fd(), name, flags | CREATE, CREATE_MODE) {
        Ok(file) => {
            let seen = entry_stat(parent, name).map_err(|_| Untrusted::Io)?;
            checked(parent, name, &seen, file, user).map(|(file, _)| file)
        }
        Err(AcquisitionError::Open(io::ErrorKind::AlreadyExists)) => {
            existing(parent, name, flags, user)
                .map(|(file, _)| file)
                .map_err(vanished)
        }
        Err(error) => Err(admitted(error)),
    }
}

/// `name` in `parent` as a plain file: looked at first, so a link, a placeholder or a second
/// name is refused before anything is opened, then opened with `flags` and checked.
pub(super) fn existing(
    parent: &File,
    name: &CStr,
    flags: libc::c_int,
    user: libc::uid_t,
) -> Result<(File, libc::stat), Untrusted> {
    let seen = look(parent, name)?;
    kind(&seen, libc::S_IFREG)?;
    if seen.st_nlink != 1 {
        return Err(Untrusted::Unsafe);
    }
    #[cfg(test)]
    tests::step(name);
    let file = open_at(parent.as_raw_fd(), name, flags, 0)
        .map_err(admitted)
        .map_err(vanished)?;
    checked(parent, name, &seen, file, user)
}

/// The open `file` is the plain file the look found as `seen` and that `name` still gives.
fn checked(
    parent: &File,
    name: &CStr,
    seen: &libc::stat,
    file: File,
    user: libc::uid_t,
) -> Result<(File, libc::stat), Untrusted> {
    let found = inspect_object(&file, user, ObjectKind::Plain)?;
    same_entry(parent, seen, &found)?;
    named(parent, name, &found)?;
    Ok((file, found))
}

fn admitted(error: AcquisitionError) -> Untrusted {
    match error {
        AcquisitionError::Admission(error) => error,
        AcquisitionError::Open(io::ErrorKind::NotFound) => Untrusted::Missing,
        AcquisitionError::Open(_) => Untrusted::Io,
    }
}

/// `Ok(None)` for `Missing`, so an absent entry is nothing rather than a refusal.
pub(super) fn present<T>(result: Result<T, Untrusted>) -> Result<Option<T>, Untrusted> {
    match result {
        Err(Untrusted::Missing) => Ok(None),
        result => result.map(Some),
    }
}

#[cfg(test)]
pub(super) mod tests;
