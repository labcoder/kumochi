//! The open chat's model choice, read by id on every settle whether or not a view shows it, and
//! what the message box's chip edits. The tracker in `Runs` owns what is owed and what an answer
//! may change; this only drives it.

use std::time::Instant;

use kumochi_protocol::message::{
    ConnectionKind, ControlToBrain, ModelChoice, SavedChoice, ThreadId,
};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::picker::{Pick, Picker};
use kumochi_shell_core::runs::{Choice, ScreenTarget, Target};
use kumochi_shell_core::settings::Settings;

use super::super::{Next, Owed, Shell};
use super::Model;

/// What the message box's chip edits, from the open chat and the brain's committed answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChipTarget {
    /// Settings › Models › Chat: in a New chat, which has no thread to set yet, and in Kumo's
    /// while it follows the default.
    Global,
    /// The chat's own choice: a task's, or Kumo's while it holds one an earlier build left.
    Chat(ThreadId),
    /// Not answered for this chat yet, or a write is unanswered: the chip reads Checking.
    Unsettled,
    /// The brain takes no write for it: the chat is gone, or the default is local or unknown.
    ReadOnly,
}

impl Model {
    pub(super) fn chip_choice(&self) -> Choice {
        if self.lent.is_some() {
            Choice::Unknown
        } else {
            self.runs.model_choice()
        }
    }

    pub(super) fn screen_request_target<'a>(&self, settings: &'a Settings) -> ScreenTarget<'a> {
        if self.lent.is_some() {
            ScreenTarget::Unsettled
        } else {
            self.runs.screen_request_target(settings)
        }
    }
}

impl Shell {
    /// What the box's chip edits. Kumo's chat edits the default while it follows it, and never
    /// gets a choice of its own from here.
    pub(super) fn chip_target(&self) -> ChipTarget {
        let m = self.chat.0.borrow();
        // shortcut: the brain refuses every write to a chat on a local model, and to every chat
        // while its saved default is local or its settings couldn't be read; the shell sees the
        // last only as no default. Revisit when LOCAL_CHAT ships a route a chat may be set to.
        let remote = |choice: &ModelChoice| choice.connection != ConnectionKind::LocalChat;
        let writable = self.prefs.default_model_choice().is_some_and(remote);
        match (m.chip_choice(), m.runs.thread()) {
            (Choice::NoThread, _) => ChipTarget::Global,
            (
                Choice::Found {
                    choice: SavedChoice::Inherit,
                    ..
                },
                _,
            ) if m.runs.target() == Target::Kumo => ChipTarget::Global,
            (Choice::Unknown, _) => ChipTarget::Unsettled,
            (Choice::Found { choice, .. }, Some(thread))
                if writable && !matches!(&choice, SavedChoice::Chosen(own) if !remote(own)) =>
            {
                ChipTarget::Chat(thread)
            }
            (Choice::Found { .. } | Choice::Missing, _) => ChipTarget::ReadOnly,
        }
    }

    /// Sends `pick` to `target`; false when nothing was sent. A chat's write leaves its chip
    /// Checking until the brain answers what it now holds.
    pub(super) fn write_model(&mut self, target: ChipTarget, pick: Pick, now: Instant) -> bool {
        let Some(session) = self.open_session() else {
            return false;
        };
        match (target, pick) {
            (ChipTarget::Global, Pick::Model(choice)) => {
                let link = &self.link;
                let sent = self.prefs.send_model_choice(choice, |op| {
                    link.send_control(&session, ControlToBrain::Settings(op))
                });
                if sent {
                    self.screen_recheck();
                }
                sent
            }
            (ChipTarget::Chat(_), pick) => {
                let choice = match pick {
                    Pick::Model(choice) => Some(choice),
                    Pick::Default => None,
                };
                let mut m = self.chat.0.borrow_mut();
                let Some(write) = m.runs.set_model(choice, now) else {
                    return false;
                };
                let sent = self.link.send_control(&session, write.clone());
                if !sent {
                    m.runs.model_unsent(&write, now);
                }
                sent
            }
            _ => false,
        }
    }

    /// Closes the box's picker once its chip edits something other than what it opened on, and
    /// puts a chat's popover back on the committed choice when a write settled otherwise. While
    /// the same chat is Checking it stays as it was. Gives the chip's target.
    pub(super) fn chip_settle(&mut self) -> ChipTarget {
        let target = self.chip_target();
        let (bound, thread) = {
            let m = self.chat.0.borrow();
            (
                m.compose.picker.as_ref().map(|(bound, _)| *bound),
                m.runs.thread(),
            )
        };
        match bound {
            Some(ChipTarget::Chat(_)) if bound == Some(target) => {
                let mut fresh = self.open_picker(target);
                let ticked = |picker: &Picker| picker.default_entry().map(|entry| entry.ticked);
                let mut m = self.chat.0.borrow_mut();
                if let Some((_, picker)) = &mut m.compose.picker
                    && (fresh.picked(), ticked(&fresh)) != (picker.picked(), ticked(picker))
                {
                    if !picker.query().is_empty() {
                        fresh.search(&self.prefs, picker.query());
                    }
                    *picker = fresh;
                }
            }
            Some(bound)
                if bound != target
                    && (target != ChipTarget::Unsettled
                        || !matches!(bound, ChipTarget::Chat(id) if Some(id) == thread)) =>
            {
                self.chat.0.borrow_mut().compose.picker = None;
            }
            _ => {}
        }
        target
    }

    /// Sends the target's owed read and screen request, if any, and asks to be woken at the
    /// nearest of their deadlines when that moved, so a failed read's retry, a lost answer's
    /// deadline or a screen request's timer needs no other event.
    pub(super) fn model_settle(&mut self, now: Instant) {
        let mut m = self.chat.0.borrow_mut();
        if let Some(session) = self.session.as_ref().filter(|s| s.open()) {
            if let Some(read) = m.runs.model_read(now)
                && !self.link.try_send_read(session, read.clone())
            {
                m.runs.model_unsent(&read, now);
            }
            let due = m.runs.screen_ask_due().is_some_and(|at| at <= now);
            let epoch = m.runs.screen_epoch();
            if due || epoch != m.screen_asked {
                m.screen_asked = epoch;
                let target = m.screen_request_target(&self.prefs);
                let link = &self.link;
                m.runs
                    .screen_ask(target, now, |ask| link.try_send_read(session, ask));
                self.screen_publish = true;
            }
        }
        let due = match (m.runs.model_due(), m.runs.screen_ask_due()) {
            (Some(model), Some(screen)) => Some(model.min(screen)),
            (model, screen) => model.or(screen),
        };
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
impl Shell {
    /// Settles, then answers read `request` of the open chat on its pair with `result`.
    pub(crate) fn read_answered(
        &mut self,
        request: u32,
        result: kumochi_protocol::message::ChoiceRead,
    ) {
        self.chat_settle(Instant::now());
        let thread = self.chat.runs().thread().expect("a chat with an id");
        let generation = self.session.as_ref().expect("a pair").generation();
        let _ = self.apply(LinkEvent::ModelChoice {
            generation,
            reply: kumochi_protocol::message::ControlToShell::ThreadModelRead {
                request,
                thread,
                result,
            },
        });
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
