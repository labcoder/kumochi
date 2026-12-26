//! Ordinary file operations where Windows' platform adapter is absent.

use std::fs::File;
use std::io;
#[cfg(target_os = "macos")]
use std::os::fd::AsFd;
use std::path::Path;
#[cfg(not(target_os = "macos"))]
use std::path::PathBuf;

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
use std::fs;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
use std::io::Write as _;

#[cfg(target_os = "macos")]
use crate::platform::macos::held_store;

/// No per-user runtime data root is configured on this platform.
#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn data_dir() -> Option<PathBuf> {
    None
}

/// No per-user runtime config root is configured on this platform.
#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn config_dir() -> Option<PathBuf> {
    None
}

/// Renames a flushed sibling to `to`, never over a file already there; [`confirm_file`] makes it
/// durable.
///
/// shortcut: volumes without a no-replace rename (SMB, NFS, FAT, exFAT) refuse; a hard-link
/// fallback would cover only NFS, so add it if a supported data folder can live there.
///
/// # Errors
/// Fails with `AlreadyExists` when `to` exists, or when the rename fails.
#[cfg(unix)]
pub(crate) fn publish_file(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::publish_file(from, to);
    }
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        from,
        rustix::fs::CWD,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(io::Error::from)
}

/// Whether the entry named `path` is a regular file, not following a link there.
///
/// # Errors
/// Fails as `std::fs::symlink_metadata` does: `NotFound` only when nothing is named `path`.
#[cfg(unix)]
pub(crate) fn entry_is_file(path: &Path) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::entry_is_file(path);
    }
    std::fs::symlink_metadata(path).map(|metadata| metadata.is_file())
}

/// The length of the file at `path`, through a link at it; a held store follows none.
///
/// # Errors
/// Fails as `std::fs::metadata` does, with `NotFound` when nothing is there.
#[cfg(unix)]
pub(crate) fn len(path: &Path) -> io::Result<u64> {
    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::len(path);
    }
    std::fs::metadata(path).map(|metadata| metadata.len())
}

/// Removes the file at `path`, or the link there.
///
/// # Errors
/// Fails as `std::fs::remove_file` does, with `NotFound` when nothing is there.
#[cfg(unix)]
pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::remove_file(path);
    }
    std::fs::remove_file(path)
}

/// Gives the file at `from` the second name `to`, never over a name already there.
///
/// # Errors
/// Fails as `std::fs::hard_link` does, with `AlreadyExists` when `to` is there.
#[cfg(unix)]
pub(crate) fn link_file(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::link_file(from, to);
    }
    std::fs::hard_link(from, to)
}

/// Creates an empty file at `path` with SQLite's permissions, never over anything already there.
///
/// # Errors
/// Fails with `AlreadyExists` when something is named `path`, or as the create fails.
#[cfg(unix)]
pub(crate) fn create_new_file(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;

    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::create_new_file(path);
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
        .map(drop)
}

/// Flushes a just-written file's contents and metadata to disk.
#[cfg(unix)]
pub(crate) fn flush_file(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::flush_file(path);
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()
}

/// Makes a published file's name durable by syncing its folder, which on macOS flushes the
/// drive's cache too. Its contents were flushed before the rename, and the file itself isn't
/// opened: closing it would drop every POSIX lock this process holds on it, SQLite's included.
///
/// # Errors
/// Fails when `path` has no folder, or the folder can't be opened or synced.
#[cfg(unix)]
pub(crate) fn confirm_file(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if crate::platform::macos::held_store::bound() {
        return crate::platform::macos::held_store::confirm_file(path);
    }
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    File::open(folder)?.sync_all()
}

/// Replaces the closed store with its flushed sibling in custody's folder. Only isolated
/// tests can replace by pathname; an uncertain scratch publication stops the test.
///
/// # Errors
/// Refuses an unbound path, a non-file, a failed barrier or a failed rename.
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    {
        // Scratch settings aren't a store file, even in a test that bound a store.
        #[cfg(target_os = "macos")]
        if held_store::resolve_path(to).is_ok() {
            return held_store::replace_file(from, to);
        }
        replace_with(from, to, |from, to| fs::rename(from, to), sync_publication)
    }
    #[cfg(not(test))]
    held_store::replace_file(from, to)
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
fn replace_with(
    from: &Path,
    to: &Path,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
    sync: impl FnOnce(&File, &File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = to
        .parent()
        .filter(|parent| parent.is_absolute() && from.parent() == Some(*parent))
        .ok_or(io::ErrorKind::InvalidInput)?;
    let directory = File::open(parent)?;
    let staged = File::open(from)?;
    staged.sync_all()?;
    match rename(from, to) {
        Ok(()) if sync(&directory, &staged).is_ok() => return Ok(()),
        Err(error) if error.raw_os_error() != Some(rustix::io::Errno::IO.raw_os_error()) => {
            return Err(error);
        }
        _ => {}
    }

    std::io::stderr()
        .write_all(b"scratch file publication is uncertain; stopping without cleanup\n")
        .ok();
    std::process::exit(crate::test_support::SCRATCH_PUBLICATION_UNCERTAIN);
}

#[cfg(all(test, target_os = "linux"))]
fn sync_publication(directory: &File, _: &File) -> io::Result<()> {
    directory.sync_all()
}

#[cfg(all(test, target_os = "macos"))]
fn sync_publication(directory: &File, staged: &File) -> io::Result<()> {
    rustix::fs::fsync(directory)?;
    staged.sync_all()
}

/// Replaces a file only when a storage adapter is available.
///
/// # Errors
/// Returns `Unsupported` without accessing either path.
#[cfg(not(any(target_os = "macos", all(test, target_os = "linux"))))]
pub fn replace_file(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Whether this host can replace the store's file, which a purge's swap needs.
pub const STORE_SWAP: bool = cfg!(any(target_os = "macos", all(test, target_os = "linux")));

/// Bytes available on the held store's volume. Only isolated tests have unbound stores.
///
/// # Errors
/// Fails for an unbound folder or if the capacity can't be measured.
#[cfg(target_os = "macos")]
pub fn free_space(dir: &Path) -> io::Result<u64> {
    #[cfg(test)]
    if !held_store::bound() {
        return volume_space(File::open(dir)?);
    }
    volume_space(held_store::folder(dir)?)
}

/// The bytes available to the caller on the filesystem containing a Unix test path.
///
/// # Errors
/// Fails when the path's filesystem can't be queried or the byte count overflows.
#[cfg(all(test, target_os = "linux"))]
pub fn free_space(dir: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(dir)?;
    available_bytes(stat.f_bavail, stat.f_frsize)
}

#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
fn available_bytes(blocks: u64, block_size: u64) -> io::Result<u64> {
    blocks
        .checked_mul(block_size)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// Reports free space only when a storage adapter is available.
///
/// # Errors
/// Returns `Unsupported`; the caller must not assume there is room.
#[cfg(not(any(target_os = "macos", all(test, target_os = "linux"))))]
pub fn free_space(_: &Path) -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}

/// The bytes available for model storage on the volume of `held`, the admitted folder at `dir`.
/// macOS asks through the descriptor, so a redirected name can't report another volume.
///
/// # Errors
/// Fails when the volume can't be queried or the byte count overflows.
// shortcut: statfs ignores purgeable APFS space, so it can refuse while Finder shows room; switch to
// the important-usage capacity if users hit NoSpace.
#[cfg(target_os = "macos")]
pub fn model_free_space(_: &Path, held: &File) -> io::Result<u64> {
    volume_space(held)
}

#[cfg(target_os = "macos")]
fn volume_space(held: impl AsFd) -> io::Result<u64> {
    let stat = rustix::fs::fstatfs(held)?;
    available_bytes(stat.f_bavail, u64::from(stat.f_bsize))
}

/// [`free_space`] of `dir`, which Unix has only in tests.
///
/// # Errors
/// As [`free_space`].
#[cfg(not(target_os = "macos"))]
pub fn model_free_space(dir: &Path, _: &File) -> io::Result<u64> {
    free_space(dir)
}

/// Only an explicit unsupported-operation error permits replacing without a hard link.
#[must_use]
pub fn links_unsupported(error: &io::Error) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(code) = error.raw_os_error() {
        use rustix::io::Errno;
        return code == Errno::NOTSUP.raw_os_error() || code == Errno::OPNOTSUPP.raw_os_error();
    }
    error.kind() == io::ErrorKind::Unsupported
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::{available_bytes, free_space, links_unsupported, replace_file, replace_with};
    use crate::test_support::{SCRATCH_PUBLICATION_UNCERTAIN, propagate_scratch_publication};
    use std::env;
    use std::fs;
    use std::io::{self, Read as _, Write as _};
    use std::path::Path;
    use std::process::{Command, Output, Stdio};

    #[test]
    fn scratch_replacement_preserves_the_old_file_until_the_rename() {
        let scratch = crate::scratch::dir("replace-sibling");
        let from = scratch.join("next");
        let to = scratch.join("current");
        let unrelated = scratch.join("other").join("next");
        fs::create_dir(scratch.join("other")).expect("other directory");
        fs::write(&unrelated, b"unrelated").expect("other file");
        fs::write(&to, b"old").expect("old file");
        let mut reader = fs::File::open(&to).expect("old reader");
        assert_eq!(
            replace_file(&unrelated, &to)
                .expect_err("not siblings")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            replace_file(&from, &to).expect_err("no source file").kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(fs::read(&to).expect("old file"), b"old");

        fs::write(&from, b"new").expect("replacement");
        let error =
            replace_file(&from, &scratch.join("other")).expect_err("destination is a directory");
        assert_eq!(error.kind(), io::ErrorKind::IsADirectory);
        assert_eq!(fs::read(&unrelated).expect("unrelated file"), b"unrelated");
        assert_eq!(fs::read(&from).expect("staged file"), b"new");
        replace_file(&from, &to).expect("rename and sync");
        assert_eq!(fs::read(&to).expect("new file"), b"new");
        assert!(!from.exists(), "the source name was moved");
        let mut held = Vec::new();
        reader.read_to_end(&mut held).expect("read old inode");
        assert_eq!(held, b"old");
    }

    #[test]
    #[ignore = "invoked with a private scratch ticket by the publication test"]
    fn publication_child() {
        let root = env::current_dir().expect("scratch directory");
        let temp = env::temp_dir().canonicalize().expect("scratch parent");
        assert_eq!(root.parent(), Some(temp.as_path()));
        let mut ticket = [0; 17];
        io::stdin().read_exact(&mut ticket).expect("scratch ticket");
        let from = root.join("next");
        let metadata = fs::symlink_metadata(&from).expect("staging metadata");
        assert!(metadata.is_file() && metadata.len() == 16);
        assert!(
            fs::read(&from).expect("staging proof") == ticket[1..],
            "scratch ticket does not match"
        );
        let scenario = ticket[0];
        assert!(scenario <= 2, "unknown publication scenario");
        if scenario == 2 {
            ticket[0] = 0;
            propagate_scratch_publication(publication_child_output(&root, &ticket).status);
            panic!("nested uncertainty returned to its parent");
        }
        let result = replace_with(
            &from,
            &root.join("current"),
            |from, to| {
                fs::rename(from, to)?;
                if scenario == 1 {
                    return Err(rustix::io::Errno::IO.into());
                }
                Ok(())
            },
            |_, _| {
                assert_eq!(scenario, 0, "rename EIO cannot reach the barrier");
                Err(rustix::io::Errno::IO.into())
            },
        );
        panic!("uncertain publication returned: {result:?}");
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "this Unix test spawns an owned child under the shared spawn lock"
    )]
    fn publication_child_output(root: &Path, ticket: &[u8; 17]) -> Output {
        let mut child = {
            let _spawning = crate::platform::spawn_lock();
            Command::new(env::current_exe().expect("test binary"))
                .args([
                    "--ignored",
                    "--exact",
                    "platform::unix::fs::tests::publication_child",
                ])
                .env_clear()
                .env("TMPDIR", env::temp_dir())
                .current_dir(root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn publication child")
        };
        let sent = child.stdin.take().expect("ticket pipe").write_all(ticket);
        let output = child.wait_with_output().expect("reap publication child");
        sent.expect("send scratch ticket");
        output
    }

    #[test]
    fn uncertain_publication_leaves_both_named_copies_without_returning() {
        for scenario in [0, 1, 2] {
            let scratch = crate::scratch::dir("replace-uncertain");
            let current = scratch.join("current");
            let old = scratch.join("old");
            let mut ticket = [scenario; 17];
            getrandom::fill(&mut ticket[1..]).expect("scratch ticket entropy");
            fs::write(&current, b"old").expect("old file");
            fs::hard_link(&current, &old).expect("old alias");
            fs::write(scratch.join("next"), &ticket[1..]).expect("staged file");
            let child = publication_child_output(scratch.path(), &ticket);
            assert_eq!(
                child.status.code(),
                Some(SCRATCH_PUBLICATION_UNCERTAIN),
                "scenario {scenario}: {child:?}"
            );
            assert_eq!(fs::read(current).expect("new canonical"), ticket[1..]);
            assert_eq!(fs::read(old).expect("old alias"), b"old");
        }
    }

    #[test]
    fn capacity_counts_wide_available_blocks_and_refuses_overflow() {
        assert_eq!(
            available_bytes(0x1_0000_0001, 4096).expect("wide capacity"),
            17_592_186_048_512
        );
        assert_eq!(
            available_bytes(u64::MAX, 2).expect_err("overflow").kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn filesystem_errors_are_not_guessed_as_capacity_or_link_support() {
        let scratch = crate::scratch::dir("fs-errors");
        assert_eq!(
            free_space(&scratch.join("absent"))
                .expect_err("no volume at an absent path")
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(links_unsupported(&io::ErrorKind::Unsupported.into()));
        assert!(!links_unsupported(&io::ErrorKind::PermissionDenied.into()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn model_space_asks_the_held_folder_not_its_name() {
        let scratch = crate::scratch::dir("fs-model-space");
        let held = std::fs::File::open(scratch.path()).expect("the held folder");
        let absent = scratch.join("absent");
        assert_eq!(
            free_space(&absent)
                .expect_err("the name resolves nowhere")
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(
            super::model_free_space(&absent, &held).is_ok(),
            "measured through the descriptor"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_two_darwin_unsupported_link_errnos_permit_fallback() {
        for code in [45, 102] {
            assert!(links_unsupported(&io::Error::from_raw_os_error(code)));
        }
        for code in [1, 5, 17, 18] {
            assert!(!links_unsupported(&io::Error::from_raw_os_error(code)));
        }
    }

    #[test]
    fn confirming_a_bare_name_syncs_the_working_folder() {
        super::confirm_file(Path::new("kumochi-confirm-bare-name.db"))
            .expect("a single-component path's folder is the working folder");
    }

    /// Closing any descriptor of a file drops every POSIX lock this process holds on it, SQLite's
    /// included; Darwin's `flock` sees those locks.
    #[cfg(target_os = "macos")]
    #[test]
    fn confirming_keeps_this_process_s_sqlite_lock() {
        let scratch = crate::scratch::dir("confirm-keeps-lock");
        let db = scratch.join("history.db");
        let conn = rusqlite::Connection::open(&db).expect("store");
        conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
            .expect("exclusive lock");
        super::confirm_file(&db).expect("confirmed");
        let probe = fs::File::open(&db).expect("probe");
        assert_eq!(
            rustix::fs::flock(&probe, rustix::fs::FlockOperation::NonBlockingLockExclusive),
            Err(rustix::io::Errno::WOULDBLOCK),
            "the store's lock outlived the confirmation"
        );
        drop(conn);
    }
}
