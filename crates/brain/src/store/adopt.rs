//! The store's move from its old name, [`LEGACY_STORE_FILE`], to its own. Builds from before the
//! profile's writer lock can still be running, paused or in another session, and act on the old
//! file and its purge files by name whenever they resume: move a stale purge copy over the old
//! file, or delete the snapshot a purge is reading. So this build copies the old file once, under
//! SQLite's exclusive lock, to a name none of them knows, and never opens the old one again.
//! Everything left under the old name is then removed with a purge's leftovers at every start,
//! since a late old build can make it again.
//!
//! Each step can be interrupted: until the copy is published under the store's name the old file
//! is untouched and the next start copies again, and once it's published the old file is only
//! debris.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kumochi_protocol::constants::LEGACY_STORE_FILE;
use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags};

use super::purge::{self, DATABASE, sidecar, utf8};
use super::{StoreError, protect_restore, retired};
use crate::platform;

/// The copy, until it's published under the store's name.
const STAGED: &str = ".adopting";

/// The store's old file beside `db`.
pub(super) fn legacy(db: &Path) -> PathBuf {
    db.with_file_name(LEGACY_STORE_FILE)
}

/// Copies the old file to `db` when `db` is missing and the old one is there; see the module.
pub(super) fn adopt(db: &Path) -> Result<(), StoreError> {
    adopt_with(db, |old, staged| {
        old.execute("VACUUM INTO ?1", [staged]).map(drop)
    })
}

/// [`adopt`], writing the locked old file's copy to the staged name with `copy`.
pub(super) fn adopt_with(
    db: &Path,
    copy: impl FnOnce(&Connection, &str) -> rusqlite::Result<()>,
) -> Result<(), StoreError> {
    if !purge::missing(db) {
        return Ok(());
    }
    let old = legacy(db);
    // A purge an old build left mid-swap: only its old copy may hold the history.
    if retired(&old) {
        return Err(StoreError::Retired);
    }
    protect_restore(&old)?;
    if purge::missing(&old) {
        return Ok(());
    }
    let staged = sidecar(db, STAGED);
    // An interrupted adoption's copy; the old file still holds everything.
    discard(&staged)?;
    let conn = Connection::open_with_flags(
        &old,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::ZERO)?;
    // The old file keeps its WAL as it was, whatever happens here.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    // The copy's read takes the file's exclusive lock and keeps it, so it's refused as busy while
    // any other connection, in any process or session, holds the file.
    conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE;")?;
    let copied = copy(&conn, utf8(&staged)?)
        .map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => StoreError::AdoptNoRoom,
            _ => error.into(),
        })
        .and_then(|()| {
            // VACUUM INTO doesn't sync its output.
            OpenOptions::new()
                .write(true)
                .open(&staged)
                .and_then(|file| file.sync_all())
                .and_then(|()| platform::publish_file(&staged, db))
                .map_err(StoreError::Adopt)
        });
    if copied.is_err()
        && let Err(error) = discard(&staged)
    {
        tracing::warn!(
            ?error,
            "the store's unfinished copy stays until the next start"
        );
    }
    copied
}

/// Removes the staged copy and what SQLite left beside it.
fn discard(staged: &Path) -> Result<(), StoreError> {
    for suffix in DATABASE {
        match fs::remove_file(sidecar(staged, suffix)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(StoreError::Adopt(error));
            }
            _ => {}
        }
    }
    Ok(())
}
