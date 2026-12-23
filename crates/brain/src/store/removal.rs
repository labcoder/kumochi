//! The content removal and purge debt shared by task deletion and main chat Clear.

use kumochi_protocol::message::{RunId, ThreadId};
use rusqlite::{OptionalExtension as _, Transaction, TransactionBehavior};

use super::{Generation, Store, StoreError, actions, row_id, sql_id};

impl Store {
    /// Clears the live main thread's contents and records a purge as owed, leaving the thread
    /// and its model choice in place. Returns the new generation and the newest run removed.
    ///
    /// # Errors
    /// `NoThread` for any other target, `ClearBusy` while main has an active run or filing send.
    /// Fails without committing if the store or card registry is unavailable.
    pub(crate) fn clear_main(
        &mut self,
        thread: ThreadId,
    ) -> Result<(Generation, Option<RunId>), StoreError> {
        if !self.serving {
            return Err(StoreError::Closed);
        }
        let thread = sql_id(thread.0, StoreError::NoThread)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (active, last_run): (bool, Option<i64>) = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE thread = ?1 AND state = 'active'),
                    (SELECT max(id) FROM runs WHERE thread = ?1)
                 FROM threads WHERE id = ?1 AND kind = 'main' AND state = 'live'",
                [thread],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::NoThread)?;
        if active || actions::has_pending_send(&tx, thread)? {
            return Err(StoreError::ClearBusy);
        }

        let retire_cards = self.side.prepare_card_removal(&tx, thread)?;
        let generation = tx.query_row(
            "UPDATE threads SET deletion_generation = deletion_generation + 1
             WHERE id = ?1 RETURNING deletion_generation",
            [thread],
            |row| row.get(0),
        )?;
        remove_content(&tx, thread)?;
        prune_tags(&tx)?;
        tx.commit()?;
        self.purge_pending = true;
        retire_cards();
        Ok((
            Generation(generation),
            last_run.map(|run| RunId(row_id(run))),
        ))
    }

    /// Whether an erase may be recorded: no thread has an active run or a filing send. One
    /// immediate transaction, so no writer is mid-way, and it writes nothing.
    ///
    /// # Errors
    /// Fails if the store is unavailable.
    pub(crate) fn erase_admits(&mut self) -> Result<bool, StoreError> {
        if !self.serving {
            return Err(StoreError::Closed);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE state = 'active')
             OR EXISTS(SELECT 1 FROM actions
                       WHERE json_extract(stage, '$.kind') IN ('preflight', 'posting'))",
            [],
            |row| row.get(0),
        )?;
        Ok(!owned)
    }

    /// Removes a hidden task's rows and records the purge as owed in one transaction. Foreign
    /// keys have no cascade, so a table this misses makes the last delete fail.
    pub(super) fn remove(&mut self, thread: i64) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        remove_content(&tx, thread)?;
        tx.execute("DELETE FROM threads WHERE id = ?1", [thread])?;
        prune_tags(&tx)?;
        tx.commit()?;
        self.purge_pending = true;
        Ok(())
    }
}

/// Drops each local tag no thread or run names any more, so the table returns to zero when they
/// do; a parked turn that still carries one writes its own frozen identity back at its bind.
fn prune_tags(tx: &Transaction<'_>) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM local_tags
         WHERE NOT EXISTS (SELECT 1 FROM threads WHERE threads.local_tag = local_tags.tag)
         AND NOT EXISTS (SELECT 1 FROM runs WHERE runs.local_tag = local_tags.tag)",
        [],
    )?;
    Ok(())
}

fn remove_content(tx: &Transaction<'_>, thread: i64) -> Result<(), StoreError> {
    tx.execute("DELETE FROM events WHERE thread = ?1", [thread])?;
    tx.execute("DELETE FROM tool_calls WHERE thread = ?1", [thread])?;
    tx.execute("DELETE FROM runs WHERE thread = ?1", [thread])?;
    tx.execute("DELETE FROM summaries WHERE thread = ?1", [thread])?;
    tx.execute("DELETE FROM actions WHERE thread = ?1", [thread])?;
    tx.execute("INSERT OR IGNORE INTO purge_pending (id) VALUES (1)", [])?;
    Ok(())
}

#[cfg(test)]
mod tests;
