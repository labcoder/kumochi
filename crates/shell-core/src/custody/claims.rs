//! The claims ledger: where each sent turn's words come home, how a run's name and end move a
//! New draft to its task and back, and what a lost pair returns.

use kumochi_protocol::message::{Content, RunId, ThreadId};

use super::slot::Claim;
use super::{Custody, End, Heard, Kind, Provisional, Retirement, SlotKey, Ticket, Told, Why};

impl Custody {
    /// Settles one event; `words` reads a sent turn's text from `Runs`' ledger by pair and turn.
    #[must_use]
    pub fn heard(
        &mut self,
        event: Heard,
        words: impl FnOnce(u64, u32) -> Option<Content>,
    ) -> Vec<Told> {
        let mut told = Vec::new();
        let (pair, run, why) = match event {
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
                    let claim = self.claims.remove(at);
                    self.settle(&mut told);
                    self.home(claim, Why::NotSent, words, &mut told);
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
            Heard::Answering { pair, run, thread }
            | Heard::Ended {
                pair,
                run,
                thread,
                end: End::Done,
            } => {
                self.provisional
                    .retain(|p| p.thread != thread || p.pair != pair);
                (pair, run, None)
            }
            Heard::Ended {
                pair,
                run,
                thread,
                end: End::Unkept,
            } => {
                for p in &mut self.provisional {
                    if p.thread == thread && p.pair == pair {
                        p.unstored = true;
                    }
                }
                (pair, run, Some(Why::NotSent))
            }
            Heard::Ended {
                pair,
                run,
                end: End::SignIn,
                ..
            } => (pair, run, Some(Why::NotSent)),
            Heard::Ended {
                pair,
                run,
                end: End::Other,
                ..
            } => (pair, run, None),
        };
        self.ran(pair, run);
        let at = self
            .claims
            .iter()
            .position(|c| c.pair == pair && c.run == Some(run));
        let claim = at.map(|at| self.claims.remove(at));
        self.settle(&mut told);
        if let (Some(claim), Some(why)) = (claim, why) {
            self.home(claim, why, words, &mut told);
        }
        told
    }

    fn named(&mut self, pair: u64, turn: u32, run: RunId, thread: ThreadId, told: &mut Vec<Told>) {
        let Some(claim) = self.claims.iter_mut().find(|c| {
            c.pair == pair
                && c.turn == turn
                && c.run.is_none()
                && c.target.is_none_or(|target| target == thread)
        }) else {
            return;
        };
        claim.run = Some(run);
        if let SlotKey::New(new) = claim.slot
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
                    .any(|c| c.slot == SlotKey::Task(p.thread))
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
    fn home(
        &mut self,
        mut claim: Claim,
        why: Why,
        words: impl FnOnce(u64, u32) -> Option<Content>,
        told: &mut Vec<Told>,
    ) {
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
        let Some((slot, mint)) = self.minting(claim.slot) else {
            return;
        };
        let Some(text) = words(claim.pair, claim.turn) else {
            return;
        };
        let write = slot.home(claim.spent, why, text, || mint.write());
        told.push(Told::Home {
            slot: claim.slot,
            why,
            write,
        });
    }

    /// The pair closed: unconfirmed promotions go back to their New drafts first, so a thread
    /// number the next brain reuses never shows them, then its waiting permits are released as
    /// refused and every claim on it comes home as delivery unknown. Nothing is sent. A hold on it
    /// ends locally.
    pub fn lost(
        &mut self,
        pair: u64,
        mut words: impl FnMut(u32) -> Option<Content>,
    ) -> (Vec<Told>, Retirement) {
        let mut told = Vec::new();
        while let Some(at) = self.provisional.iter().position(|p| p.pair == pair) {
            let p = self.provisional.remove(at);
            self.rekey(SlotKey::Task(p.thread), SlotKey::New(p.new), &mut told);
        }
        self.close_pending(|intent| intent.pair == pair);
        // Link can't send a permit of a closed pair, so its slot may send again.
        let mint = &mut self.next;
        for slot in &mut self.slots {
            let Some(held) = slot.reserved_on(pair) else {
                continue;
            };
            let write = slot.release(|| mint.write());
            if held {
                told.push(Told::Home {
                    slot: slot.key,
                    why: Why::NotSent,
                    write,
                });
            }
        }
        let (lost, kept) = std::mem::take(&mut self.claims)
            .into_iter()
            .partition(|c| c.pair == pair);
        self.claims = kept;
        self.settle(&mut told);
        for claim in lost {
            self.home(
                claim,
                Why::DeliveryUnknown,
                |_, turn| words(turn),
                &mut told,
            );
        }
        (told, self.lose(pair))
    }
}
