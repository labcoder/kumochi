//! Input custody: who holds the user's unsent words, which conversation they are for, and when a
//! press may send them. Plain state, no I/O; the pump keeps one beside `Runs`, which keeps a sent
//! turn's text. How it works: `docs/development/custody.md`.

use std::fmt;

use kumochi_protocol::message::{Content, ErrorKey, GestureId, RunId, ThreadId, WorkingTask};

use crate::presence::typing::Admission;
use crate::threads::chat::Connected;

mod claims;
#[cfg(test)]
mod order_tests;
mod reader;
mod slot;
mod spoken;
#[cfg(test)]
mod tests;

pub use reader::{Audience, Reader, Reminder};
pub use slot::{Back, End, Why};
use slot::{Claim, Draft, Slot};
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

impl Gen {
    /// An entering editor's, before its takeover is applied; never minted.
    const UNWRITTEN: Self = Self(0);
}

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

/// What a press sends: the field's words, those with the screen or an attached image, or a
/// button's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Pictured,
    Attached,
    Canned,
}

/// Why a press on a live editor sent nothing; its words stay in the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Offline,
    /// Nothing is connected that could answer.
    NoModel,
    Busy,
    /// The slot holds an unsent item; restore it first.
    Held,
    /// The field still holds words already sent, untouched since; an edit releases it.
    Sent,
    /// The press isn't what it was made as: its screen check or image went, or one came.
    Changed,
}

/// The facts a press reads but custody doesn't own, taken fresh at each decision.
#[derive(Clone, Debug)]
pub struct Facts<'a> {
    pub pair: Option<u64>,
    pub admission: Admission,
    pub main: Option<ThreadId>,
    /// The turn number a send would go as now.
    pub turn: u32,
    pub working: Option<WorkingTask>,
    pub needs_you: &'a [ThreadId],
    pub to: Reader,
    pub connected: Connected,
}

#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Pressed {
    Send(Permit),
    Asked(Offer),
    Waiting,
    Kept(Keep),
    /// The words were for the model on this computer, and this press would send them to a cloud
    /// one: they stay, and the box says so. A press made under that line sends them.
    Reminded(Reminder),
    /// The event came from an editor or generation that no longer holds the words.
    Stale,
}

/// Leave to send one frame, reserving its slot: no other send starts there until it goes back
/// through [`Custody::sent`] (Link took the frame) or [`Custody::unsent`] (Link refused it).
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub struct Permit {
    id: u64,
    kind: Kind,
    /// The field that pressed, whose words a refusal brings home.
    field: Field,
    pair: u64,
    target: Option<ThreadId>,
    replaces: Option<WorkingTask>,
}

impl Permit {
    /// Unique to the press it permits.
    pub fn id(&self) -> u64 {
        self.id
    }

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

/// A question shown before a send that would stop `working`. Its identity: a view carries it
/// back with the answer, so a stale answer can't settle a newer question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    id: u64,
    working: WorkingTask,
}

impl Offer {
    /// Unique to the question it offers.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn working(&self) -> WorkingTask {
        self.working
    }
}

/// Posted back by the editor behind its queued events, then decided as a fresh press.
#[derive(Debug, PartialEq, Eq)]
pub struct Ticket(u64);

/// One write to one editor's field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteId(u64);

/// When late words were typed, next to the keys of the editor that took the draft. It decides
/// which go first where both only added words at one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed {
    /// The field that left had the keyboard first.
    Before,
    /// Its host has opened again since it left.
    After,
}

/// Words for one editor's field. Without `if_at` the editor applies it; with it, only while its
/// field is still exactly at that source, or, for `late` words, typed on since: then it merges
/// them from the words of the write it applied there. Either way it answers
/// [`Custody::answered`] once, before any later event of its own.
#[derive(Clone, PartialEq, Eq)]
pub struct Write {
    pub id: WriteId,
    pub editor: EditorId,
    pub generation: Gen,
    pub if_at: Option<Source>,
    pub words: Content,
    /// The whole field of an editor that left, edited since (`Custody::late`).
    pub late: Option<Typed>,
}

impl fmt::Debug for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Write")
            .field("id", &self.id)
            .field("editor", &self.editor)
            .field("generation", &self.generation)
            .field("if_at", &self.if_at)
            .field("len", &self.words.len())
            .field("late", &self.late)
            .finish()
    }
}

#[must_use]
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sent {
    /// Empties the field that pressed, if it still holds what it pressed.
    pub clear: Option<Write>,
}

/// What an editor says of a write: it now stands at `Applied`'s source, or it kept its field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Applied(Source),
    Declined(Source),
    /// The editor still writes this draft, but cannot splice in the late words.
    Conflict(Source),
}

#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Entered {
    /// The takeover write. Until the editor applies it, `source` is what it leaves with.
    Took {
        write: Write,
        source: Source,
    },
    /// `writer` still writes this slot. The view asks it to hand over: it posts its `leave`, and
    /// re-enters if it stays mounted. The takeover follows that `leave`; until it is applied this
    /// editor is read-only, and `source` is what it leaves with.
    Deferred {
        writer: EditorId,
        source: Source,
    },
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
    /// [`Heard::Named`], read after its pair closed: whose receipt comes next, and no more. Its New
    /// draft stays New, since nothing else of that run is shown.
    NamedLate {
        pair: u64,
        turn: u32,
        run: RunId,
        thread: ThreadId,
    },
    /// `TurnKept`: the brain stored the run's turn, so its words are in the chat.
    Kept { pair: u64, run: RunId },
    /// `TurnKept` without it: the brain didn't store the run's turn. Its words wait for the failure that
    /// goes with it, which may say why.
    Unkept { pair: u64, run: RunId },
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

impl Heard {
    /// What this still says once its pair closed: a name promotes nothing, the rest settles as before.
    #[must_use]
    pub fn late(self) -> Self {
        match self {
            Self::Named {
                pair,
                turn,
                run,
                thread,
            } => Self::NamedLate {
                pair,
                turn,
                run,
                thread,
            },
            heard => heard,
        }
    }
}

#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    Resume(Ticket),
    /// A slot was rekeyed: a New draft named as its task, or a task rolled back to its New draft.
    Moved {
        from: SlotKey,
        to: SlotKey,
    },
    /// Words came back to `slot`: into the field, through `write` or the parked draft, or as its
    /// unsent item.
    Home {
        slot: SlotKey,
        why: Why,
        write: Option<Write>,
        /// The field that sent them, which says they came back.
        from: Field,
        kind: Kind,
    },
    /// A hold's words came back to `slot`: into its draft, through the fill `write`, or as its
    /// unsent item.
    Spoken {
        slot: SlotKey,
        why: Why,
        write: Option<Write>,
        /// The hold asked for a picture, which didn't come back.
        pictured: bool,
    },
}

/// What the user ends. Esc and Stop keep a sent turn's words until the brain says whether it kept
/// them; the rest drop them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Veto {
    Stop,
    /// The box's Stop: only what it was pressed for on `pair`, the claims of turns through
    /// `through` and the hold `hold`. The waiting intent is left to [`Custody::withdraw_of`].
    StopFor {
        pair: u64,
        through: u32,
        hold: Option<GestureId>,
    },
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

/// The one pending intent: a send that waits for its pair, or one that asks first. A canned
/// press has no field, so no source.
#[derive(Clone, Copy, Debug)]
struct Intent {
    id: u64,
    slot: SlotKey,
    source: Option<Source>,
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
    /// An unkept end proved the thread was never made; it rolls back once no claim addresses it.
    unstored: bool,
}

/// Every id and generation custody hands out, counted up together so they never repeat.
#[derive(Clone, Copy, Debug, Default)]
struct Mint(u64);

impl Mint {
    fn next(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }

    fn write(&mut self) -> (WriteId, Gen) {
        (WriteId(self.next()), Gen(self.next()))
    }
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
    next: Mint,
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
        self.next.next()
    }

    /// A key for a new-task draft; its slot is made when an editor enters it.
    pub fn new_draft(&mut self) -> SlotKey {
        SlotKey::New(NewId(self.mint()))
    }

    pub fn pane(&self) -> Pane {
        Pane(self.pane)
    }

    /// The unsent item `slot` holds, once no write is still carrying it into a field.
    pub fn held(&self, slot: SlotKey) -> Option<Why> {
        self.slot(slot)?.held()
    }

    /// Whether a write is on its way to `slot`'s field with words that came home.
    pub fn carrying(&self, slot: SlotKey) -> bool {
        self.slot(slot).is_some_and(Slot::carrying)
    }

    /// What brought `slot`'s draft back is no news: the person ended that send. The draft stays.
    pub fn end_given_back(&mut self, slot: SlotKey) {
        if let Some(slot) = self.slot_mut(slot) {
            slot.given_back = None;
        }
    }

    /// What brought `slot`'s draft back, while it is those words, unsent and untouched as far as
    /// custody has heard: a field reports its edits only as it presses, answers or leaves.
    pub fn given_back(&self, slot: SlotKey) -> Option<Back> {
        Some(self.slot(slot)?.given_back()?.0)
    }

    /// Whether a hold's picture was lost with the words [`Self::given_back`] speaks of.
    pub fn given_back_pictured(&self, slot: SlotKey) -> bool {
        (self.slot(slot).and_then(Slot::given_back)).is_some_and(|(_, pictured)| pictured)
    }

    /// The brain's reason for turning down the unsent item `slot` holds, if it gave one.
    pub fn held_for(&self, slot: SlotKey) -> Option<ErrorKey> {
        self.slot(slot)?.held_for()
    }

    /// Whether a hold's picture was lost with words of the unsent item `slot` holds.
    pub fn held_pictured(&self, slot: SlotKey) -> bool {
        self.slot(slot).is_some_and(Slot::held_pictured)
    }

    /// The brain turned down the words [`Self::heard`] just brought home to `slot`, for `reason`
    /// if it gave one.
    pub fn turned_down(&mut self, slot: SlotKey, reason: Option<ErrorKey>) {
        if let Some(slot) = self.slot_mut(slot) {
            slot.turned_down(reason);
        }
    }

    /// The hold whose words just came home to `slot` had a picture, which didn't come with them.
    pub fn picture_lost(&mut self, slot: SlotKey) {
        if let Some(slot) = self.slot_mut(slot) {
            slot.picture_lost();
        }
    }

    /// Whether `slot` holds nothing at all: no editor, draft, item, permit or sent turn.
    pub fn idle(&self, slot: SlotKey) -> bool {
        let holds = |c: &Claim| c.slot == slot && (c.over.is_none() || c.has_words());
        self.slot(slot).is_none_or(Slot::idle) && !self.claims.iter().any(holds)
    }

    /// The conversation `editor` is mounted on.
    pub fn slot_of(&self, editor: EditorId) -> Option<SlotKey> {
        (self.editors.iter().find(|m| m.editor == editor)).map(|m| m.slot)
    }

    /// Whether custody still has `slot`: a delete or an erase takes it.
    pub fn has(&self, slot: SlotKey) -> bool {
        self.slot(slot).is_some()
    }

    /// The conversation `permit` was pressed in, while its slot is held for it.
    pub fn slot_of_permit(&self, permit: &Permit) -> Option<SlotKey> {
        let mut slots = self.slots.iter();
        (slots.find(|slot| slot.reserved() == Some(permit.id))).map(|slot| slot.key)
    }

    /// The conversation box presses go to.
    pub fn box_slot(&self) -> Option<SlotKey> {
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

    /// A slot and the mint its writes take ids and generations from.
    fn minting(&mut self, key: SlotKey) -> Option<(&mut Slot, &mut Mint)> {
        let mint = &mut self.next;
        self.slots
            .iter_mut()
            .find(|slot| slot.key == key)
            .map(|slot| (slot, mint))
    }

    fn close_pending(&mut self, ends: impl Fn(&Intent) -> bool) {
        self.pending = self.pending.filter(|intent| !ends(intent));
    }

    /// Where box presses and holds go from now on. Touches no editor, offer, claim or draft; a
    /// hold for a slot no longer addressed is retired.
    pub fn intent(&mut self, shown: Shown) -> Retirement {
        if self.shown != shown {
            self.shown = shown;
            self.pane += 1;
        }
        let addressed = self.box_slot();
        self.retire(|hold| Some(hold.slot) != addressed)
    }

    /// `key`'s slot, made if it doesn't exist yet: by an editor's entry or a canned press.
    fn make(&mut self, key: SlotKey) {
        if self.slot(key).is_none() {
            let generation = Gen(self.mint());
            self.slots.push(Slot::new(key, generation));
        }
    }

    /// Mounts `editor` on `slot`, which the pump projected under `pane`. Another editor's pending action ends; its words come over at its `leave`.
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
        let ends = self
            .pending
            .and_then(|intent| intent.source)
            .is_some_and(|at| {
                Some(at.editor) == old
                    || self
                        .editors
                        .iter()
                        .any(|m| m.editor == at.editor && m.host == host)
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
        self.make(slot);
        let Some((slot, mint)) = self.minting(slot) else {
            return Entered::Stale;
        };
        let source = Source {
            editor,
            basis: Gen::UNWRITTEN,
            edits: 0,
        };
        if let Some(writer) = slot.writer {
            slot.waiting.push(editor);
            return Entered::Deferred { writer, source };
        }
        Entered::Took {
            write: slot.take(editor, mint.write().0),
            source,
        }
    }

    /// The editor hands back its field's final snapshot and stops writing. Returns the takeover
    /// for the newest editor whose entry waited on it. A late or unknown editor changes nothing.
    #[must_use]
    pub fn leave(&mut self, source: Source, words: Content) -> Option<Write> {
        let at = self
            .editors
            .iter()
            .position(|m| m.editor == source.editor)?;
        let key = self.editors.swap_remove(at).slot;
        self.close_pending(|intent| intent.source.is_some_and(|at| at.editor == source.editor));
        let (slot, mint) = self.minting(key)?;
        slot.leave(source, words, || mint.write())
    }

    /// The whole field of an editor that left, edited since its leave: it goes only to the draft
    /// that leave left (`Slot::late`), so never to another conversation's.
    #[must_use]
    pub fn late(&mut self, source: Source, words: Content, typed: Typed) -> Option<Write> {
        let key = self
            .slots
            .iter()
            .find(|slot| slot.left_by(source.editor))?
            .key;
        let (slot, mint) = self.minting(key)?;
        slot.late(source, words, typed, || mint.write())
    }

    /// The editor's answer to write `id`. An applied write that a veto withdrew is answered with
    /// a write that puts back what it replaced.
    #[must_use]
    pub fn answered(&mut self, id: WriteId, answer: Answer) -> Option<Write> {
        let (Answer::Applied(source) | Answer::Declined(source) | Answer::Conflict(source)) =
            answer;
        let key = self
            .editors
            .iter()
            .find(|m| m.editor == source.editor)?
            .slot;
        let (slot, mint) = self.minting(key)?;
        slot.answered(id, answer, || mint.write())
    }

    /// The mounted writer for `source`, if its generation is current.
    fn live(&mut self, source: Source) -> Option<Mounted> {
        let mounted = *self.editors.iter().find(|m| m.editor == source.editor)?;
        self.slot_mut(mounted.slot)?
            .current(source)
            .then_some(mounted)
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
        self.press_under(source, None, kind, facts)
    }

    /// A press made while the box showed `line`.
    pub fn press_under(
        &mut self,
        source: Source,
        line: Option<Reminder>,
        kind: Kind,
        facts: &Facts<'_>,
    ) -> Pressed {
        let mounted = self
            .editors
            .iter()
            .find(|m| m.editor == source.editor)
            .copied();
        match mounted {
            Some(mounted) if self.addressed(mounted, facts) && self.live(source).is_some() => {
                self.pending = None;
                if let (Some(line), Reader::Cloud(to)) = (line, &facts.to)
                    && let Some((slot, mint)) = self.minting(mounted.slot)
                {
                    slot.remind(to, Some(line), || mint.next());
                }
                self.decide(mounted.slot, Some(source), kind, facts, None)
            }
            _ => Pressed::Stale,
        }
    }

    /// Answers exactly the question `offer` asked, once, for a press that is `kind` now. An offer
    /// outlives a move of the intent.
    pub fn confirm(
        &mut self,
        source: Source,
        offer: &Offer,
        kind: Kind,
        facts: &Facts<'_>,
    ) -> Pressed {
        if self.live(source).is_none() {
            return Pressed::Stale;
        }
        self.answer(Some(source), offer, kind, facts)
    }

    pub fn decline(&mut self, source: Source, offer: &Offer) {
        self.close_pending(|intent| intent.id == offer.id && intent.source == Some(source));
    }

    /// A button's own words for `slot` (Carry on, a repeat), with no field: decided as a press
    /// wherever the user looks, since the pump checks the button's own visit. Its words never come
    /// home, so an unsent item or sent words in the slot's field don't hold it.
    pub fn press_canned(&mut self, slot: SlotKey, facts: &Facts<'_>) -> Pressed {
        self.pending = None;
        self.make(slot);
        self.decide(slot, None, Kind::Canned, facts, None)
    }

    /// Answers exactly the question a canned press's `offer` asked, once.
    pub fn confirm_canned(&mut self, offer: &Offer, facts: &Facts<'_>) -> Pressed {
        self.answer(None, offer, Kind::Canned, facts)
    }

    pub fn decline_canned(&mut self, offer: &Offer) {
        self.close_pending(|intent| intent.id == offer.id && intent.source.is_none());
    }

    /// A canned press that waited for its pair, decided again with today's facts once its
    /// `Resume` came.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a one-use token is taken so it can't be presented twice"
    )]
    pub fn resume_canned(&mut self, ticket: Ticket, facts: &Facts<'_>) -> Pressed {
        let Ticket(id) = ticket;
        let ours = |intent: &mut Intent| {
            intent.id == id && intent.source.is_none() && intent.asking.is_none()
        };
        match self.pending.take_if(ours) {
            Some(intent) => self.decide(intent.slot, None, Kind::Canned, facts, None),
            None => Pressed::Stale,
        }
    }

    fn answer(
        &mut self,
        source: Option<Source>,
        offer: &Offer,
        kind: Kind,
        facts: &Facts<'_>,
    ) -> Pressed {
        let asked = Some((facts.turn, offer.working));
        let stands = |intent: &mut Intent| {
            intent.id == offer.id
                && intent.source == source
                && Some(intent.pair) == facts.pair
                && intent.asking == asked
                && facts.working == Some(offer.working)
        };
        match self.pending.take_if(stands) {
            Some(intent) if intent.kind != kind => Pressed::Kept(Keep::Changed),
            Some(intent) => self.decide(intent.slot, source, kind, facts, asked.map(|a| a.1)),
            None => Pressed::Stale,
        }
    }

    /// The user took back a press waiting for its pair (Esc, a clear): it never resumes, and its
    /// words stay where they are. A question's intent waits for its own answer.
    pub fn withdraw(&mut self) {
        self.close_pending(|intent| intent.asking.is_none());
    }

    /// What `slot`'s field would send changed: a press of its words waiting or asking there ends
    /// unsent, and one already let go is [`Self::recalled`]. A canned press has its own words, so
    /// it stays.
    pub fn withdraw_slot(&mut self, slot: SlotKey) {
        self.close_pending(|intent| intent.slot == slot && intent.source.is_some());
        if let Some(slot) = self.slot_mut(slot) {
            slot.recall();
        }
    }

    /// Whether what `permit`'s field would send changed since its press. Whoever waits with it
    /// gives it back through [`Self::unsent`] instead of sending.
    pub fn recalled(&self, permit: &Permit) -> bool {
        self.slots.iter().any(|slot| slot.recalled(permit.id))
    }

    /// The pending intent, which a Stop pressed now takes back.
    pub fn waiting(&self) -> Option<u64> {
        self.pending.map(|intent| intent.id)
    }

    /// The pending intent `id` closes unsent, a question's too: a newer one stays.
    pub fn withdraw_of(&mut self, id: u64) {
        self.close_pending(|intent| intent.id == id);
    }

    /// A canned press waits for its pair: the one pending intent has no field and asks nothing.
    pub fn waits_canned(&self) -> bool {
        self.pending
            .is_some_and(|intent| intent.source.is_none() && intent.asking.is_none())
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
            intent.id == id && intent.source == Some(source) && intent.asking.is_none()
        };
        match self.pending.take_if(ours) {
            Some(intent) if intent.kind != kind => Pressed::Kept(Keep::Changed),
            Some(_) if self.addressed(mounted, facts) => {
                self.decide(mounted.slot, Some(source), kind, facts, None)
            }
            _ => Pressed::Stale,
        }
    }

    fn decide(
        &mut self,
        key: SlotKey,
        source: Option<Source>,
        kind: Kind,
        facts: &Facts<'_>,
        confirmed: Option<WorkingTask>,
    ) -> Pressed {
        let target = match key {
            SlotKey::Kumo => facts.main,
            SlotKey::Task(thread) => Some(thread),
            SlotKey::New(_) => None,
        };
        let Some(pair) = facts
            .pair
            .filter(|_| target.is_some() || key != SlotKey::Kumo)
        else {
            return Pressed::Kept(Keep::Offline);
        };
        if facts.connected == Connected::Nothing {
            return Pressed::Kept(Keep::NoModel);
        }
        let Some(slot) = self.slot(key) else {
            return Pressed::Stale;
        };
        // A canned press has its own words, so the field's unsent item or sent words don't hold it.
        if kind != Kind::Canned {
            if slot.unsent.is_some() {
                return Pressed::Kept(Keep::Held);
            }
            if source.is_some_and(|at| slot.holds_sent(at)) {
                return Pressed::Kept(Keep::Sent);
            }
            if let Some(pressed) = self.held_for_local(key, &facts.to) {
                return pressed;
            }
        }
        let Some(slot) = self.slot(key) else {
            return Pressed::Stale;
        };
        if slot.reserved().is_some()
            || (self.claims.iter()).any(|c| c.slot == key && c.run.is_none() && !c.stopped)
        {
            return Pressed::Kept(Keep::Busy);
        }
        // The brain holds one image a pair until its run takes it, and refuses a second.
        if kind == Kind::Attached
            && (self.slots.iter().any(|slot| slot.sends_image(pair))
                || (self.claims.iter()).any(|c| {
                    c.pair == pair && c.kind == Kind::Attached && c.run.is_none() && !c.stopped
                }))
        {
            return Pressed::Kept(Keep::Busy);
        }
        let field = source
            .and_then(|at| self.editors.iter().find(|m| m.editor == at.editor))
            .map_or(Field::Box, |m| m.field);
        let mut intent = Intent {
            id: self.mint(),
            slot: key,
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
                self.pressed_for(key, kind, &facts.to);
                self.pending = Some(intent);
                Pressed::Waiting
            }
            (Admission::Proceed, Some(working)) if confirmed != Some(working) => {
                intent.asking = Some((facts.turn, working));
                self.pressed_for(key, kind, &facts.to);
                self.pending = Some(intent);
                Pressed::Asked(Offer {
                    id: intent.id,
                    working,
                })
            }
            (Admission::Proceed, _) => {
                self.pressed_for(key, kind, &facts.to);
                if let Some(slot) = self.slot_mut(key) {
                    slot.reserve(intent.id, pair, source, kind, field, &facts.to);
                }
                Pressed::Send(Permit {
                    id: intent.id,
                    kind,
                    field,
                    pair,
                    target,
                    replaces: working,
                })
            }
        }
    }

    /// Link accepted the permit's frame as `turn` with `words`: the slot's generation is spent and
    /// the claim holds the words until its run answers, ends or is vetoed. The slot is found by
    /// the permit's reservation, so a rekey since the press doesn't lose it.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a one-use token is taken so it can't be presented twice"
    )]
    pub fn sent(&mut self, permit: Permit, turn: u32, words: Content) -> Sent {
        let mint = &mut self.next;
        let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| slot.reserved() == Some(permit.id))
        else {
            return Sent::default();
        };
        let key = slot.key;
        let local = slot.sends_local();
        let (clear, spent) = slot.spend(|| mint.write());
        self.claims.push(Claim {
            slot: key,
            pair: permit.pair,
            turn,
            target: permit.target,
            spent,
            kind: permit.kind,
            field: permit.field,
            run: None,
            stopped: false,
            sent: Draft { words, local },
            over: None,
            unkept: false,
            spoken: None,
        });
        Sent { clear }
    }

    /// Link refused the permit's frame: nothing is spent, and the slot may send again. Words whose
    /// field left meanwhile come back to the slot.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a one-use token is taken so it can't be presented twice"
    )]
    #[must_use]
    pub fn unsent(&mut self, permit: Permit) -> Option<Write> {
        let mint = &mut self.next;
        self.slots
            .iter_mut()
            .find(|slot| slot.reserved() == Some(permit.id))?
            .release(|| mint.write())
    }

    /// Puts the slot's unsent item first in the field, then a blank line, then `field`.
    #[must_use]
    pub fn restore(&mut self, source: Source, field: &str) -> Option<Write> {
        let mounted = self.live(source)?;
        let (slot, mint) = self.minting(mounted.slot)?;
        slot.restore(source, field, || mint.write())
    }

    /// The pair closes with a clear of `slot`, or an erase of every slot, unanswered: it may have
    /// happened, so the words sent from there and any unsent item go, and nothing brings them back.
    /// It may not have, so editors and drafts stay. Told before [`Self::lost`], which ends the rest.
    pub fn forget_sent(&mut self, slot: Option<SlotKey>) {
        let covers = |key| slot.is_none_or(|slot| slot == key);
        self.claims.retain(|c| !covers(c.slot));
        for slot in self.slots.iter_mut().filter(|slot| covers(slot.key)) {
            slot.drop_unsent();
        }
    }

    /// Ends the pending intent and hold a veto covers, with nothing they held, and its claims: a
    /// stopped one's words still come home if the brain never kept them.
    /// Returns the rollbacks that ending them settles, and the hold's retirement.
    pub fn veto(&mut self, veto: Veto) -> (Vec<Told>, Retirement) {
        let key = match veto {
            Veto::Stop => {
                self.stop(|_| true);
                self.pending = None;
                let mut told = Vec::new();
                self.settle(&mut told);
                return (told, self.retire(|_| true));
            }
            Veto::StopFor {
                pair,
                through,
                hold,
            } => {
                self.stop(|c| c.pair == pair && c.turn <= through);
                let mut told = Vec::new();
                self.settle(&mut told);
                let retired = hold.map_or(Retirement::NOTHING, |gesture| self.end(gesture, pair));
                return (told, retired);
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
                return (Vec::new(), retired);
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
                    slot.history_cleared();
                }
                SlotKey::Kumo
            }
        };
        self.close_pending(|intent| intent.slot == key);
        (Vec::new(), self.retire(|hold| hold.slot == key))
    }
}
