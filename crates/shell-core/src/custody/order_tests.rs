//! Bounded orders from small reachable seeds, checked after every step against an oracle that
//! shares no code with the reducer: every typed word is held exactly once, by a field, a slot,
//! the ledger or a step allowed to dispose of it; each refusal reads its words at most once; and
//! once every blocker clears, a fresh press in Kumo's box sends.

use kumochi_protocol::message::{Content, GestureId, RunId, ThreadId};

use super::*;
use crate::presence::typing::Admission;
use crate::runs::RunTail;

const MAIN: ThreadId = ThreadId(1);
const A: ThreadId = ThreadId(10);
const ELSEWHERE: ThreadId = ThreadId(99);
const PANEL: Host = Host(1);

/// `First` is the seed's editor; `Latest` the newest one mounted.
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
    Leave(Ed),
    Restore(Ed),
    Enter(SlotKey),
    Deliver,
    Refuse,
    WrongRefuse,
    Name,
    Answer,
    Fail(End),
    Show(Shown),
    Veto(Veto),
    Lose,
}

#[derive(Clone, Debug)]
struct Editor {
    id: EditorId,
    slot: SlotKey,
    source: Source,
    field: Vec<u32>,
    mounted: bool,
    /// False while its entry waits for the writer's snapshot: the view keeps it read-only.
    ready: bool,
}

/// A sent turn as the test's own ledger keeps it.
#[derive(Clone, Debug)]
struct Entry {
    pair: u64,
    turn: u32,
    target: Option<ThreadId>,
    run: Option<RunId>,
    typed_in: SlotKey,
    words: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
struct World {
    c: Custody,
    editors: Vec<Editor>,
    ledger: Vec<Entry>,
    disposed: Vec<u32>,
    typed: u32,
    writes: Vec<Write>,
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

/// Takes one entry's words for a refusal or failure; a second read of the same turn fails.
fn take(ledger: &mut Vec<Entry>, pair: u64, turn: u32) -> Content {
    let at = ledger
        .iter()
        .position(|entry| entry.pair == pair && entry.turn == turn)
        .unwrap_or_else(|| panic!("custody read turn {turn} on pair {pair} twice or never sent"));
    text(&ledger.remove(at).words)
}

impl World {
    fn new() -> Self {
        Self {
            pair: 1,
            ..Self::default()
        }
    }

    fn facts(&self) -> Facts<'static> {
        Facts {
            pair: Some(self.pair),
            admission: Admission::Proceed,
            main: Some(MAIN),
            turn: self.turn + 1,
            working: None,
            needs_you: &[A],
        }
    }

    fn editor(&mut self, which: Ed) -> Option<usize> {
        match which {
            Ed::First => {
                (!self.editors.is_empty() && self.editors[0].mounted && self.editors[0].ready)
                    .then_some(0)
            }
            Ed::Latest => self
                .editors
                .iter()
                .rposition(|editor| editor.mounted && editor.ready),
        }
    }

    fn apply(&mut self, write: &Write) {
        if let Some(editor) = self
            .editors
            .iter_mut()
            .find(|editor| editor.mounted && editor.id == write.editor)
            && write.if_at.is_none_or(|at| at == editor.source)
            && (write.if_at.is_none() || self.c.stands(write))
        {
            editor.field = parse(&write.words);
            editor.ready = true;
            editor.source = Source {
                editor: editor.id,
                basis: write.generation,
                edits: 0,
            };
            self.c.took(editor.source);
        }
    }

    fn told(&mut self, told: Told) {
        if let Told::Home {
            write: Some(write), ..
        } = told
        {
            self.writes.push(write);
        }
    }

    fn dispose(&mut self, ends: impl Fn(&Entry) -> bool) {
        let (gone, kept) = std::mem::take(&mut self.ledger).into_iter().partition(ends);
        self.ledger = kept;
        for entry in gone {
            self.disposed.extend(entry.words);
        }
    }

    fn dispose_slot(&mut self, key: SlotKey) {
        if let Some(slot) = self.c.slot(key) {
            let mut words = parse(&slot.parked);
            words.extend(slot.unsent.iter().flat_map(|item| parse(&item.words)));
            self.disposed.extend(words);
        }
    }

    fn unmount(&mut self, ends: impl Fn(&Editor) -> bool) {
        for editor in self
            .editors
            .iter_mut()
            .filter(|editor| editor.mounted && ends(editor))
        {
            editor.mounted = false;
            self.disposed.append(&mut editor.field);
            self.writes.retain(|write| write.editor != editor.id);
        }
    }

    #[expect(clippy::too_many_lines, reason = "one arm per step")]
    fn step(&mut self, step: Step) {
        let facts = self.facts();
        match step {
            Step::Type(which) => {
                if let Some(i) = self.editor(which) {
                    self.typed += 1;
                    self.editors[i].field.push(self.typed);
                    self.editors[i].source.edits += 1;
                }
            }
            Step::Clear(which) => {
                if let Some(i) = self
                    .editor(which)
                    .filter(|&i| !self.editors[i].field.is_empty())
                {
                    let cleared = std::mem::take(&mut self.editors[i].field);
                    self.disposed.extend(cleared);
                    self.editors[i].source.edits += 1;
                }
            }
            Step::Press(which) => {
                let Some(i) = self.editor(which) else { return };
                let before = format!("{:?}", self.c);
                match self.c.press(self.editors[i].source, Kind::Plain, &facts) {
                    Pressed::Send(permit) => {
                        let target = permit.target();
                        self.turn += 1;
                        let sent = self.c.sent(permit, self.turn);
                        if let Some(turn) = sent.disposed {
                            let pair = self.pair;
                            self.dispose(|entry| entry.pair == pair && entry.turn == turn);
                        }
                        let editor = &mut self.editors[i];
                        self.ledger.push(Entry {
                            pair: self.pair,
                            turn: self.turn,
                            target,
                            run: None,
                            typed_in: editor.slot,
                            words: std::mem::take(&mut editor.field),
                        });
                        let clear = sent.clear.expect("a plain send clears");
                        editor.field = Vec::new();
                        editor.source = Source {
                            editor: editor.id,
                            basis: clear.generation,
                            edits: 0,
                        };
                        self.c.took(editor.source);
                    }
                    Pressed::Stale => {
                        assert_eq!(
                            before,
                            format!("{:?}", self.c),
                            "a stale press changed custody"
                        );
                    }
                    Pressed::Asked(_) | Pressed::Waiting => panic!("no step asks or waits"),
                    Pressed::Kept(_) => {}
                }
            }
            Step::Leave(which) => {
                let Some(i) = self.editor(which) else { return };
                let editor = &mut self.editors[i];
                editor.mounted = false;
                let words = text(&std::mem::take(&mut editor.field));
                if let Some(takeover) = self.c.leave(editor.source, words) {
                    self.apply(&takeover);
                }
            }
            Step::Restore(which) => {
                let Some(i) = self.editor(which) else { return };
                let editor = &self.editors[i];
                if let Some(write) = self.c.restore(editor.source, &text(&editor.field)) {
                    self.writes.push(write);
                }
            }
            Step::Enter(slot) => {
                self.next_editor += 1;
                let id = EditorId(self.next_editor);
                let (field, basis, mounted, ready) =
                    match self.c.enter(id, PANEL, Field::Box, slot, self.c.pane()) {
                        Entered::Took(write) => (parse(&write.words), write.generation, true, true),
                        Entered::Deferred => (Vec::new(), Gen(0), true, false),
                        Entered::Stale => (Vec::new(), Gen(0), false, false),
                    };
                self.editors.push(Editor {
                    id,
                    slot,
                    source: Source {
                        editor: id,
                        basis,
                        edits: 0,
                    },
                    field,
                    mounted,
                    ready,
                });
            }
            Step::Deliver => {
                if !self.writes.is_empty() {
                    let write = self.writes.remove(0);
                    self.apply(&write);
                }
            }
            Step::Refuse => {
                if let Some(entry) = self.ledger.iter().find(|entry| entry.run.is_none()) {
                    let event = Heard::Refused {
                        pair: entry.pair,
                        turn: entry.turn,
                        target: entry.target,
                    };
                    let ledger = &mut self.ledger;
                    let told = self
                        .c
                        .heard(event, |pair, turn| Some(take(ledger, pair, turn)));
                    self.told(told);
                }
            }
            Step::WrongRefuse => {
                if let Some(entry) = self.ledger.first() {
                    let event = Heard::Refused {
                        pair: entry.pair,
                        turn: entry.turn,
                        target: Some(ELSEWHERE),
                    };
                    let before = format!("{:?}", self.c);
                    let told = self
                        .c
                        .heard(event, |_, _| panic!("a wrong target read words"));
                    assert_eq!(told, Told::Nothing);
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
                if let Some(entry) = self.ledger.iter_mut().find(|entry| entry.run.is_none()) {
                    entry.run = Some(run);
                    let event = Heard::Named {
                        pair: entry.pair,
                        turn: entry.turn,
                        run,
                        thread: entry.target.unwrap_or(ThreadId(100 + self.run)),
                    };
                    let told = self.c.heard(event, |_, _| panic!("a name reads no words"));
                    assert_eq!(told, Told::Nothing);
                }
            }
            Step::Answer | Step::Fail(_) => {
                let Some(at) = self.ledger.iter().position(|entry| entry.run.is_some()) else {
                    return;
                };
                let entry = self.ledger[at].clone();
                let (run, thread) = (entry.run.expect("named"), entry.target.unwrap_or(MAIN));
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
                let ledger = &mut self.ledger;
                let told = self
                    .c
                    .heard(event, |pair, turn| Some(take(ledger, pair, turn)));
                let returns = matches!(step, Step::Fail(End::SignIn | End::Unkept));
                assert_eq!(
                    matches!(told, Told::Home { .. }),
                    returns,
                    "{step:?} returns words only on a restorable failure"
                );
                self.told(told);
                self.dispose(|left| left.pair == entry.pair && left.turn == entry.turn);
            }
            Step::Show(shown) => {
                let _ = self.c.intent(shown);
            }
            Step::Veto(veto) => {
                match veto {
                    Veto::Stop => self.dispose(|_| true),
                    Veto::Delete(thread) => {
                        let key = SlotKey::Task(thread);
                        self.dispose(|entry| entry.target == Some(thread) || entry.typed_in == key);
                        self.dispose_slot(key);
                        self.unmount(|editor| editor.slot == key);
                    }
                    Veto::ClearMain => {
                        self.dispose(|entry| entry.typed_in == SlotKey::Kumo);
                        if let Some(slot) = self.c.slot(SlotKey::Kumo) {
                            let item = slot.unsent.iter().flat_map(|item| parse(&item.words));
                            self.disposed.extend(item.collect::<Vec<_>>());
                        }
                    }
                    Veto::Erase => {
                        self.dispose(|_| true);
                        let keys: Vec<SlotKey> = self.c.slots.iter().map(|slot| slot.key).collect();
                        for key in keys {
                            self.dispose_slot(key);
                        }
                        self.unmount(|_| true);
                    }
                }
                let _ = self.c.veto(veto);
            }
            Step::Lose => {
                let pair = self.pair;
                let ledger = &mut self.ledger;
                let (told, _) = self.c.lost(pair, |turn| Some(take(ledger, pair, turn)));
                for told in told {
                    assert!(
                        matches!(
                            told,
                            Told::Home {
                                why: Why::DeliveryUnknown,
                                ..
                            }
                        ),
                        "a lost turn comes home as delivery unknown"
                    );
                    self.told(told);
                }
                assert!(
                    self.ledger.iter().all(|entry| entry.pair != pair),
                    "every turn on a lost pair comes home"
                );
                self.pair += 1;
                self.turn = 0;
            }
        }
    }

    /// Every typed word is held exactly once.
    fn check(&self, trace: &[Step]) {
        let mut held: Vec<u32> = self.disposed.clone();
        for editor in self.editors.iter().filter(|editor| editor.mounted) {
            held.extend(&editor.field);
        }
        for slot in &self.c.slots {
            held.extend(parse(&slot.parked));
            held.extend(slot.unsent.iter().flat_map(|item| parse(&item.words)));
        }
        for entry in &self.ledger {
            held.extend(&entry.words);
        }
        held.sort_unstable();
        let expected: Vec<u32> = (1..=self.typed).collect();
        assert_eq!(held, expected, "words lost or doubled after {trace:?}");
    }

    /// Once every blocker clears, a fresh press in Kumo's box sends.
    fn sends_once_unblocked(mut self, trace: &[Step]) {
        self.step(Step::Show(Shown::Chat));
        while !self.writes.is_empty() {
            self.step(Step::Deliver);
        }
        while self.ledger.iter().any(|entry| entry.run.is_none()) {
            self.step(Step::Name);
        }
        let writer = self.c.slot(SlotKey::Kumo).and_then(|slot| slot.writer);
        if !self.editors.iter().any(|editor| Some(editor.id) == writer) {
            self.step(Step::Enter(SlotKey::Kumo));
        }
        let writer = self.c.slot(SlotKey::Kumo).and_then(|slot| slot.writer);
        let i = self
            .editors
            .iter()
            .position(|editor| Some(editor.id) == writer)
            .expect("Kumo's box has a writer");
        let editor = self.editors[i].clone();
        if let Some(write) = self.c.restore(editor.source, &text(&editor.field)) {
            self.apply(&write);
        }
        let mut source = self.editors[i].source;
        source.edits += 1;
        let facts = self.facts();
        let pressed = self.c.press(source, Kind::Plain, &facts);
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
        next.step(step);
        trace.push(step);
        explore(&next, alphabet, depth - 1, trace);
        trace.pop();
    }
}

fn seeded(prefix: &[Step]) -> World {
    let mut world = World::new();
    for &step in prefix {
        world.step(step);
    }
    world.check(prefix);
    world
}

const TYPED_KUMO: [Step; 3] = [
    Step::Enter(SlotKey::Kumo),
    Step::Type(Ed::First),
    Step::Press(Ed::First),
];

#[test]
fn an_unnamed_claim_survives_every_short_order() {
    let alphabet = [
        Step::Refuse,
        Step::WrongRefuse,
        Step::Name,
        Step::Type(Ed::First),
        Step::Clear(Ed::First),
        Step::Press(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Enter(SlotKey::Kumo),
        Step::Show(Shown::Overview),
        Step::Veto(Veto::Stop),
        Step::Veto(Veto::Delete(A)),
        Step::Lose,
        Step::Deliver,
        Step::Restore(Ed::Latest),
    ];
    explore(&seeded(&TYPED_KUMO), &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_named_claim_survives_every_short_order() {
    let mut prefix = TYPED_KUMO.to_vec();
    prefix.extend([Step::Name, Step::Type(Ed::First)]);
    let alphabet = [
        Step::Answer,
        Step::Fail(End::SignIn),
        Step::Fail(End::Other),
        Step::Press(Ed::Latest),
        Step::Refuse,
        Step::Name,
        Step::Leave(Ed::Latest),
        Step::Enter(SlotKey::Kumo),
        Step::Deliver,
        Step::Restore(Ed::Latest),
        Step::Veto(Veto::ClearMain),
        Step::Lose,
    ];
    explore(&seeded(&prefix), &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_held_item_survives_every_short_order() {
    let mut prefix = TYPED_KUMO.to_vec();
    prefix.extend([Step::Type(Ed::First), Step::Refuse, Step::Deliver]);
    let world = seeded(&prefix);
    assert_eq!(world.c.held(SlotKey::Kumo), Some(Why::NotSent));
    let alphabet = [
        Step::Press(Ed::Latest),
        Step::Restore(Ed::Latest),
        Step::Deliver,
        Step::Type(Ed::Latest),
        Step::Clear(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Enter(SlotKey::Kumo),
        Step::Refuse,
        Step::Veto(Veto::ClearMain),
        Step::Veto(Veto::Stop),
        Step::Veto(Veto::Erase),
        Step::Lose,
    ];
    explore(&world, &alphabet, 5, &mut Vec::new());
}

#[test]
fn a_new_tasks_claim_survives_every_short_order() {
    let new = SlotKey::New(NewId(1_000));
    let prefix = [
        Step::Show(Shown::Detail(new)),
        Step::Enter(new),
        Step::Type(Ed::First),
        Step::Press(Ed::First),
    ];
    let alphabet = [
        Step::Name,
        Step::Refuse,
        Step::Fail(End::Unkept),
        Step::Fail(End::SignIn),
        Step::Answer,
        Step::Lose,
        Step::Type(Ed::Latest),
        Step::Press(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Enter(new),
        Step::Deliver,
        Step::Veto(Veto::Stop),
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
    let world = pinned(&[
        Step::Enter(SlotKey::Kumo),
        Step::Type(Ed::First),
        Step::Press(Ed::First),
        Step::Type(Ed::First),
        Step::Clear(Ed::First),
        Step::Refuse,
        Step::Deliver,
        Step::Type(Ed::First),
    ]);
    let mut world = world;
    let source = world.editors[0].source;
    let facts = world.facts();
    assert_eq!(
        world.c.press(source, Kind::Plain, &facts),
        Pressed::Kept(Keep::Held)
    );
    world.step(Step::Restore(Ed::First));
    world.step(Step::Deliver);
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
        Step::Type(Ed::First),
        Step::Press(Ed::First),
        Step::Lose,
        Step::Deliver,
        Step::Press(Ed::First),
        Step::Refuse,
        Step::Deliver,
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
        Step::Type(Ed::First),
        Step::Show(Shown::Detail(SlotKey::Task(A))),
        Step::Press(Ed::First),
        Step::Leave(Ed::First),
        Step::Enter(SlotKey::Task(A)),
        Step::Type(Ed::Latest),
        Step::Leave(Ed::Latest),
        Step::Show(Shown::Chat),
        Step::Enter(SlotKey::Kumo),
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
        Step::Type(Ed::First),
        Step::Press(Ed::First),
        Step::Leave(Ed::First),
        Step::Show(Shown::Detail(second)),
        Step::Enter(second),
        Step::Type(Ed::Latest),
        Step::Refuse,
    ]);
    assert_eq!(parse(&world.c.slot(first).expect("first").parked), [1]);
    assert_eq!(world.editors[1].field, [2]);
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

/// A released hold retired by intent elsewhere, its run named before or after; then typing in the
/// new box, a refusal, a replayed press and a fresh one, which meets the unsent item first.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    BeforeRetire,
    AfterRetire,
}

fn spoken_trace(named: Named) {
    let named_first = named == Named::BeforeRetire;
    let mut world = World::new();
    world.step(Step::Enter(SlotKey::Kumo));
    world.c.hold(G, world.pair).expect("admitted");
    world.c.opened(G);
    world.c.released(G);
    if named_first {
        world.c.adopted(G, tail(9));
    }
    let retired = world.c.intent(Shown::Detail(SlotKey::Task(A)));
    assert_eq!(retired.cancel(), Some((G, world.pair)));
    assert_eq!(
        retired.late(),
        !named_first,
        "only an unnamed release expects a late run"
    );
    if !named_first {
        world.c.adopted(G, tail(9));
    }
    assert!(!world.c.speaks(G), "the retired hold takes no audio");
    assert_eq!(
        world.c.hold(GestureId(4), world.pair),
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
        Step::Type(Ed::Latest),
        Step::Press(Ed::Latest),
        Step::Type(Ed::Latest),
        Step::Clear(Ed::Latest),
        Step::Refuse,
        Step::Deliver,
    ];
    let mut replay = None;
    for (at, &step) in trace.iter().enumerate() {
        if matches!(step, Step::Press(_)) {
            replay = world.editors.last().map(|editor| editor.source);
        }
        world.step(step);
        world.check(&trace[..=at]);
    }
    let facts = world.facts();
    let replay = replay.expect("captured before the press");
    assert_eq!(world.c.press(replay, Kind::Plain, &facts), Pressed::Stale);
    let fresh = world.editors.last().expect("the box").source;
    assert_eq!(
        world.c.press(fresh, Kind::Plain, &facts),
        Pressed::Kept(Keep::Held)
    );
    world.step(Step::Restore(Ed::Latest));
    world.step(Step::Deliver);
    let restored = world.editors.last().expect("the box").source;
    let pressed = world.c.press(restored, Kind::Plain, &world.facts());
    assert!(
        matches!(pressed, Pressed::Send(_)),
        "the restored words send: {pressed:?}"
    );
    assert_eq!(world.c.hold(GestureId(4), world.pair), Ok(()));
}

#[test]
fn pinned_a_released_hold_retired_before_its_name() {
    spoken_trace(Named::AfterRetire);
}

#[test]
fn pinned_a_released_hold_named_before_it_is_retired() {
    spoken_trace(Named::BeforeRetire);
}
