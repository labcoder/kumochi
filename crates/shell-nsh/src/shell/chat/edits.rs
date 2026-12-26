//! Renaming and deleting a task from the Tasks tab. `Runs` keeps the delete slots and moves input
//! off a deleted task, the link holds each confirmed delete until the brain answers it, and Browse
//! drops or re-reads the task; the pump only admits a press and sequences them.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{ControlToBrain, Deleted, RunId, ThreadId, ThreadKind, ThreadOp};
use kumochi_shell_core::custody::{SlotKey, Veto};
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::Open;
use kumochi_shell_core::threads::Rename;

use super::super::{Next, Owed, Shell};
use super::Visit;
use super::tasks::DELETE_HOLD;

/// How soon deletes the control queue had no room for are tried again [guess].
const DELETE_RETRY: Duration = Duration::from_millis(250);

impl Shell {
    /// The user confirmed deleting `thread` on the shown Tasks visit. It takes a delete slot,
    /// which returns input to Kumo if it was the target, and is held until the brain answers. A
    /// stale visit, a thread that isn't a listed task, or one already holding a slot changes
    /// nothing.
    pub(super) fn task_delete(&mut self, visit: &Visit, thread: ThreadId, now: Instant) {
        {
            let mut m = self.chat.0.borrow_mut();
            let task = m
                .browse
                .row(thread)
                .is_some_and(|row| row.kind == ThreadKind::Thread);
            if m.tasks.as_ref() != Some(visit) || !task || !m.runs.confirm_delete(thread) {
                return;
            }
            m.overview.failed = None;
            m.overview.held_until = None;
            m.overview.dirty = true;
            m.hold_list(now);
            m.refresh();
            // Only a hold for this task goes; one for another conversation stays.
            let retired = m.compose.boxes.custody.retire_on(SlotKey::Task(thread));
            m.retired(retired);
        }
        self.carry_out(now);
        self.link.hold_delete(thread);
        self.send_deletes(now);
    }

    /// Sends the held deletes this connection hasn't had, once its scenes were heard, so the
    /// brain's removal of a deleted task's scenes follows them. While the control queue has no
    /// room, a wake tries again.
    fn send_deletes(&mut self, now: Instant) {
        let Some(session) = self.open_session() else {
            return;
        };
        let mut m = self.chat.0.borrow_mut();
        if m.overview.described != Some(session.generation()) {
            return;
        }
        if self.link.send_deletes(&session) {
            m.overview.delete_at = None;
            let generation = session.generation();
            if !m.runs.deleting().is_empty()
                && m.overview.held_until.is_none_or(|(on, _)| on != generation)
            {
                let at = now + DELETE_HOLD;
                m.overview.held_until = Some((generation, at));
                m.hold_list(now);
                self.owed.push(Owed::Next(Next::Wake(at)));
            }
        } else if m.overview.delete_at.is_none() {
            let at = now + DELETE_RETRY;
            m.overview.delete_at = Some(at);
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
    }

    /// Tries the deletes the control queue had no room for again, once their wake is due.
    pub(super) fn deletes_due(&mut self, now: Instant) {
        let due = {
            let mut m = self.chat.0.borrow_mut();
            m.overview.delete_at.take_if(|at| now >= *at).is_some()
        };
        if due {
            self.send_deletes(now);
        }
    }

    /// What a link event changes for deletes: a connection's scenes let its held deletes go, and
    /// the brain's answer settles one.
    pub(in crate::platform::shell) fn edits_heard(&mut self, event: &LinkEvent) {
        match *event {
            LinkEvent::ScenesV1 { generation, .. } => self.described(Some(generation)),
            LinkEvent::Scenes(_) => self.described(self.session.as_ref().map(Session::generation)),
            LinkEvent::ThreadDeleted {
                generation,
                thread,
                outcome,
                last_run,
            } => self.thread_deleted(generation, thread, outcome, last_run),
            _ => {}
        }
    }

    fn described(&mut self, generation: Option<u64>) {
        self.chat.0.borrow_mut().overview.described = generation;
        self.send_deletes(Instant::now());
    }

    /// The brain answered `thread`'s delete: the runs fence first, then the link stops sending
    /// it. A refusal keeps the task, says so on its card and reads its page again; nothing else
    /// comes back, so input stays with Kumo. Otherwise the task leaves Browse, and a drawing
    /// waiting on a replacement goes, since none will come.
    fn thread_deleted(
        &mut self,
        generation: u64,
        thread: ThreadId,
        outcome: Deleted,
        last_run: Option<RunId>,
    ) {
        {
            let mut m = self.chat.0.borrow_mut();
            let held = m.runs.deleting().contains(&thread);
            if outcome != Deleted::NotHidden {
                m.veto(Veto::Delete(thread));
            }
            let credit = m.runs.deleted(thread, outcome, last_run);
            if credit != 0
                && let Some(pair) = self
                    .session
                    .as_ref()
                    .filter(|s| s.generation() == generation)
            {
                pair.grant(credit);
            }
            if held {
                if outcome == Deleted::NotHidden {
                    m.overview.failed = Some(thread);
                    // The brain sends no events marker for a deleting thread, so its page is read.
                    m.browse.events_changed(thread);
                } else {
                    m.browse.deleted(thread);
                }
            }
            // Kumo's list names the task in its stopped notes; a deleted task's title goes too.
            if outcome != Deleted::NotHidden {
                m.threads.deleted(thread);
            }
            m.hold_list(Instant::now());
            m.overview.dirty = true;
            m.refresh();
        }
        self.send_preview_cancels();
        self.link.settle_delete(thread);
        if outcome != Deleted::NotHidden {
            #[expect(
                clippy::redundant_closure_for_method_calls,
                reason = "the method's path fixes the driver's lifetime before the borrow names it"
            )]
            self.drive(|driver| driver.thread_deleted());
        }
    }

    /// Renames the task the Tasks visit shows, and answers its editor: `None` closes it, sent or
    /// unchanged; a text keeps it open and says why nothing was sent. The title is checked here,
    /// by the brain's own rule, before it goes.
    pub(super) fn task_rename(&mut self, visit: &Visit, thread: ThreadId, title: &str) {
        let session = self.open_session();
        let notice = {
            let mut m = self.chat.0.borrow_mut();
            if m.tasks.as_ref() != Some(visit) || m.overview.open() != Open::Task(thread) {
                return;
            }
            match m.browse.prepare_rename(thread, title) {
                Ok(Rename::Blocked) => Some(Text::TurnOffline),
                Err(text) => Some(text),
                Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title }))) => {
                    let named = title.as_str().to_owned();
                    let message = ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title });
                    if session
                        .as_ref()
                        .is_some_and(|session| self.link.send_control(session, message))
                    {
                        m.browse.renamed(thread, &named);
                        m.requests = true;
                        None
                    } else {
                        Some(Text::SettingsUnavailable)
                    }
                }
                // Unchanged closes; Browse lists tasks only, so Kumo's name is never renamed here.
                Ok(Rename::Close | Rename::Send(_)) => None,
            }
        };
        if notice.is_none() {
            self.chat.0.borrow_mut().overview.rename_ended(thread);
        }
        self.owed.push(Owed::Next(Next::Renamed(thread, notice)));
    }
}
