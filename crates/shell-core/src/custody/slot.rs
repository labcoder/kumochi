//! One conversation's draft: its generation, its writer and the editors waiting to write it, the
//! words parked while no editor is mounted, its one unsent item, the one write in flight to its
//! writer, and the one permit out for it.

use std::fmt;
use std::mem;

use kumochi_protocol::message::{Content, ErrorKey, GestureId, RunId, ScreenRecipient, ThreadId};

use super::reader::{Audience, Reader, Reminded};
use super::{Answer, EditorId, Field, Gen, Kind, SlotKey, Source, Typed, Write, WriteId};

/// Why words came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NotSent,
    /// The pair closed before the brain answered, or the model server on this computer failed when
    /// it may have had the turn.
    DeliveryUnknown,
}

/// What brought back the words a slot's draft or item still is, for the line beside the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Back {
    /// The brain was lost with a hold's spoken words, or never kept them and gave no reason.
    Hold,
    /// The brain turned the turn down, for this reason if it gave one.
    Turn(Option<ErrorKey>),
    /// A Restore, of a lost hold's words whose picture didn't come back.
    Restored,
    /// The brain was lost before it said whether it kept the typed turn.
    Unknown,
}

/// How a named run ended, as the pump classifies its terminal state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    /// Failed, and the brain never kept the turn (`TurnKept`): a New thread was never made.
    Unkept,
    /// The same, for a turn of the model server on this computer.
    UnkeptLocal,
    /// Any other end: the brain's word on the turn, before or after it, says where the words are.
    Other,
}

/// A sent turn's words, held until custody's own rules settle them.
#[derive(Clone)]
pub(super) struct Claim {
    pub(super) slot: SlotKey,
    pub(super) pair: u64,
    pub(super) turn: u32,
    /// The thread it was sent to; for a New draft, the one its run names.
    pub(super) target: Option<ThreadId>,
    /// The generation the send left the slot at; words refill the field only while it stands.
    pub(super) spent: Gen,
    pub(super) kind: Kind,
    pub(super) field: Field,
    pub(super) run: Option<RunId>,
    /// Esc or Stop ended it, so it holds nothing up; its words wait only for the brain's word.
    pub(super) stopped: bool,
    pub(super) sent: Draft,
    /// The brain turned it down, and its words aren't home yet: a hold's, on the other pipe, aren't
    /// here, or a clear or erase of them is unanswered.
    pub(super) over: Option<Back>,
    /// The brain said it didn't store it, and the failure that goes with that hasn't come.
    pub(super) unkept: bool,
    /// A hold's turn, not a press's: `sent` is empty until the brain says what it heard.
    pub(super) spoken: Option<Spoken>,
}

/// What a hold's claim has beside its words.
#[derive(Clone, Debug)]
pub(super) struct Spoken {
    pub(super) gesture: GestureId,
    pub(super) to: Reader,
    pub(super) pictured: bool,
    /// The peek was told that the brain's loss brings them home.
    pub(super) told: bool,
}

impl Claim {
    /// Whether a turn is still out for `slot`. One that is over holds nothing up.
    pub(super) fn out_for(&self, slot: SlotKey) -> bool {
        self.slot == slot && self.over.is_none()
    }

    /// The hold it is for, if any.
    pub(super) fn gesture(&self) -> Option<GestureId> {
        self.spoken.as_ref().map(|spoken| spoken.gesture)
    }

    /// Whether its words are here to come home. A hold's may never come.
    pub(super) fn has_words(&self) -> bool {
        self.spoken.is_none() || !self.sent.words.is_empty()
    }
}

/// Words on their way home, and whose they were.
#[derive(Clone)]
pub(super) struct Draft {
    pub(super) words: Content,
    /// They were for the model on this computer.
    pub(super) local: bool,
}

impl fmt::Debug for Claim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Claim")
            .field("slot", &self.slot)
            .field("pair", &self.pair)
            .field("turn", &self.turn)
            .field("target", &self.target)
            .field("spent", &self.spent)
            .field("kind", &self.kind)
            .field("field", &self.field)
            .field("run", &self.run)
            .field("stopped", &self.stopped)
            .field("local", &self.sent.local)
            .field("len", &self.sent.words.len())
            .field("over", &self.over)
            .field("unkept", &self.unkept)
            .field("spoken", &self.spoken)
            .finish()
    }
}

#[derive(Clone)]
pub(super) struct Unsent {
    pub(super) words: Content,
    pub(super) why: Why,
    /// Some of them were for the model on this computer.
    local: bool,
    /// What brought them back, if the brain turned them down.
    back: Option<Back>,
    /// How many of the holds whose words these are had a picture, which didn't come back.
    pictures: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    /// A takeover: the parked words for an editor that can't have typed yet.
    Take,
    /// Empties the field a send was pressed in.
    Clear,
    /// Brings the unsent item into the field; the item stays reserved until the answer.
    Carry,
    /// Puts back what a withdrawn write replaced.
    Resync,
    /// A carrying write whose item a veto dropped: applied, it is undone by a resync.
    Withdrawn,
    /// Late words from the field that left, for the editor that took its words: it merges them
    /// onto what it typed since.
    Late,
    /// A takeover whose words late ones replaced after it went out: applied, a late write follows.
    Overtaken,
    /// Late words that newer ones replaced after they went out: applied, a late write follows.
    Followed,
    /// A lost brain's spoken words, for a field still empty at its source. They join the item
    /// only once the field didn't take them, so nothing that comes home meanwhile is spent with them.
    Fill,
}

/// The one write in flight to the slot's writer, outstanding until the editor answers it.
#[derive(Clone)]
struct Out {
    id: WriteId,
    generation: Gen,
    cond: Source,
    purpose: Purpose,
    /// What the field becomes if it applies.
    words: Content,
    /// What the field held before.
    prior: Content,
    /// A carry's item as it went out: only those words are spent with it.
    carried: Content,
    /// `words` hold some that were for the model on this computer, which the draft then holds too.
    local: bool,
    /// What brought back a fill's words.
    back: Back,
    /// The pictures lost with a fill's words, or with a carry's item as it went out.
    pictures: u32,
}

impl Out {
    /// Its words, still whose they were.
    fn home(self) -> Draft {
        Draft {
            words: self.words,
            local: self.local,
        }
    }
}

/// A permit out for this slot: no other send may start until Link takes or refuses it.
#[derive(Clone)]
struct Reserved {
    id: u64,
    pair: u64,
    /// The pressing field's; a canned press has none.
    source: Option<Source>,
    kind: Kind,
    field: Field,
    /// The pressing field's words, when it left at exactly the pressed source, with the
    /// generation the leave left the slot at: they refill the field only while it stands.
    left: Option<(Draft, Gen)>,
    /// What the field would send changed since the press, so its permit may not be spent.
    recalled: bool,
    /// Its words are the local model's if they come home: it may read them, or they were its own.
    local: bool,
    /// Its words were for the model on this computer when it was pressed. They leave with the
    /// permit, so nothing the field does later changes whose they are.
    bound: bool,
    /// The cloud model the person had sent those words on to.
    agreed: Option<ScreenRecipient>,
}

#[derive(Clone)]
pub(super) struct Slot {
    pub(super) key: SlotKey,
    pub(super) generation: Gen,
    /// The most edits an event at `generation` has counted; an event with fewer is older.
    seen: u32,
    pub(super) writer: Option<EditorId>,
    /// Editors whose entry waits for the writer's final snapshot, newest last; read-only.
    pub(super) waiting: Vec<EditorId>,
    pub(super) parked: Content,
    pub(super) unsent: Option<Unsent>,
    out: Option<Out>,
    reserved: Option<Reserved>,
    /// Sent words still in the field: the generation and edit count a declined clear left it at.
    sent_in_field: Option<(Gen, u32)>,
    /// The words the writer's last clear took were the local model's. Until it leaves: a field that
    /// never showed that clear can still bring them back.
    cleared_local: bool,
    /// The last writer's source, generation and local mark, and when its newest late words were
    /// typed. An erase by the new writer does not change whose words the old field still holds.
    last_leave: Option<(Source, Gen, bool, Typed)>,
    /// What brought the draft back, and the generation its words became the draft at: an edited or
    /// replaced draft stands at another one or counts edits. Last, whether a picture was lost with it.
    pub(super) given_back: Option<(Gen, Back, bool)>,
    /// The draft, parked or in the field, holds words that were for the model on this computer.
    /// Edits keep it so; an emptied field ends it.
    pub(super) local: bool,
    /// What the person was told of that, for the cloud model a press would send them to.
    pub(super) reminded: Option<Reminded>,
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot")
            .field("key", &self.key)
            .field("generation", &self.generation)
            .field("writer", &self.writer)
            .field("waiting", &self.waiting)
            .field("parked_len", &self.parked.len())
            .field(
                "unsent",
                &self
                    .unsent
                    .as_ref()
                    .map(|item| (item.why, item.words.len())),
            )
            .field(
                "out",
                &self
                    .out
                    .as_ref()
                    .map(|out| (out.id, out.generation, out.purpose, out.words.len())),
            )
            .field("reserved", &self.reserved.as_ref().map(|r| r.id))
            .field("sent_in_field", &self.sent_in_field)
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

impl Slot {
    pub(super) fn new(key: SlotKey, generation: Gen) -> Self {
        Self {
            key,
            generation,
            seen: 0,
            writer: None,
            waiting: Vec::new(),
            parked: Content::default(),
            unsent: None,
            out: None,
            reserved: None,
            sent_in_field: None,
            cleared_local: false,
            last_leave: None,
            given_back: None,
            local: false,
            reminded: None,
        }
    }

    /// The takeover write: unconditional, since the editor taking it is still read-only. Its words
    /// stay owed to the slot until the editor applies it, so a leave before then parks them.
    pub(super) fn take(&mut self, editor: EditorId, id: WriteId) -> Write {
        self.writer = Some(editor);
        let words = mem::take(&mut self.parked);
        self.out = Some(Out {
            id,
            generation: self.generation,
            cond: Source {
                editor,
                basis: self.generation,
                edits: 0,
            },
            purpose: Purpose::Take,
            words: words.clone(),
            prior: Content::default(),
            carried: Content::default(),
            local: false,
            back: Back::Hold,
            pictures: 0,
        });
        Write {
            id,
            editor,
            generation: self.generation,
            if_at: None,
            words,
            late: None,
        }
    }

    /// Whether `source` is the writer's, at the generation it last answered for, and no older
    /// than an event already counted there. Nothing is current while a write is in flight.
    pub(super) fn current(&mut self, source: Source) -> bool {
        let current = self.writer == Some(source.editor)
            && self.out.is_none()
            && source.basis == self.generation
            && source.edits >= self.seen;
        if current {
            self.seen = source.edits;
            if self
                .sent_in_field
                .is_some_and(|(_, edits)| source.edits > edits)
            {
                self.sent_in_field = None;
            }
        }
        current
    }

    /// Whether the write in flight carries the unsent item into a field.
    pub(super) fn carrying(&self) -> bool {
        (self.out.as_ref()).is_some_and(|out| out.purpose == Purpose::Carry)
    }

    /// The unsent item, once no write is still carrying it into a field.
    pub(super) fn held(&self) -> Option<Why> {
        self.unsent
            .as_ref()
            .filter(|_| !self.carrying())
            .map(|item| item.why)
    }

    /// What brought the draft back, while it is those words, untouched as far as custody has heard.
    /// With it, whether a hold's picture was lost with them.
    pub(super) fn given_back(&self) -> Option<(Back, bool)> {
        let (at, back, pictured) = self.given_back?;
        (at == self.generation && self.seen == 0).then_some((back, pictured))
    }

    /// The chat's history is gone, so nothing there says whether words that came back were delivered.
    pub(super) fn history_cleared(&mut self) {
        self.given_back = (self.given_back).filter(|(_, back, _)| *back != Back::Unknown);
    }

    /// The brain's reason for turning down the unsent item.
    pub(super) fn held_for(&self) -> Option<ErrorKey> {
        match self.unsent.as_ref()?.back? {
            Back::Turn(reason) => reason,
            Back::Hold | Back::Restored | Back::Unknown => None,
        }
    }

    /// The brain turned down the words that just came home: they are the item, also while a write
    /// carries it into the field, a fill on its way there, or else the draft. An item some of whose words
    /// may be delivered goes on saying so.
    pub(super) fn turned_down(&mut self, reason: Option<ErrorKey>) {
        let back = Back::Turn(reason);
        match (&mut self.unsent, &mut self.out) {
            (Some(item), _) if item.back == Some(Back::Unknown) => {}
            (Some(item), _) => item.back = Some(back),
            (None, Some(out)) if out.purpose == Purpose::Fill => out.back = back,
            (None, _) => self.given_back = Some((self.generation, back, false)),
        }
    }

    /// Whether words that come home now would wait with others that already say what became of them: the
    /// item, or a fill, which joins it if its field doesn't take it.
    pub(super) fn joins(&self) -> bool {
        self.unsent.is_some() || (self.out.as_ref()).is_some_and(|out| out.purpose == Purpose::Fill)
    }

    /// The hold whose words just came home had a picture, which didn't: it is told of wherever
    /// [`Self::turned_down`] would keep a reason.
    pub(super) fn picture_lost(&mut self) {
        match (&mut self.unsent, &mut self.out) {
            (Some(item), _) => item.pictures += 1,
            (None, Some(out)) if out.purpose == Purpose::Fill => out.pictures += 1,
            (None, _) => {
                if let Some((_, _, pictured)) = &mut self.given_back {
                    *pictured = true;
                }
            }
        }
    }

    /// Whether the unsent item holds words of a hold whose picture didn't come back.
    pub(super) fn held_pictured(&self) -> bool {
        self.unsent.as_ref().is_some_and(|item| item.pictures > 0)
    }

    /// No editor, draft, item or permit: nothing of the slot's would be lost if it stopped showing.
    pub(super) fn idle(&self) -> bool {
        // An editor waits only behind a writer, so no writer means none waits.
        self.writer.is_none()
            && self.parked.is_empty()
            && self.unsent.is_none()
            && self.reserved.is_none()
    }

    /// The field still holds words already sent, untouched since its clear was declined.
    pub(super) fn holds_sent(&self, source: Source) -> bool {
        self.sent_in_field == Some((source.basis, source.edits))
    }

    fn adopt(&mut self, generation: Gen) {
        if generation != self.generation {
            self.sent_in_field = None;
        }
        self.generation = generation;
        self.seen = 0;
    }

    /// The writer answered write `id`. An applied withdrawn write is answered with a resync.
    pub(super) fn answered(
        &mut self,
        id: WriteId,
        answer: Answer,
        fresh: impl FnOnce() -> (WriteId, Gen),
    ) -> Option<Write> {
        let out = self.out.take_if(|out| out.id == id)?;
        match answer {
            Answer::Applied(source) if source.basis == out.generation => {
                self.adopt(out.generation);
                self.seen = source.edits;
                if out.local {
                    self.mark_local();
                }
                match out.purpose {
                    Purpose::Carry => self.spent_carry(&out),
                    Purpose::Withdrawn => {
                        let (id, generation) = fresh();
                        return Some(self.offer(
                            id,
                            generation,
                            source,
                            Purpose::Resync,
                            out.prior,
                            out.words,
                        ));
                    }
                    Purpose::Overtaken | Purpose::Followed => {
                        let (id, generation) = fresh();
                        self.late_at(generation);
                        let words = out.words;
                        return Some(self.offer(
                            id,
                            generation,
                            source,
                            Purpose::Late,
                            words,
                            out.prior,
                        ));
                    }
                    Purpose::Fill => {
                        self.given_back = Some((self.generation, out.back, out.pictures > 0));
                    }
                    // What was sent left the field, so whose it was went with it.
                    Purpose::Clear => {
                        self.cleared_local = self.local;
                        self.unmark_local();
                    }
                    Purpose::Resync if out.words.is_empty() => self.unmark_local(),
                    Purpose::Take | Purpose::Resync | Purpose::Late => {}
                }
            }
            Answer::Applied(source) | Answer::Declined(source) | Answer::Conflict(source) => {
                // A takeover stays in flight until applied, so the editor's leave parks its words.
                if matches!(out.purpose, Purpose::Take | Purpose::Overtaken) {
                    self.out = Some(out);
                    return None;
                }
                let purpose = out.purpose;
                if purpose == Purpose::Fill {
                    self.keep_fill(out);
                } else if matches!(answer, Answer::Conflict(_))
                    && matches!(purpose, Purpose::Late | Purpose::Followed)
                    && source.basis == self.generation
                {
                    self.keep(Why::NotSent, out.home());
                }
                if source.basis == self.generation {
                    self.seen = self.seen.max(source.edits);
                    if purpose == Purpose::Clear {
                        // shortcut: this blocks only an immediate resend; the field still shows the
                        // sent words, so a resend after an edit repeats them, and a field emptied
                        // before it declined still counts as holding them until one more key. The
                        // box declines only for an edit inside or before the sent words.
                        self.sent_in_field = Some((source.basis, source.edits));
                    }
                }
            }
        }
        None
    }

    /// The writer, or a waiting editor, stops. A writer's final snapshot is always kept: parked,
    /// or, at exactly the source a write in flight was made for, replaced by what that write
    /// makes, or, at exactly a permit's source, held for that permit. Returns the takeover for the
    /// newest waiting editor.
    pub(super) fn leave(
        &mut self,
        source: Source,
        words: Content,
        mut fresh: impl FnMut() -> (WriteId, Gen),
    ) -> Option<Write> {
        if let Some(at) = self.waiting.iter().position(|&e| e == source.editor) {
            self.waiting.remove(at);
            return None;
        }
        if self.writer != Some(source.editor) {
            return None;
        }
        self.writer = None;
        let mut sent = self.holds_sent(source);
        let mut at = source;
        let mut left = None;
        // Whether the draft is the field's own snapshot, which a late edit may still type past.
        let mut own = false;
        let words = match self.out.take() {
            // Answers come before a leave, so an unanswered takeover never reached the field.
            Some(out) if matches!(out.purpose, Purpose::Take | Purpose::Overtaken) => {
                sent |= self.sent_in_field.is_some();
                // A field that never had the takeover hands back nothing, so the draft is unchanged.
                if words.is_empty() {
                    at = Source {
                        basis: out.generation,
                        edits: 0,
                        ..source
                    };
                }
                join(out.words, &words)
            }
            // A fill the field never took, and wouldn't have unless empty at its source: the
            // field keeps its own words and the spoken ones wait as the item.
            Some(out)
                if out.purpose == Purpose::Fill
                    && source.basis != out.generation
                    && !(source == out.cond && words.is_empty()) =>
            {
                self.keep_fill(out);
                own = true;
                words
            }
            Some(out) if source.basis == out.generation || source == out.cond => {
                let applied = source.basis == out.generation;
                if !applied {
                    at = Source {
                        basis: out.generation,
                        edits: 0,
                        ..source
                    };
                }
                if out.purpose == Purpose::Carry {
                    self.spent_carry(&out);
                }
                if out.purpose == Purpose::Fill {
                    self.given_back = Some((out.generation, out.back, out.pictures > 0));
                }
                if out.local {
                    self.mark_local();
                }
                self.generation = out.generation;
                match out.purpose {
                    Purpose::Withdrawn if source.edits == 0 && applied => out.prior,
                    _ if applied || out.purpose == Purpose::Withdrawn => {
                        own = true;
                        words
                    }
                    // Late words join typing only in the field; here they'd replace it.
                    Purpose::Late | Purpose::Followed if source.edits > 0 => {
                        own = true;
                        words
                    }
                    _ => out.words,
                }
            }
            out => {
                sent |= out.is_some_and(|out| out.purpose == Purpose::Clear);
                match &self.reserved {
                    Some(reserved)
                        if reserved.source == Some(source) && reserved.kind != Kind::Canned =>
                    {
                        left = Some(words);
                        self.given_back = None;
                        sent = false;
                        Content::default()
                    }
                    _ => {
                        own = true;
                        words
                    }
                }
            }
        };
        if at.edits > 0 || at.basis != self.generation {
            let (_, generation) = fresh();
            self.generation = generation;
        }
        if let (Some(words), Some(reserved)) = (left, &mut self.reserved) {
            let local = reserved.bound;
            reserved.left = Some((Draft { words, local }, self.generation));
        }
        self.seen = 0;
        self.park(words);
        self.sent_in_field = (sent && !self.parked.is_empty()).then_some((self.generation, 0));
        // shortcut: after a leave that parked a write's words or handed its own to a permit, the
        // field's text isn't the draft, so its late keys are lost; merge them if that bites.
        let local = std::mem::take(&mut self.cleared_local) || self.local;
        self.last_leave = own.then_some((source, self.generation, local, Typed::Before));
        let next = self.waiting.pop()?;
        let (id, _) = fresh();
        Some(self.take(next, id))
    }

    /// `words` are the draft while no editor writes; nothing is no one's.
    fn park(&mut self, words: Content) {
        if words.is_empty() {
            self.unmark_local();
        }
        self.parked = words;
    }

    /// Whether `editor` was the last writer to leave.
    pub(super) fn left_by(&self, editor: EditorId) -> bool {
        self.last_leave
            .is_some_and(|(left, ..)| left.editor == editor)
    }

    /// The whole field of the writer that left, edited after its leave. Taken only after a leave
    /// that parked that field's own snapshot, from its source with more edits than any taken, while
    /// the slot stands where the leave left it, or where the late write out takes it: as the parked
    /// words, or for the editor that took them, which merges them onto what it typed since, after
    /// the late write out if one is and not while a press waits to send. Anything else changes
    /// nothing.
    pub(super) fn late(
        &mut self,
        source: Source,
        words: Content,
        typed: Typed,
        fresh: impl FnOnce() -> (WriteId, Gen),
    ) -> Option<Write> {
        let (left, at, local, _) = self.last_leave?;
        let standing = match &self.out {
            Some(out) if matches!(out.purpose, Purpose::Late | Purpose::Followed) => out.generation,
            _ => self.generation,
        };
        if source.edits <= left.edits || at != standing {
            return None;
        }
        self.last_leave = Some((source, at, local, typed));
        match (self.writer, self.out.as_mut()) {
            (None, None) => {
                let (_, generation) = fresh();
                self.late_at(generation);
                if local {
                    self.mark_local();
                }
                self.park(words);
                self.adopt(generation);
                None
            }
            (Some(_), Some(out)) if matches!(out.purpose, Purpose::Take | Purpose::Overtaken) => {
                out.purpose = Purpose::Overtaken;
                out.words = words;
                if local {
                    self.mark_local();
                }
                None
            }
            (Some(_), Some(out)) if matches!(out.purpose, Purpose::Late | Purpose::Followed) => {
                out.purpose = Purpose::Followed;
                out.words = words;
                None
            }
            // The words a press sends were typed before these: merged in, they'd come back.
            (Some(editor), None) if self.reserved.is_none() => {
                let (id, generation) = fresh();
                self.late_at(generation);
                let cond = Source {
                    editor,
                    basis: self.generation,
                    edits: 0,
                };
                Some(self.offer(
                    id,
                    generation,
                    cond,
                    Purpose::Late,
                    words,
                    Content::default(),
                ))
            }
            // shortcut: keys typed while another write is out or a press waits are lost; queue
            // them if that bites.
            _ => None,
        }
    }

    /// Late words wait on `generation` now: taken there, they let the next late edit in too.
    fn late_at(&mut self, generation: Gen) {
        if let Some((_, at, ..)) = &mut self.last_leave {
            *at = generation;
        }
    }

    /// Reserves the slot for a permit made at `source`.
    pub(super) fn reserve(
        &mut self,
        id: u64,
        pair: u64,
        source: Option<Source>,
        kind: Kind,
        field: Field,
        to: &Reader,
    ) {
        self.reserved = Some(Reserved {
            id,
            pair,
            source,
            kind,
            field,
            left: None,
            recalled: false,
            local: to.may_be_local(),
            bound: self.local && kind != Kind::Canned,
            agreed: self.agreed(),
        });
    }

    /// Who may have the permit's words while `to` is the reader; `None` when they may not go.
    /// Sent on to a cloud model, they're still the local one's if they come home.
    pub(super) fn goes(&mut self, to: &Reader) -> Option<Audience> {
        let Some(reserved) = &mut self.reserved else {
            return Some(Audience::of(to));
        };
        let audience = match to {
            Reader::Cloud(to) if reserved.bound => {
                Audience::SentOn(reserved.agreed.clone().filter(|agreed| agreed == to)?)
            }
            Reader::Unknown { .. } if reserved.bound => return None,
            _ => Audience::of(to),
        };
        reserved.local = reserved.bound || to.may_be_local();
        Some(audience)
    }

    /// Whether what the permit sends is the local model's if it comes home.
    pub(super) fn sends_local(&self) -> bool {
        self.reserved.as_ref().is_some_and(|r| r.local)
    }

    pub(super) fn reserved(&self) -> Option<u64> {
        self.reserved.as_ref().map(|r| r.id)
    }

    /// Recalls the permit of a press made from a field; a canned press has its own words.
    pub(super) fn recall(&mut self) {
        if let Some(reserved) = self.reserved.as_mut().filter(|r| r.source.is_some()) {
            reserved.recalled = true;
        }
    }

    pub(super) fn recalled(&self, permit: u64) -> bool {
        (self.reserved.as_ref()).is_some_and(|r| r.id == permit && r.recalled)
    }

    /// The pair of the permit that reserves the slot.
    pub(super) fn reserved_pair(&self) -> Option<u64> {
        self.reserved.as_ref().map(|r| r.pair)
    }

    /// Whether a permit on `pair` reserves the slot, and if so whether it holds a left field's
    /// words, the field that pressed and what it sends.
    pub(super) fn reserved_on(&self, pair: u64) -> Option<(bool, Field, Kind)> {
        self.reserved
            .as_ref()
            .filter(|r| r.pair == pair)
            .map(|r| (r.left.is_some(), r.field, r.kind))
    }

    /// Whether a permit for an attached image on `pair` reserves the slot.
    pub(super) fn sends_image(&self, pair: u64) -> bool {
        (self.reserved.as_ref()).is_some_and(|r| r.pair == pair && r.kind == Kind::Attached)
    }

    /// Link took the permit's frame: spends the generation it was pressed at, returning the write
    /// that empties its field if it's still at the pressed source; the editor's answer tells. A
    /// field that can't get the clear is marked as holding sent words. Canned words were never
    /// the field's, so they spend nothing.
    pub(super) fn spend(&mut self, fresh: impl FnOnce() -> (WriteId, Gen)) -> (Option<Write>, Gen) {
        let Some(reserved) = self.reserved.take() else {
            return (None, self.generation);
        };
        if let Some((_, spent)) = reserved.left {
            return (None, spent);
        }
        let Some(source) = reserved.source.filter(|_| reserved.kind != Kind::Canned) else {
            return (None, self.generation);
        };
        self.given_back = None;
        self.unmark_local();
        // Until the field is emptied it still holds what was sent.
        self.local = reserved.local;
        let clearable = self.writer == Some(source.editor)
            && self.out.is_none()
            && source.basis == self.generation;
        if !clearable {
            self.sent_in_field = Some((self.generation, self.seen));
            return (None, self.generation);
        }
        let (id, generation) = fresh();
        let clear = self.offer(
            id,
            generation,
            source,
            Purpose::Clear,
            Content::default(),
            Content::default(),
        );
        (Some(clear), generation)
    }

    /// Link refused the permit's frame: the words stay, or come back if their field left.
    pub(super) fn release(&mut self, fresh: impl FnOnce() -> (WriteId, Gen)) -> Option<Write> {
        let (draft, spent) = self.reserved.take()?.left?;
        self.home(spent, Why::NotSent, draft, fresh)
    }

    fn offer(
        &mut self,
        id: WriteId,
        generation: Gen,
        cond: Source,
        purpose: Purpose,
        words: Content,
        prior: Content,
    ) -> Write {
        let write = Write {
            id,
            editor: cond.editor,
            generation,
            if_at: Some(cond),
            words: words.clone(),
            late: (self.last_leave)
                .filter(|_| purpose == Purpose::Late)
                .map(|(.., typed)| typed),
        };
        let carried = (self.unsent.as_ref())
            .filter(|_| purpose == Purpose::Carry)
            .map_or_default(|item| item.words.clone());
        let pictures = (self.unsent.as_ref())
            .filter(|_| purpose == Purpose::Carry)
            .map_or(0, |item| item.pictures);
        let local = match purpose {
            Purpose::Carry => self.unsent.as_ref().is_some_and(|i| i.local),
            Purpose::Late => self.last_leave.is_some_and(|(_, _, local, _)| local),
            _ => false,
        };
        self.out = Some(Out {
            id,
            generation,
            cond,
            purpose,
            words,
            prior,
            carried,
            local,
            back: Back::Hold,
            pictures,
        });
        write
    }

    /// A carry landed, or its field left where it would have: the item loses the words it carried
    /// and keeps any that joined it since. What turned them down goes with them.
    fn spent_carry(&mut self, out: &Out) {
        self.unsent = self.unsent.take().and_then(|item| {
            let Some(rest) = item.words.as_str().strip_prefix(out.carried.as_str()) else {
                return Some(item);
            };
            let pictured = out.pictures > 0;
            self.given_back = (item.back.or(pictured.then_some(Back::Restored)))
                .map(|back| (out.generation, back, pictured));
            let rest = rest.strip_prefix("\n\n").unwrap_or(rest);
            (!rest.is_empty()).then(|| Unsent {
                words: rest.into(),
                back: item.back.filter(|back| *back == Back::Unknown),
                // Never below zero: ending an item withdraws its carry, and one kept only gains.
                pictures: item.pictures - out.pictures,
                ..item
            })
        });
    }

    /// Words come home: into the field only at the untouched spent generation, else as the
    /// slot's one unsent item, which nothing evicts.
    pub(super) fn home(
        &mut self,
        spent: Gen,
        why: Why,
        draft: Draft,
        fresh: impl FnOnce() -> (WriteId, Gen),
    ) -> Option<Write> {
        let untouched = self.unsent.is_none()
            && self.out.is_none()
            && self.parked.is_empty()
            && self.sent_in_field.is_none()
            && self.generation == spent;
        if !untouched {
            self.keep(why, draft);
            return None;
        }
        let back = (why == Why::DeliveryUnknown).then_some(Back::Unknown);
        let Draft { words, local } = draft;
        let (id, generation) = fresh();
        let Some(editor) = self.writer else {
            if local {
                self.mark_local();
            }
            self.parked = words;
            self.adopt(generation);
            self.given_back = back.map(|back| (generation, back, false));
            return None;
        };
        let cond = Source {
            editor,
            basis: spent,
            edits: 0,
        };
        self.unsent = Some(Unsent {
            words: words.clone(),
            why,
            local,
            back,
            pictures: 0,
        });
        Some(self.offer(
            id,
            generation,
            cond,
            Purpose::Carry,
            words,
            Content::default(),
        ))
    }

    /// A lost brain's spoken words. Custody can't see the field, so they go into an idle draft or,
    /// through a fill its editor applies only to an empty field, into a quiet writer's; otherwise,
    /// and when the fill isn't taken, they join the slot's unsent item.
    pub(super) fn spoken(
        &mut self,
        draft: Draft,
        fresh: impl FnOnce() -> (WriteId, Gen),
    ) -> Option<Write> {
        let quiet = self.unsent.is_none()
            && self.out.is_none()
            && self.reserved.is_none()
            && self.sent_in_field.is_none();
        match self.writer.filter(|_| quiet) {
            Some(editor) => {
                let (id, generation) = fresh();
                let cond = Source {
                    editor,
                    basis: self.generation,
                    edits: self.seen,
                };
                let write = self.offer(
                    id,
                    generation,
                    cond,
                    Purpose::Fill,
                    draft.words,
                    Content::default(),
                );
                if let Some(out) = &mut self.out {
                    out.local = draft.local;
                }
                Some(write)
            }
            None if quiet && self.writer.is_none() && self.parked.is_empty() => {
                let (_, generation) = fresh();
                if draft.local {
                    self.mark_local();
                }
                self.parked = draft.words;
                self.adopt(generation);
                self.given_back = Some((generation, Back::Hold, false));
                None
            }
            None => {
                self.keep(Why::NotSent, draft);
                None
            }
        }
    }

    /// A fill's words, which the field didn't take, join the unsent item with what brought them back.
    fn keep_fill(&mut self, out: Out) {
        let (back, pictures) = (out.back, out.pictures);
        self.keep(Why::NotSent, out.home());
        if let Some(item) = &mut self.unsent {
            item.pictures += pictures;
            if let Back::Turn(_) = back {
                item.back.get_or_insert(back);
            }
        }
    }

    /// `draft` becomes the unsent item, after any it already holds. Once some of its words may be
    /// delivered, all of it says so.
    fn keep(&mut self, why: Why, draft: Draft) {
        let Draft { words, local } = draft;
        let unknown = [Some(why), self.unsent.as_ref().map(|item| item.why)]
            .contains(&Some(Why::DeliveryUnknown));
        let back = unknown.then_some(Back::Unknown);
        self.unsent = Some(match self.unsent.take() {
            Some(item) => Unsent {
                words: join(item.words, &words),
                why: if unknown {
                    Why::DeliveryUnknown
                } else {
                    item.why
                },
                local: item.local || local,
                back: back.or(item.back),
                pictures: item.pictures,
            },
            None => Unsent {
                words,
                why,
                local,
                back,
                pictures: 0,
            },
        });
    }

    /// Puts the unsent item first in the field, then a blank line, then `field`.
    pub(super) fn restore(
        &mut self,
        source: Source,
        field: &str,
        fresh: impl FnOnce() -> (WriteId, Gen),
    ) -> Option<Write> {
        if self.holds_sent(source) {
            return None;
        }
        let words = join(self.unsent.as_ref()?.words.clone(), field);
        let (id, generation) = fresh();
        Some(self.offer(id, generation, source, Purpose::Carry, words, field.into()))
    }

    /// A clear or erase: the item is gone, and a write carrying it, or spoken words, is undone if it
    /// lands.
    pub(super) fn drop_unsent(&mut self) {
        self.unsent = None;
        if let Some(out) =
            (self.out.as_mut()).filter(|out| matches!(out.purpose, Purpose::Carry | Purpose::Fill))
        {
            out.purpose = Purpose::Withdrawn;
        }
    }
}

/// The unsent words first, then a blank line, then what the field holds.
fn join(mut unsent: Content, field: &str) -> Content {
    if !field.is_empty() {
        unsent.push_str("\n\n");
        unsent.push_str(field);
    }
    unsent
}
