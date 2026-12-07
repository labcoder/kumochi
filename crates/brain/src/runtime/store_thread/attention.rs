//! Committed task attention for the active shell pair, on the ordered writer.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use kumochi_protocol::message::{RunId, TaskCounts, TaskFact, ThreadId, ThreadRow};
use tokio::sync::mpsc::UnboundedSender;

use super::{Purger, answer, serve_op};
use crate::coordinator::{Input, StoreOp};
use crate::store::{RunEnd, Store, StoreError, UnsentScreen, now_ms};

const READ_RETRY: Duration = Duration::from_secs(1);

enum Published {
    Unsent,
    Unavailable,
    Saved(Option<ThreadRow>),
}

pub(super) struct Attention {
    session: Option<u64>,
    published: Published,
    /// The counts last sent on this watch; none sends the next read's.
    counts: Option<TaskCounts>,
    refresh_at: Option<Instant>,
}

impl Attention {
    pub(super) const fn new() -> Self {
        Self {
            session: None,
            published: Published::Unsent,
            counts: None,
            refresh_at: None,
        }
    }

    pub(super) fn next_op(
        &mut self,
        ops: &mpsc::Receiver<StoreOp>,
        store: &mut Store,
        purger: &mut Purger,
        acks: &UnboundedSender<Input>,
    ) -> Option<StoreOp> {
        loop {
            if self.refresh_at.is_some() && self.take_refresh(Instant::now()) {
                self.publish(store, acks, None);
            }
            let purge_timeout = purger.timeout();
            let timeout = purge_timeout
                .into_iter()
                .chain(
                    self.refresh_at
                        .map(|at| at.saturating_duration_since(Instant::now())),
                )
                .min();
            let op = match timeout {
                None => ops.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(timeout) => ops.recv_timeout(timeout),
            };
            match op {
                Ok(op) => return Some(op),
                Err(RecvTimeoutError::Timeout) if timeout == purge_timeout => purger.tick(store),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// Runs one ordered operation and says whether it may have written to the WAL.
    pub(super) fn serve(
        &mut self,
        store: &mut Store,
        purger: &mut Purger,
        acks: &UnboundedSender<Input>,
        screen_repairs: &mut BTreeMap<RunId, UnsentScreen>,
        op: StoreOp,
    ) -> bool {
        if let StoreOp::WatchTaskAttention { session } = op {
            self.session = session;
            self.published = Published::Unsent;
            self.counts = None;
            self.refresh_at = None;
            self.publish(store, acks, None);
            return false;
        }
        if let StoreOp::AcknowledgeTaskDone { session, .. } = op
            && self.session.is_some_and(|watch| session != watch)
        {
            return false;
        }
        let done = match op {
            StoreOp::EndRun {
                thread,
                run,
                end: RunEnd::Done,
                ..
            } => Some((thread, run)),
            _ => None,
        };
        if serve_op(store, purger, acks, screen_repairs, op) {
            self.publish(store, acks, done);
        }
        true
    }

    fn take_refresh(&mut self, now: Instant) -> bool {
        self.refresh_at.take_if(|at| *at <= now).is_some()
    }

    fn publish(
        &mut self,
        store: &mut Store,
        acks: &UnboundedSender<Input>,
        done: Option<(ThreadId, RunId)>,
    ) {
        let Some(session) = self.session else {
            return;
        };
        let clock = (Instant::now(), now_ms());
        let read = store.reconnect().and_then(|()| {
            Ok((
                store.task_attention_at(clock.1)?,
                store.task_counts_at(clock.1)?,
            ))
        });
        let (task, (counts, asleep_ms)) = match read {
            Ok(read) => read,
            Err(error) => {
                self.read_failed(session, &error, acks);
                return;
            }
        };
        let completed = done.and_then(|(thread, run)| {
            store.completed_task(thread, run).unwrap_or_else(|error| {
                tracing::warn!(%error, "a completed task couldn't be read");
                None
            })
        });
        self.snapshot(session, task, completed, clock, acks);
        self.counted(session, counts, asleep_ms, clock, acks);
    }

    fn read_failed(&mut self, session: u64, error: &StoreError, acks: &UnboundedSender<Input>) {
        self.refresh_at = Some(Instant::now() + READ_RETRY);
        if matches!(self.published, Published::Unavailable) {
            return;
        }
        tracing::warn!(%error, "task attention couldn't be read");
        self.published = Published::Unavailable;
        answer(
            acks,
            Input::TaskAttentionRead {
                session,
                task: None,
                completed: None,
            },
        );
    }

    fn snapshot(
        &mut self,
        session: u64,
        task: Option<ThreadRow>,
        completed: Option<ThreadRow>,
        (now, now_ms): (Instant, i64),
        acks: &UnboundedSender<Input>,
    ) {
        self.refresh_at = task.as_ref().and_then(|row| {
            let expires_ms = row
                .task?
                .last_activity_ms
                .saturating_add(TaskFact::QUIET_MS + 1);
            at_wall(expires_ms, (now, now_ms))
        });
        if matches!(&self.published, Published::Saved(previous) if *previous == task)
            && completed.is_none()
        {
            return;
        }
        self.published = Published::Saved(task.clone());
        answer(
            acks,
            Input::TaskAttentionRead {
                session,
                task: task.map(Box::new),
                completed: completed.map(Box::new),
            },
        );
    }

    /// Sends changed counts, and wakes by `asleep_ms`, when the next awake task falls asleep.
    fn counted(
        &mut self,
        session: u64,
        counts: TaskCounts,
        asleep_ms: Option<i64>,
        clock: (Instant, i64),
        acks: &UnboundedSender<Input>,
    ) {
        if let Some(at) = asleep_ms.and_then(|ms| at_wall(ms, clock)) {
            self.refresh_at = Some(self.refresh_at.map_or(at, |refresh| refresh.min(at)));
        }
        if self.counts != Some(counts) {
            self.counts = Some(counts);
            answer(acks, Input::TaskCountsRead { session, counts });
        }
    }
}

/// The monotonic instant of wall time `at_ms`, read against `clock`; now when it has passed.
fn at_wall(at_ms: i64, (now, now_ms): (Instant, i64)) -> Option<Instant> {
    let delay = u64::try_from(at_ms.saturating_sub(now_ms)).unwrap_or(0);
    now.checked_add(Duration::from_millis(delay))
}

#[cfg(test)]
mod tests;
