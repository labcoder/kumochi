//! Parent-bound startup can keep legacy history, but only an inline host proves custody.

use rusqlite::{Connection, named_params};

use super::{
    Authority, AuthorityError, Kind, Layout, Missing, REPAIR_VERSION, Store, VERSION,
    checked_marker, host, open_connection,
};
use crate::platform::SessionLock;
use crate::platform::host_machine::{self, Access, Machine};

#[derive(Debug)]
pub(crate) enum BoundOpen {
    Ready(Box<Authority>),
    HistoryOnly,
}

impl Authority {
    /// Admits credentials under the held profile lock, or history alone for a valid legacy file.
    ///
    /// # Errors
    /// An unavailable, unrecognized or damaged authority cannot start a session.
    pub(crate) fn open_parent_bound(
        session: &SessionLock,
        missing: Missing,
    ) -> Result<BoundOpen, AuthorityError> {
        Self::open_parent_bound_with(session, missing, || {
            host_machine::current(session.authority_path(), Access::Ordinary)
        })
    }

    pub(super) fn open_parent_bound_with(
        session: &SessionLock,
        missing: Missing,
        machine: impl FnOnce() -> Option<Machine>,
    ) -> Result<BoundOpen, AuthorityError> {
        let policy = host::Policy::ParentBound;
        let (mut conn, version, machine) = open_connection(session, missing, policy, machine)?;
        match version {
            0 | host::VERSION => Self::open_schema(conn, version, policy, machine)
                .map(Box::new)
                .map(BoundOpen::Ready),
            1..=3 | VERSION => {
                let tx = conn.transaction()?;
                validate(&tx, version)?;
                tx.commit()?;
                Ok(BoundOpen::HistoryOnly)
            }
            REPAIR_VERSION => Err(AuthorityError::NewerSchema),
            newer if newer > host::VERSION => Err(AuthorityError::NewerSchema),
            _ => Err(AuthorityError::Corrupt),
        }
    }
}

pub(super) fn require_empty(conn: &Connection) -> Result<(), AuthorityError> {
    let empty: bool = conn.query_row(
        "SELECT application_id = 0 AND NOT EXISTS(SELECT 1 FROM sqlite_schema)
         FROM pragma_application_id",
        [],
        |row| row.get(0),
    )?;
    empty.then_some(()).ok_or(AuthorityError::Corrupt)
}

pub(super) fn validate(conn: &Connection, version: i64) -> Result<(), AuthorityError> {
    let current: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != current {
        return Err(AuthorityError::Conflict);
    }
    if version == 0 {
        return require_empty(conn);
    }
    let inline = version == host::VERSION;
    let valid: Option<bool> = conn.query_row(
        "SELECT count(*) = :heads AND count(DISTINCT CASE
             WHEN typeof(revision) = 'integer' AND revision >= 0 AND
             (kind IN ('host','chatgpt','revoke','anthropic') OR (:heads = 5 AND kind = 'github'))
             THEN kind END) = :heads
         AND (SELECT count(*) FROM control) = 1
         AND EXISTS(SELECT 1 FROM control WHERE id = 1
                    AND typeof(lifetime) = 'integer' AND lifetime >= 0)
         AND NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view'))
         AND (SELECT count(*) FROM pragma_table_list WHERE schema = 'main' AND type = 'table'
              AND strict = 1 AND name IN ('heads','control','generations','profile_host'))
             = 3 + :inline
         AND (SELECT group_concat(name ORDER BY cid) FROM pragma_table_xinfo('heads')) = 'kind,revision'
         AND (SELECT group_concat(name ORDER BY cid) FROM pragma_table_xinfo('control')) = :control
         AND (SELECT group_concat(name ORDER BY cid) FROM pragma_table_xinfo('generations'))
             IN (:columns, :with_custody)
         AND (SELECT count(*) FROM sqlite_schema WHERE type = 'index'
              AND name IN ('one_pending','one_active')
              AND instr(:indexes, char(10) || sql || ';' || char(10)) > 0) = 2
         AND NOT EXISTS(SELECT 1 FROM generations NOT INDEXED
              WHERE state IN ('active','pending') GROUP BY kind,state HAVING count(*) > 1)
         AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)
         FROM heads",
        named_params! {
            ":heads": if version < 3 { 4 } else { 5 },
            ":inline": inline,
            ":indexes": super::GENERATION_INDEXES,
            ":control": if version == 1 {
                "id,lifetime,marker"
            } else {
                "id,lifetime,marker,legacy_deleted_in,legacy_done"
            },
            ":columns": match version {
                VERSION => "generation,kind,state,chunks,bytes,deleted_in,store",
                host::VERSION => "generation,kind,state,chunks,bytes,deleted_in,custody,store",
                _ => "generation,kind,state,chunks,bytes,deleted_in",
            },
            ":with_custody": (version == VERSION)
                .then_some("generation,kind,state,chunks,bytes,deleted_in,store,custody"),
        },
        |row| row.get(0),
    )?;
    if valid != Some(true) {
        return Err(AuthorityError::Corrupt);
    }
    if !inline {
        host::refuse_legacy_header(conn)?;
        checked_marker(conn)?.ok_or(AuthorityError::Corrupt)?;
    }
    let integrity: String = conn.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(AuthorityError::Corrupt);
    }
    let mut records = conn.prepare(if version < VERSION {
        "SELECT kind, chunks, bytes, 'private' FROM generations WHERE chunks IS NOT NULL"
    } else {
        "SELECT kind, chunks, bytes, store FROM generations WHERE chunks IS NOT NULL"
    })?;
    let mut rows = records.query([])?;
    while let Some(row) = rows.next()? {
        let kind = Kind::parse(&row.get::<_, String>(0)?)?;
        let layout = Layout::from_sql(row.get(1)?, row.get(2)?)?;
        Store::parse(&row.get::<_, String>(3)?, kind, layout)?;
    }
    Ok(())
}
