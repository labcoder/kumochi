//! The one voice hold, from admission until its run takes it or it is retired, and the paired
//! value retiring it returns.

use kumochi_protocol::message::{GestureId, HoldStatus, RunId};

use super::{Custody, SlotKey};
use crate::runs::RunTail;

#[derive(Clone, Copy, Debug)]
pub(super) struct Hold {
    gesture: GestureId,
    pub(super) slot: SlotKey,
    pair: u64,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Admitted here; the recognition isn't queued yet.
    Staged,
    /// The brain was told.
    Open,
    /// `KeyUp` accepted by the control queue.
    Released,
    /// `Thinking` named its run.
    Adopted(RunTail),
}

/// Everything retiring a hold owes, as one of the cases its state allows.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub struct Retirement(Case);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Nothing,
    /// Local teardown only: the brain never heard of it.
    Unpublished {
        gesture: GestureId,
    },
    /// Revoke input, then one cancel; once released, a run may still be named late.
    Published {
        gesture: GestureId,
        pair: u64,
        released: bool,
    },
    /// Revoke, cancel, then quiet exactly this run.
    Adopted {
        gesture: GestureId,
        pair: u64,
        run: RunTail,
    },
    /// The pair is gone: nothing on the wire.
    LostLocalOnly {
        gesture: GestureId,
    },
}

impl Retirement {
    /// The hold whose input and device the executor ends.
    pub fn gesture(&self) -> Option<GestureId> {
        match self.0 {
            Case::Nothing => None,
            Case::Unpublished { gesture }
            | Case::Published { gesture, .. }
            | Case::Adopted { gesture, .. }
            | Case::LostLocalOnly { gesture } => Some(gesture),
        }
    }

    /// The one `GestureCancel` owed, and the pair it goes on.
    pub fn cancel(&self) -> Option<(GestureId, u64)> {
        match self.0 {
            Case::Published { gesture, pair, .. } | Case::Adopted { gesture, pair, .. } => {
                Some((gesture, pair))
            }
            _ => None,
        }
    }

    /// Released but not yet named: the brain may still name its run, which then needs a stop.
    pub fn late(&self) -> bool {
        matches!(self.0, Case::Published { released: true, .. })
    }
}

/// What the executor's enqueue of the cancel did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enqueued {
    Accepted,
    /// Another cancel of this gesture was already enqueued on this pair.
    Covered,
    Failed,
    /// No cancel was owed.
    NotNeeded,
}

/// What follows the cancel.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    Nothing,
    /// Quiet this run's speaker.
    Quiet(RunTail),
    /// The pair failed under an owed cancel: seal it.
    Seal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldRefused {
    /// The overview has no box to hold for.
    Nowhere,
    /// A hold is already live.
    Busy,
    /// A retired hold's cancel isn't enqueued yet on this pair.
    Owed,
}

impl Custody {
    /// Admits a hold for the box's slot. Every refusal is checked before anything changes.
    pub fn hold(&mut self, gesture: GestureId, pair: u64) -> Result<(), HoldRefused> {
        let slot = self.box_slot().ok_or(HoldRefused::Nowhere)?;
        if self.hold.is_some() {
            return Err(HoldRefused::Busy);
        }
        if self.owed.is_some_and(|(_, owed)| owed == pair) {
            return Err(HoldRefused::Owed);
        }
        self.hold = Some(Hold {
            gesture,
            slot,
            pair,
            stage: Stage::Staged,
        });
        Ok(())
    }

    fn step(&mut self, gesture: GestureId, from: Stage, to: Stage) {
        if let Some(hold) = self
            .hold
            .as_mut()
            .filter(|hold| hold.gesture == gesture && hold.stage == from)
        {
            hold.stage = to;
        }
    }

    /// The recognition was enqueued.
    pub fn opened(&mut self, gesture: GestureId) {
        self.step(gesture, Stage::Staged, Stage::Open);
    }

    /// The proof a `KeyUp` or a PCM frame for `gesture` needs.
    pub fn speaks(&self, gesture: GestureId) -> bool {
        self.hold
            .is_some_and(|hold| hold.gesture == gesture && hold.stage == Stage::Open)
    }

    /// The control queue accepted the `KeyUp`.
    pub fn released(&mut self, gesture: GestureId) {
        self.step(gesture, Stage::Open, Stage::Released);
    }

    /// `Thinking` named the released hold's run.
    pub fn adopted(&mut self, gesture: GestureId, run: RunTail) {
        self.step(gesture, Stage::Released, Stage::Adopted(run));
    }

    /// A negative status ends an un-adopted hold with no cancel owed; there is no wire refusal.
    pub fn status(&mut self, gesture: GestureId, status: HoldStatus) {
        let ends = matches!(
            status,
            HoldStatus::Empty | HoldStatus::Cancelled | HoldStatus::Failed(_)
        );
        if ends {
            self.hold = self
                .hold
                .filter(|hold| hold.gesture != gesture || matches!(hold.stage, Stage::Adopted(_)));
        }
    }

    /// An adopted hold's run answered or ended: the run owns it now.
    pub(super) fn ran(&mut self, run: RunId) {
        self.hold = self
            .hold
            .filter(|hold| !matches!(hold.stage, Stage::Adopted(tail) if tail.run == run));
    }

    pub(super) fn retire(&mut self, when: impl FnOnce(&Hold) -> bool) -> Retirement {
        let Some(Hold {
            gesture,
            pair,
            stage,
            ..
        }) = self.hold.take_if(|hold| when(hold))
        else {
            return Retirement(Case::Nothing);
        };
        let case = match stage {
            Stage::Staged => return Retirement(Case::Unpublished { gesture }),
            Stage::Open | Stage::Released => Case::Published {
                gesture,
                pair,
                released: stage == Stage::Released,
            },
            Stage::Adopted(run) => Case::Adopted { gesture, pair, run },
        };
        self.owed = Some((gesture, pair));
        Retirement(case)
    }

    /// The pair closed: a hold on it ends locally, and no cancel is owed on it any more.
    pub(super) fn lose(&mut self, pair: u64) -> Retirement {
        self.owed = self.owed.filter(|(_, owed)| *owed != pair);
        match self.hold.take_if(|hold| hold.pair == pair) {
            Some(hold) => Retirement(Case::LostLocalOnly {
                gesture: hold.gesture,
            }),
            None => Retirement(Case::Nothing),
        }
    }

    /// The executor reports the cancel's enqueue. Only an accepted cancel of an adopted hold is
    /// followed by its speaker's quiet; a stale or unneeded report changes nothing.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a one-use token is taken so it can't be presented twice"
    )]
    pub fn published(&mut self, retirement: Retirement, outcome: Enqueued) -> Follow {
        if retirement
            .cancel()
            .is_none_or(|owed| self.owed != Some(owed))
        {
            return Follow::Nothing;
        }
        if matches!(outcome, Enqueued::Accepted | Enqueued::Covered) {
            self.owed = None;
        }
        let Retirement(case) = retirement;
        match (outcome, case) {
            (Enqueued::Accepted, Case::Adopted { run, .. }) => Follow::Quiet(run),
            (Enqueued::Failed, _) => Follow::Seal,
            _ => Follow::Nothing,
        }
    }
}
