//! The main thread, and what the shell may change about a thread: a task's title and a thread's
//! model choice. Neither change moves a thread in the list.

use kumochi_protocol::message::{
    ChoiceRead, ChoiceRev, ConnectionKind, LocalModelId, ModelChoice, ModelSlug, RunId,
    SavedChoice, ScreenRecipient, ThreadId, ThreadKind, ThreadTitle,
};
use rusqlite::{OptionalExtension as _, TransactionBehavior, params};

use super::choice::{StoredChoice, change_body, connection_text, effort_text};
use super::{FellBack, Generation, Store, StoreError, now_ms, row_id, sql_id};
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

    /// Says in a live `thread` that its older turns no longer fit the context of the local model
    /// `run` answers on, once until its model changes, and never after a change made since that
    /// run's turn. Whether it was said now.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn note_older_left_out(
        &mut self,
        thread: ThreadId,
        run: RunId,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let noted = tx.execute(
            "INSERT INTO events (thread, run, kind, created_ms)
             SELECT id, NULL, 'older_left_out', ?2 FROM threads
             WHERE id = ?1 AND state = 'live'
             AND (SELECT kind FROM events WHERE thread = ?1
                  AND kind IN ('older_left_out', 'model_changed')
                  ORDER BY id DESC LIMIT 1) IS NOT 'older_left_out'
             AND NOT EXISTS(SELECT 1 FROM events WHERE thread = ?1 AND kind = 'model_changed'
                 AND id > (SELECT max(id) FROM events WHERE run = ?3 AND kind = 'user'))",
            params![
                sql_id(thread.0, StoreError::NoThread)?,
                now_ms(),
                sql_id(run.0, StoreError::NoRun)?
            ],
        )?;
        tx.commit()?;
        Ok(noted == 1)
    }

    /// Stores a live thread's model and effort, or clears them with `None` so each later run
    /// uses the global default, and advances its revision in the same transaction. Kumo's main
    /// chat takes this write like any task, and a change leaves a line in it. Answers what was
    /// committed: `Missing` for a missing, hidden or unrepresentable thread, and `Failed` with
    /// nothing written once the revision can't advance, or for a task holding a turn that wasn't
    /// for the cloud: it stays with the model on this computer that has its words. Kumo's chat
    /// may always change, since its requests leave such turns out.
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
                &format!(
                    "SELECT model_choice_rev, connection, model, effort, {HOLDS_LOCAL}
                     FROM threads t WHERE id = ?1 AND state = 'live'"
                ),
                params![thread],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((revision, connection, model, effort, kept)) = row else {
            return Ok(ChoiceRead::Missing);
        };
        if kept {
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

    /// Whether `thread` is a stored task no local server is tied to yet, which a local turn ties.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn untied(&self, thread: ThreadId) -> Result<bool, StoreError> {
        let thread = sql_id(thread.0, StoreError::NoThread)?;
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads
             WHERE id = ?1 AND kind = 'thread' AND local_tag IS NULL)",
            params![thread],
            |row| row.get(0),
        )?)
    }

    /// Whether `thread` runs on `to`: its own saved choice, else `default`. One that can't be used
    /// runs on nothing.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn runs_on(
        &self,
        thread: ThreadId,
        default: Option<ModelChoice>,
        to: &ScreenRecipient,
    ) -> Result<bool, StoreError> {
        let own = self
            .conn
            .query_row(
                "SELECT model, effort, connection FROM threads WHERE id = ?1",
                params![sql_id(thread.0, StoreError::NoThread)?],
                |row| {
                    Ok(StoredChoice::decode(
                        row.get_ref(0)?.as_str_or_null()?,
                        row.get_ref(1)?.as_str_or_null()?,
                        row.get_ref(2)?.as_str_or_null()?,
                    ))
                },
            )
            .optional()?
            .unwrap_or(StoredChoice::Absent);
        let runs = own.execution(default).ok().flatten();
        Ok(runs.is_some_and(|runs| runs.connection == to.connection && runs.model == to.slug))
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

    /// [`Store::begin_routed_turn`] for a plain turn in an existing thread.
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    #[cfg(test)]
    pub(crate) fn begin_local_turn(
        &mut self,
        thread: ThreadId,
        local: LocalClaim<'_>,
        run: kumochi_protocol::message::RunId,
        text: &str,
        screen: Option<kumochi_protocol::message::HeldScreen>,
    ) -> Result<LocalBind, StoreError> {
        self.begin_routed_turn((thread, None), run, text, screen, None, Claim::Local(local))
    }
}

/// What storing a turn for a local server came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalBind {
    /// The turn is this server's to answer, and may be written.
    Bound,
    /// The task is bound to another server. A task never moves, so this refuses.
    Moved,
    /// The thread's choice, its own or the default's, names another server than this one.
    Unlisted,
    /// The thread can't take this server at all: another route, a zero tag, or words in it whose
    /// origin is unknown.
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
    /// The default when it's a local one, which a thread with no choice of its own follows.
    pub(crate) default: Option<&'a ModelChoice>,
}

/// Lets `thread` take a turn for the local server `local` names, before that turn is written in the
/// same transaction; what it came to, with nothing written unless [`LocalBind::Bound`].
///
/// A task's first local turn binds it for good: it takes the server's tag, and its route is saved
/// when it only followed the default. A bound one takes turns only under the same tag. Kumo's chat
/// is never bound, since each of its turns is marked with its own server. A task holding turns of
/// unknown origin takes none.
///
/// The tag's recorded identity must be the arrival's own: a different one moves the task, and a tag
/// already referenced with no recorded identity is unknown (a pre-V20 binding), so it refuses rather
/// than adopt a new endpoint.
pub(super) fn bind_local(
    tx: &rusqlite::Connection,
    thread: i64,
    local: LocalClaim<'_>,
) -> Result<LocalBind, StoreError> {
    let row: Option<LocalRow> = tx
        .query_row(
            "SELECT model, effort, connection, local_tag, kind = 'thread',
             EXISTS(SELECT 1 FROM runs WHERE thread = ?1 AND cloud = 0 AND local_tag IS NULL
                 AND sent_on IS NULL)
             OR EXISTS(SELECT 1 FROM events WHERE thread = ?1 AND run IS NULL AND kind IN
                 ('user', 'assistant_text', 'note', 'output_item', 'tool_result'))
             FROM threads WHERE id = ?1 AND state = 'live'",
            params![thread],
            |row| {
                Ok(LocalRow {
                    choice: StoredChoice::decode(
                        row.get_ref(0)?.as_str_or_null()?,
                        row.get_ref(1)?.as_str_or_null()?,
                        row.get_ref(2)?.as_str_or_null()?,
                    ),
                    bound: row.get(3)?,
                    task: row.get(4)?,
                    unknown: row.get(5)?,
                })
            },
        )
        .optional()?;
    let Some(row) = row else {
        return Ok(LocalBind::Refused);
    };
    let inherits = row.choice == StoredChoice::Absent;
    let Some(choice) = row
        .choice
        .execution(local.default.cloned())
        .ok()
        .flatten()
        .filter(|choice| choice.connection == ConnectionKind::LocalChat)
    else {
        return Ok(LocalBind::Refused);
    };
    let Some(wanted) = local_tag(local.tag) else {
        return Ok(LocalBind::Refused);
    };
    match row.bound {
        Some(bound) if bound != wanted => return Ok(LocalBind::Moved),
        None if row.task && row.unknown => return Ok(LocalBind::Refused),
        None if choice.model != *local.slug => return Ok(LocalBind::Unlisted),
        _ if !names(tx, &wanted, local.endpoint, local.model)? => return Ok(LocalBind::Moved),
        Some(_) => return Ok(LocalBind::Bound),
        None => {}
    }
    if row.task {
        tx.execute(
            "UPDATE threads SET local_tag = ?2 WHERE id = ?1",
            params![thread, wanted],
        )?;
    }
    if row.task && inherits {
        tx.execute(
            "UPDATE threads SET model = ?2, effort = ?3, connection = ?4,
             model_choice_rev = model_choice_rev + 1 WHERE id = ?1",
            params![
                thread,
                choice.model.as_str(),
                effort_text(choice.effort),
                connection_text(choice.connection)
            ],
        )?;
    }
    Ok(LocalBind::Bound)
}

/// Whether `tag` names the server at `endpoint` serving `model`, recording that it does when no row
/// says yet and nothing names the tag.
fn names(
    tx: &rusqlite::Connection,
    tag: &[u8],
    endpoint: &str,
    model: &LocalModelId,
) -> Result<bool, StoreError> {
    let recorded: Option<(String, String)> = tx
        .query_row(
            "SELECT endpoint, model FROM local_tags WHERE tag = ?1",
            [tag],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((at, serving)) = recorded {
        return Ok(at == endpoint && serving == model.as_str());
    }
    if referenced(tx, tag)? {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO local_tags (tag, endpoint, model) VALUES (?1, ?2, ?3)",
        params![tag, endpoint, model.as_str()],
    )?;
    Ok(true)
}

/// Whether any thread, whatever its state, or any run still names `tag`.
pub(super) fn referenced(tx: &rusqlite::Connection, tag: &[u8]) -> Result<bool, StoreError> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM threads WHERE local_tag = ?1)
         OR EXISTS(SELECT 1 FROM runs WHERE local_tag = ?1)",
        [tag],
        |row| row.get(0),
    )?)
}

/// What a local turn's write reads of its thread first.
struct LocalRow {
    choice: StoredChoice,
    bound: Option<Vec<u8>>,
    task: bool,
    /// It holds words no run says who they were for.
    unknown: bool,
}

/// Whether thread `t` is kept from every other thread's cloud requests whole, its title included:
/// its choice is local, or it's a task whose first turn isn't the cloud's, since its title may be
/// those words, or one holding words no run wrote. Any other turn that isn't the cloud's is left out
/// by itself ([`CLOUD_EVENT`]). A search asks this of every hit, so both lookups have an index, and
/// the first is skipped while no turn at all is anyone else's.
pub(super) const LOCAL_THREAD: &str = "(t.connection IS 'local_chat' OR t.kind = 'thread'
    AND (EXISTS(SELECT 1 FROM runs WHERE cloud = 0)
         AND EXISTS(SELECT 1 FROM runs l WHERE l.cloud = 0
                    AND l.id = (SELECT min(id) FROM runs WHERE thread = t.id))
         OR EXISTS(SELECT 1 FROM events w WHERE w.thread = t.id AND w.run IS NULL
                   AND w.kind IN ('user', 'assistant_text'))))";

/// Whether event `e` is of a run every cloud model may read, which other threads' cloud requests
/// ask of each event of a task. While every run is, no event's own is looked up.
pub(super) const CLOUD_EVENT: &str = "(e.run IS NOT NULL
    AND (NOT EXISTS(SELECT 1 FROM runs WHERE cloud = 0)
         OR EXISTS(SELECT 1 FROM runs c WHERE c.id = e.run AND c.cloud = 1)))";

/// When task `t` was last used, as a cloud model may be told it: a turn that isn't the cloud's
/// doesn't count.
pub(super) const CLOUD_USE: &str = "CASE
    WHEN EXISTS(SELECT 1 FROM runs WHERE cloud = 0)
         AND EXISTS(SELECT 1 FROM runs l WHERE l.thread = t.id AND l.cloud = 0)
    THEN coalesce((SELECT e.created_ms FROM events e JOIN runs c ON c.id = e.run
                   WHERE e.thread = t.id AND c.cloud = 1 ORDER BY e.id DESC LIMIT 1), t.created_ms)
    ELSE t.updated_ms END";

/// Whether thread `t`'s own requests go to a model on this computer alone. A task that holds only
/// turns sent on to a cloud model that never got them isn't one: its own cloud requests leave those
/// out one by one.
pub(super) const TIED: &str = "(t.connection IS 'local_chat' OR t.kind = 'thread'
    AND (t.local_tag IS NOT NULL
         OR EXISTS(SELECT 1 FROM runs l
                   WHERE l.thread = t.id AND l.cloud = 0 AND l.sent_on IS NULL)
         OR EXISTS(SELECT 1 FROM events w WHERE w.thread = t.id AND w.run IS NULL
                   AND w.kind IN ('user', 'assistant_text'))))";

/// Whether thread `t` is a task holding a turn stored for a local server, or of unknown origin, so
/// its model never changes again. A turn sent on to a cloud model that never got it doesn't tie
/// the task: its own requests leave that run out, as Kumo's chat's do.
pub(super) const HOLDS_LOCAL: &str = "(t.kind = 'thread' AND (t.local_tag IS NOT NULL
    OR EXISTS(SELECT 1 FROM runs l WHERE l.thread = t.id AND l.cloud = 0 AND l.sent_on IS NULL)))";

/// Who a turn is stored for.
#[derive(Clone, Copy)]
pub(crate) enum Claim<'a> {
    /// The cloud: every cloud model reads it from here on.
    Cloud,
    /// Words written for a model on this computer that the user sent on to this cloud model. They
    /// stay local until [`Store::reached_cloud`].
    SentOn(&'a ScreenRecipient),
    /// This local server.
    Local(LocalClaim<'a>),
}

impl<'a> Claim<'a> {
    pub(super) fn local(self) -> Option<LocalClaim<'a>> {
        match self {
            Self::Local(local) => Some(local),
            Self::Cloud | Self::SentOn(_) => None,
        }
    }
}

/// Whose requests read a thread's history. A run is read only by the ones it was stored for. A
/// local server also reads what was said in cloud runs, and words sent on that never reached one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reader<'a> {
    /// Any cloud model's.
    Cloud,
    /// Of the cloud model answering `run`: it reads that run too when the user sent its words on
    /// to exactly this model.
    Answering {
        run: RunId,
        model: &'a ModelChoice,
    },
    Local(ConnectionTag),
}

impl Reader<'_> {
    /// The tag of the runs it reads beside the cloud's; `None` for a cloud model.
    pub(super) fn local_tag(self) -> Option<Vec<u8>> {
        match self {
            Self::Cloud | Self::Answering { .. } => None,
            Self::Local(tag) => local_tag(tag),
        }
    }

    /// The one run it answers, and the `sent_on` that run must have for this model to read it
    /// before it is the cloud's.
    pub(super) fn answering(self) -> (Option<i64>, Option<String>) {
        match self {
            Self::Answering { run, model } => (
                i64::try_from(run.0).ok(),
                Some(sent_on(model.connection, &model.model)),
            ),
            Self::Cloud | Self::Local(_) => (None, None),
        }
    }
}

/// A cloud model as `runs.sent_on` names it.
pub(super) fn sent_on(connection: ConnectionKind, model: &ModelSlug) -> String {
    format!("{}/{}", connection_text(connection), model.as_str())
}

impl Store {
    /// `to`, the cloud model the user sent `run`'s words on to, has them or may: from here the run is
    /// ordinary cloud history. Nothing else moves a run stored for a local model to the cloud, so one
    /// whose words never left stays local for good. Returns its live thread when the run had already
    /// ended, since the end was the last thing to refresh its page.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn reached_cloud(
        &mut self,
        run: RunId,
        to: &ScreenRecipient,
    ) -> Result<Option<ThreadId>, StoreError> {
        let ended = self
            .conn
            .query_row(
                "UPDATE runs SET cloud = 1, sent_on = NULL WHERE id = ?1 AND sent_on = ?2
                 RETURNING CASE WHEN state <> 'active' THEN
                     (SELECT id FROM threads WHERE id = runs.thread AND state = 'live') END",
                params![
                    sql_id(run.0, StoreError::NoRun)?,
                    sent_on(to.connection, &to.slug)
                ],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();
        Ok(ended.map(|id| ThreadId(row_id(id))))
    }

    /// Moves `run`, in Kumo's chat and still going, to the local server `tag` names, as if its turn
    /// had been stored for it: no cloud request reads it from here on. The chat says so after the
    /// turn, and a `turns_left_out` line before the turn goes when this server reads the turns that
    /// line is about. False, with nothing written, when the run can't be that server's.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn fall_back(
        &mut self,
        thread: ThreadId,
        run: RunId,
        (tag, endpoint, model): (ConnectionTag, &str, &LocalModelId),
        moved: &FellBack,
    ) -> Result<bool, StoreError> {
        let (thread, run) = (
            sql_id(thread.0, StoreError::NoThread)?,
            sql_id(run.0, StoreError::NoRun)?,
        );
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(tag) = local_tag(tag) else {
            return Ok(false);
        };
        if !names(&tx, &tag, endpoint, model)? {
            return Ok(false);
        }
        let marked = tx.execute(
            "UPDATE runs SET cloud = 0, sent_on = NULL, local_tag = ?3
             WHERE id = ?2 AND thread = ?1 AND state = 'active' AND local_tag IS NULL
             AND EXISTS(SELECT 1 FROM threads
                        WHERE id = ?1 AND kind = 'main' AND state = 'live')",
            params![thread, run, tag],
        )?;
        if marked == 0 {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM events WHERE kind = 'turns_left_out'
             AND id = (SELECT max(id) FROM events WHERE thread = ?1
                       AND id < (SELECT min(id) FROM events WHERE run = ?2))
             AND EXISTS(SELECT 1 FROM runs
                        WHERE id = (SELECT max(id) FROM runs WHERE thread = ?1 AND id < ?2)
                        AND (local_tag IS ?3 OR sent_on IS NOT NULL))",
            params![thread, run, tag],
        )?;
        tx.execute(
            "INSERT INTO events (thread, run, kind, body, created_ms)
             VALUES (?1, ?2, 'fell_back', ?3, ?4)",
            params![
                thread,
                run,
                serde_json::to_string(moved).expect("fixed metadata serializes"),
                now_ms()
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }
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
