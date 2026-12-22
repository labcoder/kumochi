//! A user turn that failed, or was replaced unsent, sent again as a new turn that names it
//! (docs/development/store.md, "Repeats"): which recorded failures allow it, and the turn that
//! repeats one.

use kumochi_protocol::message::{
    DeliveryProof, EventId, HistoryFailure, RepeatHow, RunId, ThreadId, WorkingTask,
};
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};

use super::threads::{LocalClaim, Reader};
use super::{Store, StoreError, insert_turn, now_ms, sql_id};

/// What [`Store::begin_repeat`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Begun {
    /// The repeating turn and its run are stored.
    Stored,
    /// The event can't be repeated that way now; nothing was written.
    Unrepeatable,
    /// The local task is bound to another server; nothing was written.
    LocalMoved,
    /// The task's choice names another local server.
    LocalUnlisted,
    /// The local task wouldn't take the turn under that server; nothing was written.
    LocalRefused,
}

/// How a failed turn may be repeated, from the failure its page shows: one that never left is
/// tried again, and one that may have been read (a partial answer, an unproven or no recorded
/// delivery) is asked again. One the provider turned down waits for its cause's fix.
pub(super) fn offered(failure: Option<HistoryFailure>) -> Option<RepeatHow> {
    match failure.map(|failure| failure.delivery) {
        Some(DeliveryProof::NotSent) => Some(RepeatHow::TryAgain),
        Some(DeliveryProof::PartialAnswer | DeliveryProof::Unproven) | None => {
            Some(RepeatHow::AskAgain)
        }
        Some(DeliveryProof::NotAccepted) => None,
    }
}

pub(super) fn column(how: RepeatHow) -> &'static str {
    match how {
        RepeatHow::TryAgain => "try_again",
        RepeatHow::AskAgain => "ask_again",
    }
}

pub(super) fn how(column: &str) -> Option<RepeatHow> {
    [RepeatHow::TryAgain, RepeatHow::AskAgain]
        .into_iter()
        .find(|&how| self::column(how) == column)
}

impl Store {
    /// Stores the turn that repeats `event` with `event`'s words and no screen, in one
    /// transaction, bound to the local server `local` names when there is one. `event` must be
    /// the live thread's newest user turn and its run failed, or was replaced unsent, in a way that
    /// [`offered`] `how`, and one its new route may read: words said to a model on this computer go
    /// nowhere else. A repeat's own turn is newer, so an event is repeated once.
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    pub(crate) fn begin_repeat(
        &mut self,
        thread: ThreadId,
        run: RunId,
        event: EventId,
        how: RepeatHow,
        local: Option<LocalClaim<'_>>,
        replaced: Option<WorkingTask>,
    ) -> Result<Begun, StoreError> {
        let (thread, run, event) = (
            sql_id(thread.0, StoreError::NoThread)?,
            sql_id(run.0, StoreError::NoRun)?,
            sql_id(event.0, StoreError::Read)?,
        );
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reader = Reader::of(local);
        let Some((text, read)) = repeatable(&tx, thread, event, how, reader)? else {
            return Ok(Begun::Unrepeatable);
        };
        if let Some(local) = local {
            match super::threads::bind_local(&tx, thread, local)? {
                super::threads::LocalBind::Bound => {}
                super::threads::LocalBind::Moved => return Ok(Begun::LocalMoved),
                super::threads::LocalBind::Unlisted => return Ok(Begun::LocalUnlisted),
                super::threads::LocalBind::Refused => return Ok(Begun::LocalRefused),
            }
        }
        if !read {
            return Ok(Begun::Unrepeatable);
        }
        insert_turn(&tx, (thread, run, replaced), reader, &text, None, now_ms())?;
        tx.execute(
            "UPDATE runs SET repeats = ?2, repeat = ?3 WHERE id = ?1",
            params![run, event, column(how)],
        )?;
        tx.commit()?;
        Ok(Begun::Stored)
    }
}

/// `event`'s words when it may be repeated as `how`, and whether `reader` may read them.
fn repeatable(
    conn: &Connection,
    thread: i64,
    event: i64,
    how: RepeatHow,
    reader: Reader,
) -> Result<Option<(String, bool)>, StoreError> {
    let row = conn
        .query_row(
            concat!(
                "SELECT e.text, r.screen, r.state = 'active', r.state = 'failed', ",
                super::history_failure::shown_reason!(),
                ", r.cloud = 1 OR (?3 IS NOT NULL AND r.local_tag IS ?3)
             FROM events e
             JOIN threads t ON t.id = e.thread AND t.state = 'live'
             JOIN runs r ON r.id = e.run AND r.thread = e.thread
             WHERE e.id = ?2
             AND e.id = (SELECT max(id) FROM events WHERE thread = ?1 AND kind = 'user')"
            ),
            params![thread, event, reader.local_tag()],
            |row| {
                let reason = row.get_ref(4)?.as_bytes_or_null()?;
                let failed = row.get::<_, bool>(3)? || reason.is_some();
                let (_, failure) = super::pages::user_facts(
                    row.get_ref(1)?.as_str_or_null()?,
                    row.get(2)?,
                    reason,
                );
                Ok((failed && offered(failure) == Some(how))
                    .then_some((row.get::<_, String>(0)?, row.get(5)?)))
            },
        )
        .optional()?;
    Ok(row.flatten())
}
