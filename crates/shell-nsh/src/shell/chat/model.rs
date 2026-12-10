//! The open chat's model choice, read by id on every settle whether or not a view shows it. The
//! tracker in `Runs` owns what is owed and what an answer may change; this only drives it.

use std::time::Instant;

use kumochi_shell_core::link::LinkEvent;

use super::super::{Next, Owed, Shell};

impl Shell {
    /// Sends the target's owed read, if any, and asks to be woken at `Runs::model_due` when that
    /// moved, so a failed read's retry or a lost answer's deadline needs no other event.
    pub(super) fn model_settle(&mut self, now: Instant) {
        let mut m = self.chat.0.borrow_mut();
        if let Some(session) = self.session.as_ref().filter(|s| s.open())
            && let Some(read) = m.runs.model_read(now)
            && !self.link.try_send_read(session, read.clone())
        {
            m.runs.model_unsent(&read);
        }
        let due = m.runs.model_due();
        if std::mem::replace(&mut m.choice_at, due) != due
            && let Some(at) = due
        {
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
    }

    /// Applies a `ModelChoice` from the open pair only: request numbers start again on each
    /// connection, so an earlier pair's answer could match this one's read.
    pub(super) fn model_heard(&self, event: &LinkEvent) {
        if let LinkEvent::ModelChoice { generation, reply } = event
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.generation() == *generation)
        {
            self.chat
                .0
                .borrow_mut()
                .runs
                .apply_model(reply, Instant::now());
        }
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
