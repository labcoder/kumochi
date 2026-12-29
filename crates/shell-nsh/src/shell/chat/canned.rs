//! Carry on and a message's repeat: a control's own words, pressed through input custody as a
//! canned press. A refusal shows on the control that pressed it. Only having no model is said in the
//! box instead, whose line is read out and brings the card with the way out into view.

use kumochi_protocol::message::{EventId, RepeatHow, RunId, ScreenRecipient, ThreadId};
use kumochi_shell_core::custody::{Audience, Keep, Offer, Pressed, Reader, SlotKey, Ticket};
use kumochi_shell_core::presence::typing;
use kumochi_shell_core::runs::{CarryOn, Claimed, Refused, RepeatRefusal, Target, TaskReplacement};
use kumochi_shell_core::strings::Text;

use super::super::Shell;
use super::boxed::{BoxTold, Route, kept, refusal};
use super::compose::Question;
use super::{Model, Visit};
use crate::words::catalog;

/// The control a canned press came from: where its refusal shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Issuer {
    /// A message's Try again or Ask again, whose row says why through `Runs`.
    Repeat(EventId),
    /// Kumo's note that a turn stopped a task.
    Note(EventId),
    /// The stopped task's head in Tasks, for the stopped run it offered Carry on on.
    Head(ThreadId, RunId),
}

/// What a canned press sends.
pub(super) enum Act {
    CarryOn(ThreadId, CarryOn),
    /// The repeat `Runs` holds asked, and the cloud model the user sent its words on to.
    Repeat(Option<ScreenRecipient>),
}

/// The line a message written for the model on this computer shows once its repeat would go to a
/// cloud model: a press under it, and no other, sends the words on to the model it names.
pub(super) struct RepeatLine {
    pub(super) event: EventId,
    pub(super) how: RepeatHow,
    pub(super) to: ScreenRecipient,
    /// Its name.
    pub(super) model: String,
}

/// A canned press the pump holds while it waits for its pair or while its question shows.
pub(super) struct Canned {
    pub(super) visit: Visit,
    pub(super) issuer: Issuer,
    pub(super) act: Act,
}

/// How a canned press is decided.
enum How {
    Fresh,
    Resume(Ticket),
    /// Send and stop it, with Carry on's replacement.
    Confirm(Offer, Option<TaskReplacement>),
}

impl Issuer {
    pub(super) fn carries_on(self) -> bool {
        !matches!(self, Self::Repeat(_))
    }
}

impl super::Model {
    /// Says why a canned press won't go on the control that pressed it; a blank refusal says
    /// nothing. Shown on no other surface, and gone with that control.
    pub(super) fn refuse_canned(&mut self, issuer: Issuer, text: Option<Text>) {
        if let Some(text) = text {
            self.passes(text);
        }
        if issuer.carries_on() {
            self.overview.offer_again();
            self.compose.carried = text.map(|text| (issuer, text));
        } else {
            self.runs.refuse_asked_repeat(match text {
                Some(Text::TurnOffline) => RepeatRefusal::Offline,
                _ => RepeatRefusal::Busy,
            });
        }
        self.overview.dirty = true;
        self.refresh();
    }

    /// The same for a press custody kept in `slot`. Having no model is said by the box of the
    /// conversation that shows the control.
    fn keep_canned(&mut self, issuer: Issuer, slot: SlotKey, keep: Keep) {
        let text = kept(keep);
        if keep != Keep::NoModel {
            return self.refuse_canned(issuer, Some(text));
        }
        self.runs.drop_repeat();
        self.refuse_canned(issuer, None);
        let slot = match issuer {
            Issuer::Note(_) => SlotKey::Kumo,
            Issuer::Repeat(_) | Issuer::Head(..) => slot,
        };
        self.tell(BoxTold::Kept {
            slot: Some(slot),
            text,
        });
    }

    /// Custody's one pending intent is the waiting press's own: Esc, Stop, a clear, a box's press
    /// or a lost pair that ended it ends the pump's copy too, and a repeat's ask with it.
    pub(super) fn canned_settle(&mut self) {
        if self.compose.canned.is_some() && !self.compose.boxes.custody.waits_canned() {
            self.drop_canned();
        }
    }

    /// The canned press waiting for its pair goes, as custody's pending intent did.
    pub(super) fn drop_canned(&mut self) {
        let dropped = (self.compose.canned.take()).or(self.compose.resumed.take().map(|(c, _)| c));
        if dropped.is_some_and(|canned| !canned.issuer.carries_on()) {
            self.runs.drop_repeat();
            self.refresh();
        }
    }

    /// The brain refused turn `turn` on `pair`: a Carry on's control says it wasn't sent.
    pub(super) fn carry_on_refused(&mut self, pair: u64, turn: u32) {
        let carrying =
            (self.compose.carrying).take_if(|(on, sent, _)| (*on, *sent) == (pair, turn));
        if let Some((.., issuer)) = carrying {
            self.refuse_canned(issuer, Some(Text::TurnNotSent));
        }
    }

    /// The brain named the run of turn `turn` on `pair`: a Carry on that went is settled, so a
    /// refusal a press gave while it went leaves its control.
    pub(super) fn carry_on_named(&mut self, pair: u64, turn: u32) {
        let named = (self.compose.carrying).take_if(|(on, sent, _)| (*on, *sent) == (pair, turn));
        if let Some((.., issuer)) = named
            && self.compose.carried.is_some_and(|(on, _)| on == issuer)
        {
            self.compose.carried = None;
            self.overview.dirty = true;
            self.refresh();
        }
    }

    /// The Carry on refusal `issuer` shows.
    pub(super) fn carried(&self, issuer: Issuer) -> Option<Text> {
        (self.compose.carried).and_then(|(on, text)| (on == issuer).then_some(text))
    }
}

impl Shell {
    /// The open task's Carry on, from its head: a new turn in its stopped conversation.
    pub(in crate::platform::shell) fn carry_on(&mut self) {
        let visit = self.chat.0.borrow().visit.clone();
        let Some(visit) = visit.filter(|visit| self.admits_chat(visit.host())) else {
            return;
        };
        let Target::Task(thread) = self.chat.0.borrow().runs.target() else {
            return;
        };
        // Only a head with a run has a stopped line, and so a Carry on.
        let run = (self.chat.0.borrow().browse.row(thread))
            .and_then(|row| row.task?.latest_run)
            .map(|run| run.id);
        if let Some(run) = run {
            self.carry_on_in(visit, Issuer::Head(thread, run), thread);
        }
    }

    /// Kumo's chat's Carry on, on its note `event` that the user's turn stopped a task: input's
    /// target is lent to the task, as a card's reply lends it, so a hold meanwhile goes to the
    /// task too. A press once the task moved on sends nothing.
    pub(in crate::platform::shell) fn carry_on_from_chat(&mut self, visit: &Visit, event: EventId) {
        if !self.admits_chat(visit.host()) {
            return;
        }
        let issuer = Issuer::Note(event);
        let thread = {
            let mut m = self.chat.0.borrow_mut();
            // Only a note that still offers Carry on, on the visit that shows it, has a press.
            let Some((thread, run)) = m.stopped_task(event) else {
                return;
            };
            if m.visit.as_ref() != Some(visit) || !m.waiting(thread, run) {
                return;
            }
            // A lent target is the task's, so a press while it is lent goes nowhere.
            if m.runs.target() != Target::Kumo {
                return m.refuse_canned(issuer, Some(Text::TurnBusy));
            }
            thread
        };
        if !self
            .open_session()
            .is_some_and(|pair| self.lend_task(thread, &pair))
        {
            return self
                .chat
                .0
                .borrow_mut()
                .refuse_canned(issuer, Some(Text::TurnBusy));
        }
        self.chat.0.borrow_mut().refresh();
        self.carry_on_in(visit.clone(), issuer, thread);
    }

    fn carry_on_in(&mut self, visit: Visit, issuer: Issuer, thread: ThreadId) {
        let action = {
            let mut m = self.chat.0.borrow_mut();
            m.compose.carried = None;
            // Runs refuses a latest run that wasn't stopped.
            let latest = m.carry_on_row(thread).and_then(|row| row.task?.latest_run);
            m.carry_on_row(thread)
                .zip(latest)
                .map_or(Err(Refused::Busy), |(row, latest)| {
                    m.runs.offer_carry_on(row, latest.id)
                })
        };
        match action {
            Ok(action) => {
                let act = Act::CarryOn(thread, action);
                self.canned_press(Canned { visit, issuer, act }, How::Fresh);
            }
            Err(refused) => (self.chat.0.borrow_mut()).refuse_canned(issuer, refusal(refused)),
        }
    }

    /// A message's Try again or Ask again, pressed `under` the line naming a cloud model: a second
    /// press while one goes does nothing. Words written for the model on this computer that would
    /// go to a cloud model now get their line instead, unless it named that model.
    pub(crate) fn repeat(
        &mut self,
        visit: Visit,
        event: EventId,
        how: RepeatHow,
        under: Option<&ScreenRecipient>,
    ) {
        if !self.admits_chat(visit.host()) || self.chat.0.borrow().visit.as_ref() != Some(&visit) {
            return;
        }
        let sent_on = {
            let mut m = self.chat.0.borrow_mut();
            m.project();
            let reader = m
                .member()
                .1
                .for_local(event)
                .then(|| self.canned_reader(&m, m.runs.thread()));
            match reader {
                Some(Reader::Cloud(to)) if under != Some(&to) => {
                    let model = self.model_name(&to);
                    m.compose.repeat_line = Some(RepeatLine {
                        event,
                        how,
                        to,
                        model,
                    });
                    m.refresh();
                    return;
                }
                Some(Reader::Cloud(to)) => Some(to),
                // The brain refuses it if a cloud model would answer after all.
                Some(Reader::Local | Reader::Unknown { .. }) | None => None,
            }
        };
        if self.chat.0.borrow_mut().runs.ask_repeat(event, how) {
            self.chat.0.borrow_mut().compose.repeat_line = None;
            let (issuer, act) = (Issuer::Repeat(event), Act::Repeat(sent_on));
            self.canned_press(Canned { visit, issuer, act }, How::Fresh);
        }
    }

    /// Send and stop it, for a canned press's question at `visit`, answered for `offer`. A box's
    /// own question is custody's (`box_press`).
    pub(super) fn confirm_asked(&mut self, visit: &Visit, offer: Option<Offer>) {
        let question = (self.chat.0.borrow_mut().compose.asking).take_if(|(asked, question)| {
            asked == visit
                && matches!(question, Question::Canned(..))
                && Some(question.offer()) == offer
        });
        if let Some((_, Question::Canned(canned, offer, replacement))) = question {
            self.canned_press(canned, How::Confirm(offer, replacement));
        }
    }

    /// The canned press its pair's `TextReady` resumed.
    pub(super) fn canned_resumed(&mut self) {
        let resumed = self.chat.0.borrow_mut().compose.resumed.take();
        if let Some((canned, ticket)) = resumed {
            self.canned_press(canned, How::Resume(ticket));
        }
    }

    /// Who a canned press's own words go to now.
    fn canned_reader(&self, m: &Model, target: Option<ThreadId>) -> Reader {
        target.map_or_else(
            || Reader::unknown(&self.prefs),
            |thread| self.reader(m, Route::Card(thread)),
        )
    }

    /// Decides a canned press, then writes its frame, asks, waits for its pair or says why not.
    fn canned_press(&mut self, canned: Canned, how: How) {
        let session = self.open_session();
        let admission = typing::admit(&self.link, session.as_ref());
        let audio = self.link.audio_session();
        let mut m = self.chat.0.borrow_mut();
        let m = &mut *m;
        let issuer = canned.issuer;
        let slot = match (&canned.act, m.runs.target()) {
            (Act::CarryOn(thread, _), _) => SlotKey::Task(*thread),
            (Act::Repeat(_), Target::Task(thread)) => SlotKey::Task(thread),
            (Act::Repeat(_), Target::Kumo) => SlotKey::Kumo,
            (Act::Repeat(_), Target::New) => return m.refuse_canned(issuer, Some(Text::TurnBusy)),
        };
        m.drop_canned();
        if matches!(how, How::Fresh) {
            // A new press replaces the open question, as its Not now would close it.
            m.close_question();
        }
        let to = Reader::unknown(&self.prefs);
        let facts = (m.runs).facts(admission, &[], to, m.connected);
        let custody = &mut m.compose.boxes.custody;
        let (pressed, consent) = match how {
            How::Fresh => (custody.press_canned(slot, &facts), None),
            How::Resume(ticket) => (custody.resume_canned(ticket, &facts), None),
            How::Confirm(offer, replacement) => {
                (custody.confirm_canned(&offer, &facts), replacement)
            }
        };
        let words = match canned.act {
            Act::CarryOn(..) => catalog().get(Text::TaskCarryOnWords),
            Act::Repeat(_) => String::new(),
        };
        match pressed {
            Pressed::Send(permit) => {
                let (target, pair) = (permit.target(), permit.pair());
                let mut audience = Audience::of(&self.canned_reader(m, target));
                let frame = match canned.act {
                    Act::Repeat(sent_on) => {
                        audience = sent_on.map_or(audience, Audience::SentOn);
                        m.project();
                        let offered = (m.runs.repeat_asked()).and_then(|e| m.member().1.offered(e));
                        let confirmed = permit.replaces();
                        Some(Claimed::Repeat { offered, confirmed })
                    }
                    Act::CarryOn(thread, action) => {
                        (m.carry_on_row(thread).cloned()).map(|task| Claimed::CarryOn {
                            task,
                            action,
                            consent,
                        })
                    }
                };
                // Only while input still targets the permit's thread (D1).
                let sent = match (frame, &session) {
                    (Some(frame), Some(session)) if m.runs.thread() == target => m
                        .runs
                        .submit_claimed(&words, audio, frame, &audience, |message| {
                            self.link.send_data(session, message)
                        })
                        .map_err(refusal),
                    _ => Err(Some(Text::TurnNotSent)),
                };
                match sent {
                    Ok(turn) => {
                        let sent = m.sent(permit, turn, words.into());
                        debug_assert!(sent.clear.is_none(), "a canned press clears no field");
                        if issuer.carries_on() {
                            m.compose.carrying = Some((pair, turn, issuer));
                        }
                    }
                    Err(text) => {
                        let write = m.compose.boxes.custody.unsent(permit);
                        debug_assert!(write.is_none(), "a canned press's words never come home");
                        m.refuse_canned(issuer, text);
                    }
                }
            }
            Pressed::Asked(offer) => {
                let replacement = match &canned.act {
                    Act::Repeat(_) => Ok(None),
                    Act::CarryOn(..) => match m.runs.offer_task_replacement(&words) {
                        Ok(Some(replacement)) => Ok(Some(replacement)),
                        Ok(None) => Err(Some(Text::TurnBusy)),
                        Err(refused) => Err(refusal(refused)),
                    },
                };
                match replacement {
                    Ok(replacement) => {
                        let visit = canned.visit.clone();
                        let question = Question::Canned(canned, offer, replacement);
                        m.compose.asking = Some((visit, question));
                    }
                    Err(text) => {
                        m.compose.boxes.custody.decline_canned(&offer);
                        m.refuse_canned(issuer, text);
                    }
                }
            }
            Pressed::Waiting => m.compose.canned = Some(canned),
            Pressed::Kept(keep) => m.keep_canned(issuer, slot, keep),
            // Its words are the button's own, never the field's.
            Pressed::Reminded(_) | Pressed::Stale => m.refuse_canned(issuer, Some(Text::TurnBusy)),
        }
        m.refresh();
    }
}

#[cfg(test)]
impl super::Chat {
    /// `event`'s repeat was held back to ask about `to`.
    pub(crate) fn fixture_repeat_line(&self, event: EventId, to: ScreenRecipient, model: &str) {
        let mut m = self.0.borrow_mut();
        m.compose.repeat_line = Some(RepeatLine {
            event,
            how: RepeatHow::AskAgain,
            to,
            model: model.to_owned(),
        });
        m.refresh();
    }

    /// Kumo's note `event` says why its last Carry on wasn't sent.
    pub(crate) fn note_refused_for_tests(&self, event: EventId, text: Text) {
        let mut m = self.0.borrow_mut();
        m.compose.carried = Some((Issuer::Note(event), text));
        m.refresh();
    }
}
