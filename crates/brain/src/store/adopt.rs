//! The store's move from its old name, [`LEGACY_STORE_FILE`], to its own. Builds from before the
//! profile's writer lock can still be running, paused or in another session, and act on the old
//! file and its purge files by name whenever they resume: move a stale purge copy over the old
//! file, or delete the snapshot a purge is reading. So this build copies the old file once, under
//! SQLite's exclusive lock, to a name none of them knows, and never opens the old one again.
//! Everything left under the old name is then removed with a purge's leftovers at every start,
//! since a late old build can make it again.
//!
//! Each step can be interrupted: until the copy is published under the store's name the old file
//! is untouched and the next start copies again. Once it's published the old file is only debris,
//! but it's removed only after a start has confirmed the publication is on disk.
//!
//! Only the profile's store, a file named [`STORE_FILE`], has an old name.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kumochi_protocol::constants::{LEGACY_STORE_FILE, STORE_FILE, STORE_STAGE_FILE};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags};

use super::purge::{self, DATABASE, sidecar, utf8};
use super::{StoreError, protect_restore, retired};
use crate::platform;

/// The store's old file beside `db`, if `db` is the profile's store.
pub(super) fn legacy(db: &Path) -> Option<PathBuf> {
    (db.file_name()? == STORE_FILE).then(|| db.with_file_name(LEGACY_STORE_FILE))
}

/// The copy of the old file beside `db` until it's published.
pub(super) fn staged(db: &Path) -> PathBuf {
    db.with_file_name(STORE_STAGE_FILE)
}

/// Confirms a published copy while the old file remains, and copies the old file to a missing
/// `db` when `create` is `OpenFlags::SQLITE_OPEN_CREATE`; see the module.
pub(super) fn adopt(db: &Path, create: OpenFlags) -> Result<(), StoreError> {
    adopt_with(
        db,
        create,
        platform::create_new_file,
        vacuum,
        platform::confirm_file,
    )
}

/// Writes the locked old file's copy to `staged`.
pub(super) fn vacuum(old: &Connection, staged: &str) -> rusqlite::Result<()> {
    old.execute("VACUUM INTO ?1", [staged]).map(drop)
}

/// [`adopt`], making a missing old file with `new_file`, which never replaces one, writing the locked
/// old file's copy to the staged name with `copy` and making a published file durable with
/// `confirm`.
pub(super) fn adopt_with(
    db: &Path,
    create: OpenFlags,
    new_file: impl FnOnce(&Path) -> io::Result<()>,
    copy: impl FnOnce(&Connection, &str) -> rusqlite::Result<()>,
    confirm: impl Fn(&Path) -> io::Result<()>,
) -> Result<(), StoreError> {
    let Some(old) = legacy(db) else {
        return Ok(());
    };
    if !purge::missing(db) {
        // A failure or crash after the rename may have left it unproven, and the old file is
        // swept once this open succeeds.
        if !purge::missing(&old) {
            confirm(db).map_err(failed)?;
        }
        return Ok(());
    }
    if create.is_empty() {
        return Ok(());
    }
    // A purge an old build left mid-swap: only its old copy may hold the history.
    if retired(&old) {
        return Err(StoreError::Retired);
    }
    protect_restore(&old)?;
    let staged = staged(db);
    // An interrupted adoption's copy; the old file still holds everything.
    discard(&staged, &DATABASE)?;
    // A journal or WAL left beside a store deleted by hand would be replayed into the copy.
    discard(db, &DATABASE[1..])?;
    // A missing old file is created empty and locked like a found one, so a build from before the
    // lock can't create and commit to it between this check and the publication: whatever it
    // wrote first is copied, and anything later finds the file busy until the store is published.
    // Only a file this start's own exclusive create made is removed after the copy; one that
    // another process made first is a found file.
    let made = match new_file(&old) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(StoreError::Adopt(error)),
    };
    // The file is there now, made or found, so SQLite doesn't create it: a dangling link at the
    // name fails the open rather than having its target made.
    let conn = Connection::open_with_flags(
        &old,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::ZERO)?;
    conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
    // The old file keeps its WAL as it was, whatever happens here.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    // In exclusive locking mode the lock an exclusive transaction takes outlives it, in rollback and
    // WAL mode alike: no other connection, in any process or session, reads or writes the file
    // until this one closes, and one that holds it now makes this busy.
    conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")?;
    let copied = copy(&conn, utf8(&staged)?)
        .map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => StoreError::AdoptNoRoom,
            _ => error.into(),
        })
        .and_then(|()| {
            // VACUUM INTO doesn't sync its output.
            platform::flush_file(&staged)
                .and_then(|()| platform::publish_file(&staged, db))
                .and_then(|()| confirm(db))
                .map_err(failed)
        });
    if copied.is_err()
        && let Err(error) = discard(&staged, &DATABASE)
    {
        tracing::warn!(
            ?error,
            "the store's unfinished copy stays until the next start"
        );
    }
    drop(conn);
    // The file this start made has served its purpose once the copy is confirmed, so it goes now
    // rather than waiting for the store thread's sweep, which a quick exit can beat.
    if made
        && copied.is_ok()
        && let Err(error) = discard(&old, &DATABASE)
    {
        tracing::warn!(?error, "the old name stays until the store thread's sweep");
    }
    copied
}

fn failed(error: io::Error) -> StoreError {
    if error.kind() == io::ErrorKind::StorageFull {
        StoreError::AdoptNoRoom
    } else {
        StoreError::Adopt(error)
    }
}

/// Removes the files named `main` with each of `suffixes`.
fn discard(main: &Path, suffixes: &[&str]) -> Result<(), StoreError> {
    for suffix in suffixes {
        match platform::remove_file(&sidecar(main, suffix)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(StoreError::Adopt(error));
            }
            _ => {}
        }
    }
    Ok(())
}
