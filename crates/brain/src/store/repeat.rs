//! A user turn that failed, or ended unsent, sent again as a new turn that names it
//! (docs/development/store.md, "Repeats"): which recorded failures allow it, and the turn that
//! repeats one.

use kumochi_protocol::message::{
    DeliveryProof, EventId, HistoryFailure, HistoryFailureCause, RepeatHow, RunId, ThreadId,
    WorkingTask,
};
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};

use super::threads::Claim;
use super::{Store, StoreError, insert_turn, now_ms, sql_id};

/// SQL for whether run `r` moved from a cloud model to a local server. Its words were typed for a
/// cloud model, so unlike others that server has, they may be sent on to one by name.
macro_rules! fell_back {
    () => {
        "EXISTS(SELECT 1 FROM events f WHERE f.run = r.id AND f.kind = 'fell_back')"
    };
}
pub(super) use fell_back;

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
    /// Its words were written for a model on this computer and never reached a cloud one, and the
    /// user hasn't sent them on to the one that would answer; nothing was written.
    Unasked,
}

/// Whether a repeat's new reader may have the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Readable {
    Yes,
    /// Once the user, told whose they were, sends them on again.
    IfAsked,
    No,
}

/// How a failed turn may be repeated, from the failure its page shows: one that never left is
/// tried again, and one that may have been read (a partial answer, an unproven or no recorded
/// delivery) is asked again. One the provider turned down waits for its cause's fix, and is tried
/// again when it has none.
pub(super) fn offered(failure: Option<HistoryFailure>) -> Option<RepeatHow> {
    match failure.map(|failure| failure.delivery) {
        Some(DeliveryProof::NotSent) => Some(RepeatHow::TryAgain),
        Some(DeliveryProof::PartialAnswer | DeliveryProof::Unproven) | None => {
            Some(RepeatHow::AskAgain)
        }
        Some(DeliveryProof::NotAccepted) => failure
            .filter(|failure| failure.cause == HistoryFailureCause::Refused)
            .map(|_| RepeatHow::TryAgain),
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
    /// Stores the turn that repeats `event` with `event`'s words and mark and no screen, in one
    /// transaction, for whom `claim` names. `event` must be the live thread's newest user turn and
    /// its run failed, or ended unsent, in a way that [`offered`] `how`, and one its new
    /// route may read: words said to a model on this computer go nowhere else, and ones sent on to
    /// a cloud model that never got them, or that fell back to a local one, go to a cloud model only
    /// when sent on to it by name again.
    /// A repeat's own turn is newer, so an event is repeated once.
    ///
    /// # Errors
    /// As [`Store::begin_turn`].
    pub(crate) fn begin_repeat(
        &mut self,
        thread: ThreadId,
        run: RunId,
        event: EventId,
        how: RepeatHow,
        claim: Claim<'_>,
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
        let Some((text, written, readable)) = repeatable(&tx, thread, event, how, claim)? else {
            return Ok(Begun::Unrepeatable);
        };
        if let Some(local) = claim.local() {
            match super::threads::bind_local(&tx, thread, local)? {
                super::threads::LocalBind::Bound => {}
                super::threads::LocalBind::Moved => return Ok(Begun::LocalMoved),
                super::threads::LocalBind::Unlisted => return Ok(Begun::LocalUnlisted),
                super::threads::LocalBind::Refused => return Ok(Begun::LocalRefused),
            }
        }
        match readable {
            Readable::Yes => {}
            Readable::IfAsked if matches!(claim, Claim::SentOn(_)) => {}
            Readable::IfAsked => return Ok(Begun::Unasked),
            Readable::No => return Ok(Begun::Unrepeatable),
        }
        // Words the cloud already has stay the cloud's, however they are sent again.
        let claim = match claim {
            Claim::SentOn(_) if readable == Readable::Yes => Claim::Cloud,
            claim => claim,
        };
        let words = (text.as_str(), written);
        insert_turn(&tx, (thread, run, replaced), claim, words, None, now_ms())?;
        tx.execute(
            "UPDATE runs SET repeats = ?2, repeat = ?3 WHERE id = ?1",
            params![run, event, column(how)],
        )?;
        tx.commit()?;
        Ok(Begun::Stored)
    }
}

/// `event`'s words when it may be repeated as `how`, whether the person wrote them, and whether a
/// turn for `claim` may have them.
fn repeatable(
    conn: &Connection,
    thread: i64,
    event: i64,
    how: RepeatHow,
    claim: Claim<'_>,
) -> Result<Option<(String, bool, Readable)>, StoreError> {
    let tag = (claim.local()).and_then(|local| super::threads::local_tag(local.tag));
    let row = conn
        .query_row(
            concat!(
                "SELECT e.text, r.screen, r.state = 'active', r.reason, ",
                super::history_failure::shown_failed!(),
                ", r.cloud = 1 OR (?3 IS NOT NULL AND (r.local_tag IS ?3 OR r.sent_on IS NOT NULL)),
                r.sent_on IS NOT NULL OR (?3 IS NULL AND ",
                fell_back!(),
                "), r.written
             FROM events e
             JOIN threads t ON t.id = e.thread AND t.state = 'live'
             JOIN runs r ON r.id = e.run AND r.thread = e.thread
             WHERE e.id = ?2
             AND e.id = (SELECT max(id) FROM events WHERE thread = ?1 AND kind = 'user')"
            ),
            params![thread, event, tag],
            |row| {
                let (_, failure) = super::pages::user_facts(
                    row.get_ref(1)?.as_str_or_null()?,
                    row.get(2)?,
                    row.get_ref(3)?.as_bytes_or_null()?,
                );
                let failed: bool = row.get(4)?;
                let readable = match (row.get(5)?, row.get(6)?) {
                    (true, _) => Readable::Yes,
                    (false, true) => Readable::IfAsked,
                    (false, false) => Readable::No,
                };
                Ok((failed && offered(failure) == Some(how)).then_some((
                    row.get(0)?,
                    row.get(7)?,
                    readable,
                )))
            },
        )
        .optional()?;
    Ok(row.flatten())
}
