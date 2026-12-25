//! The one voice hold, from admission until its run takes it or it is retired, and the paired
//! value retiring it returns. A hold is named by its gesture and pair: the shell never reuses a
//! gesture id, but a late event from an earlier pair must not move a hold on the next.

use kumochi_protocol::message::{
    Content, GestureId, HoldStatus, MAX_TRANSCRIPT_BYTES, RunId, ThreadId,
};

use super::slot::Spoken;
use super::{
    Back, Claim, Custody, Draft, Field, Gen, Kind, Provisional, Reader, SlotKey, Told, Write,
};
use crate::runs::RunTail;

#[derive(Clone, Copy, Debug)]
pub(super) struct Hold {
    gesture: GestureId,
    pub(super) slot: SlotKey,
    pub(super) pair: u64,
    stage: Stage,
    /// The brain stored its turn, so the task its run names is made.
    stored: bool,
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
    pub(super) const NOTHING: Self = Self(Case::Nothing);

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
    /// A retired hold's cancel isn't enqueued yet on this pair.
    Owed,
}

impl Hold {
    fn is(&self, gesture: GestureId, pair: u64) -> bool {
        self.gesture == gesture && self.pair == pair
    }
}

impl Custody {
    /// Admits a hold for the box's slot, replacing a live one: every refusal is checked first,
    /// and only an admitted hold retires the one before it, returned in full. The live hold is
    /// never this gesture's: the recognizer reports each gesture's hold once and never reuses an id.
    pub fn hold(&mut self, gesture: GestureId, pair: u64) -> Result<Retirement, HoldRefused> {
        let slot = self.box_slot().ok_or(HoldRefused::Nowhere)?;
        if self.owed.is_some_and(|(_, owed)| owed == pair) {
            return Err(HoldRefused::Owed);
        }
        let replaced = self.retire(|_| true);
        self.hold = Some(Hold {
            gesture,
            slot,
            pair,
            stage: Stage::Staged,
            stored: false,
        });
        Ok(replaced)
    }

    fn step(&mut self, gesture: GestureId, pair: u64, from: Stage, to: Stage) -> bool {
        match self
            .hold
            .as_mut()
            .filter(|hold| hold.is(gesture, pair) && hold.stage == from)
        {
            Some(hold) => {
                hold.stage = to;
                true
            }
            None => false,
        }
    }

    /// The live hold, by its gesture and pair.
    pub fn holding(&self) -> Option<(GestureId, u64)> {
        self.hold.map(|hold| (hold.gesture, hold.pair))
    }

    /// The conversation the live hold `gesture` is for.
    pub fn hold_slot(&self, gesture: GestureId) -> Option<SlotKey> {
        (self.hold.filter(|hold| hold.gesture == gesture)).map(|hold| hold.slot)
    }

    /// The recognition was enqueued.
    pub fn opened(&mut self, gesture: GestureId, pair: u64) {
        self.step(gesture, pair, Stage::Staged, Stage::Open);
    }

    /// Whatever the brain hears of the live hold is its slot's from now on, as a sent turn's words
    /// are: the hold's own end doesn't drop them. `to` is who it is for.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the hold asked for a picture"
    )]
    pub fn listens(&mut self, gesture: GestureId, pair: u64, to: Reader, pictured: bool) {
        let Some(slot) = (self.hold.filter(|hold| hold.is(gesture, pair))).map(|hold| hold.slot)
        else {
            return;
        };
        self.claims.push(Claim {
            slot,
            pair,
            // A press's turn counts from 1, so none settles this one.
            turn: 0,
            target: None,
            spent: Gen::UNWRITTEN,
            kind: Kind::Plain,
            field: Field::Box,
            run: None,
            // A hold never holds up a press.
            stopped: true,
            sent: Draft {
                words: Content::default(),
                local: false,
            },
            over: None,
            unkept: false,
            spoken: Some(Spoken {
                gesture,
                to,
                pictured,
                told: false,
            }),
        });
    }

    fn spoke(&self, gesture: GestureId, pair: u64) -> Option<usize> {
        (self.claims.iter())
            .position(|c| c.pair == pair && c.spoken.as_ref().is_some_and(|s| s.gesture == gesture))
    }

    /// What the brain heard of a hold. Once the hold is over they come home at once, unless a clear
    /// or erase that is unanswered `covers` them.
    #[must_use]
    pub fn words(
        &mut self,
        gesture: GestureId,
        pair: u64,
        words: Content,
        covers: impl Fn(SlotKey) -> bool,
    ) -> Vec<Told> {
        let mut told = Vec::new();
        if words.len() > MAX_TRANSCRIPT_BYTES {
            tracing::warn!("held words over the bound");
            return told;
        }
        // The brain tells holds' words in order, so none can come for one over before this.
        self.claims.retain(|c| {
            let earlier = c.spoken.as_ref().is_some_and(|s| s.gesture.0 < gesture.0);
            !earlier || c.over.is_none() || c.has_words()
        });
        let Some(at) = self.spoke(gesture, pair) else {
            return told;
        };
        let claim = &mut self.claims[at];
        if claim.sent.words.is_empty() {
            claim.sent.words = words;
        }
        if let Some(back) = claim.over {
            self.over(at, back, covers, &mut told);
        }
        told
    }

    /// The brain stored a hold's turn. Told on the data pipe, so it may come before the control pipe
    /// names the run.
    pub fn stored(&mut self, gesture: GestureId, pair: u64) {
        if let Some(hold) = self.hold.as_mut().filter(|hold| hold.is(gesture, pair)) {
            hold.stored = true;
        }
        if let Some(at) = self.spoke(gesture, pair) {
            self.kept(at);
        }
    }

    /// A negative status for a hold with no run: the words it heard come home, unless a clear or
    /// erase that is unanswered `covers` them.
    #[must_use]
    pub fn refused(
        &mut self,
        gesture: GestureId,
        pair: u64,
        status: HoldStatus,
        covers: impl Fn(SlotKey) -> bool,
    ) -> Vec<Told> {
        let mut told = Vec::new();
        let at = (self.spoke(gesture, pair)).filter(|&at| self.claims[at].run.is_none());
        match (at, status) {
            (Some(at), HoldStatus::Empty) => drop(self.claims.remove(at)),
            (Some(at), HoldStatus::Cancelled | HoldStatus::Failed(_)) => {
                self.over(at, Back::Hold, covers, &mut told);
            }
            _ => {}
        }
        told
    }

    /// `Thinking` named a hold's run, whose word on the turn settles what it heard, also once the hold
    /// was retired.
    pub fn hold_named(&mut self, gesture: GestureId, pair: u64, run: RunId, thread: ThreadId) {
        if let Some(at) = self.spoke(gesture, pair) {
            self.claims[at].run = Some(run);
            self.claims[at].target = Some(thread);
        }
    }

    /// The hold whose words `run` answers, until they are settled.
    pub fn spoken_as(&self, pair: u64, run: RunId) -> Option<GestureId> {
        (self.claims.iter())
            .filter(|c| c.pair == pair && c.run == Some(run))
            .find_map(|c| c.spoken.as_ref().map(|spoken| spoken.gesture))
    }

    /// Whether the words of a hold still out on `pair` are here; none once they are settled.
    pub fn hears(&self, gesture: GestureId, pair: u64) -> Option<bool> {
        (self.spoke(gesture, pair)).map(|at| self.claims[at].has_words())
    }

    /// Whether losing the brain now brings a hold's words back to the box, and if so, whether that
    /// hold asked for a picture. Said once.
    pub fn spoken_lost(&mut self) -> Option<bool> {
        let slot = self.box_slot()?;
        let spoken = (self.claims.iter_mut().rev())
            .filter(|c| c.slot == slot && !c.sent.words.is_empty())
            .find_map(|c| c.spoken.as_mut())?;
        (!std::mem::replace(&mut spoken.told, true)).then_some(spoken.pictured)
    }

    /// The proof a `KeyUp` or a PCM frame for `gesture` needs.
    pub fn speaks(&self, gesture: GestureId, pair: u64) -> bool {
        self.hold
            .is_some_and(|hold| hold.is(gesture, pair) && hold.stage == Stage::Open)
    }

    /// The control queue accepted the `KeyUp`.
    pub fn released(&mut self, gesture: GestureId, pair: u64) {
        self.step(gesture, pair, Stage::Open, Stage::Released);
    }

    /// [`Self::hold_named`] on an open pair. Spoken by the live, released one from a New box, the box
    /// becomes the run's task as a typed turn's would, reported as `Told::Moved`: provisionally,
    /// unless the brain already said it stored the turn.
    #[must_use]
    pub fn adopted(&mut self, gesture: GestureId, pair: u64, run: RunTail) -> Vec<Told> {
        let mut told = Vec::new();
        self.hold_named(gesture, pair, run.run, run.thread);
        if !self.step(gesture, pair, Stage::Released, Stage::Adopted(run)) {
            return told;
        }
        if let Some(SlotKey::New(new)) = self.hold.map(|hold| hold.slot)
            && self.slot(SlotKey::Task(run.thread)).is_none()
        {
            self.rekey(SlotKey::New(new), SlotKey::Task(run.thread), &mut told);
            self.provisional.push(Provisional {
                new,
                thread: run.thread,
                pair,
                unstored: false,
            });
        }
        if self.hold.is_some_and(|hold| hold.stored) {
            self.made(pair, run.thread);
        }
        told
    }

    /// A negative status ends an un-adopted hold with no cancel owed; there is no wire refusal.
    pub fn status(&mut self, gesture: GestureId, pair: u64, status: HoldStatus) {
        let ends = match status {
            HoldStatus::Admitted | HoldStatus::Loading | HoldStatus::Transcribing => false,
            HoldStatus::Empty | HoldStatus::Cancelled | HoldStatus::Failed(_) => true,
        };
        if ends {
            self.hold = self
                .hold
                .filter(|hold| !hold.is(gesture, pair) || matches!(hold.stage, Stage::Adopted(_)));
        }
    }

    /// The hold ends here, not by the brain: Link refused the recognition, the key came up
    /// before it opened, the device failed, or Enter cancelled voice. Typed claims stay.
    pub fn end(&mut self, gesture: GestureId, pair: u64) -> Retirement {
        self.retire(|hold| hold.is(gesture, pair))
    }

    /// The user deleted the task `slot` is: a hold for it is retired at the press.
    pub fn retire_on(&mut self, slot: SlotKey) -> Retirement {
        self.retire(|hold| hold.slot == slot)
    }

    /// A hold's words come home to `key` by `Slot::spoken`. The write is a fill, which its editor
    /// applies only to an empty field. `to` is who the hold was for.
    #[must_use]
    pub fn spoken_home(&mut self, key: SlotKey, words: Content, to: &Reader) -> Option<Write> {
        self.make(key);
        let (slot, mint) = self.minting(key)?;
        let local = to.may_be_local();
        slot.spoken(Draft { words, local }, || mint.write())
    }

    /// An adopted hold's run answered or ended: the run owns it now.
    pub(super) fn ran(&mut self, pair: u64, run: RunId) {
        self.hold = self.hold.filter(|hold| {
            hold.pair != pair || !matches!(hold.stage, Stage::Adopted(tail) if tail.run == run)
        });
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
    /// followed by its speaker's quiet; a report for a retirement that owes no cancel, or a stale
    /// one, changes nothing.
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
