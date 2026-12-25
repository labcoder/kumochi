//! The claims ledger: where each sent turn's words come home, how a run's name and end move a
//! New draft to its task and back, and what a lost pair returns.

use kumochi_protocol::message::{ErrorKey, GestureId, RunId, ThreadId};

use super::slot::{Claim, Slot};
use super::{
    Back, Custody, End, Heard, Kind, Provisional, Reader, Retirement, SlotKey, Ticket, Told, Why,
};

impl Custody {
    /// Settles one event.
    #[must_use]
    pub fn heard(&mut self, event: Heard) -> Vec<Told> {
        self.heard_under(event, None, |_| false)
    }

    /// Settles one event while a clear or erase the user confirmed is unanswered: words sent from a
    /// slot it `covers` wait for its answer ([`Self::decided`]) instead of coming home. A hold's words
    /// take the brain's `reason` home with them; a typed turn's is told after ([`Self::turned_down`]).
    #[must_use]
    #[expect(clippy::too_many_lines, reason = "one arm per event custody hears")]
    pub fn heard_under(
        &mut self,
        event: Heard,
        reason: Option<ErrorKey>,
        covers: impl Fn(SlotKey) -> bool,
    ) -> Vec<Told> {
        let mut told = Vec::new();
        // Only the server on this computer fails so, whatever the shell took the model for.
        let mut local = false;
        let (pair, run, unkept) = match event {
            Heard::Ready { pair } => {
                if let Some(intent) = self
                    .pending
                    .filter(|intent| intent.pair == pair && intent.asking.is_none())
                {
                    told.push(Told::Resume(Ticket(intent.id)));
                }
                return told;
            }
            Heard::Refused { pair, turn, target } => {
                let matches = |c: &Claim| {
                    c.pair == pair && c.turn == turn && c.target == target && c.run.is_none()
                };
                if let Some(at) = self.claims.iter().position(matches) {
                    self.over(at, Back::Turn(reason), covers, &mut told);
                }
                return told;
            }
            Heard::Named {
                pair,
                turn,
                run,
                thread,
            } => {
                self.named(pair, turn, run, thread, &mut told);
                return told;
            }
            Heard::NamedLate {
                pair,
                turn,
                run,
                thread,
            } => {
                self.name(pair, turn, run, thread);
                return told;
            }
            Heard::Kept { pair, run } => {
                if let Some(at) = self.claim(pair, run) {
                    self.kept(at);
                }
                return told;
            }
            Heard::Unkept { pair, run } => {
                if let Some(at) = self.claim(pair, run) {
                    self.claims[at].unkept = true;
                }
                return told;
            }
            Heard::Answering { pair, run, thread }
            | Heard::Ended {
                pair,
                run,
                thread,
                end: End::Done,
            } => {
                self.made(pair, thread);
                (pair, run, false)
            }
            Heard::Ended {
                pair,
                run,
                thread,
                end: end @ (End::Unkept | End::UnkeptLocal),
            } => {
                local = end == End::UnkeptLocal;
                for p in &mut self.provisional {
                    if p.thread == thread && p.pair == pair {
                        p.unstored = true;
                    }
                }
                (pair, run, true)
            }
            Heard::Ended {
                pair,
                run,
                end: End::Other,
                ..
            } => (pair, run, false),
        };
        self.ran(pair, run);
        if unkept && let Some(at) = self.claim(pair, run) {
            let claim = &mut self.claims[at];
            claim.sent.local |= local;
            let back = match &mut claim.spoken {
                Some(spoken) => {
                    if local {
                        spoken.to = Reader::Local;
                    }
                    reason.map_or(Back::Hold, |reason| Back::Turn(Some(reason)))
                }
                None => Back::Turn(reason),
            };
            self.over(at, back, covers, &mut told);
            return told;
        }
        // The brain's word may still come after such an end. Canned words never come home, so they
        // don't wait for it.
        let waits = matches!(
            event,
            Heard::Ended {
                end: End::Other,
                ..
            }
        );
        if let Some(at) = self
            .claim(pair, run)
            .filter(|&at| !waits || self.claims[at].kind == Kind::Canned)
        {
            self.claims.remove(at);
        }
        self.settle(&mut told);
        told
    }

    /// The brain turned the claim `at` down: its words come home as `back`, or once they are here and
    /// no unanswered clear or erase `covers` them.
    pub(super) fn over(
        &mut self,
        at: usize,
        back: Back,
        covers: impl Fn(SlotKey) -> bool,
        told: &mut Vec<Told>,
    ) {
        let claim = &mut self.claims[at];
        claim.over = Some(back);
        claim.stopped = true;
        let comes = claim.has_words() && !covers(claim.slot);
        let claim = comes.then(|| self.claims.remove(at));
        self.settle(told);
        if let Some(claim) = claim {
            self.home(claim, Why::NotSent, told);
        }
    }

    /// Brings home the next turned-down words that waited for a clear or erase and that none still
    /// unanswered `covers`, with the brain's reason. A granted one took them ([`Self::veto`]), as did a
    /// loss before its answer ([`Self::forget_sent`]).
    pub fn decided(
        &mut self,
        covers: impl Fn(SlotKey) -> bool,
    ) -> Option<(Vec<Told>, Option<ErrorKey>)> {
        let waited = |c: &Claim| c.over.is_some() && c.has_words() && !covers(c.slot);
        let at = self.claims.iter().position(waited)?;
        let claim = self.claims.remove(at);
        let reason = match claim.over {
            Some(Back::Turn(reason)) => reason,
            _ => None,
        };
        let mut told = Vec::new();
        self.home(claim, Why::NotSent, &mut told);
        Some((told, reason))
    }

    /// The brain stored the turn of the claim `at`: its words are in the chat, and a task it made is
    /// real. Another turn sent from the same New draft may have moved the claim to its own task,
    /// which this proves nothing of.
    pub(super) fn kept(&mut self, at: usize) {
        let Claim { target, pair, .. } = self.claims.remove(at);
        if let Some(thread) = target {
            self.made(pair, thread);
        }
    }

    /// Ends each claim whose turn the brain showed it stored, as [`Heard::Kept`] does: one whose run it
    /// `stored`, or whose turn made a task it `lists`. Returns their pairs, runs and holds.
    // shortcut: output read before its run is named isn't counted, so if every later word of the run is
    // lost too, saved words come back as delivery unknown; keep the newest unnamed runs if that's seen.
    pub fn shown_stored(
        &mut self,
        stored: impl Fn(u64, RunId, Option<GestureId>) -> bool,
        lists: impl Fn(u64, ThreadId) -> bool,
    ) -> Vec<(u64, RunId, Option<GestureId>)> {
        let mut shown = Vec::new();
        while let Some((at, run)) = self.claims.iter().enumerate().find_map(|(at, c)| {
            let run = c.run?;
            let listed = || (self.makes(c)).is_some_and(|thread| lists(c.pair, thread));
            (stored(c.pair, run, c.gesture()) || listed()).then_some((at, run))
        }) {
            let claim = &self.claims[at];
            shown.push((claim.pair, run, claim.gesture()));
            self.kept(at);
        }
        shown
    }

    /// The task `claim`'s turn makes once it is stored: the one its New draft was named. A later turn
    /// sent there makes nothing, since the first one's claim ends before it and confirms the task.
    fn makes(&self, claim: &Claim) -> Option<ThreadId> {
        let thread = claim.target?;
        let unconfirmed =
            |p: &Provisional| (p.pair, p.thread, p.unstored) == (claim.pair, thread, false);
        let new = matches!(claim.slot, SlotKey::New(_)) || self.provisional.iter().any(unconfirmed);
        new.then_some(thread)
    }

    /// The brain stored a turn in `thread`, so the task a promotion moved a New draft to is real.
    pub(super) fn made(&mut self, pair: u64, thread: ThreadId) {
        self.provisional
            .retain(|p| p.pair != pair || p.thread != thread);
    }

    fn claim(&self, pair: u64, run: RunId) -> Option<usize> {
        (self.claims.iter()).position(|c| c.pair == pair && c.run == Some(run))
    }

    /// Esc or Stop on the claims `covers` names.
    pub(super) fn stop(&mut self, covers: impl Fn(&Claim) -> bool) {
        for claim in &mut self.claims {
            claim.stopped |= covers(claim);
        }
    }

    /// Gives turn `turn`'s claim its run, once.
    fn name(&mut self, pair: u64, turn: u32, run: RunId, thread: ThreadId) -> Option<&Claim> {
        let claim = self.claims.iter_mut().find(|c| {
            c.pair == pair
                && c.turn == turn
                && c.run.is_none()
                && c.target.is_none_or(|target| target == thread)
        })?;
        claim.run = Some(run);
        claim.target = Some(thread);
        Some(claim)
    }

    fn named(&mut self, pair: u64, turn: u32, run: RunId, thread: ThreadId, told: &mut Vec<Told>) {
        let Some(claim) = self.name(pair, turn, run, thread) else {
            return;
        };
        if let SlotKey::New(new) = claim.slot
            && !claim.stopped
            && self.slot(SlotKey::Task(thread)).is_none()
        {
            self.rekey(SlotKey::New(new), SlotKey::Task(thread), told);
            self.provisional.push(Provisional {
                new,
                thread,
                pair,
                unstored: false,
            });
        }
    }

    /// Rolls back every promotion proven never stored that no claim addresses any more.
    pub(super) fn settle(&mut self, told: &mut Vec<Told>) {
        while let Some(at) = self.provisional.iter().position(|p| {
            p.unstored
                && !self
                    .claims
                    .iter()
                    .any(|c| c.out_for(SlotKey::Task(p.thread)))
        }) {
            let p = self.provisional.remove(at);
            self.rekey(SlotKey::Task(p.thread), SlotKey::New(p.new), told);
        }
    }

    pub(super) fn rekey(&mut self, from: SlotKey, to: SlotKey, told: &mut Vec<Told>) {
        let moves = |key: &mut SlotKey| {
            if *key == from {
                *key = to;
            }
        };
        self.slots.iter_mut().for_each(|slot| moves(&mut slot.key));
        self.editors.iter_mut().for_each(|m| moves(&mut m.slot));
        self.claims.iter_mut().for_each(|c| moves(&mut c.slot));
        if let Some(intent) = &mut self.pending {
            moves(&mut intent.slot);
        }
        if let Some(hold) = &mut self.hold {
            moves(&mut hold.slot);
        }
        if let super::Shown::Detail(key) = &mut self.shown {
            moves(key);
        }
        told.push(Told::Moved { from, to });
    }

    /// Brings a settled claim's words home to its slot, wherever a rekey just moved it.
    pub(super) fn home(&mut self, mut claim: Claim, why: Why, told: &mut Vec<Told>) {
        for moved in told.iter() {
            if let Told::Moved { from, to } = *moved
                && from == claim.slot
            {
                claim.slot = to;
            }
        }
        if claim.kind == Kind::Canned {
            return;
        }
        if let Some(spoken) = claim.spoken {
            if !claim.sent.words.is_empty() {
                let write = self.spoken_home(claim.slot, claim.sent.words, &spoken.to);
                if let Some(Back::Turn(reason)) = claim.over {
                    self.turned_down(claim.slot, reason);
                }
                if spoken.pictured {
                    self.picture_lost(claim.slot);
                }
                told.push(Told::Spoken {
                    slot: claim.slot,
                    why,
                    write,
                    pictured: spoken.pictured,
                });
            }
            return;
        }
        let Some((slot, mint)) = self.minting(claim.slot) else {
            return;
        };
        let joins = slot.joins();
        let write = slot.home(claim.spent, why, claim.sent, || mint.write());
        if why == Why::NotSent && !joins {
            slot.turned_down(None);
        }
        told.push(Told::Home {
            slot: claim.slot,
            why,
            write,
            from: claim.field,
            kind: claim.kind,
        });
    }

    /// Only `open` is open now: every other pair custody holds anything on is lost. It reads no
    /// order, so the pump needs no record of the pair that closed.
    pub fn paired(&mut self, open: Option<u64>) -> (Vec<Told>, Retirement) {
        let mut gone: Vec<u64> = (self.claims.iter().map(|c| c.pair))
            .chain(self.provisional.iter().map(|p| p.pair))
            .chain(self.pending.map(|intent| intent.pair))
            .chain(self.slots.iter().filter_map(Slot::reserved_pair))
            .chain(self.owed.map(|(_, pair)| pair))
            .chain(self.hold.as_ref().map(|hold| hold.pair))
            .filter(|pair| Some(*pair) != open)
            .collect();
        gone.sort_unstable();
        gone.dedup();
        let mut told = Vec::new();
        let mut retired = Retirement::NOTHING;
        for pair in gone {
            let (more, retiring) = self.lost(pair);
            told.extend(more);
            if retiring.gesture().is_some() {
                retired = retiring;
            }
        }
        (told, retired)
    }

    /// The pair closed: unconfirmed promotions go back to their New drafts first, so a thread
    /// number the next brain reuses never shows them, then its waiting permits are released as
    /// refused and every claim on it comes home as delivery unknown, or as not sent once the brain said
    /// it didn't keep a typed one. Nothing is sent. A hold on it ends locally.
    pub fn lost(&mut self, pair: u64) -> (Vec<Told>, Retirement) {
        let mut told = Vec::new();
        while let Some(at) = self.provisional.iter().position(|p| p.pair == pair) {
            let p = self.provisional.remove(at);
            self.rekey(SlotKey::Task(p.thread), SlotKey::New(p.new), &mut told);
        }
        self.close_pending(|intent| intent.pair == pair);
        // Link can't send a permit of a closed pair, so its slot may send again.
        let mint = &mut self.next;
        for slot in &mut self.slots {
            let Some((held, from, kind)) = slot.reserved_on(pair) else {
                continue;
            };
            let write = slot.release(|| mint.write());
            if held {
                told.push(Told::Home {
                    slot: slot.key,
                    why: Why::NotSent,
                    write,
                    from,
                    kind,
                });
            }
        }
        let (lost, kept) = std::mem::take(&mut self.claims)
            .into_iter()
            .partition(|c| c.pair == pair);
        self.claims = kept;
        self.settle(&mut told);
        for claim in lost {
            // The loss itself tells the peek that a hold's words weren't sent.
            let why = if claim.unkept && claim.spoken.is_none() {
                Why::NotSent
            } else {
                Why::DeliveryUnknown
            };
            self.home(claim, why, &mut told);
        }
        (told, self.lose(pair))
    }
}
