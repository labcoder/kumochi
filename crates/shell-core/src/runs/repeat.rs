//! A stored message sent again ([`DataToBrain::Repeat`]): the click's ask, its single use, and
//! what the message's row shows while it goes. The page decides whether a message offers a
//! repeat; this decides only what one click does.

use kumochi_protocol::message::{DataToBrain, EventId, RepeatHow, WorkingTask};

use super::{Runs, Submitted};
use crate::link::SendDenied;
use crate::presence::typing::Admission;

/// Why a repeat wasn't sent, or wasn't kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatRefusal {
    Offline,
    NoModel,
    Busy,
    /// A message sent after the click went first.
    Superseded,
    /// The store wouldn't repeat it, or the page no longer offers it.
    Unrepeatable,
    /// The thread's model isn't available on the account.
    ModelUnavailable,
}

impl From<SendDenied> for RepeatRefusal {
    fn from(denied: SendDenied) -> Self {
        match denied {
            SendDenied::Busy => Self::Busy,
            SendDenied::Offline => Self::Offline,
        }
    }
}

/// What a message's repeat is doing, for its row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Asking {
    #[default]
    Idle,
    Sending,
    Refused(RepeatRefusal),
}

/// What [`Runs::decide_repeat`] did with the asked repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatDecision {
    Sent,
    /// The pair isn't open to turns yet: decide again at its `TextReady`.
    Wait,
    /// It would stop this working task: decide again with it confirmed, or drop it.
    Ask(WorkingTask),
    Refused(RepeatRefusal),
    /// Nothing was asked.
    Ignore,
}

/// The one repeat a click started, from the click until its turn is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Repeating {
    Asked {
        event: EventId,
        how: RepeatHow,
        revision: u64,
        /// `turns_sent` at the click, so a message sent while it waited goes first.
        after: u32,
        connection: Option<u64>,
    },
    Sent {
        event: EventId,
        turn: u32,
    },
    Refused {
        event: EventId,
        why: RepeatRefusal,
    },
}

impl Runs {
    /// The click on `event`'s repeat. False while one is asked or sent: a second click does
    /// nothing.
    pub fn ask_repeat(&mut self, event: EventId, how: RepeatHow) -> bool {
        if matches!(
            self.repeating,
            Some(Repeating::Asked { .. } | Repeating::Sent { .. })
        ) {
            return false;
        }
        self.repeating = Some(Repeating::Asked {
            event,
            how,
            revision: self.revision,
            after: self.turns_sent,
            connection: self.connection,
        });
        true
    }

    /// The asked repeat's message, while it waits for its decision.
    pub fn repeat_asked(&self) -> Option<EventId> {
        match self.repeating {
            Some(Repeating::Asked { event, .. }) => Some(event),
            _ => None,
        }
    }

    /// The asked repeat won't go, for `why`: its row says so.
    pub fn refuse_asked_repeat(&mut self, why: RepeatRefusal) {
        if let Some(event) = self.repeat_asked() {
            self.repeating = Some(Repeating::Refused { event, why });
        }
    }

    /// A model can answer again, so no repeat was refused for want of one.
    pub fn model_connected(&mut self) {
        self.repeating.take_if(|r| {
            matches!(
                r,
                Repeating::Refused {
                    why: RepeatRefusal::NoModel,
                    ..
                }
            )
        });
    }

    /// Drops the asked repeat, as the task question's Not now does.
    pub fn drop_repeat(&mut self) {
        self.repeating
            .take_if(|r| matches!(r, Repeating::Asked { .. }));
    }

    /// The one decision, at the click, at `TextReady` or at the task question's answer. Only
    /// `Wait` and `Ask` keep the ask; any other answer uses it up. Right before it sends, it
    /// re-checks that the pair it was asked on is up, no turn was sent since, the selection
    /// hasn't moved, the page (`offered`) still offers it that way, and a confirmed task is
    /// still the one working.
    pub fn decide_repeat(
        &mut self,
        admission: Admission,
        offered: impl Fn(EventId) -> Option<RepeatHow>,
        confirmed: Option<WorkingTask>,
        send: impl FnOnce(DataToBrain) -> Result<(), SendDenied>,
    ) -> RepeatDecision {
        let Some(Repeating::Asked {
            event,
            how,
            revision,
            after,
            connection,
        }) = self.repeating
        else {
            return RepeatDecision::Ignore;
        };
        if admission == Admission::Wait {
            return RepeatDecision::Wait;
        }
        let checked = match (admission, self.thread()) {
            (Admission::Ignore, _) => Err(RepeatRefusal::Offline),
            _ if connection != self.connection => Err(RepeatRefusal::Offline),
            (Admission::Refused(_), _) => Err(RepeatRefusal::Busy),
            _ if self.turns_sent != after => Err(RepeatRefusal::Superseded),
            (_, None) => Err(RepeatRefusal::Busy),
            _ if revision != self.revision => Err(RepeatRefusal::Busy),
            _ if offered(event) != Some(how) => Err(RepeatRefusal::Unrepeatable),
            (_, Some(thread)) => self
                .next_slot()
                .map(|turn| (turn, thread))
                .map_err(|_| RepeatRefusal::Busy),
        };
        let checked = match (checked, self.hold_warning()) {
            (Ok(_), Some(working)) if confirmed.is_none() => return RepeatDecision::Ask(working),
            (Ok(_), working) if working != confirmed => Err(RepeatRefusal::Busy),
            (checked, _) => checked,
        };
        let (turn, thread) = match checked {
            Ok(go) => go,
            Err(why) => return self.refuse_repeat(event, why),
        };
        let message = DataToBrain::Repeat {
            turn,
            thread,
            event,
            how,
            working: confirmed,
        };
        if let Err(denied) = send(message) {
            return self.refuse_repeat(event, denied.into());
        }
        if confirmed.is_some() {
            self.forget_texts(|_| true);
        }
        self.submitted.push_back(Submitted {
            revision: self.revision,
            turn,
            thread: Some(thread),
            replaces: None,
            text: None,
            claimed: false,
            answering: false,
            pictured: false,
        });
        self.turns_sent = turn;
        self.repeating = Some(Repeating::Sent { event, turn });
        RepeatDecision::Sent
    }

    /// What `event`'s repeat is doing.
    pub fn asking(&self, event: EventId) -> Asking {
        match self.repeating {
            Some(Repeating::Asked { event: e, .. } | Repeating::Sent { event: e, .. })
                if e == event =>
            {
                Asking::Sending
            }
            Some(Repeating::Refused { event: e, why }) if e == event => Asking::Refused(why),
            _ => Asking::Idle,
        }
    }

    /// Typed turn `turn` was answered: refused with `why`, or by its run's first state.
    pub(super) fn repeat_answered(&mut self, turn: u32, why: Option<RepeatRefusal>) {
        let Some(Repeating::Sent { event, turn: sent }) = self.repeating else {
            return;
        };
        if sent == turn {
            self.repeating = why.map(|why| Repeating::Refused { event, why });
        }
    }

    fn refuse_repeat(&mut self, event: EventId, why: RepeatRefusal) -> RepeatDecision {
        self.repeating = Some(Repeating::Refused { event, why });
        RepeatDecision::Refused(why)
    }
}
