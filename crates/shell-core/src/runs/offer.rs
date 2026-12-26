//! A pair has one FIFO request in flight. A changed or expired request still owns its one
//! reply: until it drains, even an identical target cannot be answered by a fresh request.

use std::time::Instant;

use kumochi_protocol::message::{
    ControlToBrain, NoticeRevision, ScreenClass, ScreenHolds, ScreenOff, ScreenRecipient,
};

use super::{MODEL_READ_RETRY, MODEL_READ_TIME, Runs, ScreenLine, ScreenTarget};

/// What `state` says of every target: a refusal no model changes. With the user's switch off, what
/// a typed message may do on one model says only the switch of any other.
fn global(state: &ScreenHolds) -> Option<ScreenHolds> {
    match state {
        ScreenHolds::Off(ScreenOff::TurnedOff | ScreenOff::Unsupported) => Some(state.clone()),
        ScreenHolds::TypedOnly { .. } | ScreenHolds::TypedOff(_) => {
            Some(ScreenHolds::TypedOff(ScreenOff::NotReady))
        }
        ScreenHolds::On { .. } | ScreenHolds::Off(_) => None,
    }
}

pub(super) struct Asked {
    model: ScreenRecipient,
    own: bool,
}

impl Asked {
    fn matches(&self, target: ScreenTarget<'_>) -> bool {
        matches!(
            target,
            ScreenTarget::Model { connection, slug, own, .. }
                if connection == self.model.connection
                    && *slug == self.model.slug
                    && own == self.own
        )
    }

    fn permits(&self, state: &ScreenHolds) -> bool {
        state.for_typed().is_ok_and(|offer| {
            offer.connection == self.model.connection && *offer.slug == self.model.slug
        }) || matches!(state, ScreenHolds::Off(_) | ScreenHolds::TypedOff(_))
    }
}

#[derive(Default)]
pub(super) enum Offer {
    #[default]
    Standing,
    Owed,
    Retry(Instant),
    Waiting(Asked, Instant),
    Draining,
    Answered(Asked),
}

impl Offer {
    pub(super) fn answers(&self, target: ScreenTarget<'_>) -> bool {
        match self {
            Self::Standing => matches!(target, ScreenTarget::Model { own: false, .. }),
            Self::Answered(asked) => asked.matches(target),
            _ => false,
        }
    }

    pub(super) fn accepts(
        &self,
        notice: Option<NoticeRevision>,
        state: Option<&ScreenHolds>,
    ) -> bool {
        match self {
            Self::Standing => notice.is_some(),
            Self::Answered(_) => {
                matches!(state, Some(ScreenHolds::On { revision, .. }) if Some(*revision) == notice)
            }
            _ => false,
        }
    }
}

impl Runs {
    /// Counts what can move a screen target. A shell reads it each settle and resolves the
    /// target only when it changed, so a frame or a tick costs one comparison.
    pub fn screen_epoch(&self) -> u64 {
        self.screen_epoch
    }

    pub(super) fn screen_moved(&mut self) {
        self.screen_epoch = self.screen_epoch.wrapping_add(1);
    }

    /// A settings or catalog change outside the runs can move the request target, or leave an
    /// owed ask with no timer: count it like a move so the shell observes it and asks again.
    /// The shell calls this once per such event, never per tick.
    pub fn screen_recheck(&mut self) {
        self.screen_moved();
    }

    pub(super) fn reset_screen_offer(&mut self) {
        self.screen_holds = None;
        self.screen_offer = Offer::Standing;
        self.lose_screen_offer(None);
        self.screen_moved();
    }

    /// The chat's selection moved: a request still owns its one reply and drains, and an answer
    /// is withdrawn, so returning to the same target never revives either.
    pub(super) fn selection_moved(&mut self) {
        self.screen_moved();
        self.screen_offer = match &self.screen_offer {
            Offer::Waiting(..) => Offer::Draining,
            Offer::Answered(_) => Offer::Owed,
            _ => return,
        };
        self.lose_screen_offer(None);
    }

    /// Observe each target change, even when no send is possible. Returning to the previous
    /// target never revives a request or a hold's release.
    pub fn observe_screen_target(&mut self, target: ScreenTarget<'_>) {
        if matches!(self.screen_offer, Offer::Standing)
            && let Some(hold) = self.hold.filter(|hold| hold.release_due)
        {
            self.releases_screen(hold.gesture, target);
        }
        self.screen_offer = match &self.screen_offer {
            Offer::Standing if matches!(target, ScreenTarget::Model { own: true, .. }) => {
                Offer::Owed
            }
            Offer::Waiting(asked, _) if !asked.matches(target) => Offer::Draining,
            Offer::Answered(asked) if !asked.matches(target) => Offer::Owed,
            _ => return,
        };
        self.lose_screen_offer(None);
    }

    /// Offer the current target's request to the pair's read-only control queue. `send` must
    /// return true exactly when it queued the message; only that creates a reply obligation.
    pub fn screen_ask(
        &mut self,
        target: ScreenTarget<'_>,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        self.screen_ask_for::<{ kumochi_protocol::constants::SCOPED_GATE }>(target, now, send);
    }

    /// [`Self::screen_ask`], with `SCOPED` saying whether this Gate's control pipe admits only
    /// the default request (`ScreenOfferFor(None)`): an own model then stays inert, unasked,
    /// instead of ending the pair.
    pub fn screen_ask_for<const SCOPED: bool>(
        &mut self,
        target: ScreenTarget<'_>,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        if self.connection.is_none() {
            return;
        }
        self.observe_screen_target(target);
        match self.screen_offer {
            Offer::Waiting(_, until) if now >= until => {
                self.screen_offer = Offer::Draining;
                return;
            }
            Offer::Owed => {}
            Offer::Retry(at) if now >= at => {}
            _ => return,
        }
        let ScreenTarget::Model {
            connection,
            slug,
            own,
            ..
        } = target
        else {
            self.screen_offer = Offer::Owed;
            return;
        };
        if SCOPED && own {
            self.screen_offer = Offer::Owed;
            return;
        }
        let model = ScreenRecipient {
            connection,
            slug: slug.clone(),
        };
        self.screen_offer = if send(ControlToBrain::ScreenOfferFor(own.then(|| model.clone()))) {
            Offer::Waiting(Asked { model, own }, now + MODEL_READ_TIME)
        } else {
            Offer::Retry(now + MODEL_READ_RETRY)
        };
    }

    /// The next wake needed in the absence of another event. A timed-out request cannot
    /// be retried until the old answer arrives or the pair ends.
    pub fn screen_ask_due(&self) -> Option<Instant> {
        match self.screen_offer {
            Offer::Waiting(_, at) | Offer::Retry(at) => Some(at),
            _ => None,
        }
    }

    /// Apply only the ordered reply, on the pair that asked, before its deadline. A mismatched
    /// answer drains the request but leaves the current target owing a new one. Returns whether
    /// this reply was accepted, so a caller ties a side effect (clearing the shown marks) to the
    /// answer and not to any reply that happens to say the same thing.
    pub fn screen_answered(
        &mut self,
        generation: u64,
        target: ScreenTarget<'_>,
        state: ScreenHolds,
        now: Instant,
    ) -> bool {
        if self.connection != Some(generation) {
            return false;
        }
        self.screen_moved();
        self.observe_screen_target(target);
        if !matches!(self.screen_offer, Offer::Waiting(..) | Offer::Draining) {
            return false;
        }
        let pending = std::mem::replace(&mut self.screen_offer, Offer::Owed);
        if let Offer::Waiting(asked, until) = pending
            && now < until
            && asked.permits(&state)
        {
            self.screen_offer = Offer::Answered(asked);
            self.hold_loses_consent(&state);
            self.screen_holds = Some(state);
            return true;
        }
        false
    }

    /// A broadcast can withdraw an answered offer but cannot answer an ask. A display-name
    /// change alone keeps the same authority and the same release.
    pub fn set_screen_holds(&mut self, state: ScreenHolds) {
        self.screen_moved();
        self.hold_loses_consent(&state);
        if let Offer::Answered(asked) = &self.screen_offer {
            let old = self.screen_holds.as_ref();
            let same = matches!(
                (old.map(ScreenHolds::for_typed), state.for_typed()),
                (Some(Ok(old)), Ok(new)) if old.revision == new.revision && asked.permits(&state)
            );
            if same {
                self.screen_holds = Some(state);
                return;
            }
            self.screen_offer = Offer::Owed;
            self.lose_screen_offer(Some(&state));
        }
        self.screen_holds = if matches!(self.screen_offer, Offer::Standing) {
            Some(state)
        } else {
            global(&state)
        };
    }

    /// A hold whose model can't see says the user turned sharing off once they do, as one that was
    /// to carry the screen does. One that already has a run keeps the reason its turn is stored with.
    fn hold_loses_consent(&mut self, state: &ScreenHolds) {
        let cant_see = Some(ScreenLine::NotIncluded(ScreenClass::ModelCantSee));
        if state.for_hold() == Err(ScreenOff::TurnedOff)
            && let Some(hold) = &mut self.hold
            && hold.run.is_none()
            && hold.screen == cant_see
        {
            hold.screen = Some(ScreenLine::TurnedOff);
        }
    }

    fn lose_screen_offer(&mut self, update: Option<&ScreenHolds>) {
        self.screen_holds = self.screen_holds.as_ref().and_then(global);
        if let Some(hold) = self.hold.as_mut().filter(|hold| hold.release_due) {
            hold.release_due = false;
            hold.screen = match update.map(ScreenHolds::for_hold) {
                Some(Err(ScreenOff::TurnedOff)) => Some(ScreenLine::TurnedOff),
                Some(Err(ScreenOff::Unsupported)) => None,
                _ => Some(ScreenLine::NotIncluded(ScreenClass::NotReady)),
            };
        }
    }
}
