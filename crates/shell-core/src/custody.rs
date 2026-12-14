//! Input custody: who holds the user's unsent words, which conversation they are for, and when a
//! press may send them. Plain state, no I/O; the pump keeps one beside `Runs`, which keeps a sent
//! turn's text. How it works: `docs/development/custody.md`.

use std::fmt;

use kumochi_protocol::message::{Content, GestureId, RunId, ThreadId, WorkingTask};

use crate::presence::typing::Admission;

#[cfg(test)]
mod order_tests;
mod slot;
mod spoken;
#[cfg(test)]
mod tests;

use slot::{Claim, Slot};
pub use slot::{End, Why};
use spoken::Hold;
pub use spoken::{Enqueued, Follow, HoldRefused, Retirement};

/// A conversation's draft. Selection never changes a key; only a run's name or its rollback does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKey {
    Kumo,
    Task(ThreadId),
    New(NewId),
}

/// A new-task draft, never reused, so two of them, or one from before a reconnect, stay apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewId(u64);

/// One mounted editor, minted by the view at mount: the box in one host, or one card's field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorId(pub u64);

/// The window an editor is mounted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Host(pub u64);

/// A slot's draft generation. Minted only here: by a send, a handoff with edits, a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gen(u64);

/// One projection of [`Shown`]; a mount for an older one is stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pane(u64);

/// Captured where an event is made, never worked out when it is consumed: the editor, the
/// generation it last took, and how many edits it has made since.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub editor: EditorId,
    pub basis: Gen,
    pub edits: u32,
}

/// Where the box's presses and holds go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    Chat,
    Overview,
    Detail(SlotKey),
}

/// Which kind of editor is mounted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The message box of Kumo, a task or New.
    Box,
    /// A Needs-you card's reply field on the overview.
    Card,
}

/// What a press sends: the field's words, the field's words with the screen, or a button's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Pictured,
    Canned,
}

/// Why a press on a live editor sent nothing; its words stay in the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Offline,
    Busy,
    /// The slot holds an unsent item; restore it first.
    Held,
    /// A pictured send came back without its screen check.
    Unpictured,
}

/// The facts a press reads but custody doesn't own, taken fresh at each decision.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    pub pair: Option<u64>,
    pub admission: Admission,
    pub main: Option<ThreadId>,
    /// The turn number a send would go as now.
    pub turn: u32,
    pub working: Option<WorkingTask>,
    pub needs_you: &'a [ThreadId],
}

#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Pressed {
    Send(Permit),
    Asked(Offer),
    Waiting,
    Kept(Keep),
    /// The event came from an editor or generation that no longer holds the words.
    Stale,
}

/// Leave to send one frame. Nothing is spent until [`Custody::sent`]; dropping it, as when Link
/// refuses the frame, leaves the words with the editor.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub struct Permit {
    slot: SlotKey,
    source: Source,
    kind: Kind,
    pair: u64,
    target: Option<ThreadId>,
    replaces: Option<WorkingTask>,
}

impl Permit {
    /// The frame's thread; `None` starts a new task.
    pub fn target(&self) -> Option<ThreadId> {
        self.target
    }

    /// The working task a confirmed send replaces.
    pub fn replaces(&self) -> Option<WorkingTask> {
        self.replaces
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn pair(&self) -> u64 {
        self.pair
    }
}

/// A question shown before a send that would stop `working`.
#[derive(Debug, PartialEq, Eq)]
pub struct Offer {
    id: u64,
    working: WorkingTask,
}

impl Offer {
    pub fn working(&self) -> WorkingTask {
        self.working
    }
}

/// Posted back by the editor behind its queued events, then decided as a fresh press.
#[derive(Debug, PartialEq, Eq)]
pub struct Ticket(u64);

/// Words for one editor's field. With `if_at`, the editor applies it only while it is still
/// exactly at that source; otherwise it ignores it, and an unsent item stays.
#[derive(Clone, PartialEq, Eq)]
pub struct Write {
    pub editor: EditorId,
    pub generation: Gen,
    pub if_at: Option<Source>,
    pub words: Content,
}

impl fmt::Debug for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Write")
            .field("editor", &self.editor)
            .field("generation", &self.generation)
            .field("if_at", &self.if_at)
            .field("len", &self.words.len())
            .finish()
    }
}

#[must_use]
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sent {
    /// Empties the field that pressed, if it still holds what it pressed.
    pub clear: Option<Write>,
    /// The same slot's earlier named turn whose words no longer come home.
    pub disposed: Option<u32>,
}

#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Entered {
    Took(Write),
    /// Another editor still writes this slot; the takeover follows its `leave`.
    Deferred,
    Stale,
}

/// What the brain or the pair said, as the pump receives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// The pair opened to turns.
    Ready { pair: u64 },
    /// `TurnRefused`, with the thread exactly as the wire carried it.
    Refused {
        pair: u64,
        turn: u32,
        target: Option<ThreadId>,
    },
    /// `Thinking` named a typed turn's run.
    Named {
        pair: u64,
        turn: u32,
        run: RunId,
        thread: ThreadId,
    },
    Answering {
        pair: u64,
        run: RunId,
        thread: ThreadId,
    },
    Ended {
        pair: u64,
        run: RunId,
        thread: ThreadId,
        end: End,
    },
}

#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    Nothing,
    Resume(Ticket),
    /// Words came back to `slot`: into the field, through `write` or the parked draft, or as its
    /// unsent item.
    Home {
        slot: SlotKey,
        why: Why,
        write: Option<Write>,
    },
}

/// Ends that drop sent words instead of returning them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Veto {
    Stop,
    Delete(ThreadId),
    ClearMain,
    Erase,
}

#[derive(Clone, Copy, Debug)]
struct Mounted {
    editor: EditorId,
    host: Host,
    field: Field,
    slot: SlotKey,
}

/// The one pending intent: a send that waits for its pair, or one that asks first.
#[derive(Clone, Copy, Debug)]
struct Intent {
    id: u64,
    slot: SlotKey,
    source: Source,
    kind: Kind,
    pair: u64,
    asking: Option<(u32, WorkingTask)>,
}

/// An unconfirmed promotion: the New draft a run named, on the pair that named it.
#[derive(Clone, Copy, Debug)]
struct Provisional {
    new: NewId,
    thread: ThreadId,
    pair: u64,
}

#[derive(Clone, Default)]
pub struct Custody {
    slots: Vec<Slot>,
    editors: Vec<Mounted>,
    claims: Vec<Claim>,
    provisional: Vec<Provisional>,
    shown: Shown,
    pane: u64,
    pending: Option<Intent>,
    hold: Option<Hold>,
    owed: Option<(GestureId, u64)>,
    next: u64,
}

impl fmt::Debug for Custody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Custody")
            .field("slots", &self.slots)
            .field("editors", &self.editors.len())
            .field("claims", &self.claims)
            .field("shown", &self.shown)
            .field("pending", &self.pending)
            .field("hold", &self.hold)
            .finish_non_exhaustive()
    }
}

impl Custody {
    fn mint(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn fresh(&mut self) -> Gen {
        Gen(self.mint())
    }

    /// A key for a new-task draft; its slot is made when an editor enters it.
    pub fn new_draft(&mut self) -> SlotKey {
        SlotKey::New(NewId(self.mint()))
    }

    pub fn pane(&self) -> Pane {
        Pane(self.pane)
    }

    /// The unsent item `slot` holds, if any.
    pub fn held(&self, slot: SlotKey) -> Option<Why> {
        self.slot(slot)?.unsent.as_ref().map(|item| item.why)
    }

    fn box_slot(&self) -> Option<SlotKey> {
        match self.shown {
            Shown::Chat => Some(SlotKey::Kumo),
            Shown::Detail(key) => Some(key),
            Shown::Overview => None,
        }
    }

    fn slot(&self, key: SlotKey) -> Option<&Slot> {
        self.slots.iter().find(|slot| slot.key == key)
    }

    fn slot_mut(&mut self, key: SlotKey) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| slot.key == key)
    }

    fn close_pending(&mut self, ends: impl Fn(&Intent) -> bool) {
        self.pending = self.pending.filter(|intent| !ends(intent));
    }

    /// Where box presses and holds go from now on. Touches no editor, offer, claim or draft.
    pub fn intent(&mut self, shown: Shown) -> Retirement {
        self.shown = shown;
        self.pane += 1;
        let addressed = self.box_slot();
        self.retire(|hold| Some(hold.slot) != addressed)
    }

    /// Mounts `editor` on `slot`, which the pump projected under `pane`. The only way a slot is
    /// made. Another editor's pending action ends; its words come over at its `leave`.
    pub fn enter(
        &mut self,
        editor: EditorId,
        host: Host,
        field: Field,
        slot: SlotKey,
        pane: Pane,
    ) -> Entered {
        let shown = if field == Field::Card {
            self.shown == Shown::Overview && matches!(slot, SlotKey::Task(_))
        } else {
            self.box_slot() == Some(slot)
        };
        if pane.0 != self.pane || !shown || self.editors.iter().any(|m| m.editor == editor) {
            return Entered::Stale;
        }
        let old = self.slot(slot).and_then(|slot| slot.writer);
        let ends = self.pending.is_some_and(|intent| {
            Some(intent.source.editor) == old
                || self
                    .editors
                    .iter()
                    .any(|m| m.editor == intent.source.editor && m.host == host)
        });
        if ends {
            self.pending = None;
        }
        self.editors.push(Mounted {
            editor,
            host,
            field,
            slot,
        });
        if self.slot(slot).is_none() {
            let generation = self.fresh();
            self.slots.push(Slot::new(slot, generation));
        }
        let slot = self.slot_mut(slot).expect("made above");
        if slot.writer.is_some() {
            slot.next = Some(editor);
            return Entered::Deferred;
        }
        slot.writer = Some(editor);
        Entered::Took(slot.take(editor))
    }

    /// The editor hands back its field's final snapshot and stops writing. Returns the takeover
    /// for an editor whose entry waited on it. A late or unknown editor changes nothing.
    pub fn leave(&mut self, source: Source, words: Content) -> Option<Write> {
        let at = self
            .editors
            .iter()
            .position(|m| m.editor == source.editor)?;
        let key = self.editors.swap_remove(at).slot;
        self.close_pending(|intent| intent.source.editor == source.editor);
        let fresh = self.fresh();
        self.slot_mut(key)?.leave(source, words, fresh)
    }

    /// The editor applied a conditional write and now stands at `source`.
    pub fn took(&mut self, source: Source) {
        let _ = self.live(source);
    }

    /// The field changed while an intent was pending: the intent ends.
    pub fn edited(&mut self, source: Source) {
        self.close_pending(|intent| intent.source.editor == source.editor);
    }

    /// The mounted writer for `source`, if its generation is current.
    fn live(&mut self, source: Source) -> Option<Mounted> {
        let mounted = *self.editors.iter().find(|m| m.editor == source.editor)?;
        let slot = self.slot_mut(mounted.slot)?;
        (slot.writer == Some(source.editor) && slot.current(source)).then_some(mounted)
    }

    /// Whether a fresh press from `mounted` goes where the user is looking.
    fn addressed(&self, mounted: Mounted, facts: &Facts<'_>) -> bool {
        if mounted.field == Field::Card {
            self.shown == Shown::Overview
                && matches!(mounted.slot, SlotKey::Task(t) if facts.needs_you.contains(&t))
        } else {
            self.box_slot() == Some(mounted.slot)
        }
    }

    pub fn press(&mut self, source: Source, kind: Kind, facts: &Facts<'_>) -> Pressed {
        let mounted = self
            .editors
            .iter()
            .find(|m| m.editor == source.editor)
            .copied();
        match mounted {
            Some(mounted) if self.addressed(mounted, facts) && self.live(source).is_some() => {
                self.pending = None;
                self.decide(mounted.slot, source, kind, facts, None)
            }
            _ => Pressed::Stale,
        }
    }

    /// Answers exactly the question `offer` asked, once. An offer outlives a move of the intent.
    pub fn confirm(&mut self, source: Source, offer: &Offer, facts: &Facts<'_>) -> Pressed {
        if self.live(source).is_none() {
            return Pressed::Stale;
        }
        let asked = Some((facts.turn, offer.working));
        let stands = |intent: &mut Intent| {
            intent.id == offer.id
                && intent.source == source
                && Some(intent.pair) == facts.pair
                && intent.asking == asked
                && facts.working == Some(offer.working)
        };
        match self.pending.take_if(stands) {
            Some(intent) => {
                self.decide(intent.slot, source, intent.kind, facts, asked.map(|a| a.1))
            }
            None => Pressed::Stale,
        }
    }

    pub fn decline(&mut self, source: Source, offer: &Offer) {
        self.close_pending(|intent| intent.id == offer.id && intent.source == source);
    }

    /// The editor posted back `ticket`: decided as a press, with today's facts.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a one-use token is taken so it can't be presented twice"
    )]
    pub fn resume(
        &mut self,
        source: Source,
        ticket: Ticket,
        kind: Kind,
        facts: &Facts<'_>,
    ) -> Pressed {
        let Some(mounted) = self.live(source) else {
            return Pressed::Stale;
        };
        let Ticket(id) = ticket;
        let ours = |intent: &mut Intent| {
            intent.id == id && intent.source == source && intent.asking.is_none()
        };
        match self.pending.take_if(ours) {
            Some(intent) if intent.kind == Kind::Pictured && kind != Kind::Pictured => {
                Pressed::Kept(Keep::Unpictured)
            }
            Some(_) if self.addressed(mounted, facts) => {
                self.decide(mounted.slot, source, kind, facts, None)
            }
            _ => Pressed::Stale,
        }
    }

    fn decide(
        &mut self,
        slot: SlotKey,
        source: Source,
        kind: Kind,
        facts: &Facts<'_>,
        confirmed: Option<WorkingTask>,
    ) -> Pressed {
        let target = match slot {
            SlotKey::Kumo => facts.main,
            SlotKey::Task(thread) => Some(thread),
            SlotKey::New(_) => None,
        };
        let Some(pair) = facts
            .pair
            .filter(|_| target.is_some() || slot != SlotKey::Kumo)
        else {
            return Pressed::Kept(Keep::Offline);
        };
        if self.slot(slot).is_some_and(|slot| slot.unsent.is_some()) {
            return Pressed::Kept(Keep::Held);
        }
        if self
            .claims
            .iter()
            .any(|c| c.slot == slot && c.run.is_none())
        {
            return Pressed::Kept(Keep::Busy);
        }
        let mut intent = Intent {
            id: self.mint(),
            slot,
            source,
            kind,
            pair,
            asking: None,
        };
        let working = facts
            .working
            .filter(|working| target != Some(working.thread));
        match (facts.admission, working) {
            (Admission::Ignore, _) => Pressed::Kept(Keep::Offline),
            (Admission::Refused(_), _) => Pressed::Kept(Keep::Busy),
            (Admission::Wait, _) => {
                self.pending = Some(intent);
                Pressed::Waiting
            }
            (Admission::Proceed, Some(working)) if confirmed != Some(working) => {
                intent.asking = Some((facts.turn, working));
                self.pending = Some(intent);
                Pressed::Asked(Offer {
                    id: intent.id,
                    working,
                })
            }
            (Admission::Proceed, _) => Pressed::Send(Permit {
                slot,
                source,
                kind,
                pair,
                target,
                replaces: working,
            }),
        }
    }

    /// Link accepted the permit's frame as `turn`: the slot's generation is spent and the claim
    /// records where the words come home.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a one-use token is taken so it can't be presented twice"
    )]
    pub fn sent(&mut self, permit: Permit, turn: u32) -> Sent {
        let Permit {
            slot: key,
            source,
            kind,
            pair,
            target,
            ..
        } = permit;
        let fresh = self.fresh();
        let Some(slot) = self.slot_mut(key) else {
            return Sent::default();
        };
        let clear = slot.spend(source, kind, fresh);
        let spent = clear
            .as_ref()
            .map_or(slot.generation, |clear| clear.generation);
        let disposed = self
            .claims
            .iter()
            .position(|c| c.slot == key && c.run.is_some())
            .map(|at| self.claims.remove(at).turn);
        self.claims.push(Claim {
            slot: key,
            pair,
            turn,
            target,
            spent,
            kind,
            run: None,
        });
        Sent { clear, disposed }
    }

    /// Puts the slot's unsent item first in the field, then a blank line, then `field`.
    pub fn restore(&mut self, source: Source, field: &str) -> Option<Write> {
        let mounted = self.live(source)?;
        let fresh = self.fresh();
        self.slot_mut(mounted.slot)?.restore(source, field, fresh)
    }

    /// Whether `write` may still be applied: its editor writes the slot and nothing replaced it.
    pub fn stands(&self, write: &Write) -> bool {
        self.editors
            .iter()
            .find(|m| m.editor == write.editor)
            .and_then(|m| self.slot(m.slot))
            .is_some_and(|slot| slot.stands(write))
    }

    /// Settles one event; `words` reads a sent turn's text from `Runs`' ledger by pair and turn.
    pub fn heard(&mut self, event: Heard, words: impl FnOnce(u64, u32) -> Option<Content>) -> Told {
        let (pair, run, why) = match event {
            Heard::Ready { pair } => {
                return match self.pending {
                    Some(intent) if intent.pair == pair && intent.asking.is_none() => {
                        Told::Resume(Ticket(intent.id))
                    }
                    _ => Told::Nothing,
                };
            }
            Heard::Refused { pair, turn, target } => {
                let matches = |c: &Claim| {
                    c.pair == pair && c.turn == turn && c.target == target && c.run.is_none()
                };
                return match self.claims.iter().position(matches) {
                    Some(at) => {
                        let claim = self.claims.remove(at);
                        self.home(claim, Why::NotSent, words)
                    }
                    None => Told::Nothing,
                };
            }
            Heard::Named {
                pair,
                turn,
                run,
                thread,
            } => {
                self.named(pair, turn, run, thread);
                return Told::Nothing;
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
                self.demote(thread, |c| c.pair == pair && c.run != Some(run));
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
        self.ran(run);
        let at = self
            .claims
            .iter()
            .position(|c| c.pair == pair && c.run == Some(run));
        match (at.map(|at| self.claims.remove(at)), why) {
            (Some(claim), Some(why)) => self.home(claim, why, words),
            _ => Told::Nothing,
        }
    }

    fn named(&mut self, pair: u64, turn: u32, run: RunId, thread: ThreadId) {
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
            self.rekey(SlotKey::New(new), SlotKey::Task(thread));
            self.provisional.push(Provisional { new, thread, pair });
        }
    }

    /// Takes `thread` back to the New draft it was promoted from, unless a claim `owed` still
    /// addresses it.
    fn demote(&mut self, thread: ThreadId, owed: impl Fn(&Claim) -> bool) -> Option<NewId> {
        let key = SlotKey::Task(thread);
        if self.claims.iter().any(|c| c.slot == key && owed(c)) {
            return None;
        }
        let at = self.provisional.iter().position(|p| p.thread == thread)?;
        let new = self.provisional.remove(at).new;
        self.rekey(key, SlotKey::New(new));
        Some(new)
    }

    fn rekey(&mut self, from: SlotKey, to: SlotKey) {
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
        if let Shown::Detail(key) = &mut self.shown {
            moves(key);
        }
    }

    fn home(
        &mut self,
        claim: Claim,
        why: Why,
        words: impl FnOnce(u64, u32) -> Option<Content>,
    ) -> Told {
        let fresh = self.fresh();
        let text = (claim.kind != Kind::Canned).then(|| words(claim.pair, claim.turn));
        match (self.slot_mut(claim.slot), text.flatten()) {
            (Some(slot), Some(text)) => Told::Home {
                slot: claim.slot,
                why,
                write: slot.home(claim.spent, why, text, fresh),
            },
            _ => Told::Nothing,
        }
    }

    /// The pair closed: unconfirmed promotions go back to their New drafts first, so a thread
    /// number the next brain reuses never shows them, then every claim on it comes home as
    /// delivery unknown. Nothing is sent.
    pub fn lost(
        &mut self,
        pair: u64,
        mut words: impl FnMut(u32) -> Option<Content>,
    ) -> (Vec<Told>, Retirement) {
        let threads: Vec<ThreadId> = self
            .provisional
            .iter()
            .filter(|p| p.pair == pair)
            .map(|p| p.thread)
            .collect();
        for thread in threads {
            self.demote(thread, |_| false);
        }
        self.close_pending(|intent| intent.pair == pair);
        let (lost, kept) = std::mem::take(&mut self.claims)
            .into_iter()
            .partition(|c| c.pair == pair);
        self.claims = kept;
        let told = lost
            .into_iter()
            .map(|claim| self.home(claim, Why::DeliveryUnknown, |_, turn| words(turn)))
            .collect();
        (told, self.lose(pair))
    }

    /// Ends the claims, pending intent and hold a veto covers; nothing they held comes back.
    pub fn veto(&mut self, veto: Veto) -> Retirement {
        let key = match veto {
            Veto::Stop => {
                self.claims.clear();
                self.pending = None;
                return self.retire(|_| true);
            }
            Veto::Erase => {
                let retired = self.retire(|_| true);
                *self = Self {
                    shown: self.shown,
                    pane: self.pane,
                    owed: self.owed,
                    next: self.next,
                    ..Self::default()
                };
                return retired;
            }
            Veto::Delete(thread) => {
                let key = SlotKey::Task(thread);
                self.claims
                    .retain(|c| c.target != Some(thread) && c.slot != key);
                self.slots.retain(|slot| slot.key != key);
                self.editors.retain(|m| m.slot != key);
                self.provisional.retain(|p| p.thread != thread);
                // The projection lost the task, so a mount queued before the delete is stale.
                self.pane += 1;
                key
            }
            Veto::ClearMain => {
                self.claims.retain(|c| c.slot != SlotKey::Kumo);
                if let Some(slot) = self.slot_mut(SlotKey::Kumo) {
                    slot.drop_unsent();
                }
                SlotKey::Kumo
            }
        };
        self.close_pending(|intent| intent.slot == key);
        self.retire(|hold| hold.slot == key)
    }
}
