//! The shell's side of the drawing: its owner's port, its stage events, and its notices.

use std::time::Instant;

use kumochi_protocol::message::ThreadId;
use kumochi_render::Event as StageEvent;
#[cfg(test)]
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::link::Session;
use kumochi_shell_core::presenter::{Refuser, owner};
use kumochi_shell_core::strings::Text;

use super::{Act, Next, Owed, Shell};
use crate::drawing::{Drawings, Driver, Events, SavedDrawingNotice};

/// What the shell does with scene traffic.
pub(super) enum Scenes {
    /// No drawing surface, only where the platform wires no Drawing role: each frame's credit, and
    /// a refusal of the scene a call draws on.
    Refused(Refuser),
    /// The drawing owner, which every platform wiring the Drawing role starts before it links.
    Drawn(Box<Drawings>),
}

/// The refuser's state, or only that the drawing owner is in place.
impl std::fmt::Debug for Scenes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refuser) => f.debug_tuple("Refused").field(refuser).finish(),
            Self::Drawn(_) => f.write_str("Drawn"),
        }
    }
}

impl Shell {
    /// The same shell with the drawing owner in place of the refuser.
    #[cfg(test)]
    pub(crate) fn drawing(link: LinkHandle, drawings: Drawings) -> Self {
        Self {
            scenes: Scenes::Drawn(Box::new(drawings)),
            ..Self::new(link)
        }
    }

    /// Runs `then` on the drawing owner's port, if this shell has one, and hands the root what it
    /// asked. A pair it sealed, or dropped because the link had closed it, is lost here as the
    /// refuser's seal is.
    pub(super) fn drive<R>(&mut self, then: impl FnOnce(&mut Driver<'_>) -> R) -> Option<R> {
        let paired = self.session.is_some();
        let Scenes::Drawn(drawings) = &mut self.scenes else {
            return None;
        };
        let out = then(&mut Driver {
            link: &self.link,
            session: &mut self.session,
            prefs: &self.prefs,
            drawings,
            saved_drawing_notice: &mut self.saved_drawing_notice,
        });
        let asks = drawings.take_watch_asks();
        let acts: Vec<Act> = drawings.take_acts().collect();
        let told: Vec<_> = drawings.take_told().collect();
        for ask in asks {
            self.owed.push(Owed::Next(Next::Watch(ask)));
        }
        let sealed = acts.iter().any(|act| matches!(act, Act::End(..)));
        if sealed || paired && self.session.is_none() {
            self.pair_lost();
        }
        self.owed.extend(acts.into_iter().map(Owed::Act));
        for (session, sent) in told {
            self.hold.sent(session, sent);
        }
        Some(out)
    }

    /// The session is gone: nothing more is credited, refused or drawn for it.
    pub(super) fn forget_scenes(&mut self) {
        if let Scenes::Refused(refuser) = &mut self.scenes {
            refuser.disconnected();
        }
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        self.drive(|driver| driver.ended());
    }

    /// A hold or a run started: the drawing stage, if this shell draws, makes its device now.
    pub(super) fn wake_stage(&mut self) {
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.wake();
        }
    }

    /// One of the drawing stage's events; its warm, or its stop, may be what the replay's question
    /// waits for.
    pub(crate) fn stage(&mut self, event: StageEvent) {
        self.stage_at(event, Instant::now());
    }

    pub(super) fn stage_at(&mut self, event: StageEvent, now: Instant) {
        self.drive(|driver| driver.stage(event));
        self.clear_left_over(now);
        self.settle_picture(now);
        self.follow_panel_placement(now);
        self.ask_fixture();
    }

    /// Takes down what was on screen when the last app switch was seen, a frame's receipt that
    /// comes after the switch included.
    pub(super) fn clear_left_over(&mut self, now: Instant) {
        if self.drive(|driver| driver.preview_left_over()) == Some(true) {
            self.hide_drawing(None);
        }
        if self.drive(|driver| driver.leaves_over()) == Some(true) {
            let chat = self.chat.clone();
            self.drive(|driver| owner::clear_left_over(driver, &mut chat.runs_mut(), now));
        }
    }

    /// The drawing stage's route ended.
    pub(crate) fn stage_ended(&mut self) {
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        self.drive(|driver| driver.stage_ended());
        self.settle_picture(Instant::now());
        self.ask_fixture();
    }

    /// The drawing's deadline came.
    pub(crate) fn due(&mut self, now: Instant) {
        let notice = self.saved_drawing_notice;
        self.drive(|driver| driver.due(now));
        if notice != self.saved_drawing_notice {
            self.tell_kumo(now);
        }
        self.settle_picture(now);
        self.follow_panel_placement(now);
    }

    /// What the drawing is owed after an event; the deadline to wake it at.
    pub(crate) fn drawn(&mut self) -> Option<Instant> {
        // Before the host settles, so a still its owner may no longer show never reaches it.
        self.follow_preview();
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        let at = self.drive(|driver| driver.settle());
        at.flatten()
            .into_iter()
            .chain(self.follow_panel_placement(Instant::now()))
            .chain(self.picture_due())
            .min()
    }

    pub(super) fn fine_drawing_wait(&self, at: Instant) -> bool {
        match &self.scenes {
            Scenes::Drawn(drawings) => {
                self.frozen_picture_pending()
                    || drawings.fine_deadline(self.session.as_ref().map(Session::generation))
                        == Some(at)
            }
            Scenes::Refused(_) => false,
        }
    }

    /// Settles the stage's events the pump took but won't apply.
    pub(super) fn drain(&mut self, events: &Events) {
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.drain(events);
        }
    }

    /// The peek's line while the answer on screen lost its marks to a changed screen.
    pub(super) fn marks_line(&self) -> Option<Text> {
        let Scenes::Drawn(drawings) = &self.scenes else {
            return None;
        };
        let shown = self.chat.runs().shown().map(|shown| shown.run);
        drawings.marks_skipped(shown).then_some(Text::MarksSkipped)
    }

    pub(super) fn drawing_notice(&self, thread: Option<ThreadId>) -> Option<Text> {
        self.session.as_ref().filter(|session| session.open())?;
        if let Some((owner, text)) = self.drawing_turn_notice
            && Some(owner) == thread
        {
            Some(text)
        } else {
            (self.saved_drawing_notice == SavedDrawingNotice::Showing)
                .then_some(Text::SavedDrawingRejected)
        }
    }

    pub(super) fn reset_drawing_notices(&mut self) {
        self.drawing_turn_notice = None;
        self.drawing_notice_run = None;
        self.saved_drawing_notice = SavedDrawingNotice::Unseen;
    }

    /// The peek's two-line notice: why the live hold's screen was left out, else a drawing's.
    /// Last, and only while the answer has no line of its own, why the screen was left out of
    /// the hold that answer is to.
    pub(super) fn peek_notice(&self) -> Option<Text> {
        // shortcut: this one is too long for the card even at 100% text, and nothing sends it now.
        // Give it shorter words here if a worker ever does.
        let fits = |why: &Text| *why != Text::ScreenNotIncludedUnreadable;
        let kept = || {
            self.answer_reason()
                .filter(|_| self.answer_line().is_none())
        };
        (self.chat.runs().hold_screen_text().filter(fits))
            .or_else(|| self.peek_drawing_notice())
            .or_else(|| kept().map(|(_, why)| why).filter(fits))
    }

    pub(super) fn peek_drawing_notice(&self) -> Option<Text> {
        if !self.chat.runs().maintenance_connection() {
            return self.drawing_notice(self.chat.peek_thread());
        }
        None
    }

    pub(super) fn dismissal_connection(&self, opening: u64) -> Option<u64> {
        let session = self.session.as_ref().filter(|session| session.open())?;
        (!self.quitting_or_restarting()
            && self
                .display
                .as_ref()
                .is_none_or(|display| !display.is_set())
            && self
                .panel()
                .is_some_and(|panel| panel.activated && panel.opening.id() == opening))
        .then(|| session.generation())
    }

    pub(super) fn follow_dismissal(&mut self) {
        let panel = self
            .panel()
            .and_then(|panel| self.dismissal_connection(panel.opening.id()));
        let drawing = match (&self.scenes, panel) {
            (Scenes::Drawn(drawings), Some(_)) => Some(drawings),
            _ => None,
        };
        let sample = drawing.and_then(|drawings| drawings.dismissal_sample());
        let previous = self.dismissal_sample;
        if previous.map(|(sample, _)| sample) == sample {
            return;
        }
        self.dismissal_sample = sample.zip(drawing).map(|(sample, drawings)| {
            let display = previous
                .filter(|(old, _)| old.display == sample.display)
                .and_then(|(_, display)| display)
                .or_else(|| drawings.dismissal_display());
            (sample, display)
        });
        let available = matches!(self.dismissal_sample, Some((_, Some(true))))
            && drawing.is_some_and(|drawings| drawings.presenter().has_dismiss_target());
        if std::mem::replace(&mut self.dismissal_available, available) != available {
            self.owed
                .push(Owed::Next(Next::DismissAvailable(available)));
        }
    }
}
