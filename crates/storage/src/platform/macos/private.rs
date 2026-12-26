//! Owner-only folders and private trees, checked through held descriptors.
//!
//! A sample under serialized, cooperating writers: fds hold objects, not names, so nothing here
//! is a frozen pathname or an atomic snapshot. Nothing is re-secured; an unsafe object refuses.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::path::Path;

use super::protected::{ObjectKind, hold_chain, hold_from, inspect_private};
use super::shell_files::{Entries, Next, writable_volume};
use crate::Untrusted;
use crate::platform::unix::{
    AcquisitionError, FILE_FLAGS, components, entry_stat, named, open_directory, same_entry,
    same_inspection, stat, user,
};

/// How far a private walk goes before it refuses.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// Folders below the root.
    pub(super) depth: usize,
    /// Entries seen across the whole walk.
    pub(super) entries: usize,
}

// SDK sys/stat.h's SF_DATALESS; libc does not declare it.
pub(super) const DATALESS: u32 = 0x4000_0000;
const EF_IS_SYNC_ROOT: u64 = 0x0000_0004;

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static SYNC_ROOT: std::cell::Cell<Option<(libc::dev_t, libc::ino_t)>> = const { std::cell::Cell::new(None) };
}

/// Treats a held fixture folder as a sync root on this test thread, without a file provider.
///
/// # Panics
/// If the fixture's identity cannot be read.
#[cfg(any(test, feature = "test-support"))]
pub fn with_sync_root(folder: &File, check: impl FnOnce()) {
    let identity = stat(folder.as_raw_fd()).expect("fixture folder");
    let previous = SYNC_ROOT.replace(Some((identity.st_dev, identity.st_ino)));
    check();
    SYNC_ROOT.set(previous);
}

pub(super) const LIMITS: Limits = Limits {
    depth: 32,
    entries: 65_536,
};

/// Creates `path` when it's missing as a folder only this user may use (mode 0700, no ACL), then
/// opens and checks it. An existing folder is used only if it passes the same checks; one that
/// doesn't is refused, never re-secured. A folder this call made that a umask or an inherited ACL
/// left unprivate is refused too, and stays. Its parent is held from `/` and must sit on a local,
/// writable APFS volume that enforces ownership.
///
/// # Errors
/// Refuses a relative or root path, a privileged or mixed identity, an untrusted parent chain,
/// a link, anything but a private folder, and every failed or incomplete inspection.
pub fn owner_only_dir(path: &Path) -> Result<File, Untrusted> {
    let (parent, name, user) = held_parent(path)?;
    owner_only_at(&parent, &name, user)
}

/// Holds the chain without admitting a marked sync root or a dataless folder.
///
/// # Errors
/// As [`hold_chain`], or if a folder's flags are unavailable or disallowed.
pub fn hold_local_chain(path: &Path) -> Result<Vec<File>, Untrusted> {
    let held = hold_chain(path)?;
    for folder in &held {
        local_folder(folder)?;
    }
    Ok(held)
}

fn local_folder(folder: &File) -> Result<(), Untrusted> {
    #[repr(C)]
    struct Flags {
        length: u32,
        common: u32,
        extended: u64,
    }
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_FLAGS,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: libc::ATTR_CMNEXT_EXT_FLAGS,
    };
    let mut found = Flags {
        length: 0,
        common: 0,
        extended: 0,
    };
    // SAFETY: the held descriptor and both writable records live throughout the call.
    let result = unsafe {
        libc::fgetattrlist(
            folder.as_raw_fd(),
            (&raw mut attributes).cast(),
            (&raw mut found).cast(),
            size_of::<Flags>(),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    if result != 0 || usize::try_from(found.length).ok() != Some(size_of::<Flags>()) {
        return Err(Untrusted::Io);
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Some(root) = SYNC_ROOT.get() {
        let identity = stat(folder.as_raw_fd())?;
        if (identity.st_dev, identity.st_ino) == root {
            found.extended |= EF_IS_SYNC_ROOT;
        }
    }
    local_flags(found.common, found.extended)
}

fn local_flags(flags: u32, extended: u64) -> Result<(), Untrusted> {
    if flags & DATALESS != 0 || extended & EF_IS_SYNC_ROOT != 0 {
        return Err(Untrusted::Unsafe);
    }
    Ok(())
}

/// Checks `path` and everything in it, each entry looked at without following it: every folder
/// must be private like [`owner_only_dir`]'s, without a sync-root flag, and every file owned by
/// this user, mode 0600, with one link and no ACL at all. A file is opened read-only for its
/// metadata and closed; it is never read. Nothing else may be there, and nothing is re-secured.
/// Its parent is held from `/`.
///
/// # Errors
/// `Missing` when `path` is; otherwise refuses like [`owner_only_dir`], and on a file that isn't
/// private, a link, any other object, a listing failure, or more than 32 levels or 65,536 entries.
pub fn private_tree(path: &Path) -> Result<(), Untrusted> {
    let (parent, name, user) = held_parent(path)?;
    private_at(&parent, &name, user, LIMITS)
}

pub(super) fn held_parent(path: &Path) -> Result<(File, CString, libc::uid_t), Untrusted> {
    if !path.is_absolute() {
        return Err(Untrusted::Unsafe);
    }
    let mut names = components(path)?;
    let name = names.pop().ok_or(Untrusted::Unsafe)?;
    let user = user()?;
    let root = open_directory(libc::AT_FDCWD, c"/")?;
    let parent = hold_from(root, &names, user)?.pop().ok_or(Untrusted::Io)?;
    writable_volume(&parent)?;
    Ok((parent, name, user))
}

fn owner_only_at(parent: &File, name: &CStr, user: libc::uid_t) -> Result<File, Untrusted> {
    // SAFETY: parent is held and name is one validated component; nothing existing is changed.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0
        && io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST)
    {
        return Err(Untrusted::Io);
    }
    private_folder(parent, name, user).map(|(folder, _)| folder)
}

/// `name` in `parent`, looked at without following it, opened, and checked as a private folder
/// on its parent's device that the name still gives. `Missing` only when the first look finds
/// nothing.
pub(super) fn private_folder(
    parent: &File,
    name: &CStr,
    user: libc::uid_t,
) -> Result<(File, libc::stat), Untrusted> {
    folder_at(parent, name, &look(parent, name)?, user)
}

/// [`private_folder`] after its look, which found `seen`.
fn folder_at(
    parent: &File,
    name: &CStr,
    seen: &libc::stat,
    user: libc::uid_t,
) -> Result<(File, libc::stat), Untrusted> {
    match seen.st_mode & libc::S_IFMT {
        libc::S_IFDIR => {}
        libc::S_IFLNK => return Err(Untrusted::Reparse),
        _ => return Err(Untrusted::Unsafe),
    }
    let folder = open_directory(parent.as_raw_fd(), name).map_err(|error| match error {
        Untrusted::Missing => Untrusted::Io,
        error => error,
    })?;
    let checked = inspect_private(&folder, user, ObjectKind::Directory)?;
    same_entry(parent, seen, &checked)?;
    named(parent, name, &checked)?;
    Ok((folder, checked))
}

/// `name` in `parent`, a regular file at the look, opened read-only without following it and
/// checked as a private file on its parent's device that the name still gives. Never read.
fn private_file(
    parent: &File,
    name: &CStr,
    seen: &libc::stat,
    user: libc::uid_t,
) -> Result<(), Untrusted> {
    // A file with a second name refuses before it's opened: closing an fd releases this process's
    // record locks on the inode, whichever name took them.
    if seen.st_nlink != 1 {
        return Err(Untrusted::Unsafe);
    }
    #[cfg(test)]
    tests::step(tests::Step::Looked);
    // SAFETY: parent is held and name is one listed component; there's no creation flag.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), FILE_FLAGS) };
    if fd < 0 {
        return Err(match io::Error::last_os_error().raw_os_error() {
            Some(libc::ELOOP) => Untrusted::Reparse,
            _ => Untrusted::Io,
        });
    }
    // SAFETY: the successful open transferred a fresh, uniquely owned descriptor.
    let file = unsafe { OwnedFd::from_raw_fd(fd) };
    let checked = inspect_private(&file, user, ObjectKind::Regular)?;
    same_entry(parent, seen, &checked)?;
    #[cfg(test)]
    tests::step(tests::Step::Checked);
    named(parent, name, &checked)
}

pub(super) fn look(parent: &File, name: &CStr) -> Result<libc::stat, Untrusted> {
    let metadata = entry_stat(parent, name).map_err(|error| match error.raw_os_error() {
        Some(libc::ENOENT) => Untrusted::Missing,
        _ => Untrusted::Io,
    })?;
    // An entry already dataless here has its contents with a file provider; opening it could
    // fetch them. This samples the look; activation still needs a base outside file providers.
    if metadata.st_flags & DATALESS != 0 {
        return Err(Untrusted::Unsafe);
    }
    Ok(metadata)
}

fn private_at(
    parent: &File,
    name: &CStr,
    user: libc::uid_t,
    limits: Limits,
) -> Result<(), Untrusted> {
    walk(parent, name, user, limits, 0, &mut 0)
}

fn walk(
    parent: &File,
    name: &CStr,
    user: libc::uid_t,
    limits: Limits,
    depth: usize,
    seen: &mut usize,
) -> Result<(), Untrusted> {
    let found = look(parent, name)?;
    // The root is a folder; only what's in it may be a file.
    if depth > 0 && found.st_mode & libc::S_IFMT == libc::S_IFREG {
        return private_file(parent, name, &found, user);
    }
    // The depth limit counts folders: a file, link or anything else in the deepest allowed folder
    // gets its own answer.
    if found.st_mode & libc::S_IFMT == libc::S_IFDIR && depth > limits.depth {
        return Err(Untrusted::Io);
    }
    let (folder, checked) = folder_at(parent, name, &found, user)?;
    local_folder(&folder)?;
    for child in list(&folder, limits, seen)? {
        match walk(&folder, &child, user, limits, depth + 1, seen) {
            Ok(()) | Err(Untrusted::Missing) => {}
            Err(error) => return Err(error),
        }
    }
    // A folder renamed or replaced during the walk refuses rather than passing.
    let now = stat(folder.as_raw_fd())?;
    if !same_inspection(&checked, &now) {
        return Err(Untrusted::Unsafe);
    }
    named(parent, name, &now)
}

/// Every name in `folder` but the dots, counted into `seen`. A failed or partial listing refuses.
pub(super) fn list(
    folder: &File,
    limits: Limits,
    seen: &mut usize,
) -> Result<Vec<CString>, Untrusted> {
    let mut entries = Entries::open(folder).map_err(|error| match error {
        AcquisitionError::Admission(error) => error,
        AcquisitionError::Open(_) => Untrusted::Io,
    })?;
    let mut names = Vec::new();
    loop {
        let name = match entries.next_name() {
            Next::Name(name) => name,
            Next::End => {
                #[cfg(test)]
                tests::listed(&mut names);
                return Ok(names);
            }
            Next::Malformed | Next::Failed => return Err(Untrusted::Io),
        };
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        *seen += 1;
        if *seen > limits.entries {
            return Err(Untrusted::Io);
        }
        names.push(name);
    }
}

pub(super) fn kind(seen: &libc::stat, expected: libc::mode_t) -> Result<(), Untrusted> {
    match seen.st_mode & libc::S_IFMT {
        found if found == expected => Ok(()),
        libc::S_IFLNK => Err(Untrusted::Reparse),
        _ => Err(Untrusted::Unsafe),
    }
}

pub(super) fn unlink(folder: &File, name: &CStr, flags: libc::c_int) -> Result<(), Untrusted> {
    // SAFETY: folder is held and name a validated component just compared; it isn't followed.
    if unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), flags) } != 0 {
        return Err(Untrusted::Io);
    }
    Ok(())
}

/// `fsync` of a held folder, which records its entries.
pub(super) fn sync(folder: &File) -> Result<(), Untrusted> {
    // SAFETY: folder is a held descriptor this call doesn't consume.
    if unsafe { libc::fsync(folder.as_raw_fd()) } != 0 {
        return Err(Untrusted::Io);
    }
    Ok(())
}

/// Something the look found that's gone by the open.
pub(super) fn vanished(error: Untrusted) -> Untrusted {
    match error {
        Untrusted::Missing => Untrusted::Io,
        error => error,
    }
}

#[cfg(test)]
mod tests;
