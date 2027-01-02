//! Bounded orders from small reachable seeds, checked after every step against an oracle that
//! shares no code with the reducer. Writes reach the view and its answers reach the pump as
//! separate steps, so either can interleave with presses, refusals, vetoes, unmounts and Link.
//!
//! The oracle: no typed word is lost, and none is held twice except where the design shows it
//! twice on purpose: sent words a field still shows until its clear lands, an item the field
//! took but whose answer hasn't arrived, and words a withdrawn write put back in a field. A press
//! is sent to the target its slot names and a refusal comes home to the slot the model expects,
//! after the model's own promotions and rollbacks. Once every blocker clears, a fresh press in
//! Kumo's box sends.
//!
//! The model has the user take sent words back out of a field before typing past them, so an
//! edit never resends them; what the reducer does there is a unit test's.

use kumochi_protocol::message::{Content, GestureId, RunId, ThreadId, WorkingTask};

use super::*;
use crate::presence::typing::Admission;
use crate::runs::RunTail;

const MAIN: ThreadId = ThreadId(1);
const A: ThreadId = ThreadId(10);
const ELSEWHERE: ThreadId = ThreadId(99);
const PANEL: Host = Host(1);
const CLOUD: Reader = Reader::Unknown { local: false };
const WORKING: WorkingTask = WorkingTask {
    thread: ELSEWHERE,
    run: RunId(900),
};

/// `First` is the seed's editor; `Latest` the newest one ready.
#[derive(Clone, Copy, Debug)]
enum Ed {
    First,
    Latest,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Type(Ed),
    Clear(Ed),
    Press(Ed),
    /// A pictured press: the permit waits for the screen check until Link takes or refuses it.
    Picture(Ed),
    Canned(Ed),
    /// A press that would stop another task, so it asks first.
    Ask(Ed),
    Confirm,
    /// Link takes, or refuses, the oldest waiting permit's frame.
    Take,
    Bounce,
    Leave(Ed),
    /// The newest field that left hears one more key before it goes read-only.
    Late,
    /// The newest editor whose takeover hasn't reached it unmounts.
    Unmount,
    Restore(Ed),
    Enter(SlotKey),
    /// A Needs-you card for task A on the overview.
    Card,
    /// The view gets the oldest write and applies or declines it.
    Deliver,
    /// The pump gets the oldest answer.
    Answer,
    Refuse,
    WrongRefuse,
    Name,
    /// The brain says it stored the oldest named turn.
    Keep,
    Reply,
    Fail(End),
    Show(Shown),
    Veto(Veto),
    Lose,
    /// A lost brain gives back a hold's words for Kumo's slot.
    Spoken,
}

#[derive(Clone, Debug)]
struct Editor {
    id: EditorId,
    slot: SlotKey,
    source: Source,
    field: Vec<u32>,
    /// The words of the write it applied last, which late words are merged from.
    took: Vec<u32>,
    mounted: bool,
    /// False while its entry waits for the writer's snapshot: the view keeps it read-only.
    ready: bool,
    /// Its field is untouched since a clear it declined, or since it took a slot whose parked
    /// words were already sent: a press there must not send them again.
    kept_sent: bool,
    /// Once it left: where its field stands, counting late keys, and what it still shows until it
    /// goes read-only.
    left: Option<(Source, Vec<u32>)>,
}

/// A sent turn as the test's own ledger keeps it.
#[derive(Clone, Debug)]
struct Entry {
    pair: u64,
    turn: u32,
    target: Option<ThreadId>,
    run: Option<RunId>,
    thread: Option<ThreadId>,
    /// Where its words come home, by the model's own promotions.
    home: SlotKey,
    words: Vec<u32>,
    canned: bool,
    /// Esc ended it: it holds up no press and names no New draft.
    stopped: bool,
}

/// A permit waiting for Link, kept as data since a permit is a one-use token.
#[derive(Clone, Debug)]
struct Waiting {
    id: u64,
    kind: Kind,
    pair: u64,
    target: Option<ThreadId>,
    editor: EditorId,
    source: Source,
    home: SlotKey,
    words: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
struct Provisional {
    new: SlotKey,
    thread: ThreadId,
    pair: u64,
    unstored: bool,
}

#[derive(Clone, Debug)]
struct Answered {
    id: WriteId,
    editor: EditorId,
    answer: Answer,
    /// Words an applied write put in a field that custody still holds until it hears this.
    landed: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
struct World {
    c: Custody,
    editors: Vec<Editor>,
    ledger: Vec<Entry>,
    disposed: Vec<u32>,
    /// Words the design shows twice for now, each with how many extra copies it may have.
    shown_twice: Vec<u32>,
    /// Words a veto dropped that a write already on its way may still put in a field.
    withdrawn: Vec<u32>,
    /// The fill custody has out, its editor and the spoken words only it holds until settled.
    fill: Option<(WriteId, EditorId, Vec<u32>)>,
    /// Every fill custody issued: the view applies one only to an empty field.
    fills: Vec<WriteId>,
    typed: u32,
    writes: Vec<Write>,
    /// The ids of every clear custody issued.
    clears: Vec<WriteId>,
    /// Slots whose parked words were already sent.
    sent_parked: Vec<SlotKey>,
    answers: Vec<Answered>,
    waiting: Vec<Waiting>,
    offer: Option<(u64, EditorId)>,
    keys: Vec<SlotKey>,
    provisional: Vec<Provisional>,
    pair: u64,
    turn: u32,
    run: u64,
    next_editor: u64,
}

fn text(words: &[u32]) -> Content {
    let words: Vec<String> = words.iter().map(|word| format!("w{word}")).collect();
    words.join(" ").into()
}

fn parse(words: &str) -> Vec<u32> {
    words
        .split_whitespace()
        .map(|word| word[1..].parse().expect("a test word"))
        .collect()
}

fn expected_target(slot: SlotKey) -> Option<ThreadId> {
    match slot {
        SlotKey::Kumo => Some(MAIN),
        SlotKey::Task(thread) => Some(thread),
        SlotKey::New(_) => None,
    }
}

fn moved(mut key: SlotKey, moves: &[(SlotKey, SlotKey)]) -> SlotKey {
    for &(from, to) in moves {
        if key == from {
            key = to;
        }
    }
    key
}

impl World {
    fn new() -> Self {
        Self {
            pair: 1,
            ..Self::default()
        }
    }

    fn facts(&self, working: Option<WorkingTask>) -> Facts<'static> {
        Facts {
            pair: Some(self.pair),
            admission: Admission::Proceed,
            main: Some(MAIN),
            turn: self.turn + 1,
            working,
            needs_you: &[A],
            to: CLOUD,
            connected: Connected::Something,
        }
    }

    fn editor(&self, which: Ed) -> Option<usize> {
        let usable = |editor: &Editor| editor.mounted && editor.ready;
        match which {
            Ed::First => self.editors.first().filter(|e| usable(e)).map(|_| 0),
            Ed::Latest => self.editors.iter().rposition(usable),
        }
    }

    fn index(&self, id: EditorId) -> Option<usize> {
        self.editors.iter().position(|e| e.id == id && e.mounted)
    }

    /// The pump hears every answer the view posted before the view's next event.
    fn flush(&mut self) {
        while !self.answers.is_empty() {
            self.answer();
        }
    }

    fn answer(&mut self) {
        let answered = self.answers.remove(0);
        self.fill.take_if(|(id, ..)| *id == answered.id);
        if let Some(write) = self.c.answered(answered.id, answered.answer) {
            self.writes.push(write);
        }
        // Custody lets go of its copy; a word the user already took out of the field is gone.
        for word in answered.landed {
            if let Some(at) = self.shown_twice.iter().position(|&w| w == word) {
                self.shown_twice.remove(at);
            } else {
                self.disposed.push(word);
            }
        }
    }

    fn deliver(&mut self) {
        if self.writes.is_empty() {
            return;
        }
        let write = self.writes.remove(0);
        let Some(i) = self.index(write.editor) else {
            return;
        };
        let clear = self.clears.contains(&write.id);
        let fill = (self.fill.as_ref())
            .filter(|(id, ..)| *id == write.id)
            .map(|(.., words)| words.clone());
        let slot = self.editors[i].slot;
        let took_sent = write.if_at.is_none() && self.unpark_sent(slot);
        let (_, item) = self.slot_words(slot);
        let editor = &mut self.editors[i];
        // A fill lands only on an empty field.
        let refused = self.fills.contains(&write.id) && !editor.field.is_empty();
        // Late words join a field typed on since the write they name, as the box merges them.
        let late = write.late.is_some()
            && write.if_at.is_some_and(|at| {
                at.editor == editor.id && at.basis == editor.source.basis && editor.ready
            });
        if refused || !late && write.if_at.is_some_and(|at| at != editor.source) {
            editor.kept_sent |= clear;
            self.answers.push(Answered {
                id: write.id,
                editor: write.editor,
                answer: Answer::Declined(editor.source),
                landed: Vec::new(),
            });
            return;
        }
        let words = parse(&write.words);
        let joined: Vec<u32> = (words.iter().copied())
            .filter(|w| late && !editor.took.contains(w) && !editor.field.contains(w))
            .collect();
        let field = if late {
            editor.field.iter().copied().chain(joined.clone()).collect()
        } else {
            words.clone()
        };
        let old = std::mem::replace(&mut editor.field, field);
        editor.kept_sent = took_sent;
        editor.ready = true;
        editor.source = Source {
            editor: editor.id,
            basis: write.generation,
            edits: u32::from(editor.field != words),
        };
        editor.took = words;
        let landed: Vec<u32> = editor
            .field
            .iter()
            .copied()
            .filter(|w| item.contains(w) || fill.as_ref().is_some_and(|f| f.contains(w)))
            .collect();
        let source = editor.source;
        // A write replaces the field: what it held and the write doesn't bring back is gone.
        for word in old {
            if self.editors[i].field.contains(&word) || self.withdrawn.contains(&word) {
                continue;
            }
            let at = self.shown_twice.iter().position(|&w| w == word);
            let at =
                at.unwrap_or_else(|| panic!("a write overwrote word {word}, held nowhere else"));
            self.shown_twice.remove(at);
        }
        self.shown_twice.extend(&landed);
        // A late key that joined a field may no longer go missing.
        self.disposed.retain(|w| !joined.contains(w));
        self.withdrawn.retain(|w| !joined.contains(w));
        self.answers.push(Answered {
            id: write.id,
            editor: write.editor,
            answer: Answer::Applied(source),
            landed,
        });
    }

    /// Editor `i` unmounts and posts its leave; writes still on their way to it are dropped.
    fn leave(&mut self, i: usize) {
        self.flush();
        let editor = self.editors[i].clone();
        let source = editor.source;
        // Custody settles its fill at the leave: parked, or the item.
        self.fill.take_if(|(_, to, _)| *to == editor.id);
        let clear_missed = self.writes.iter().any(|w| {
            w.editor == editor.id && self.clears.contains(&w.id) && w.if_at != Some(source)
        });
        let permit_holds = self
            .waiting
            .iter()
            .any(|w| w.source == source && w.kind != Kind::Canned);
        // An editor whose takeover never reached it leaves the slot's parked words as they were.
        if editor.ready {
            self.sent_parked.retain(|&k| k != editor.slot);
            if !editor.field.is_empty() && (editor.kept_sent || clear_missed) && !permit_holds {
                self.sent_parked.push(editor.slot);
            }
        }
        self.editors[i].mounted = false;
        self.writes
            .retain(|w| w.editor != editor.id || w.if_at.is_some());
        let field = std::mem::take(&mut self.editors[i].field);
        self.editors[i].left = Some((source, field.clone()));
        self.writes.extend(self.c.leave(source, text(&field)));
    }

    fn unpark_sent(&mut self, slot: SlotKey) -> bool {
        let parked = self.sent_parked.contains(&slot);
        self.sent_parked.retain(|&k| k != slot);
        parked
    }

    /// Words custody or the ledger holds apart from any field.
    fn elsewhere(&self) -> Vec<u32> {
        let mut words: Vec<u32> = self.ledger.iter().flat_map(|e| e.words.clone()).collect();
        for slot in &self.c.slots {
            words.extend(slot.unsent.iter().flat_map(|item| parse(&item.words)));
        }
        words
    }

    /// Copies a field lost by being replaced: legal only for words held elsewhere too.
    fn drop_copies(&mut self, gone: &[u32]) {
        for &word in gone {
            if let Some(at) = self.shown_twice.iter().position(|&w| w == word) {
                self.shown_twice.remove(at);
            } else if !self.withdrawn.contains(&word) {
                self.disposed.push(word);
            }
        }
    }

    fn dispose(&mut self, ends: impl Fn(&Entry) -> bool) {
        let (gone, kept) = std::mem::take(&mut self.ledger).into_iter().partition(ends);
        self.ledger = kept;
        for entry in gone {
            self.disposed.extend(entry.words);
        }
    }

    fn slot_words(&self, key: SlotKey) -> (Vec<u32>, Vec<u32>) {
        self.c.slot(key).map_or((Vec::new(), Vec::new()), |slot| {
            (
                parse(&slot.parked),
                slot.unsent
                    .iter()
                    .flat_map(|item| parse(&item.words))
                    .collect(),
            )
        })
    }

    /// Takeover writes on their way to editors a veto forgets: their words go with the veto.
    fn drop_writes(&mut self, ends: impl Fn(&Editor) -> bool) {
        let ids: Vec<EditorId> = self
            .editors
            .iter()
            .filter(|e| e.mounted && ends(e))
            .map(|e| e.id)
            .collect();
        let (gone, kept): (Vec<Write>, Vec<Write>) = std::mem::take(&mut self.writes)
            .into_iter()
            .partition(|w| ids.contains(&w.editor));
        self.writes = kept;
        for write in gone.iter().filter(|w| w.if_at.is_none()) {
            self.drop_copies(&parse(&write.words));
        }
    }

    fn unmount(&mut self, ends: impl Fn(&Editor) -> bool) {
        for i in 0..self.editors.len() {
            if self.editors[i].mounted && ends(&self.editors[i]) {
                self.editors[i].mounted = false;
                let field = std::mem::take(&mut self.editors[i].field);
                self.drop_copies(&field);
            }
        }
    }

    /// Applies the model's own expected rekeys, then checks the reducer reported exactly them.
    fn moves(&mut self, told: &[Told], expected: &[(SlotKey, SlotKey)]) {
        let got: Vec<(SlotKey, SlotKey)> = told
            .iter()
            .filter_map(|told| match *told {
                Told::Moved { from, to } => Some((from, to)),
                _ => None,
            })
            .collect();
        assert_eq!(got, expected, "rekeys");
        for &(from, to) in expected {
            let moves = |key: &mut SlotKey| {
                if *key == from {
                    *key = to;
                }
            };
            self.editors.iter_mut().for_each(|e| moves(&mut e.slot));
            self.ledger.iter_mut().for_each(|e| moves(&mut e.home));
            self.waiting.iter_mut().for_each(|w| moves(&mut w.home));
            self.keys.iter_mut().for_each(moves);
        }
    }

    /// The model's rollbacks: every promotion proven never stored that nothing addresses.
    fn settle(&mut self, moves: &mut Vec<(SlotKey, SlotKey)>) {
        while let Some(at) = self.provisional.iter().position(|p| {
            p.unstored
                && !self
                    .ledger
                    .iter()
                    .any(|e| e.home == SlotKey::Task(p.thread))
        }) {
            let p = self.provisional.remove(at);
            moves.push((SlotKey::Task(p.thread), p.new));
            self.rehome(SlotKey::Task(p.thread), p.new);
        }
    }

    fn rehome(&mut self, from: SlotKey, to: SlotKey) {
        self.ledger.iter_mut().for_each(|e| {
            if e.home == from {
                e.home = to;
            }
        });
    }

    /// Words that came home: each to the slot the model expects, and any write goes to the view.
    fn homes(&mut self, told: Vec<Told>, expected: &[(SlotKey, Why)]) {
        let mut got = Vec::new();
        for told in told {
            if let Told::Home {
                slot, why, write, ..
            } = told
            {
                got.push((slot, why));
                self.writes.extend(write);
            }
        }
        assert_eq!(got, expected, "homes");
    }

    fn send(&mut self, waiting: Waiting, turn: u32) {
        let permit = Permit {
            id: waiting.id,
            kind: waiting.kind,
            field: Field::Box,
            pair: waiting.pair,
            target: waiting.target,
            replaces: None,
        };
        let sent = self.c.sent(permit, turn, text(&waiting.words));
        let field = self
            .index(waiting.editor)
            .filter(|_| waiting.kind != Kind::Canned)
            .filter(|_| {
                self.c
                    .slot(waiting.home)
                    .is_some_and(|slot| slot.writer == Some(waiting.editor))
            });
        let in_flight = self.writes.iter().any(|w| w.editor == waiting.editor)
            || self.answers.iter().any(|a| a.editor == waiting.editor);
        let clearable = field
            .is_some_and(|i| self.editors[i].source.basis == waiting.source.basis && !in_flight);
        assert_eq!(
            sent.clear.is_some(),
            clearable,
            "a send clears exactly the field that pressed, while it writes at the pressed basis"
        );
        let left_at_source = self.index(waiting.editor).is_none()
            && self
                .editors
                .iter()
                .any(|e| e.id == waiting.editor && e.source == waiting.source);
        if waiting.kind != Kind::Canned && !clearable && !left_at_source {
            // Whatever field or draft the slot has now may still show the sent words.
            let writer = self.c.slot(waiting.home).and_then(|slot| slot.writer);
            match self
                .editors
                .iter()
                .position(|e| e.mounted && Some(e.id) == writer)
            {
                Some(i) => self.editors[i].kept_sent = true,
                None => self.sent_parked.push(waiting.home),
            }
        }
        self.clears
            .extend(sent.clear.as_ref().map(|clear| clear.id));
        self.writes.extend(sent.clear);
        if waiting.kind != Kind::Canned {
            self.shown_twice.extend(&waiting.words);
        }
        self.ledger.push(Entry {
            pair: waiting.pair,
            turn,
            target: waiting.target,
            run: None,
            thread: None,
            home: waiting.home,
            words: if waiting.kind == Kind::Canned {
                Vec::new()
            } else {
                waiting.words
            },
            canned: waiting.kind == Kind::Canned,
            stopped: false,
        });
    }

    fn pressed(&mut self, i: usize, pressed: Pressed, kind: Kind, before: &str) {
        let editor = self.editors[i].clone();
        match pressed {
            Pressed::Send(permit) => {
                assert_eq!(
                    permit.target(),
                    expected_target(editor.slot),
                    "a press goes to its slot's thread"
                );
                assert!(
                    !self.waiting.iter().any(|w| w.home == editor.slot),
                    "one permit per slot"
                );
                let waiting = Waiting {
                    id: permit.id,
                    kind,
                    pair: permit.pair(),
                    target: permit.target(),
                    editor: editor.id,
                    source: editor.source,
                    home: editor.slot,
                    words: editor.field,
                };
                if kind == Kind::Pictured {
                    self.waiting.push(waiting);
                } else {
                    self.turn += 1;
                    self.send(waiting, self.turn);
                }
            }
            Pressed::Stale => {
                assert_eq!(
                    before,
                    format!("{:?}", self.c),
                    "a stale press changed custody"
                );
            }
            Pressed::Kept(Keep::Busy) => assert!(
                self.waiting.iter().any(|w| w.home == editor.slot)
                    || self
                        .ledger
                        .iter()
                        .any(|e| e.home == editor.slot && e.run.is_none() && !e.stopped),
                "busy with nothing under way"
            ),
            Pressed::Kept(Keep::Held) => assert!(self.c.held(editor.slot).is_some()),
            Pressed::Kept(Keep::Sent) => {
                assert!(editor.kept_sent, "kept as sent in a field the user edited");
            }
            other => panic!("{other:?} from {kind:?}"),
        }
    }

    #[expect(clippy::too_many_lines, reason = "one arm per step")]
    fn step(&mut self, step: Step) {
        match step {
            Step::Type(which) => {
                if let Some(i) = self.editor(which) {
                    // Typing past sent words a clear didn't reach, the user takes them out first.
                    let elsewhere = self.elsewhere();
                    let editor = &mut self.editors[i];
                    let kept_sent = editor.kept_sent;
                    let (sent, kept): (Vec<u32>, Vec<u32>) = editor
                        .field
                        .iter()
                        .partition(|w| kept_sent && elsewhere.contains(w));
                    editor.field = kept;
                    editor.kept_sent = false;
                    self.typed += 1;
                    editor.field.push(self.typed);
                    editor.source.edits += 1;
                    self.drop_copies(&sent);
                }
            }
            Step::Clear(which) => {
                if let Some(i) = self
                    .editor(which)
                    .filter(|&i| !self.editors[i].field.is_empty())
                {
                    let cleared = std::mem::take(&mut self.editors[i].field);
                    self.editors[i].source.edits += 1;
                    self.editors[i].kept_sent = false;
                    self.drop_copies(&cleared);
                }
            }
            Step::Press(which) | Step::Picture(which) | Step::Canned(which) => {
                self.flush();
                let Some(i) = self.editor(which) else { return };
                let kind = match step {
                    Step::Picture(_) => Kind::Pictured,
                    Step::Canned(_) => Kind::Canned,
                    _ => Kind::Plain,
                };
                let before = format!("{:?}", self.c);
                let facts = self.facts(None);
                let pressed = if kind == Kind::Canned {
                    self.c.press_canned(self.editors[i].slot, &facts)
                } else {
                    self.c.press(self.editors[i].source, kind, &facts)
                };
                self.pressed(i, pressed, kind, &before);
            }
            Step::Ask(which) => {
                self.flush();
                let Some(i) = self.editor(which) else { return };
                let facts = self.facts(Some(WORKING));
                let before = format!("{:?}", self.c);
                match self.c.press(self.editors[i].source, Kind::Plain, &facts) {
                    Pressed::Asked(offer) => self.offer = Some((offer.id, self.editors[i].id)),
                    other => self.pressed(i, other, Kind::Plain, &before),
                }
            }
            Step::Confirm => {
                self.flush();
                let Some((id, editor)) = self.offer else {
                    return;
                };
                let Some(i) = self.index(editor) else { return };
                let offer = Offer {
                    id,
                    working: WORKING,
                };
                let facts = self.facts(Some(WORKING));
                let before = format!("{:?}", self.c);
                let pressed = self
                    .c
                    .confirm(self.editors[i].source, &offer, Kind::Plain, &facts);
                if matches!(pressed, Pressed::Send(_)) {
                    self.offer = None;
                }
                self.pressed(i, pressed, Kind::Plain, &before);
            }
            Step::Take => {
                if !self.waiting.is_empty() {
                    let waiting = self.waiting.remove(0);
                    self.turn += 1;
                    self.send(waiting, self.turn);
                }
            }
            Step::Bounce => {
                if !self.waiting.is_empty() {
                    let waiting = self.waiting.remove(0);
                    let permit = Permit {
                        id: waiting.id,
                        kind: waiting.kind,
                        field: Field::Box,
                        pair: waiting.pair,
                        target: waiting.target,
                        replaces: None,
                    };
                    self.writes.extend(self.c.unsent(permit));
                }
            }
            Step::Leave(which) => {
                if let Some(i) = self.editor(which) {
                    self.leave(i);
                }
            }
            Step::Late => {
                self.flush();
                let Some(i) = self.editors.iter().rposition(|e| e.left.is_some()) else {
                    return;
                };
                // As with typing, the user takes sent words out of the field first.
                let elsewhere = self.elsewhere();
                let kept_sent = std::mem::take(&mut self.editors[i].kept_sent);
                self.typed += 1;
                // Custody may drop a late key, but no other word.
                self.disposed.push(self.typed);
                self.withdrawn.push(self.typed);
                let Some((source, shows)) = &mut self.editors[i].left else {
                    return;
                };
                shows.retain(|w| !(kept_sent && elsewhere.contains(w)));
                shows.push(self.typed);
                source.edits += 1;
                let late = self.c.late(*source, text(shows), Typed::Before);
                self.writes.extend(late);
            }
            Step::Unmount => {
                if let Some(i) = self.editors.iter().rposition(|e| e.mounted && !e.ready) {
                    self.leave(i);
                }
            }
            Step::Restore(which) => {
                self.flush();
                let Some(i) = self.editor(which) else { return };
                let editor = &self.editors[i];
                let write = self.c.restore(editor.source, &text(&editor.field));
                self.writes.extend(write);
            }
            Step::Enter(slot) => self.enter(Field::Box, slot),
            Step::Card => self.enter(Field::Card, SlotKey::Task(A)),
            Step::Deliver => self.deliver(),
            Step::Answer => {
                if !self.answers.is_empty() {
                    self.answer();
                }
            }
            Step::Refuse => {
                let Some(entry) = self.ledger.iter().find(|e| e.run.is_none()).cloned() else {
                    return;
                };
                let event = Heard::Refused {
                    pair: entry.pair,
                    turn: entry.turn,
                    target: entry.target,
                };
                let told = self.c.heard(event);
                self.ledger
                    .retain(|e| e.pair != entry.pair || e.turn != entry.turn);
                let mut moves = Vec::new();
                self.settle(&mut moves);
                self.moves(&told, &moves);
                let home = moved(entry.home, &moves);
                let expected: Vec<(SlotKey, Why)> = (!entry.canned)
                    .then_some((home, Why::NotSent))
                    .into_iter()
                    .collect();
                self.homes(told, &expected);
            }
            Step::WrongRefuse => {
                if let Some(entry) = self.ledger.first() {
                    let event = Heard::Refused {
                        pair: entry.pair,
                        turn: entry.turn,
                        target: Some(ELSEWHERE),
                    };
                    let before = format!("{:?}", self.c);
                    let told = self.c.heard(event);
                    let nothing: [Told; 0] = [];
                    assert_eq!(told, nothing);
                    assert_eq!(
                        before,
                        format!("{:?}", self.c),
                        "a wrong refusal changed custody"
                    );
                }
            }
            Step::Name => {
                self.run += 1;
                let run = RunId(self.run);
                let Some(at) = self.ledger.iter().position(|e| e.run.is_none()) else {
                    return;
                };
                let thread = self.ledger[at].target.unwrap_or(ThreadId(100 + self.run));
                let entry = &mut self.ledger[at];
                entry.run = Some(run);
                entry.thread = Some(thread);
                let (pair, turn, home) = (entry.pair, entry.turn, entry.home);
                let stopped = entry.stopped;
                let event = Heard::Named {
                    pair,
                    turn,
                    run,
                    thread,
                };
                let told = self.c.heard(event);
                let mut moves = Vec::new();
                if matches!(home, SlotKey::New(_))
                    && !stopped
                    && !self.keys.contains(&SlotKey::Task(thread))
                {
                    moves.push((home, SlotKey::Task(thread)));
                    self.provisional.push(Provisional {
                        new: home,
                        thread,
                        pair,
                        unstored: false,
                    });
                }
                self.rehome_all(&moves);
                self.moves(&told, &moves);
                self.homes(told, &[]);
            }
            Step::Keep => {
                let Some(at) = self.ledger.iter().position(|e| e.run.is_some()) else {
                    return;
                };
                let entry = self.ledger[at].clone();
                let (pair, run) = (entry.pair, entry.run.expect("named"));
                self.provisional
                    .retain(|p| p.pair != pair || SlotKey::Task(p.thread) != entry.home);
                self.dispose(|left| left.pair == pair && left.turn == entry.turn);
                let told = self.c.heard(Heard::Kept { pair, run });
                self.moves(&told, &[]);
                self.homes(told, &[]);
            }
            Step::Reply | Step::Fail(_) => {
                let Some(at) = self.ledger.iter().position(|e| e.run.is_some()) else {
                    return;
                };
                let entry = self.ledger[at].clone();
                let (run, thread) = (
                    entry.run.expect("named"),
                    entry.thread.expect("named on a thread"),
                );
                let event = match step {
                    Step::Fail(end) => Heard::Ended {
                        pair: entry.pair,
                        run,
                        thread,
                        end,
                    },
                    _ => Heard::Answering {
                        pair: entry.pair,
                        run,
                        thread,
                    },
                };
                match step {
                    Step::Fail(End::Unkept) => {
                        for p in &mut self.provisional {
                            if p.thread == thread && p.pair == entry.pair {
                                p.unstored = true;
                            }
                        }
                    }
                    Step::Reply | Step::Fail(End::Done) => self
                        .provisional
                        .retain(|p| p.thread != thread || p.pair != entry.pair),
                    _ => {}
                }
                let returns = matches!(step, Step::Fail(End::Unkept)) && !entry.canned;
                let told = self.c.heard(event);
                let waits = matches!(step, Step::Fail(End::Other)) && !entry.canned;
                if waits {
                } else if returns {
                    self.ledger
                        .retain(|left| left.pair != entry.pair || left.turn != entry.turn);
                } else {
                    self.dispose(|left| left.pair == entry.pair && left.turn == entry.turn);
                }
                let mut moves = Vec::new();
                self.settle(&mut moves);
                self.moves(&told, &moves);
                let home = moved(entry.home, &moves);
                let expected: Vec<(SlotKey, Why)> = returns
                    .then_some((home, Why::NotSent))
                    .into_iter()
                    .collect();
                self.homes(told, &expected);
            }
            Step::Show(shown) => assert_eq!(self.c.intent(shown).gesture(), None),
            Step::Veto(veto) => self.veto(veto),
            Step::Lose => self.lose(),
            Step::Spoken => {
                self.flush();
                self.typed += 1;
                let words = vec![self.typed];
                if let Some(write) = self.c.spoken_home(SlotKey::Kumo, text(&words), &CLOUD) {
                    assert!(self.fill.is_none(), "one fill at a time");
                    self.fill = Some((write.id, write.editor, words));
                    self.fills.push(write.id);
                    self.writes.push(write);
                }
            }
        }
    }

    fn rehome_all(&mut self, moves: &[(SlotKey, SlotKey)]) {
        for &(from, to) in moves {
            self.rehome(from, to);
        }
    }

    fn enter(&mut self, field: Field, slot: SlotKey) {
        self.next_editor += 1;
        let id = EditorId(self.next_editor);
        let entered = self.c.enter(id, PANEL, field, slot, self.c.pane());
        let writer = self
            .editors
            .iter()
            .rev()
            .find(|e| e.mounted && e.ready && e.slot == slot)
            .map(|e| e.id);
        let (mounted, basis) = match entered {
            Entered::Took { write, source } => {
                assert_eq!(writer, None, "took a slot another editor writes");
                self.writes.push(write);
                (true, source.basis)
            }
            Entered::Deferred {
                writer: named,
                source,
            } => {
                assert!(
                    writer.is_none() || writer == Some(named),
                    "deferred behind {named:?}, not the writer"
                );
                (true, source.basis)
            }
            Entered::Stale => (false, Gen::UNWRITTEN),
        };
        if mounted && !self.keys.contains(&slot) {
            self.keys.push(slot);
        }
        self.editors.push(Editor {
            id,
            slot,
            source: Source {
                editor: id,
                basis,
                edits: 0,
            },
            kept_sent: false,
            took: Vec::new(),
            field: Vec::new(),
            mounted,
            ready: false,
            left: None,
        });
    }

    fn veto(&mut self, veto: Veto) {
        match veto {
            Veto::Stop => {
                self.dispose(|entry| entry.canned);
                self.ledger
                    .iter_mut()
                    .for_each(|entry| entry.stopped = true);
            }
            Veto::StopFor { .. } => unreachable!("the model never presses the box's Stop"),
            Veto::Delete(thread) => {
                let key = SlotKey::Task(thread);
                self.dispose(|entry| entry.target == Some(thread) || entry.home == key);
                let (parked, item) = self.slot_words(key);
                self.disposed.extend(parked);
                self.disposed.extend(item);
                self.drop_writes(|editor| editor.slot == key);
                self.unmount(|editor| editor.slot == key);
                self.keys.retain(|&k| k != key);
                self.sent_parked.retain(|&k| k != key);
                self.provisional.retain(|p| p.thread != thread);
                self.waiting.retain(|w| w.home != key);
            }
            Veto::ClearMain => {
                self.dispose(|entry| entry.home == SlotKey::Kumo);
                let (_, mut item) = self.slot_words(SlotKey::Kumo);
                item.extend(self.fill.take().map_or_default(|(.., words)| words));
                self.withdrawn.extend(&item);
                self.disposed.extend(item);
            }
            Veto::Erase => {
                self.dispose(|_| true);
                if let Some((.., words)) = self.fill.take() {
                    self.disposed.extend(words);
                }
                for key in self.keys.clone() {
                    let (parked, item) = self.slot_words(key);
                    self.disposed.extend(parked);
                    self.disposed.extend(item);
                }
                self.drop_writes(|_| true);
                self.unmount(|_| true);
                self.keys.clear();
                self.sent_parked.clear();
                self.provisional.clear();
                self.waiting.clear();
                self.writes.clear();
                self.answers.clear();
            }
        }
        if matches!(veto, Veto::Stop) {
            self.offer = None;
        }
        let (told, _) = self.c.veto(veto);
        let mut moves = Vec::new();
        if veto == Veto::Stop {
            self.settle(&mut moves);
        }
        self.moves(&told, &moves);
        self.homes(told, &[]);
    }

    fn lose(&mut self) {
        let pair = self.pair;
        let mut moves = Vec::new();
        while let Some(at) = self.provisional.iter().position(|p| p.pair == pair) {
            let p = self.provisional.remove(at);
            moves.push((SlotKey::Task(p.thread), p.new));
            self.rehome(SlotKey::Task(p.thread), p.new);
        }
        let mut expected: Vec<(SlotKey, Why)> = self
            .ledger
            .iter()
            .filter(|e| e.pair == pair && !e.canned)
            .map(|e| (e.home, Why::DeliveryUnknown))
            .collect();
        // Link refuses every waiting permit of a closed pair: words a field left with come home.
        expected.extend(
            self.waiting
                .iter()
                .filter(|w| {
                    w.pair == pair
                        && w.kind != Kind::Canned
                        && self.index(w.editor).is_none()
                        && self
                            .editors
                            .iter()
                            .any(|e| e.id == w.editor && e.source == w.source)
                })
                .map(|w| (w.home, Why::NotSent)),
        );
        let (told, _) = self.c.lost(pair);
        self.ledger.retain(|e| e.pair != pair);
        let before = moves.len();
        self.settle(&mut moves);
        for (slot, _) in &mut expected {
            *slot = moved(*slot, &moves[before..]);
        }
        self.moves(&told, &moves);
        let mut got = Vec::new();
        for told in told {
            if let Told::Home {
                slot, why, write, ..
            } = told
            {
                got.push((slot, why));
                self.writes.extend(write);
            }
        }
        got.sort_by_key(|(slot, _)| format!("{slot:?}"));
        expected.sort_by_key(|(slot, _)| format!("{slot:?}"));
        assert_eq!(got, expected, "lost turns and waiting words come home");
        self.waiting.clear();
        self.offer = None;
        self.pair += 1;
        self.turn = 0;
    }

    /// No word lost, none held twice beyond what the design shows twice.
    fn check(&self, trace: &[Step]) {
        let mut held: Vec<u32> = Vec::new();
        for editor in self.editors.iter().filter(|editor| editor.mounted) {
            held.extend(&editor.field);
        }
        for slot in &self.c.slots {
            held.extend(parse(&slot.parked));
            held.extend(slot.unsent.iter().flat_map(|item| parse(&item.words)));
        }
        for write in self.writes.iter().filter(|write| write.if_at.is_none()) {
            held.extend(parse(&write.words));
        }
        for entry in &self.ledger {
            held.extend(&entry.words);
        }
        held.extend(self.fill.iter().flat_map(|(.., words)| words));
        // A field that left at its permit's source handed its words to the permit.
        for waiting in self.waiting.iter().filter(|w| {
            self.index(w.editor).is_none()
                && self
                    .editors
                    .iter()
                    .any(|e| e.id == w.editor && e.source == w.source)
        }) {
            held.extend(&waiting.words);
        }
        for word in 1..=self.typed {
            let copies = held.iter().filter(|&&w| w == word).count();
            let twice = self.shown_twice.iter().filter(|&&w| w == word).count();
            let disposed = self.disposed.contains(&word);
            let allowed = if disposed && !self.withdrawn.contains(&word) {
                0..=twice
            } else if disposed {
                0..=1 + twice
            } else {
                1..=1 + twice
            };
            assert!(
                allowed.contains(&copies),
                "word {word} held {copies} times (disposed: {disposed}) after {trace:?}"
            );
        }
    }

    fn settle_all(&mut self) {
        while !self.writes.is_empty() || !self.answers.is_empty() {
            self.deliver();
            self.flush();
        }
    }

    /// Once every blocker clears, a fresh press in Kumo's box sends.
    fn sends_once_unblocked(mut self, trace: &[Step]) {
        self.step(Step::Show(Shown::Chat));
        while !self.waiting.is_empty() {
            self.step(Step::Bounce);
        }
        self.settle_all();
        while self.ledger.iter().any(|entry| entry.run.is_none()) {
            self.step(Step::Name);
        }
        let writer = self.c.slot(SlotKey::Kumo).and_then(|slot| slot.writer);
        if !self
            .editors
            .iter()
            .any(|e| e.mounted && Some(e.id) == writer)
        {
            self.step(Step::Enter(SlotKey::Kumo));
            self.settle_all();
        }
        let writer = self.c.slot(SlotKey::Kumo).and_then(|slot| slot.writer);
        let i = self
            .editors
            .iter()
            .position(|e| e.mounted && Some(e.id) == writer)
            .expect("Kumo's box has a writer");
        self.editors[i].source.edits += 1;
        let editor = self.editors[i].clone();
        if let Some(write) = self.c.restore(editor.source, &text(&editor.field)) {
            self.writes.push(write);
            self.settle_all();
            self.editors[i].source.edits += 1;
        }
        let facts = self.facts(None);
        let pressed = self.c.press(self.editors[i].source, Kind::Plain, &facts);
        assert!(
            matches!(pressed, Pressed::Send(_)),
            "a cleared Kumo box couldn't send after {trace:?}: {pressed:?}"
        );
    }
}

fn explore(world: &World, alphabet: &[Step], depth: usize, trace: &mut Vec<Step>) {
    world.check(trace);
    world.clone().sends_once_unblocked(trace);
    if depth == 0 {
        return;
    }
    for &step in alphabet {
        let mut next = world.clone();
        trace.push(step);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| next.step(step))).is_ok(),
            "the step above failed after {trace:?}"
        );
        explore(&next, alphabet, depth - 1, trace);
        trace.pop();
    }
}

fn seeded(prefix: &[Step]) -> World {
    let mut world = World::new();
    for (at, &step) in prefix.iter().enumerate() {
        world.step(step);
        world.check(&prefix[..=at]);
    }
    world
}

const TYPED_KUMO: [Step; 4] = [
    Step::Enter(SlotKey::Kumo),
    Step::Deliver,
    Step::Type(Ed::First),
    Step::Press(Ed::First),
];

#[test]
fn an_unnamed_claim_survives_every_short_order() {
    let alphabet = [
        Step::Deliver,
        Step::Answer,
        Step::Refuse,
        Step::WrongRefuse,
        Step::Name,
        Step::Type(Ed::First),
        Step::Clear(Ed::First),
        Step::Press(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Late,
        Step::Enter(SlotKey::Kumo),
        Step::Unmount,
        Step::Show(Shown::Overview),
        Step::Veto(Veto::Stop),
        Step::Veto(Veto::ClearMain),
        Step::Lose,
        Step::Restore(Ed::Latest),
    ];
    explore(&seeded(&TYPED_KUMO), &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_named_claim_survives_every_short_order() {
    let mut prefix = TYPED_KUMO.to_vec();
    prefix.extend([Step::Name, Step::Type(Ed::First)]);
    let alphabet = [
        Step::Keep,
        Step::Fail(End::Unkept),
        Step::Fail(End::Other),
        Step::Press(Ed::Latest),
        Step::Refuse,
        Step::Name,
        Step::Leave(Ed::Latest),
        Step::Late,
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
        Step::Answer,
        Step::Restore(Ed::Latest),
        Step::Veto(Veto::ClearMain),
        Step::Lose,
    ];
    explore(&seeded(&prefix), &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_held_item_survives_every_short_order() {
    let mut prefix = TYPED_KUMO.to_vec();
    prefix.extend([
        Step::Deliver,
        Step::Answer,
        Step::Type(Ed::First),
        Step::Refuse,
        Step::Deliver,
        Step::Answer,
    ]);
    let world = seeded(&prefix);
    assert_eq!(world.c.held(SlotKey::Kumo), Some(Why::NotSent));
    let alphabet = [
        Step::Press(Ed::Latest),
        Step::Restore(Ed::Latest),
        Step::Deliver,
        Step::Answer,
        Step::Type(Ed::Latest),
        Step::Clear(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Late,
        Step::Enter(SlotKey::Kumo),
        Step::Refuse,
        Step::Veto(Veto::ClearMain),
        Step::Veto(Veto::Stop),
        Step::Veto(Veto::Erase),
        Step::Lose,
    ];
    explore(&world, &alphabet, 5, &mut Vec::new());
}

/// A lost brain's spoken words reach a box that writes words it took over, with a sent turn's
/// claim still alive: a fill, a leave before its answer and words coming home meanwhile.
#[test]
fn spoken_words_survive_every_short_order() {
    let mut prefix = TYPED_KUMO.to_vec();
    prefix.extend([
        Step::Deliver,
        Step::Answer,
        Step::Type(Ed::First),
        Step::Leave(Ed::First),
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
    ]);
    let alphabet = [
        Step::Spoken,
        Step::Deliver,
        Step::Answer,
        Step::Type(Ed::Latest),
        Step::Clear(Ed::Latest),
        Step::Press(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Late,
        Step::Enter(SlotKey::Kumo),
        Step::Restore(Ed::Latest),
        Step::Refuse,
        Step::Veto(Veto::ClearMain),
        Step::Lose,
    ];
    explore(&seeded(&prefix), &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_new_tasks_claim_survives_every_short_order() {
    let new = SlotKey::New(NewId(1_000));
    let prefix = [
        Step::Show(Shown::Detail(new)),
        Step::Enter(new),
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Press(Ed::First),
    ];
    let alphabet = [
        Step::Name,
        Step::Refuse,
        Step::Fail(End::Unkept),
        Step::Keep,
        Step::Reply,
        Step::Lose,
        Step::Type(Ed::Latest),
        Step::Press(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Late,
        Step::Enter(new),
        Step::Deliver,
        Step::Answer,
        Step::Veto(Veto::Stop),
    ];
    explore(&seeded(&prefix), &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_waiting_permit_survives_every_short_order() {
    let prefix = [
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Picture(Ed::First),
    ];
    let alphabet = [
        Step::Take,
        Step::Bounce,
        Step::Type(Ed::Latest),
        Step::Press(Ed::Latest),
        Step::Canned(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Late,
        Step::Enter(SlotKey::Kumo),
        Step::Unmount,
        Step::Deliver,
        Step::Answer,
        Step::Refuse,
        Step::Name,
        Step::Veto(Veto::ClearMain),
        Step::Lose,
    ];
    explore(&seeded(&prefix), &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_cards_offer_survives_every_short_order() {
    let task = SlotKey::Task(A);
    let prefix = [
        Step::Show(Shown::Overview),
        Step::Card,
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Ask(Ed::First),
    ];
    let alphabet = [
        Step::Confirm,
        Step::Type(Ed::Latest),
        Step::Ask(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Late,
        Step::Show(Shown::Detail(task)),
        Step::Enter(task),
        Step::Show(Shown::Overview),
        Step::Deliver,
        Step::Answer,
        Step::Refuse,
        Step::Name,
        Step::Veto(Veto::Delete(A)),
        Step::Lose,
    ];
    explore(&seeded(&prefix), &alphabet, 5, &mut Vec::new());
}

fn pinned(steps: &[Step]) -> World {
    let mut world = World::new();
    for (at, &step) in steps.iter().enumerate() {
        world.step(step);
        world.check(&steps[..=at]);
        world.clone().sends_once_unblocked(&steps[..=at]);
    }
    world
}

#[test]
fn pinned_edit_clear_refusal_then_restore_and_press() {
    let mut world = pinned(&[
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Press(Ed::First),
        Step::Deliver,
        Step::Answer,
        Step::Type(Ed::First),
        Step::Clear(Ed::First),
        Step::Refuse,
        Step::Deliver,
        Step::Answer,
        Step::Type(Ed::First),
    ]);
    let source = world.editors[0].source;
    let facts = world.facts(None);
    assert_eq!(
        world.c.press(source, Kind::Plain, &facts),
        Pressed::Kept(Keep::Held)
    );
    world.step(Step::Restore(Ed::First));
    world.step(Step::Deliver);
    world.step(Step::Answer);
    assert_eq!(
        world.editors[0].field,
        [1, 3],
        "the unsent words come first"
    );
    let source = world.editors[0].source;
    assert!(
        matches!(world.c.press(source, Kind::Plain, &facts), Pressed::Send(_)),
        "sends"
    );
}

#[test]
fn pinned_reconnect_with_a_reused_turn_number() {
    let world = pinned(&[
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Press(Ed::First),
        Step::Deliver,
        Step::Answer,
        Step::Lose,
        Step::Deliver,
        Step::Answer,
        Step::Press(Ed::First),
        Step::Deliver,
        Step::Answer,
        Step::Refuse,
        Step::Deliver,
        Step::Answer,
    ]);
    assert_eq!(
        world.editors[0].field,
        [1],
        "the same words came home twice, once each time"
    );
}

#[test]
fn pinned_a_to_b_to_a_with_a_late_event_from_as_first_editor() {
    let world = pinned(&[
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Show(Shown::Detail(SlotKey::Task(A))),
        Step::Press(Ed::First),
        Step::Leave(Ed::First),
        Step::Enter(SlotKey::Task(A)),
        Step::Deliver,
        Step::Type(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Show(Shown::Chat),
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
        Step::Press(Ed::Latest),
    ]);
    assert_eq!(world.ledger.len(), 1, "only the remounted editor sent");
    assert_eq!(world.ledger[0].words, [1]);
}

#[test]
fn pinned_new_one_sent_new_two_opened_new_one_refused() {
    let first = SlotKey::New(NewId(1_000));
    let second = SlotKey::New(NewId(1_001));
    let world = pinned(&[
        Step::Show(Shown::Detail(first)),
        Step::Enter(first),
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Press(Ed::First),
        Step::Deliver,
        Step::Answer,
        Step::Leave(Ed::First),
        Step::Show(Shown::Detail(second)),
        Step::Enter(second),
        Step::Deliver,
        Step::Type(Ed::Latest),
        Step::Refuse,
    ]);
    assert_eq!(parse(&world.c.slot(first).expect("first").parked), [1]);
    assert_eq!(world.editors[1].field, [2]);
}

#[test]
fn pinned_card_confirmed_into_new_then_the_task_detail_mounts() {
    let new = SlotKey::New(NewId(1_000));
    let world = pinned(&[
        Step::Show(Shown::Overview),
        Step::Card,
        Step::Deliver,
        Step::Type(Ed::First),
        Step::Ask(Ed::First),
        Step::Show(Shown::Detail(new)),
        Step::Confirm,
        Step::Show(Shown::Detail(SlotKey::Task(A))),
        Step::Enter(SlotKey::Task(A)),
        Step::Leave(Ed::First),
        Step::Deliver,
        Step::Deliver,
        Step::Answer,
        Step::Refuse,
        Step::Deliver,
        Step::Answer,
    ]);
    assert_eq!(world.ledger.len(), 0);
    assert_eq!(
        world.editors[1].field,
        [1],
        "the card's refused words came home to the task's box"
    );
}

const G: GestureId = GestureId(3);

fn tail(run: u64) -> RunTail {
    RunTail {
        run: RunId(run),
        thread: MAIN,
        control_closed: false,
        data_ended: false,
    }
}

/// When a released hold's run is named, relative to its retirement.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    BeforeRetire,
    AfterRetire,
}

/// A released hold retired by intent elsewhere, its run named before or after; then typing in the
/// new box, a refusal, a replayed press and a fresh one, which meets the unsent item first.
fn spoken_trace(named: Named) {
    let named_first = named == Named::BeforeRetire;
    let mut world = World::new();
    world.step(Step::Enter(SlotKey::Kumo));
    world.step(Step::Deliver);
    let pair = world.pair;
    let _none = world.c.hold(G, pair).expect("admitted");
    world.c.opened(G, pair);
    world.c.released(G, pair);
    if named_first {
        assert_eq!(world.c.adopted(G, pair, tail(9)), Vec::<Told>::new());
    }
    let retired = world.c.intent(Shown::Detail(SlotKey::Task(A)));
    assert_eq!(retired.cancel(), Some((G, pair)));
    assert_eq!(
        retired.late(),
        !named_first,
        "only an unnamed release expects a late run"
    );
    if !named_first {
        assert_eq!(world.c.adopted(G, pair, tail(9)), Vec::<Told>::new());
    }
    assert!(!world.c.speaks(G, pair), "the retired hold takes no audio");
    assert_eq!(
        world.c.hold(GestureId(4), pair).map(|r| r.gesture()),
        Err(HoldRefused::Owed)
    );
    let follow = world.c.published(retired, Enqueued::Accepted);
    assert_eq!(
        follow == Follow::Quiet(tail(9)),
        named_first,
        "quiet only an adopted run"
    );
    let trace = [
        Step::Enter(SlotKey::Task(A)),
        Step::Deliver,
        Step::Type(Ed::Latest),
        Step::Press(Ed::Latest),
        Step::Deliver,
        Step::Answer,
        Step::Type(Ed::Latest),
        Step::Refuse,
        Step::Deliver,
        Step::Answer,
    ];
    let mut replay = None;
    for (at, &step) in trace.iter().enumerate() {
        if matches!(step, Step::Press(_)) {
            replay = world.editors.last().map(|editor| editor.source);
        }
        world.step(step);
        world.check(&trace[..=at]);
    }
    let facts = world.facts(None);
    let replay = replay.expect("captured before the press");
    assert_eq!(world.c.press(replay, Kind::Plain, &facts), Pressed::Stale);
    let fresh = world.editors.last().expect("the box").source;
    assert_eq!(
        world.c.press(fresh, Kind::Plain, &facts),
        Pressed::Kept(Keep::Held)
    );
    for step in [Step::Restore(Ed::Latest), Step::Deliver, Step::Answer] {
        world.step(step);
    }
    let restored = world.editors.last().expect("the box").source;
    let pressed = world.c.press(restored, Kind::Plain, &world.facts(None));
    assert!(
        matches!(pressed, Pressed::Send(_)),
        "the restored words send: {pressed:?}"
    );
    assert_eq!(
        world.c.hold(GestureId(4), pair).map(|r| r.gesture()),
        Ok(None)
    );
}

#[test]
fn pinned_a_released_hold_retired_before_its_name() {
    spoken_trace(Named::AfterRetire);
}

#[test]
fn pinned_a_released_hold_named_before_it_is_retired() {
    spoken_trace(Named::BeforeRetire);
}
