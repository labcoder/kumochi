//! A pair has one FIFO request in flight. A changed or expired request still owns its one
//! reply: until it drains, even an identical target cannot be answered by a fresh request.

use std::time::Instant;

use kumochi_protocol::message::{
    ControlToBrain, NoticeRevision, ScreenClass, ScreenHolds, ScreenOff, ScreenRecipient,
};

use super::{MODEL_READ_RETRY, MODEL_READ_TIME, Runs, ScreenLine, ScreenTarget};

fn global(state: &ScreenHolds) -> bool {
    matches!(
        state,
        ScreenHolds::Off(ScreenOff::TurnedOff | ScreenOff::Unsupported)
    )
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
        match state {
            ScreenHolds::On {
                connection, slug, ..
            } => *connection == self.model.connection && *slug == self.model.slug,
            ScreenHolds::Off(_) => true,
        }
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
    pub(super) fn reset_screen_offer(&mut self) {
        self.screen_holds = None;
        self.screen_offer = Offer::Standing;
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
    /// answer drains the request but leaves the current target owing a new one.
    pub fn screen_answered(
        &mut self,
        generation: u64,
        target: ScreenTarget<'_>,
        state: ScreenHolds,
        now: Instant,
    ) {
        if self.connection != Some(generation) {
            return;
        }
        self.observe_screen_target(target);
        if !matches!(self.screen_offer, Offer::Waiting(..) | Offer::Draining) {
            return;
        }
        let pending = std::mem::replace(&mut self.screen_offer, Offer::Owed);
        if let Offer::Waiting(asked, until) = pending
            && now < until
            && asked.permits(&state)
        {
            self.screen_offer = Offer::Answered(asked);
            self.screen_holds = Some(state);
        }
    }

    /// A broadcast can withdraw an answered offer but cannot answer an ask. A display-name
    /// change alone keeps the same authority and the same release.
    pub fn set_screen_holds(&mut self, state: ScreenHolds) {
        if let Offer::Answered(asked) = &self.screen_offer {
            let same = matches!(
                (&self.screen_holds, &state),
                (Some(ScreenHolds::On { revision: old, .. }), ScreenHolds::On { revision, .. })
                    if old == revision && asked.permits(&state)
            );
            if same {
                self.screen_holds = Some(state);
                return;
            }
            self.screen_offer = Offer::Owed;
            self.lose_screen_offer(Some(&state));
        }
        let usable = matches!(self.screen_offer, Offer::Standing) || global(&state);
        self.screen_holds = usable.then_some(state);
    }

    fn lose_screen_offer(&mut self, update: Option<&ScreenHolds>) {
        if !self.screen_holds.as_ref().is_some_and(global) {
            self.screen_holds = None;
        }
        if let Some(hold) = self.hold.as_mut().filter(|hold| hold.release_due) {
            hold.release_due = false;
            hold.screen = match update {
                Some(ScreenHolds::Off(ScreenOff::TurnedOff)) => Some(ScreenLine::TurnedOff),
                Some(ScreenHolds::Off(ScreenOff::Unsupported)) => None,
                _ => Some(ScreenLine::NotIncluded(ScreenClass::NotReady)),
            };
        }
    }
}
