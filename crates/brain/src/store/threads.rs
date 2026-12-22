//! The main thread, and what the shell may change about a thread: a task's title and a thread's
//! model choice. Neither change moves a thread in the list.

use kumochi_protocol::message::{
    ChoiceRead, ChoiceRev, ConnectionKind, LocalModelId, ModelChoice, ModelSlug, RunId,
    SavedChoice, ThreadId, ThreadKind, ThreadTitle,
};
use rusqlite::{OptionalExtension as _, TransactionBehavior, params};

use super::choice::{StoredChoice, change_body, connection_text, effort_text};
use super::{Generation, Store, StoreError, insert_turn, now_ms, row_id, sql_id};
use crate::connections::facts;
use crate::context::ConnectionTag;

/// Who set a task's title. A first-words title is `BeginTurn`'s, and only it can be replaced by
/// a model's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleSource {
    /// The user's, which replaces any title.
    User,
    /// A model's, applied only over first words and only while the thread's deletion generation
    /// is still this one.
    Model(Generation),
}

impl Store {
    /// Creates the main thread if it's missing, in one statement of its own: a start cut short
    /// before it commits leaves none, and the next start creates it. The unique index keeps it one.
    pub(super) fn create_main(&self) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO threads (title, kind, created_ms, updated_ms)
             SELECT '', 'main', ?1, ?1 WHERE NOT EXISTS (SELECT 1 FROM threads WHERE kind = 'main')",
            params![now_ms()],
        )?;
        Ok(())
    }

    /// The main thread, which [`Store::recover`] creates.
    ///
    /// # Errors
    /// Fails with [`StoreError::NoThread`] before the recovery scan has run, and when SQLite fails.
    pub fn main_thread(&self) -> Result<ThreadId, StoreError> {
        let id: Option<i64> = self
            .conn
            .query_row("SELECT id FROM threads WHERE kind = 'main'", [], |row| {
                row.get(0)
            })
            .optional()?;
        id.map(|id| ThreadId(row_id(id)))
            .ok_or(StoreError::NoThread)
    }

    /// Retitles a live task, and says whether it did. The main thread's stored title stays
    /// empty, and a title that can't apply (a missing, hidden or main thread, or a model title
    /// the rules turn away) changes nothing.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub fn set_title(
        &mut self,
        thread: ThreadId,
        title: &ThreadTitle,
        source: TitleSource,
    ) -> Result<bool, StoreError> {
        let Ok(thread) = sql_id(thread.0, StoreError::NoThread) else {
            return Ok(false);
        };
        let (source, generation) = match source {
            TitleSource::User => ("user", None),
            TitleSource::Model(Generation(generation)) => ("model", Some(generation)),
        };
        let changed = self.conn.execute(
            "UPDATE threads SET title = ?2, title_source = ?3
             WHERE id = ?1 AND state = 'live' AND kind = 'thread'
             AND (?4 IS NULL OR (title_source = 'words' AND deletion_generation = ?4))",
            params![thread, title.as_str(), source, generation],
        )?;
        Ok(changed > 0)
    }

    /// Notes in Kumo's conversation that the user's default model changed, after the settings
    /// file committed it; the note isn't the authority, so a failure here leaves the setting.
    /// Answers the conversation it landed in, `None` without a live main thread.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub fn note_default_model(
        &mut self,
        choice: &ModelChoice,
    ) -> Result<Option<ThreadId>, StoreError> {
        // An explicit transaction, so an error raised at commit reaches the caller.
        let tx = self.conn.transaction()?;
        let thread: Option<i64> = tx
            .query_row(
                "INSERT INTO events (thread, run, kind, body, created_ms)
                 SELECT id, NULL, 'model_changed', ?1, ?2 FROM threads
                 WHERE kind = 'main' AND state = 'live' RETURNING thread",
                params![change_body(Some(choice)), now_ms()],
                |row| row.get(0),
            )
            .optional()?;
        tx.commit()?;
        Ok(thread.map(|thread| ThreadId(row_id(thread))))
    }

    /// Stores a live thread's model and effort, or clears them with `None` so each later run
    /// uses the global default, and advances its revision in the same transaction. Kumo's main
    /// chat takes this write like any task, and a change leaves a line in it. Answers what was
    /// committed: `Missing` for a missing, hidden or unrepresentable thread, and `Failed` with
    /// nothing written once the revision can't advance, or for a thread whose saved route is the
    /// local server: no build serves it yet, so it stays, and a turn typed under it never meets
    /// another route at the store.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub fn set_model(
        &mut self,
        thread: ThreadId,
        choice: Option<&ModelChoice>,
    ) -> Result<ChoiceRead, StoreError> {
        let Ok(thread) = sql_id(thread.0, StoreError::NoThread) else {
            return Ok(ChoiceRead::Missing);
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT model_choice_rev, connection, model, effort FROM threads
                 WHERE id = ?1 AND state = 'live'",
                params![thread],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((revision, connection, model, effort)) = row else {
            return Ok(ChoiceRead::Missing);
        };
        if connection.as_deref() == Some(connection_text(ConnectionKind::LocalChat)) {
            return Ok(ChoiceRead::Failed);
        }
        let Some((next, rev)) = revision
            .checked_add(1)
            .and_then(|next| Some((next, u64::try_from(next).ok()?)))
        else {
            tracing::warn!("a model choice's revision can't advance");
            return Ok(ChoiceRead::Failed);
        };
        let spelled = (
            choice.map(|choice| choice.model.as_str()),
            choice.map(|choice| effort_text(choice.effort)),
            choice.map(|choice| connection_text(choice.connection)),
        );
        tx.execute(
            "UPDATE threads SET model = ?2, effort = ?3, connection = ?4, model_choice_rev = ?5
             WHERE id = ?1",
            params![thread, spelled.0, spelled.1, spelled.2, next],
        )?;
        // A line marks a change; the same choice again leaves none.
        if (model.as_deref(), effort.as_deref(), connection.as_deref()) != spelled {
            tx.execute(
                "INSERT INTO events (thread, run, kind, body, created_ms)
                 VALUES (?1, NULL, 'model_changed', ?2, ?3)",
                params![thread, change_body(choice), now_ms()],
            )?;
        }
        tx.commit()?;
        Ok(ChoiceRead::Found {
            choice: choice.map_or(SavedChoice::Inherit, |choice| {
                SavedChoice::Chosen(choice.clone())
            }),
            revision: ChoiceRev(rev),
        })
    }

    /// The route a thread's own saved choice names; `None` for a thread with none, a spelling no
    /// build wrote, or no such thread yet.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn saved_route(
        &self,
        thread: ThreadId,
    ) -> Result<Option<ConnectionKind>, StoreError> {
        let Ok(thread) = sql_id(thread.0, StoreError::NoThread) else {
            return Ok(None);
        };
        let saved: Option<String> = self
            .conn
            .query_row(
                "SELECT connection FROM threads WHERE id = ?1",
                params![thread],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(saved.as_deref().and_then(facts::stored))
    }

    /// `thread`'s generation, which clearing or deleting it moves; `None` unless it's live.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn generation(&self, thread: ThreadId) -> Result<Option<Generation>, StoreError> {
        let thread = sql_id(thread.0, StoreError::NoThread)?;
        Ok(self
            .conn
            .query_row(
                "SELECT deletion_generation FROM threads WHERE id = ?1 AND state = 'live'",
                params![thread],
                |row| Ok(Generation(row.get(0)?)),
            )
            .optional()?)
    }

    /// Stores a local task's turn bound to the local server `tag` names, with what its screen
    /// carried as [`Store::begin_held_turn`] keeps it, in one transaction: a task with no binding
    /// takes `tag` only while it has no runs or events beyond model-change lines, and a bound one
    /// only under the same tag. Answers [`LocalBind::Bound`] once the turn is written; otherwise
    /// nothing is written and it says why: a thread that isn't a live task with a valid saved local
    /// choice, an unbound task with history or whose choice names another server, or another
    /// server's tag.
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    pub(crate) fn begin_local_turn(
        &mut self,
        thread: ThreadId,
        local: LocalClaim<'_>,
        run: RunId,
        text: &str,
        screen: Option<kumochi_protocol::message::HeldScreen>,
    ) -> Result<LocalBind, StoreError> {
        let (thread, run) = (
            sql_id(thread.0, StoreError::NoThread)?,
            sql_id(run.0, StoreError::NoRun)?,
        );
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let bind = bind_local(&tx, thread, local)?;
        if bind != LocalBind::Bound {
            return Ok(bind);
        }
        insert_turn(&tx, (thread, run, None), text, screen, now_ms())?;
        tx.commit()?;
        Ok(LocalBind::Bound)
    }
}

/// What binding a local turn to its server came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalBind {
    /// The task is bound to this server; the turn may be written.
    Bound,
    /// The task is bound to another server. A task never moves, so this refuses.
    Moved,
    /// The unbound task's saved choice names another server than this one, so nothing is bound.
    Unlisted,
    /// The thread can't take this server at all: another route, a zero tag, or an unbound task
    /// with history.
    Refused,
}

/// A local server as a turn arrived under it: its tag, and the endpoint and model that server
/// had then, frozen so a later bind never reads a newer server's identity.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalClaim<'a> {
    pub(crate) tag: ConnectionTag,
    pub(crate) endpoint: &'a str,
    pub(crate) model: &'a LocalModelId,
    /// What a choice of that server names it by.
    pub(crate) slug: &'a ModelSlug,
}

/// Binds `thread` to the local server `local` names, as [`Store::begin_local_turn`] says, before
/// its turn is written in the same transaction; what it came to, with nothing written unless
/// [`LocalBind::Bound`]. The tag's recorded identity must be the arrival's own: a different one
/// moves the task, and a tag any thread already references with no recorded identity is unknown
/// (a pre-V20 binding), so it refuses rather than adopt a new endpoint.
pub(super) fn bind_local(
    tx: &rusqlite::Connection,
    thread: i64,
    local: LocalClaim<'_>,
) -> Result<LocalBind, StoreError> {
    let row: Option<LocalRow> = tx
        .query_row(
            "SELECT model, effort, connection, local_tag,
             EXISTS(SELECT 1 FROM runs WHERE thread = ?1)
             OR EXISTS(SELECT 1 FROM events WHERE thread = ?1 AND kind <> 'model_changed')
             FROM threads WHERE id = ?1 AND state = 'live' AND kind = 'thread'",
            params![thread],
            |row| {
                Ok(LocalRow {
                    choice: StoredChoice::decode(
                        row.get_ref(0)?.as_str_or_null()?,
                        row.get_ref(1)?.as_str_or_null()?,
                        row.get_ref(2)?.as_str_or_null()?,
                    ),
                    bound: row.get(3)?,
                    used: row.get(4)?,
                })
            },
        )
        .optional()?;
    let Some(row) = row.filter(|row| {
        matches!(
            row.choice,
            StoredChoice::Valid {
                connection: ConnectionKind::LocalChat,
                effort: Some(_),
                ..
            }
        )
    }) else {
        return Ok(LocalBind::Refused);
    };
    let Some(wanted) = local_tag(local.tag) else {
        return Ok(LocalBind::Refused);
    };
    let recorded: Option<(String, String)> = tx
        .query_row(
            "SELECT endpoint, model FROM local_tags WHERE tag = ?1",
            [&wanted],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let same = recorded.as_ref().is_some_and(|(endpoint, model)| {
        endpoint == local.endpoint && model == local.model.as_str()
    });
    match row.bound {
        Some(bound) if bound != wanted => Ok(LocalBind::Moved),
        Some(_) if same => Ok(LocalBind::Bound),
        Some(_) => Ok(LocalBind::Moved),
        None if row.used => Ok(LocalBind::Refused),
        None if !matches!(&row.choice, StoredChoice::Valid { model, .. } if model == local.slug) => {
            Ok(LocalBind::Unlisted)
        }
        None if recorded.is_some() && !same => Ok(LocalBind::Moved),
        None if recorded.is_none() && referenced(tx, &wanted)? => Ok(LocalBind::Moved),
        None => {
            if recorded.is_none() {
                tx.execute(
                    "INSERT INTO local_tags (tag, endpoint, model) VALUES (?1, ?2, ?3)",
                    params![wanted, local.endpoint, local.model.as_str()],
                )?;
            }
            tx.execute(
                "UPDATE threads SET local_tag = ?2 WHERE id = ?1",
                params![thread, wanted],
            )?;
            Ok(LocalBind::Bound)
        }
    }
}

/// Whether any thread, whatever its state, still names `tag`.
pub(super) fn referenced(tx: &rusqlite::Connection, tag: &[u8]) -> Result<bool, StoreError> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM threads WHERE local_tag = ?1)",
        [tag],
        |row| row.get(0),
    )?)
}

/// What a local turn's write reads of its thread first.
struct LocalRow {
    choice: StoredChoice,
    bound: Option<Vec<u8>>,
    used: bool,
}

/// A local server's tag as its thread stores it: eight bytes, big-endian; `None` for the zero
/// tag, which names no server.
pub(super) fn local_tag(tag: ConnectionTag) -> Option<Vec<u8>> {
    (tag.0 != 0).then(|| tag.0.to_be_bytes().to_vec())
}

/// A stored `kind`. One no build wrote fails the read rather than being guessed at.
pub(super) fn kind_of(text: &str) -> rusqlite::Result<ThreadKind> {
    match text {
        "main" => Ok(ThreadKind::Main),
        "thread" => Ok(ThreadKind::Thread),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

/// Displays a structurally valid saved selection without requiring a live catalog.
pub(super) fn choice_of(
    model: Option<&str>,
    effort: Option<&str>,
    connection: Option<&str>,
) -> rusqlite::Result<Option<ModelChoice>> {
    StoredChoice::decode(model, effort, connection).display()
}
