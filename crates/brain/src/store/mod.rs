//! The brain's SQLite store: threads, their events, runs, full-text search and deletion.
//!
//! One file in WAL mode. Every commit is durable (`synchronous=FULL`), so "saved" means the
//! transaction committed. Deleting a thread is two transactions: the first hides it and bumps its
//! deletion generation, the second removes every row and records a purge as owed. Clearing
//! main chat keeps its thread row and does the rest in one transaction. The purge
//! replaces the file with a clean copy, so no copy of the deleted text survives in page gaps or
//! FTS index keys (architecture v1 §6.4).

/// Every `runs.screen` value whose picture may still go or may have gone: a pending or granted
/// one, of each origin, as an SQL list.
macro_rules! unsettled {
    () => {
        "('pending_attached', 'pending_screen', 'pending_image',
          'granted_attached', 'granted_screen', 'granted_image')"
    };
}

mod actions;
#[cfg(test)]
mod actions_tests;
#[cfg(test)]
mod admission_tests;
mod adopt;
mod calls;
#[cfg(test)]
mod calls_tests;
mod cards;
pub(crate) mod choice;
pub(crate) mod context;
mod drawing;
#[cfg(test)]
mod duplicate_tests;
mod heard;
#[cfg(test)]
mod heard_tests;
mod held;
#[cfg(test)]
mod held_tests;
mod history_failure;
#[cfg(test)]
mod issue_scope_tests;
#[cfg(test)]
mod local_tests;
#[cfg(test)]
mod model_choice_tests;
mod pages;
mod purge;
#[cfg(test)]
mod rearm_tests;
pub(crate) mod recall;
mod removal;
mod repeat;
#[cfg(test)]
mod repeat_tests;
mod rounds;
mod scenes;
mod schema;
mod side;
mod summaries;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod thread_tests;
mod threads;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kumochi_protocol::constants;
use kumochi_protocol::message::{
    AppName, Deleted, HeldScreen, HistoryFailure, RunId, ThreadId, WorkingTask,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, TransactionBehavior, params};

pub use drawing::DrawingRecovery;
pub use held::UnsentScreen;
#[cfg(test)]
pub(crate) use pages::Pages;
pub use purge::{Cancel, Copied, Leftovers, Owed, Swap};
#[cfg(test)]
pub(crate) use purge::{Pause, Pauses, Point};
pub(crate) use purge::{files as purge_files, held_names};
pub(crate) use repeat::Begun;
pub(crate) use scenes::cleared_body;
pub use scenes::{SceneState, SceneTarget};
pub use side::Side;
use threads::LOCAL_THREAD;
pub use threads::TitleSource;
pub(crate) use threads::{Claim, LocalBind, LocalClaim, Reader};

/// Why the store failed.
#[derive(thiserror::Error)]
pub enum StoreError {
    /// No absolute data root: `%LOCALAPPDATA%` on Windows or OS Application Support on macOS.
    #[error("{}", crate::platform::DATA_ROOT_ERROR)]
    NoLocalAppData,
    /// The store's folder couldn't be created.
    #[error("can't create the store's folder")]
    Folder(#[source] io::Error),
    /// The file was written by a newer Kumochi; an older brain never opens it.
    #[error("the store has schema {found}, newer than this build's {known}")]
    NewerSchema {
        /// The file's `user_version`.
        found: i64,
        /// The newest schema this build knows.
        known: usize,
    },
    /// SQLite kept a rollback journal instead of WAL, which would keep deleted pages around.
    #[error("SQLite refused WAL")]
    NoWal(String),
    /// The thread doesn't exist or is being deleted, so it takes no new work.
    #[error("no such live thread")]
    NoThread,
    /// Main chat has an active run or a filing send.
    #[error("the main chat is busy")]
    ClearBusy,
    /// The run isn't an active run of that thread, so its late work is refused.
    #[error("no such active run in the thread")]
    NoRun,
    /// A new thread or run id isn't above the highest ever issued.
    #[error("the id was issued before")]
    StaleId,
    /// The store is missing or empty and a purge's old copy may remain. Refused before SQLite opens.
    /// shortcut: detached startup only logs this; show recovery steps once it can surface errors.
    #[error("the store is missing or empty, but a purge's old copy of it remains")]
    Retired,
    /// Another connection holds the file, so its schema stays as it was: a brain from before the
    /// profile's writer lock may still have it open in another session.
    #[error("another connection holds the store")]
    Shared,
    /// A reopened file isn't at this build's schema, so something else replaced it.
    #[error("the store's file isn't at this build's schema")]
    Replaced,
    /// A page couldn't be read or encoded; SQLite details may contain user content.
    #[error("can't read the store page")]
    Read,
    /// A replay read exhausted its budget; no partial context is usable.
    #[error("the history read exhausted its budget")]
    RecallBudget,
    /// `ChatGPT`'s history is fenced while its sign-in is unproved.
    #[error("the ChatGPT history is fenced")]
    RecoveryContext,

    /// A drawing write or recovery failed; no database or drawing content is exposed.
    #[error("can't store or recover the drawing")]
    Drawing,

    /// A tool call's write failed; no database or call content is exposed.
    #[error("can't store the tool call")]
    Call,

    /// An issue action's write, read or recovery failed; no database or issue content is exposed.
    #[error("can't store or recover the issue action")]
    Issue,

    /// A swap's reopen failed, or the store's thread ended, so the file is closed to reads.
    #[error("the store's file isn't open")]
    Closed,
    /// A purge's copy of the store couldn't be written, moved or removed.
    #[error("a purge file couldn't be written, moved or removed")]
    Purge(#[source] io::Error),
    /// The volume has no room for the copy that moves the store to its own name; the old file
    /// stays as it was.
    #[error("no room to move the store to its new name")]
    AdoptNoRoom,
    /// The copy that moves the store to its own name couldn't be written or published; the old
    /// file stays as it was.
    #[error("the store couldn't be moved to its new name")]
    Adopt(#[source] io::Error),
    /// SQLite failed.
    #[error("{}", SqlDiagnostic(.0))]
    Sql(rusqlite::Error),
    /// A stored scene row didn't decode and is skipped.
    #[error("stored scene row doesn't decode")]
    SceneRow(i64),
    /// A round's native item or result doesn't decode or is over its bound.
    #[error("a stored round record doesn't decode")]
    RoundRecord,
}

impl std::fmt::Debug for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::NoLocalAppData => "NoLocalAppData",
            Self::Folder(_) => "Folder",
            Self::NewerSchema { found, known } => {
                return f
                    .debug_struct("NewerSchema")
                    .field("found", found)
                    .field("known", known)
                    .finish();
            }
            Self::NoWal(_) => "NoWal",
            Self::NoThread => "NoThread",
            Self::ClearBusy => "ClearBusy",
            Self::NoRun => "NoRun",
            Self::StaleId => "StaleId",
            Self::Retired => "Retired",
            Self::Shared => "Shared",
            Self::Replaced => "Replaced",
            Self::Read => "Read",
            Self::RecallBudget => "RecallBudget",
            Self::RecoveryContext => "RecoveryContext",
            Self::Drawing => "Drawing",
            Self::Call => "Call",
            Self::Issue => "Issue",
            Self::Closed => "Closed",
            Self::Purge(_) => "Purge",
            Self::AdoptNoRoom => "AdoptNoRoom",
            Self::Adopt(_) => "Adopt",
            Self::Sql(_) => return std::fmt::Display::fmt(self, f),
            Self::SceneRow(_) => "SceneRow",
            Self::RoundRecord => "RoundRecord",
        };
        f.write_str(name)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

struct SqlDiagnostic<'a>(&'a rusqlite::Error);

impl std::fmt::Display for SqlDiagnostic<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.sqlite_extended_error_code() {
            Some(code) => write!(f, "SQLite operation failed (code {code})"),
            None => f.write_str("SQLite operation failed"),
        }
    }
}

/// What an event records. Media are referenced by asset id once assets arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// The user's turn.
    User,
    /// Text the assistant streamed.
    AssistantText,
    /// Repair text replayed to the model but not shown as a reply.
    Note,
    /// The display metadata of an answered tool call.
    ToolCall,
    /// One committed drawing step.
    SceneStep,
    /// The steps that stayed on screen when the user stopped the run, as a JSON list.
    Revealed,
    /// A scene began; the event's id is the scene's.
    SceneBegin,
    /// A scene left the visible set; the body names it.
    SceneCleared,
    /// An authoritative cut in a typed scene's lifetime log.
    SceneCut,
    /// A native output item of a model round, kept for replay.
    OutputItem,
    /// The result Kumochi answered a model's call with.
    ToolResult,
}

impl EventKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::AssistantText => "assistant_text",
            Self::Note => "note",
            Self::ToolCall => "tool_call",
            Self::SceneStep => "scene_step",
            Self::Revealed => "revealed",
            Self::SceneBegin => "scene_begin",
            Self::SceneCleared => "scene_cleared",
            Self::SceneCut => "scene_cut",
            Self::OutputItem => "output_item",
            Self::ToolResult => "tool_result",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ToolCallEvent {
    pub(crate) call: u32,
    pub(crate) tool: kumochi_protocol::message::Tool,
    pub(crate) outcome: kumochi_protocol::message::CallOutcome,
}

impl ToolCallEvent {
    pub(crate) fn body(self) -> String {
        serde_json::to_string(&self).expect("fixed call metadata serializes")
    }
}

/// What a `fell_back` event's body holds: the line that says a model on this computer took a turn a
/// cloud model couldn't.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct FellBack {
    pub(crate) why: kumochi_protocol::message::FallbackReason,
    pub(crate) from: kumochi_protocol::message::ConnectionKind,
    pub(crate) model: kumochi_protocol::message::ModelName,
    /// Its hold's screenshot didn't go with it.
    #[serde(default)]
    pub(crate) without_screen: bool,
}

/// An event to append. Its `Debug` shows only the kind, so a log line can't carry content.
#[derive(Clone, Copy)]
pub struct NewEvent<'a> {
    /// What it records.
    pub kind: EventKind,
    /// The event's text, which search may expose depending on its kind.
    pub text: Option<&'a str>,
    /// The typed record as JSON.
    pub body: Option<&'a str>,
}

impl std::fmt::Debug for NewEvent<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewEvent")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// The engine finished.
    Done,
    /// Stopped before it finished.
    Interrupted(Interruption),
    /// Ended by an error.
    Failed(Failure),
}

/// Why a run was interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    /// The user pressed Esc or Stop.
    Stop,
    /// The user pressed Esc or Stop before any grant could carry the turn's words.
    StoppedUnsent,
    /// A new turn began.
    Replaced,
    /// A new turn began before any grant could carry this one's words.
    ReplacedUnsent,
    /// The shell went away.
    ShellLost,
    /// The shell stopped taking data.
    ViewStalled,
    /// The user deleted the run's thread. A thread whose hide didn't commit keeps this outcome.
    Deleted,
}

/// Why a run failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// A run budget was exceeded.
    Budget,
    /// The engine failed.
    Engine,
    /// A closed cause with proof from this run's original attempt.
    Connection(HistoryFailure),
    /// The store refused a write.
    Store,
}

/// A thread's deletion generation. Work stamped with an older one is stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Generation(pub i64);

/// What [`Store::delete`] came to.
#[derive(Debug)]
pub struct Deletion {
    /// How far it got.
    pub outcome: Deleted,
    /// The thread's newest stored run, read before any row went; `None` on `NotHidden`.
    pub last_run: Option<RunId>,
    /// What stopped it short of `Removed`.
    pub error: Option<StoreError>,
}

impl Deletion {
    fn removed(last_run: Option<RunId>) -> Self {
        Self {
            outcome: Deleted::Removed,
            last_run,
            error: None,
        }
    }
}

/// What the recovery scan changed at start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recovered {
    /// Runs still active when the last brain died, now `failed(crash)`.
    pub crashed_runs: usize,
    /// Deletions the last brain didn't finish, now finished.
    pub finished_deletions: usize,
    /// A deletion's purge is owed; the store's thread runs it once no run is active.
    pub purge_pending: bool,
    /// Deletions that failed again; their threads stay hidden and the next start retries them.
    pub failed_deletions: usize,
    /// Issue sends cut short before anything was sent, now `Failed`.
    pub failed_sends: usize,
    /// Issue sends cut short after one may have been sent, now `Unknown`.
    pub unknown_sends: usize,
}

/// The open store. Not `Sync`: one thread owns it.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    issue_scope: Option<crate::issues::WriteScope>,
    path: PathBuf,
    /// Mirrors the `purge_pending` row, read only from an open file.
    purge_pending: bool,
    /// False after a swap's reopen failed, until [`Store::reconnect`] opens the file again.
    serving: bool,
    /// The page reader's and the checkpoint helper's connections.
    side: Arc<Side>,
}

/// The store's file, in the data folder.
///
/// # Errors
/// Fails without a local application data root on Windows or an OS Application Support
/// candidate on macOS.
/// Other builds without a data folder also fail.
pub fn default_path() -> Result<PathBuf, StoreError> {
    Ok(crate::platform::data_dir()
        .ok_or(StoreError::NoLocalAppData)?
        .join(constants::STORE_FILE))
}

/// Whether this build can open the store at `path`: one that isn't there yet, or one whose
/// schema isn't newer than this build's. Read-only, so asking writes nothing into it; SQLite
/// may leave its empty log beside it.
pub(crate) fn fits(path: &Path) -> bool {
    match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => schema::pending(&conn).is_ok(),
        Err(_) => matches!(path.try_exists(), Ok(false)),
    }
}

impl Store {
    #[cfg(test)]
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Opens or creates the store at `path` and brings its schema up to date.
    ///
    /// # Errors
    /// Fails when the folder or file can't be created, the schema is newer than this build's,
    /// another connection holds the file busy or holds one that needs migrating
    /// ([`StoreError::Shared`]), or SQLite fails.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        // A held store's folder is custody's, which made it; its name may now be another's.
        if let Some(dir) = path.parent().filter(|_| !crate::platform::store_held()) {
            std::fs::create_dir_all(dir).map_err(StoreError::Folder)?;
        }
        Self::opened(path, OpenFlags::SQLITE_OPEN_CREATE)
    }

    /// Opens the store at `path` like [`Store::open`], creating neither the file nor its folder.
    ///
    /// # Errors
    /// Fails when the file is missing, the schema is newer than this build's, another connection
    /// holds the file busy or holds one that needs migrating ([`StoreError::Shared`]), or SQLite
    /// fails.
    pub fn open_existing(path: &Path) -> Result<Self, StoreError> {
        Self::opened(path, OpenFlags::empty())
    }

    fn opened(path: &Path, create: OpenFlags) -> Result<Self, StoreError> {
        // Files a purge left are removed by the store's thread, not here on the way to the first
        // turn. Only a store missing beside its old copy stops the start: creating an empty
        // store there would hide the old one.
        if retired(path) {
            return Err(StoreError::Retired);
        }
        if !purge::missing(&purge::old(path)) {
            crate::platform::confirm_purge(path).map_err(StoreError::Purge)?;
        }
        // At startup a busy file, at any step, means another connection holds it.
        let (conn, purge_pending) = admit(path, create).map_err(|error| match error {
            StoreError::Sql(sql)
                if sql.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) =>
            {
                StoreError::Shared
            }
            error => error,
        })?;
        Ok(Self {
            conn,
            issue_scope: None,
            path: path.to_owned(),
            purge_pending,
            serving: true,
            side: Arc::new(Side::new(path.to_owned())),
        })
    }

    /// Opens the file again after a swap's reopen failed; does nothing while it's open. It never
    /// creates a file, so a missing store stays unavailable rather than coming back empty.
    ///
    /// # Errors
    /// Fails while the file still can't be opened, is older than this build's schema
    /// ([`StoreError::Replaced`]) or newer ([`StoreError::NewerSchema`]); the store stays
    /// unavailable.
    pub fn reconnect(&mut self) -> Result<(), StoreError> {
        if self.serving {
            return Ok(());
        }
        let side = Arc::clone(&self.side);
        let held = side.hold();
        self.reopen()?;
        held.available();
        Ok(())
    }

    /// Opens the file again, reading its owed purge, while the side connections are held.
    fn reopen(&mut self) -> Result<(), StoreError> {
        crate::platform::confirm_purge(&self.path).map_err(StoreError::Purge)?;
        let conn = connect(&self.path, OpenFlags::empty())?;
        schema::require_current(&conn)?;
        self.purge_pending = owes(&conn)?;
        self.conn = conn;
        self.serving = true;
        Ok(())
    }

    /// The side connections, for the page reader and the checkpoint helper.
    pub fn side(&self) -> Arc<Side> {
        Arc::clone(&self.side)
    }

    /// Whether a deletion's purge is still owed.
    pub fn purge_pending(&self) -> bool {
        self.purge_pending
    }

    /// Whether the live file is confirmed and open after a swap.
    pub(crate) fn serving(&self) -> bool {
        self.serving
    }

    /// The recovery scan (architecture v1 §2.3): runs left active become `failed(crash)`,
    /// deletions left pending finish, and the main thread is created if it's missing, so it exists
    /// before [`Store::high_water`] is read. An owed purge is only reported: the store's thread runs
    /// it once no run is active, so a slow or failing purge can't hold up the start. Run it
    /// once at start, before any new run.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub fn recover(&mut self) -> Result<Recovered, StoreError> {
        let mut recovered = Recovered::default();
        let pending: Vec<i64> = self
            .conn
            .prepare("SELECT id FROM threads WHERE state = 'deleting'")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for thread in pending {
            // One stuck deletion mustn't keep the brain from starting; the thread stays hidden.
            match self.remove(thread) {
                Ok(()) => recovered.finished_deletions += 1,
                Err(error) => {
                    tracing::error!(%error, "a pending deletion failed again");
                    recovered.failed_deletions += 1;
                }
            }
        }
        // Only live threads' runs: a thread whose deletion failed again isn't coming back.
        recovered.crashed_runs = self.conn.execute(
            "UPDATE runs SET state = 'failed', reason = 'crash', ended_ms = ?1
             WHERE state = 'active'
             AND thread IN (SELECT id FROM threads WHERE state = 'live')",
            params![now_ms()],
        )?;
        held::recover(&self.conn)?;
        (recovered.failed_sends, recovered.unknown_sends) = self.recover_sends()?;
        self.create_main()?;
        recovered.purge_pending = self.purge_pending;
        Ok(recovered)
    }

    /// The highest thread and run ids ever issued, deleted ones included. New ids must be above
    /// them.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub fn high_water(&self) -> Result<(ThreadId, RunId), StoreError> {
        let seq = |table: &str| -> Result<u64, StoreError> {
            let seq: Option<i64> = self
                .conn
                .query_row(
                    "SELECT seq FROM sqlite_sequence WHERE name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(seq.map_or(0, row_id))
        };
        Ok((ThreadId(seq("threads")?), RunId(seq("runs")?)))
    }

    /// Stores a user turn in one transaction: the thread when `title` names a new one, the run,
    /// and the user's text. Ids come from the caller and must be above [`Store::high_water`].
    /// The turn isn't marked as the person's words: only [`Store::begin_linked_turn`] can say so.
    ///
    /// # Errors
    /// Fails with [`StoreError::NoThread`] when an existing thread isn't live, and with
    /// [`StoreError::StaleId`] when an id isn't new.
    pub fn begin_turn(
        &mut self,
        thread: ThreadId,
        title: Option<&str>,
        run: RunId,
        text: &str,
    ) -> Result<(), StoreError> {
        self.begin_held_turn(thread, title, run, text, None)
    }

    /// [`Store::begin_turn`] for a hold's turn: `screen`, what the hold carried into it, goes in
    /// the run's row in the same transaction, so it's committed before any request exists; a
    /// picture goes in pending, until a send carrying it settles.
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    pub fn begin_held_turn(
        &mut self,
        thread: ThreadId,
        title: Option<&str>,
        run: RunId,
        text: &str,
        screen: Option<HeldScreen>,
    ) -> Result<(), StoreError> {
        self.begin_turn_replacing(thread, title, run, text, screen, None)
    }

    /// [`Store::begin_held_turn`] for a turn whose run replaced `replaced`, the run the
    /// coordinator ended for it: when that was a task's run and the turn is in Kumo's chat, Kumo's
    /// note that the task stopped goes in with the turn.
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    pub fn begin_turn_replacing(
        &mut self,
        thread: ThreadId,
        title: Option<&str>,
        run: RunId,
        text: &str,
        screen: Option<HeldScreen>,
        replaced: Option<WorkingTask>,
    ) -> Result<(), StoreError> {
        self.begin_routed_turn((thread, title), run, text, screen, replaced, Claim::Cloud)
            .map(|_| ())
    }

    /// [`Store::begin_turn_replacing`] for whom `claim` names. A turn a local server can't take
    /// writes nothing, the new thread included, and the answer says why; any other is always
    /// [`LocalBind::Bound`].
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    pub(crate) fn begin_routed_turn(
        &mut self,
        (thread, title): (ThreadId, Option<&str>),
        run: RunId,
        text: &str,
        screen: Option<HeldScreen>,
        replaced: Option<WorkingTask>,
        claim: Claim<'_>,
    ) -> Result<LocalBind, StoreError> {
        let words = (text, false);
        self.begin_linked_turn((thread, title, None), run, words, screen, replaced, claim)
    }

    /// [`Store::begin_routed_turn`], with the app the thread `title` makes is linked to, and
    /// whether the person typed or spoke `text`.
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    pub(crate) fn begin_linked_turn(
        &mut self,
        (thread, title, app): (ThreadId, Option<&str>, Option<&AppName>),
        run: RunId,
        (text, written): (&str, bool),
        screen: Option<HeldScreen>,
        replaced: Option<WorkingTask>,
        claim: Claim<'_>,
    ) -> Result<LocalBind, StoreError> {
        let (thread, run) = (
            sql_id(thread.0, StoreError::NoThread)?,
            sql_id(run.0, StoreError::NoRun)?,
        );
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(title) = title {
            let inserted = tx.execute(
                "INSERT INTO threads (id, title, created_ms, updated_ms, app)
                 SELECT ?1, ?2, ?3, ?3, ?4
                 WHERE ?1 > coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'threads'), 0)",
                params![thread, title, now, app.map(AppName::as_str)],
            )?;
            if inserted == 0 {
                return Err(StoreError::StaleId);
            }
        }
        if let Some(local) = claim.local() {
            let bind = threads::bind_local(&tx, thread, local)?;
            if bind != LocalBind::Bound {
                return Ok(bind);
            }
        }
        note_left_out(&tx, thread, claim, now)?;
        let words = (text, written);
        insert_turn(&tx, (thread, run, replaced), claim, words, screen, now)?;
        tx.commit()?;
        Ok(LocalBind::Bound)
    }

    /// Appends a run's last `events` and ends it, in one transaction, so its outcome is never
    /// stored without them. A run that already ended keeps its first outcome.
    ///
    /// # Errors
    /// Fails with [`StoreError::NoRun`] when the run isn't an active run of the thread, and
    /// with [`StoreError::NoThread`] when there are events and the thread isn't live.
    pub fn end_run(
        &mut self,
        thread: ThreadId,
        run: RunId,
        events: &[NewEvent<'_>],
        end: RunEnd,
    ) -> Result<(), StoreError> {
        self.end_run_with_screen(thread, run, events, end, None)
    }

    pub(crate) fn end_run_with_screen(
        &mut self,
        thread: ThreadId,
        run: RunId,
        events: &[NewEvent<'_>],
        end: RunEnd,
        screen: Option<held::UnsentScreen>,
    ) -> Result<(), StoreError> {
        let connection_reason;
        let (state, reason) = match end {
            RunEnd::Done => ("done", None),
            RunEnd::Interrupted(why) => (
                "interrupted",
                Some(match why {
                    Interruption::Stop => "stop",
                    Interruption::StoppedUnsent => history_failure::STOPPED_UNSENT,
                    Interruption::Replaced => "replaced",
                    Interruption::ReplacedUnsent => history_failure::REPLACED_UNSENT,
                    Interruption::ShellLost => "shell_lost",
                    Interruption::ViewStalled => "view_stalled",
                    Interruption::Deleted => "deleted",
                }),
            ),
            RunEnd::Failed(Failure::Budget) => ("failed", Some("budget")),
            RunEnd::Failed(Failure::Engine) => ("failed", Some("engine")),
            RunEnd::Failed(Failure::Store) => ("failed", Some("store")),
            RunEnd::Failed(Failure::Connection(failure)) => {
                connection_reason = history_failure::encode(failure);
                ("failed", Some(connection_reason.as_str()))
            }
        };
        self.end_run_with_reason(thread, run, events, state, reason, screen)
    }

    /// Ends a run with a closed connection failure and proven delivery disposition, atomically
    /// with its last events. Callers without proof use the generic failure in [`Self::end_run`].
    ///
    /// # Errors
    /// Fails under the same conditions as [`Self::end_run`].
    pub fn end_run_with_connection_failure(
        &mut self,
        thread: ThreadId,
        run: RunId,
        events: &[NewEvent<'_>],
        failure: HistoryFailure,
    ) -> Result<(), StoreError> {
        self.end_run(
            thread,
            run,
            events,
            RunEnd::Failed(Failure::Connection(failure)),
        )
    }

    fn end_run_with_reason(
        &mut self,
        thread: ThreadId,
        run: RunId,
        events: &[NewEvent<'_>],
        state: &str,
        reason: Option<&str>,
        screen: Option<held::UnsentScreen>,
    ) -> Result<(), StoreError> {
        let (thread, run) = (
            sql_id(thread.0, StoreError::NoThread)?,
            sql_id(run.0, StoreError::NoRun)?,
        );
        let tx = self.conn.transaction()?;
        let now = now_ms();
        if !events.is_empty() {
            insert_events(&tx, thread, run, events, now)?;
        }
        let ended = tx.execute(
            concat!(
                "UPDATE runs SET state = ?3, reason = ?4, ended_ms = ?5,
                 screen = CASE WHEN ?6 AND screen IN ",
                unsettled!(),
                " THEN ?7 ELSE screen END
                 WHERE id = ?1 AND thread = ?2 AND state = 'active'"
            ),
            params![
                run,
                thread,
                state,
                reason,
                now,
                screen.is_some(),
                screen.map(held::UnsentScreen::column)
            ],
        )?;
        if ended == 0 {
            return Err(StoreError::NoRun);
        }
        tx.commit()?;
        Ok(())
    }

    /// Appends events to an active run of a live thread, in one transaction.
    ///
    /// # Errors
    /// Fails with [`StoreError::NoThread`] when the thread isn't live, and with
    /// [`StoreError::NoRun`] when the run isn't an active run of that thread.
    pub fn append(
        &mut self,
        thread: ThreadId,
        run: RunId,
        events: &[NewEvent<'_>],
    ) -> Result<(), StoreError> {
        let (thread, run) = (
            sql_id(thread.0, StoreError::NoThread)?,
            sql_id(run.0, StoreError::NoRun)?,
        );
        let tx = self.conn.transaction()?;
        insert_events(&tx, thread, run, events, now_ms())?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a thread whatever state it's in: a live one is hidden, then removed; one already
    /// being deleted is removed; an absent one is already gone. The thread's newest run is read
    /// before any row goes. A failure before the hide commits leaves it `NotHidden`, and after
    /// it `Hidden`, which the next start finishes.
    pub fn delete(&mut self, thread: ThreadId) -> Deletion {
        // An id past i64::MAX names nothing.
        let Ok(id) = i64::try_from(thread.0) else {
            return Deletion::removed(None);
        };
        let found = self
            .conn
            .query_row(
                "SELECT state = 'live', (SELECT max(id) FROM runs WHERE thread = ?1)
                 FROM threads WHERE id = ?1",
                params![id],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<i64>>(1)?)),
            )
            .optional();
        let (live, last_run) = match found {
            Ok(Some((live, run))) => (live, run.map(|run| RunId(row_id(run)))),
            Ok(None) => return Deletion::removed(None),
            Err(error) => {
                return Deletion {
                    outcome: Deleted::NotHidden,
                    last_run: None,
                    error: Some(error.into()),
                };
            }
        };
        if live && let Err(error) = self.begin_delete(thread) {
            return Deletion {
                outcome: Deleted::NotHidden,
                last_run: None,
                error: Some(error),
            };
        }
        match self.finish_delete(thread) {
            Ok(()) => Deletion::removed(last_run),
            Err(error) => Deletion {
                outcome: Deleted::Hidden,
                last_run,
                error: Some(error),
            },
        }
    }

    /// Deletion's first transaction: from here the thread is hidden, can't be sent as context,
    /// and takes no new work, and a task leaves an untitled note in Kumo's conversation, so its
    /// title still leaves the files with it. A note of a task no cloud request was told of says so,
    /// and only the user sees it. Returns its new generation; anything stamped with an
    /// older one is stale. Call [`Store::finish_delete`] once its producers are stopped.
    ///
    /// # Errors
    /// Fails with [`StoreError::NoThread`] when the thread isn't live.
    pub fn begin_delete(&mut self, thread: ThreadId) -> Result<Generation, StoreError> {
        let thread = sql_id(thread.0, StoreError::NoThread)?;
        // An explicit transaction, so an error raised at commit reaches the caller; an
        // autocommit statement read through query_row would drop it.
        let tx = self.conn.transaction()?;
        let (generation, kind): (i64, String) = tx
            .query_row(
                "UPDATE threads SET state = 'deleting',
                 deletion_generation = deletion_generation + 1
                 WHERE id = ?1 AND state = 'live' RETURNING deletion_generation, kind",
                params![thread],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::NoThread)?;
        if kind == "thread" {
            tx.execute(
                &format!(
                    "INSERT INTO events (thread, run, kind, body, created_ms)
                     SELECT m.id, NULL, 'task_deleted',
                         (SELECT '{{\"hidden\":true}}' FROM threads t WHERE t.id = ?2 AND {LOCAL_THREAD}),
                         ?1 FROM threads m WHERE m.kind = 'main'"
                ),
                params![now_ms(), thread],
            )?;
        }
        self.side.prepare_card_removal(&tx, thread)?();
        tx.commit()?;
        Ok(Generation(generation))
    }

    /// Deletion's second transaction: removes every row of a thread [`Store::begin_delete`]
    /// fenced and records the purge as owed. The store's thread runs the purge once no run is
    /// active; until then old copies of the rows may remain in the files.
    ///
    /// # Errors
    /// Fails with [`StoreError::NoThread`] when the thread isn't being deleted.
    pub fn finish_delete(&mut self, thread: ThreadId) -> Result<(), StoreError> {
        let thread = sql_id(thread.0, StoreError::NoThread)?;
        let deleting: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM threads WHERE id = ?1 AND state = 'deleting'",
                params![thread],
                |row| row.get(0),
            )
            .optional()?;
        if deleting.is_none() {
            return Err(StoreError::NoThread);
        }
        self.remove(thread)
    }
}

/// Opens the store's file in WAL mode with its settings; `create` is
/// `OpenFlags::SQLITE_OPEN_CREATE` where a missing file may be created. Commits never checkpoint:
/// the store's thread hands that to its helper.
fn connect(path: &Path, create: OpenFlags) -> Result<Connection, StoreError> {
    configured(open_file(path, create)?)
}

/// The serving connection and whether a purge is owed, migrating first when the file is older.
fn admit(path: &Path, create: OpenFlags) -> Result<(Connection, bool), StoreError> {
    adopt::adopt(path, create)?;
    let mut conn = connect(path, create)?;
    if schema::pending(&conn)? {
        drop(conn);
        migrate_alone(path)?;
        conn = connect(path, OpenFlags::empty())?;
        schema::require_current(&conn)?;
    }
    let owed = owes(&conn)?;
    Ok((conn, owed))
}

/// Migrates the file on a connection that takes SQLite's exclusive lock at its first access and
/// keeps it, so the migration is refused while any other connection, in any process or session,
/// holds the file, such as a SQLite tool.
fn migrate_alone(path: &Path) -> Result<(), StoreError> {
    let conn = open_file(path, OpenFlags::empty())?;
    conn.busy_timeout(Duration::ZERO)?;
    conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE;")?;
    let mut conn = configured(conn)?;
    schema::migrate(&mut conn)
}

fn open_file(path: &Path, create: OpenFlags) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | create,
    )
}

/// `conn` in WAL mode with the store's settings.
fn configured(conn: Connection) -> Result<Connection, StoreError> {
    // journal_mode answers with a row, so it's read rather than set.
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if mode != "wal" {
        return Err(StoreError::NoWal(mode));
    }
    conn.execute_batch(
        "PRAGMA synchronous = FULL;
         PRAGMA wal_autocheckpoint = 0;
         PRAGMA foreign_keys = ON;
         PRAGMA secure_delete = ON;
         PRAGMA temp_store = MEMORY;",
    )?;
    pages::register(&conn)?;
    Ok(conn)
}

pub(crate) fn protect_restore(path: &Path) -> Result<(), StoreError> {
    if !purge::missing(&purge::old(path)) && crate::platform::len(path).is_ok_and(|len| len == 0) {
        return Err(StoreError::Retired);
    }
    Ok(())
}

/// Whether a purge's old copy remains beside a missing store at `path`.
fn retired(path: &Path) -> bool {
    purge::missing(path) && !purge::missing(&purge::old(path))
}

/// Whether the file records an owed purge.
fn owes(conn: &Connection) -> Result<bool, StoreError> {
    Ok(conn
        .query_row("SELECT 1 FROM purge_pending", [], |_| Ok(()))
        .optional()?
        .is_some())
}

/// Copies the WAL into the main file and truncates it to zero bytes; false when a reader holding
/// an older snapshot blocked it. It never waits on that reader.
fn checkpoint_now(conn: &Connection) -> rusqlite::Result<bool> {
    let wait: i64 = conn.query_row("PRAGMA busy_timeout", [], |row| row.get(0))?;
    conn.busy_timeout(Duration::ZERO)?;
    let busy = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        row.get::<_, i64>(0)
    });
    conn.busy_timeout(Duration::from_millis(u64::try_from(wait).unwrap_or(0)))?;
    Ok(busy? == 0)
}

/// Inserts events for an active run of a live thread, marking the thread changed.
fn insert_events(
    conn: &Connection,
    thread: i64,
    run: i64,
    events: &[NewEvent<'_>],
    now: i64,
) -> Result<(), StoreError> {
    if !touch(conn, thread, now)? {
        return Err(StoreError::NoThread);
    }
    let active: Option<i64> = conn
        .query_row(
            "SELECT id FROM runs WHERE id = ?1 AND thread = ?2 AND state = 'active'",
            params![run, thread],
            |row| row.get(0),
        )
        .optional()?;
    if active.is_none() {
        return Err(StoreError::NoRun);
    }
    for event in events {
        insert_event(
            conn,
            thread,
            Some(run),
            event.kind,
            event.text,
            event.body,
            now,
        )?;
    }
    Ok(())
}

/// Marks a live thread changed; false when it isn't live.
fn touch(conn: &Connection, thread: i64, now: i64) -> Result<bool, StoreError> {
    Ok(conn.execute(
        "UPDATE threads SET updated_ms = ?2 WHERE id = ?1 AND state = 'live'",
        params![thread, now],
    )? == 1)
}

/// A `turns_left_out` line when the requests of a turn stored as `claim` leave out the turn just
/// before it.
fn note_left_out(
    conn: &Connection,
    thread: i64,
    claim: Claim<'_>,
    now: i64,
) -> Result<(), StoreError> {
    let tag = claim
        .local()
        .and_then(|local| threads::local_tag(local.tag));
    conn.execute(
        "INSERT INTO events (thread, run, kind, created_ms)
         SELECT thread, NULL, 'turns_left_out', ?3 FROM runs
         WHERE id = (SELECT max(id) FROM runs WHERE thread = ?1)
         AND cloud = 0 AND (?2 IS NULL OR (local_tag IS NOT ?2 AND sent_on IS NULL))",
        params![thread, tag, now],
    )?;
    Ok(())
}

/// A turn's run, marked with who it's for, what a hold carried into it and whether the person wrote
/// its words, and its user text, in a live thread, then Kumo's note when the run it replaced was a
/// task's.
fn insert_turn(
    conn: &Connection,
    (thread, run, replaced): (i64, i64, Option<WorkingTask>),
    claim: Claim<'_>,
    (text, written): (&str, bool),
    screen: Option<HeldScreen>,
    now: i64,
) -> Result<(), StoreError> {
    if !touch(conn, thread, now)? {
        return Err(StoreError::NoThread);
    }
    let (cloud, local_tag, sent_on) = match claim {
        Claim::Cloud => (true, None, None),
        Claim::SentOn(to) => (false, None, Some(threads::sent_on(to.connection, &to.slug))),
        Claim::Local(local) => (false, threads::local_tag(local.tag), None),
    };
    let screen = screen.map(held::begun);
    let inserted = conn.execute(
        "INSERT INTO runs (id, thread, state, started_ms, screen, cloud, local_tag, sent_on, written)
         SELECT ?1, ?2, 'active', ?3, ?4, ?5, ?6, ?7, ?8
         WHERE ?1 > coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'runs'), 0)",
        params![run, thread, now, screen, cloud, local_tag, sent_on, written],
    )?;
    if inserted == 0 {
        return Err(StoreError::StaleId);
    }
    insert_event(
        conn,
        thread,
        Some(run),
        EventKind::User,
        Some(text),
        None,
        now,
    )?;
    note_stopped_task(conn, thread, replaced, now)?;
    Ok(())
}

/// Kumo's note that a turn in its thread stopped a working task: written only for the exact run
/// the coordinator named as replaced, when it is stored ended `replaced` in a task. Run ids can be
/// issued again after a restart, so nothing is inferred from them. Whether it was written.
fn note_stopped_task(
    conn: &Connection,
    thread: i64,
    replaced: Option<WorkingTask>,
    now: i64,
) -> Result<bool, StoreError> {
    let Some((Ok(task), Ok(stopped))) =
        replaced.map(|r| (i64::try_from(r.thread.0), i64::try_from(r.run.0)))
    else {
        return Ok(false);
    };
    let written = conn.execute(
        "INSERT INTO events (thread, run, kind, body, created_ms)
         SELECT ?1, NULL, 'task_stopped', json_object('thread', s.thread, 'run', s.id), ?4
         FROM runs s JOIN threads t ON t.id = s.thread AND t.kind = 'thread'
         WHERE s.id = ?3 AND s.thread = ?2 AND s.state = 'interrupted'
         AND s.reason IN ('replaced', 'connection/replaced/not_sent')
         AND EXISTS (SELECT 1 FROM threads m WHERE m.id = ?1 AND m.kind = 'main')",
        params![thread, task, stopped, now],
    )?;
    Ok(written > 0)
}

impl Store {
    /// Kumo's note that a turn in `thread` stopped `task`'s working run, written after that
    /// run's outcome is stored. Nothing is written unless the run is stored ended `replaced` in
    /// a task thread and `thread` is Kumo's chat. Whether it was written.
    pub(crate) fn note_task_stopped(
        &mut self,
        thread: ThreadId,
        task: ThreadId,
        run: RunId,
    ) -> Result<bool, StoreError> {
        let thread = sql_id(thread.0, StoreError::NoThread)?;
        let stopped = WorkingTask { thread: task, run };
        note_stopped_task(&self.conn, thread, Some(stopped), now_ms())
    }
}

fn insert_event(
    conn: &Connection,
    thread: i64,
    run: Option<i64>,
    kind: EventKind,
    text: Option<&str>,
    body: Option<&str>,
    now: i64,
) -> Result<(), StoreError> {
    // Only a plain INSERT may write events: OR REPLACE would skip the FTS delete trigger.
    conn.execute(
        "INSERT INTO events (thread, run, kind, text, body, created_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![thread, run, kind.as_str(), text, body, now],
    )?;
    Ok(())
}

#[cfg(test)]
impl Store {
    /// The raw connection, for tests that inspect rows the API doesn't return.
    pub(crate) fn conn_for_tests(&self) -> &Connection {
        &self.conn
    }
}

/// Unix milliseconds on the same wall clock as persisted activity.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A rowid as a protocol id.
fn row_id(raw: i64) -> u64 {
    u64::try_from(raw).expect("rowids the store assigns are positive")
}

/// A protocol id as a rowid. An id past `i64::MAX` can only come from a bad peer and names
/// nothing, so it fails with `missing`.
fn sql_id(id: u64, missing: StoreError) -> Result<i64, StoreError> {
    i64::try_from(id).map_err(|_| missing)
}
