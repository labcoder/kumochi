use kumochi_protocol::message::{
    Content, GestureId, HoldFailure, HoldStatus, MAX_TRANSCRIPT_BYTES, RunId, ThreadId, WorkingTask,
};

use super::*;
use crate::presence::typing::Admission;
use crate::runs::RunTail;

mod reader;

const MAIN: ThreadId = ThreadId(1);
const A: ThreadId = ThreadId(10);
const B: ThreadId = ThreadId(20);
const T: ThreadId = ThreadId(30);
const PAIR: u64 = 7;
const PANEL: Host = Host(1);
const WINDOW: Host = Host(2);
const WORKING_B: WorkingTask = WorkingTask {
    thread: B,
    run: RunId(50),
};
const NOTHING: [Told; 0] = [];
const G: GestureId = GestureId(3);
/// Who reads these tests' sends, unless one says: no model on this computer.
const CLOUD: Reader = Reader::Unknown { local: false };

fn facts() -> Facts<'static> {
    Facts {
        pair: Some(PAIR),
        admission: Admission::Proceed,
        main: Some(MAIN),
        turn: 1,
        working: None,
        needs_you: &[A],
        to: CLOUD,
        connected: Connected::Something,
    }
}

fn at(editor: EditorId, write: &Write) -> Source {
    Source {
        editor,
        basis: write.generation,
        edits: 0,
    }
}

fn typed(source: Source, edits: u32) -> Source {
    Source {
        edits: source.edits + edits,
        ..source
    }
}

fn mount(c: &mut Custody, id: u64, host: Host, field: Field, slot: SlotKey) -> (Source, String) {
    let editor = EditorId(id);
    match c.enter(editor, host, field, slot, c.pane()) {
        Entered::Took { write, .. } => (apply(c, &write), write.words.into_string()),
        other => panic!("{id} didn't take {slot:?}: {other:?}"),
    }
}

fn boxed(c: &mut Custody, id: u64, slot: SlotKey) -> Source {
    mount(c, id, PANEL, Field::Box, slot).0
}

fn permit(pressed: Pressed) -> Permit {
    match pressed {
        Pressed::Send(permit) => permit,
        other => panic!("expected a permit, got {other:?}"),
    }
}

/// The editor applies `write` and says so; returns where its field now stands.
fn apply(c: &mut Custody, write: &Write) -> Source {
    let applied = at(write.editor, write);
    assert_eq!(c.answered(write.id, Answer::Applied(applied)), None);
    applied
}

/// Presses from `source`, has Link accept the frame as `turn`, and applies the clear.
/// What a test sends as turn `turn` unless it names its words.
fn said(turn: u32) -> Content {
    match turn {
        1 => "one",
        2 => "two",
        _ => "more",
    }
    .into()
}

fn send(c: &mut Custody, source: Source, turn: u32) -> Source {
    send_words(c, source, turn, said(turn))
}

fn send_words(c: &mut Custody, source: Source, turn: u32, words: Content) -> Source {
    let permit = permit(c.press(source, Kind::Plain, &facts()));
    let sent = c.sent(permit, turn, words);
    let clear = sent.clear.expect("a plain send clears its field");
    assert_eq!(clear.if_at, Some(source));
    apply(c, &clear)
}

fn refused(pair: u64, turn: u32, target: Option<ThreadId>) -> Heard {
    Heard::Refused { pair, turn, target }
}

fn named(turn: u32, run: u64, thread: ThreadId) -> Heard {
    Heard::Named {
        pair: PAIR,
        turn,
        run: RunId(run),
        thread,
    }
}

fn ended(run: u64, thread: ThreadId, end: End) -> Heard {
    Heard::Ended {
        pair: PAIR,
        run: RunId(run),
        thread,
        end,
    }
}

fn home_write(told: Vec<Told>) -> Option<Write> {
    match told
        .into_iter()
        .find(|told| matches!(told, Told::Home { .. }))
    {
        Some(Told::Home { write, .. }) => write,
        other => panic!("expected words home, got {other:?}"),
    }
}

fn tail_in(run: u64, thread: ThreadId) -> RunTail {
    RunTail {
        run: RunId(run),
        thread,
        control_closed: false,
        data_ended: false,
    }
}

fn tail(run: u64) -> RunTail {
    tail_in(run, MAIN)
}

/// A hold on Kumo's box, moved to `stage` (0 staged, 1 open, 2 released, 3 adopted by run 9).
fn holding(stage: u8) -> Custody {
    let mut c = Custody::default();
    let _none = c.hold(G, PAIR).expect("admitted");
    if stage >= 1 {
        c.opened(G, PAIR);
    }
    if stage >= 2 {
        c.released(G, PAIR);
    }
    if stage >= 3 {
        assert_eq!(c.adopted(G, PAIR, tail(9)), NOTHING);
    }
    c
}

/// Moves the intent with no hold live, so nothing is retired.
fn show(c: &mut Custody, shown: Shown) {
    assert_eq!(c.intent(shown).gesture(), None);
}

fn parked(c: &Custody, slot: SlotKey) -> String {
    c.slot(slot).expect("slot").parked.as_str().to_owned()
}

#[test]
fn an_offer_closes_when_another_editor_mounts_on_its_host_and_not_on_a_stale_mount() {
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press(typed(card, 2), Kind::Plain, &working) else {
        panic!("a send that stops B asks first");
    };
    let stale = c.pane();
    show(&mut c, Shown::Chat);
    assert_eq!(
        c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, stale),
        Entered::Stale
    );
    mount(&mut c, 3, WINDOW, Field::Box, SlotKey::Kumo);
    assert!(
        c.pending.is_some(),
        "neither a stale mount nor another host closes it"
    );
    show(&mut c, Shown::Detail(SlotKey::Task(B)));
    mount(&mut c, 4, PANEL, Field::Box, SlotKey::Task(B));
    assert_eq!(
        c.confirm(typed(card, 2), &offer, Kind::Plain, &working),
        Pressed::Stale
    );
}

#[test]
fn a_card_press_needs_the_overview_as_the_intent() {
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    show(&mut c, Shown::Detail(SlotKey::Task(B)));
    assert_eq!(
        c.press(typed(card, 1), Kind::Plain, &facts()),
        Pressed::Stale
    );
    show(&mut c, Shown::Overview);
    let not_needed = Facts {
        needs_you: &[],
        ..facts()
    };
    assert_eq!(
        c.press(typed(card, 1), Kind::Plain, &not_needed),
        Pressed::Stale
    );
    let sends = permit(c.press(typed(card, 1), Kind::Plain, &facts()));
    assert_eq!(sends.target(), Some(A));
}

#[test]
fn a_confirmation_queued_behind_open_spends_its_exact_offer_once() {
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press(typed(card, 1), Kind::Plain, &working) else {
        panic!("asks first");
    };
    let new = c.new_draft();
    show(&mut c, Shown::Detail(new));
    let sends = permit(c.confirm(typed(card, 1), &offer, Kind::Plain, &working));
    assert_eq!(
        (sends.target(), sends.replaces()),
        (Some(A), Some(WORKING_B))
    );
    // Link refused the frame, so the field is still live and the slot free: only the spent
    // offer stops a second confirmation.
    assert_eq!(c.unsent(sends), None);
    assert_eq!(
        c.confirm(typed(card, 1), &offer, Kind::Plain, &working),
        Pressed::Stale
    );
}

#[test]
fn a_box_press_for_a_slot_the_intent_left_keeps_its_words() {
    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    assert_eq!(
        c.press(typed(kumo, 5), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(c.leave(typed(kumo, 5), "hello".into()), None);
    show(&mut c, Shown::Chat);
    assert_eq!(
        mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo).1,
        "hello"
    );
}

#[test]
fn a_resume_goes_only_with_its_own_ticket_editor_and_generation() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 3);
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    let ticket = |told: Vec<Told>| match told.as_slice() {
        [Told::Resume(Ticket(id))] => *id,
        other => panic!("its own pair opened: {other:?}"),
    };
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    assert_eq!(c.heard(Heard::Ready { pair: PAIR + 1 }), NOTHING);
    let id = ticket(c.heard(Heard::Ready { pair: PAIR }));
    assert_eq!(
        c.resume(kumo, Ticket(id + 100), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(
        {
            let resumed = permit(c.resume(kumo, Ticket(id), Kind::Plain, &facts()));
            c.unsent(resumed)
        },
        None
    );
    assert_eq!(
        c.resume(kumo, Ticket(id), Kind::Plain, &facts()),
        Pressed::Stale
    );

    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    let id = ticket(c.heard(Heard::Ready { pair: PAIR }));
    assert_eq!(
        c.resume(typed(kumo, 1), Ticket(id), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(
        c.resume(kumo, Ticket(id), Kind::Plain, &facts()),
        Pressed::Stale
    );

    let kumo = typed(kumo, 2);
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    let id = ticket(c.heard(Heard::Ready { pair: PAIR }));
    show(&mut c, Shown::Overview);
    assert_eq!(
        c.resume(kumo, Ticket(id), Kind::Plain, &facts()),
        Pressed::Stale
    );
}

#[test]
fn a_stale_edit_or_press_never_touches_a_newer_generation() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 2);
    let after = send(&mut c, first, 1);
    let _ = c.heard(named(1, 5, MAIN));
    assert_eq!(c.press(first, Kind::Plain, &facts()), Pressed::Stale);
    assert_eq!(
        c.press(typed(first, 1), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(c.leave(typed(after, 1), "draft".into()), None);
    show(&mut c, Shown::Detail(SlotKey::Task(B)));
    let b = boxed(&mut c, 2, SlotKey::Task(B));
    assert_eq!(c.leave(b, Content::default()), None);
    show(&mut c, Shown::Chat);
    let (again, draft) = mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "draft");
    assert_eq!(
        c.press(typed(after, 1), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(c.leave(typed(after, 4), "old".into()), None);
    assert_eq!(c.leave(typed(again, 1), "draft!".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "draft!");
}

#[test]
fn a_deleted_slot_is_not_recreated_by_a_late_event() {
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let pane = c.pane();
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    assert_eq!(c.veto(Veto::Delete(A)).0, NOTHING);
    assert_eq!(c.leave(typed(card, 1), "late".into()), None);
    assert_eq!(
        c.press(typed(card, 1), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(
        c.enter(EditorId(2), PANEL, Field::Card, SlotKey::Task(A), pane),
        Entered::Stale
    );
    assert!(c.slot(SlotKey::Task(A)).is_none(), "no event made it again");
}

#[test]
fn a_replayed_press_is_not_a_fresh_retry() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, first, 1, "a".into());
    let touched = typed(cleared, 1);
    let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN))))
        .expect("the untouched field is offered the words");
    assert_eq!(offered.if_at, Some(cleared));
    assert_eq!(c.answered(offered.id, Answer::Declined(touched)), None);
    let captured = touched;
    assert_eq!(
        c.press(captured, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    let restored = c.restore(captured, "b").expect("restores");
    assert_eq!(restored.words, "a\n\nb");
    assert_eq!(c.press(captured, Kind::Plain, &facts()), Pressed::Stale);
    let applied = apply(&mut c, &restored);
    assert_eq!(c.press(captured, Kind::Plain, &facts()), Pressed::Stale);
    let _ = permit(c.press(applied, Kind::Plain, &facts()));
    assert_eq!(c.press(captured, Kind::Plain, &facts()), Pressed::Stale);
}

#[test]
fn a_refused_turn_goes_home_by_its_claim_whatever_is_selected() {
    let mut c = Custody::default();
    let new = c.new_draft();
    let moves = [
        Shown::Detail(SlotKey::Task(B)),
        Shown::Overview,
        Shown::Detail(new),
    ];
    for (turn, shown) in (1..).zip(moves) {
        show(&mut c, Shown::Chat);
        let kumo = typed(boxed(&mut c, u64::from(turn), SlotKey::Kumo), 1);
        let _none = c.hold(G, PAIR).expect("admitted");
        let after = send_words(&mut c, kumo, turn, "hi".into());
        let retired = c.intent(shown);
        assert_eq!(retired.gesture(), Some(G));
        assert_eq!(c.leave(after, Content::default()), None);
        let told = c.heard(refused(PAIR, turn, Some(MAIN)));
        assert_eq!(
            told,
            [Told::Home {
                slot: SlotKey::Kumo,
                why: Why::NotSent,
                write: None,
                from: Field::Box,
                kind: Kind::Plain,
            }]
        );
        assert_eq!(parked(&c, SlotKey::Kumo), "hi");
        c.slots.clear();
    }
}

#[test]
fn a_refusal_for_another_target_spends_no_claim() {
    let mut c = Custody::default();
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 1, SlotKey::Task(A)), 1);
    let _ = send_words(&mut c, a, 4, "x".into());
    assert_eq!(c.heard(refused(PAIR, 4, Some(B))), NOTHING);
    assert_eq!(c.heard(refused(PAIR, 4, None)), NOTHING);
    assert_eq!(c.heard(refused(PAIR, 5, Some(A))), NOTHING);
    assert_eq!(c.heard(refused(PAIR + 1, 4, Some(A))), NOTHING);
    let _ = home_write(c.heard(refused(PAIR, 4, Some(A))));
}

#[test]
fn a_second_refusal_returns_nothing() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send_words(&mut c, kumo, 1, "x".into());
    let _ = home_write(c.heard(refused(PAIR, 1, Some(MAIN))));
    assert_eq!(c.heard(refused(PAIR, 1, Some(MAIN))), NOTHING);
}

#[test]
fn words_return_to_the_field_only_at_the_untouched_spent_generation() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    assert_eq!(c.leave(cleared, Content::default()), None);
    assert_eq!(home_write(c.heard(refused(PAIR, 1, Some(MAIN)))), None);
    assert_eq!(c.held(SlotKey::Kumo), None);
    assert_eq!(mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo).1, "one");

    // Send, edit, clear, unmount, refusal: the empty snapshot still counts its edits.
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, kumo, 1, "two".into());
    assert_eq!(c.leave(typed(cleared, 2), Content::default()), None);
    assert_eq!(home_write(c.heard(refused(PAIR, 1, Some(MAIN)))), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    let (fresh, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "");
    assert_eq!(
        c.press(typed(fresh, 1), Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    let restored = c.restore(typed(fresh, 1), "").expect("restores");
    assert_eq!(restored.words, "two");
    let applied = apply(&mut c, &restored);
    let _ = permit(c.press(applied, Kind::Plain, &facts()));
}

#[test]
fn a_held_unsent_item_refuses_the_next_send_and_is_never_evicted() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, kumo, 1, "kept".into());
    let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("offered to the field");
    // Until the field answers the offer, nothing it sends is current.
    let moved = typed(cleared, 1);
    assert_eq!(c.press(moved, Kind::Plain, &facts()), Pressed::Stale);
    assert_eq!(c.answered(offered.id, Answer::Declined(moved)), None);
    assert_eq!(c.press(cleared, Kind::Plain, &facts()), Pressed::Stale);
    assert_eq!(
        c.press(moved, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    assert_eq!(
        c.answered(offered.id, Answer::Applied(at(EditorId(1), &offered))),
        None,
        "an answered write is answered once"
    );
    assert_eq!(c.restore(cleared, ""), None);
    assert_eq!(c.leave(moved, "mine".into()), None);
    show(&mut c, Shown::Overview);
    assert_eq!(c.veto(Veto::Stop).0, NOTHING);
    show(&mut c, Shown::Chat);
    let (again, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "mine");
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(
        c.press(again, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    let restored = c.restore(again, "mine").expect("restores");
    assert_eq!(restored.words, "kept\n\nmine");
    let applied = apply(&mut c, &restored);
    let _ = permit(c.press(applied, Kind::Plain, &facts()));
    assert_eq!(c.held(SlotKey::Kumo), None);
}

#[test]
fn one_unnamed_turn_per_slot_reserves_its_home() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    assert_eq!(
        c.press(typed(cleared, 1), Kind::Plain, &facts()),
        Pressed::Kept(Keep::Busy)
    );
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let _ = send(&mut c, a, 2);
    show(&mut c, Shown::Chat);
    let _ = c.heard(named(1, 5, MAIN));
    let _ = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
}

#[test]
fn a_named_turn_keeps_its_claim_until_answering_or_its_end() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send_words(&mut c, kumo, 1, "x".into());
    let _ = c.heard(named(1, 5, MAIN));
    let _ = c.heard(named(1, 6, MAIN));
    assert_eq!(
        c.claims[0].run,
        Some(RunId(5)),
        "a duplicate name changes nothing"
    );
    let _ = c.heard(Heard::Ended {
        pair: PAIR + 1,
        run: RunId(5),
        thread: MAIN,
        end: End::Unkept,
    });
    assert_eq!(
        home_write(c.heard(ended(5, MAIN, End::Unkept))).map(|write| write.words.into_string()),
        Some("x".to_owned())
    );

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send_words(&mut c, kumo, 1, "x".into());
    let _ = c.heard(named(1, 5, MAIN));
    let answering = Heard::Answering {
        pair: PAIR,
        run: RunId(5),
        thread: MAIN,
    };
    assert_eq!(c.heard(answering), NOTHING);
    assert_eq!(c.heard(ended(5, MAIN, End::Unkept)), NOTHING);
}

/// A New draft `n` sent as turn 1 from editor 1 and left, so its slot is parked and empty.
fn new_sent(c: &mut Custody) -> SlotKey {
    let new = c.new_draft();
    show(c, Shown::Detail(new));
    let source = typed(boxed(c, 1, new), 1);
    let cleared = send(c, source, 1);
    assert_eq!(c.leave(cleared, Content::default()), None);
    new
}

fn moved(from: SlotKey, to: SlotKey) -> Told {
    Told::Moved { from, to }
}

#[test]
fn an_unkept_new_turn_returns_to_the_provisional_slot_that_sent_it() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    assert_eq!(c.heard(named(1, 5, T)), [moved(first, SlotKey::Task(T))]);
    let second = c.new_draft();
    show(&mut c, Shown::Detail(second));
    let (other, _) = mount(&mut c, 2, PANEL, Field::Box, second);
    let told = c.heard(ended(5, T, End::Unkept));
    assert_eq!(
        told,
        [
            moved(SlotKey::Task(T), first),
            Told::Home {
                slot: first,
                why: Why::NotSent,
                write: None,
                from: Field::Box,
                kind: Kind::Plain,
            }
        ]
    );
    assert_eq!(parked(&c, first), "one");
    assert!(
        c.slot(SlotKey::Task(T)).is_none(),
        "the thread was never made"
    );
    assert_eq!(c.leave(typed(other, 1), "two".into()), None);
    assert_eq!(parked(&c, second), "two");
}

/// The brain's word that it didn't keep a turn stands if it is lost before the failure: a typed turn's
/// words go back to their New draft as not sent, unless an unanswered erase may have taken them. Another
/// pair's word says nothing of it, and a hold's loss tells the peek itself. Mutations: forget the word;
/// take another pair's; say it of a hold.
#[test]
fn an_unkept_turn_lost_before_its_failure_comes_home_as_not_sent() {
    let run = RunId(5);
    let (not_sent, unknown) = (Back::Turn(None), Back::Unknown);
    for (pair, erase, says) in [
        (PAIR, false, Some((Why::NotSent, not_sent))),
        (PAIR + 1, false, Some((Why::DeliveryUnknown, unknown))),
        (PAIR, true, None),
    ] {
        let case = format!("pair {pair}, erase {erase}");
        let mut c = Custody::default();
        let new = new_sent(&mut c);
        assert_eq!(c.heard(named(1, 5, T)), [moved(new, SlotKey::Task(T))]);
        assert_eq!(c.heard(Heard::Unkept { pair, run }), NOTHING, "{case}");
        if erase {
            c.forget_sent(None);
        }
        let mut back = vec![moved(SlotKey::Task(T), new)];
        back.extend(says.map(|(why, _)| Told::Home {
            slot: new,
            why,
            write: None,
            from: Field::Box,
            kind: Kind::Plain,
        }));
        assert_eq!(c.lost(PAIR).0, back, "{case}");
        assert_eq!(c.given_back(new), says.map(|(_, back)| back), "{case}");
        assert_eq!(parked(&c, new), if erase { "" } else { "one" }, "{case}");
        assert_eq!(c.lost(PAIR).0, NOTHING, "{case}: once");
    }
    let mut c = heard_on(SlotKey::Kumo);
    let _ = c.adopted(G, PAIR, tail(5));
    assert_eq!(c.heard(Heard::Unkept { pair: PAIR, run }), NOTHING);
    let told = c.lost(PAIR).0;
    let home = (SlotKey::Kumo, Why::DeliveryUnknown, "spoken".to_owned());
    assert_eq!(spoken(&c, &told), Some(home), "a hold's");
    assert_eq!(c.given_back(SlotKey::Kumo), Some(Back::Hold));
}

/// Words lost after the brain said it didn't keep them say so only where nothing is said yet: joining
/// others behind Restore, or beside a fill on its way, they leave the brain's reason. Words that may be
/// delivered win over both, in either order, and go on saying so once restored, until the history is
/// cleared. Mutations: say "not sent" wherever they land; keep the first words' line; let a reason
/// replace the unknown; drop it at the Restore.
#[test]
fn unkept_words_that_join_others_leave_what_those_already_say() {
    const KUMO: SlotKey = SlotKey::Kumo;
    let reason = Some(kumochi_protocol::message::ErrorKey::ModelUnavailable);
    let unkept = |run| Heard::Unkept {
        pair: PAIR,
        run: RunId(run),
    };
    let sure = (Some(Why::NotSent), reason, Back::Turn(reason));
    let unsure = (Some(Why::DeliveryUnknown), None, Back::Unknown);
    for (first, second, says) in [
        ("refused", "unkept", sure),
        ("unknown", "unkept", unsure),
        ("unkept", "unknown", unsure),
        ("refused", "unknown", unsure),
    ] {
        let case = format!("{first}, then {second}");
        let mut c = Custody::default();
        let field = typed(boxed(&mut c, 1, KUMO), 1);
        let field = typed(send(&mut c, field, 1), 1);
        assert_eq!(c.heard(named(1, 5, MAIN)), NOTHING);
        let field = send(&mut c, field, 2);
        assert_eq!(c.heard(named(2, 6, MAIN)), NOTHING);
        if first == "refused" {
            let told = c.heard_under(ended(5, MAIN, End::Unkept), reason, |_| false);
            assert_eq!(home_write(told), None, "{case}: it waits behind Restore");
            c.turned_down(KUMO, reason);
        }
        for (run, what) in [(5, first), (6, second)] {
            if what == "unkept" {
                assert_eq!(c.heard(unkept(run)), NOTHING, "{case}");
            }
        }
        assert_eq!(home_write(c.lost(PAIR).0), None, "{case}");
        let (why, held_for, back) = says;
        assert_eq!((c.held(KUMO), c.held_for(KUMO)), (why, held_for), "{case}");
        if says == unsure {
            c.turned_down(KUMO, reason);
            assert_eq!(c.held_for(KUMO), None, "{case}: a later reason");
        }
        let restore = c.restore(field, "").expect("restores");
        assert_eq!(restore.words, "one\n\ntwo", "{case}");
        let _ = apply(&mut c, &restore);
        assert_eq!(c.given_back(KUMO), Some(back), "{case}: restored");
        let _ = c.veto(Veto::ClearMain);
        let after = (says == sure).then_some(back);
        assert_eq!(c.given_back(KUMO), after, "{case}: cleared");
    }

    for (word, says) in [("unkept", sure), ("unknown", unsure)] {
        let mut c = Custody::default();
        let field = typed(boxed(&mut c, 1, KUMO), 1);
        let field = typed(send(&mut c, field, 1), 1);
        assert_eq!(c.heard(named(1, 5, MAIN)), NOTHING);
        if word == "unkept" {
            assert_eq!(c.heard(unkept(5)), NOTHING);
        }
        let fill = (c.spoken_home(KUMO, "spoken".into(), &CLOUD)).expect("offered");
        c.turned_down(KUMO, reason);
        assert_eq!(home_write(c.lost(PAIR).0), None, "{word}: behind the fill");
        assert_eq!(c.answered(fill.id, Answer::Declined(field)), None);
        let (why, held_for, back) = says;
        let joined = "the fill, once it joins";
        assert_eq!(
            (c.held(KUMO), c.held_for(KUMO)),
            (why, held_for),
            "{word}: {joined}"
        );
        let restore = c.restore(field, "").expect("restores");
        assert_eq!(c.spoken_home(KUMO, "later".into(), &CLOUD), None);
        let field = apply(&mut c, &restore);
        assert_eq!(c.given_back(KUMO), Some(back), "{word}: restored");
        let rest = c.restore(field, "").expect("what joined meanwhile");
        let _ = apply(&mut c, &rest);
        let still = (says == unsure).then_some(back);
        assert_eq!(c.given_back(KUMO), still, "{word}: and the rest");
    }
}

/// A turn the model server on this computer never had, and the brain never kept, goes back to New as
/// not sent, its words still that model's. Mutation: treat it as any unkept end.
#[test]
fn an_unkept_local_turn_returns_to_new_and_stays_the_local_models() {
    for (end, local) in [(End::Unkept, false), (End::UnkeptLocal, true)] {
        let mut c = Custody::default();
        let new = new_sent(&mut c);
        assert_eq!(c.heard(named(1, 5, T)), [moved(new, SlotKey::Task(T))]);
        let told = c.heard(ended(5, T, end));
        assert_eq!(told[0], moved(SlotKey::Task(T), new), "{end:?}");
        assert_eq!(home_write(told), None, "{end:?}: no field to take them");
        assert_eq!(
            (parked(&c, new), c.was_local(new)),
            ("one".to_owned(), local),
            "{end:?}"
        );
    }
}

#[test]
fn a_name_promotes_only_the_new_slot_that_sent_it() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let second = c.new_draft();
    show(&mut c, Shown::Detail(second));
    let (other, _) = mount(&mut c, 2, PANEL, Field::Box, second);
    assert_eq!(c.heard(named(1, 5, T)), [moved(first, SlotKey::Task(T))]);
    assert!(c.slot(first).is_none(), "the sender became the task");
    assert!(
        c.slot(SlotKey::Task(T)).is_some(),
        "the task has the sender's slot"
    );
    assert_eq!(c.shown, Shown::Detail(second));
    let _ = permit(c.press(typed(other, 1), Kind::Plain, &facts()));
}

#[test]
fn a_lost_pair_returns_unanswered_turns_as_delivery_unknown_and_sends_nothing() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let kumo = send_words(&mut c, kumo, 1, "t1".into());
    assert_eq!(c.leave(kumo, Content::default()), None);
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let a = send_words(&mut c, a, 2, "t2".into());
    let _ = c.heard(named(2, 6, A));
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    assert_eq!(c.press(typed(a, 1), Kind::Plain, &waits), Pressed::Waiting);
    let (told, retired) = c.lost(PAIR);
    assert_eq!(retired.gesture(), None);
    let whys: Vec<_> = told
        .iter()
        .map(|told| match told {
            Told::Home { slot, why, .. } => (*slot, *why),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        whys,
        [
            (SlotKey::Kumo, Why::DeliveryUnknown),
            (SlotKey::Task(A), Why::DeliveryUnknown)
        ]
    );
    assert_eq!(parked(&c, SlotKey::Kumo), "t1");
    assert!(
        c.pending.is_none() && c.claims.is_empty(),
        "nothing waits to send"
    );
}

#[test]
fn a_reused_turn_number_on_the_next_pair_matches_no_old_claim() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send_words(&mut c, kumo, 1, "old".into());
    let (told, _) = c.lost(PAIR);
    let restored = home_write(told).expect("offered");
    let next = Facts {
        pair: Some(PAIR + 1),
        ..facts()
    };
    let fresh = typed(apply(&mut c, &restored), 1);
    let sends = permit(c.press(fresh, Kind::Plain, &next));
    assert_eq!(sends.pair(), PAIR + 1);
    let _ = c.sent(sends, 1, said(1));
    assert_eq!(c.heard(refused(PAIR, 1, Some(MAIN))), NOTHING);
    assert_eq!(c.heard(named(1, 5, MAIN)), NOTHING);
    assert_eq!(c.claims[0].run, None, "an old pair's name binds nothing");
}

#[test]
fn delete_clear_and_erase_end_a_claim_before_any_return() {
    let vetoes = [
        (Veto::Delete(A), SlotKey::Task(A)),
        (Veto::ClearMain, SlotKey::Kumo),
        (Veto::Erase, SlotKey::Kumo),
    ];
    for (veto, slot) in vetoes {
        let target = if slot == SlotKey::Kumo { MAIN } else { A };
        let setup = |c: &mut Custody| {
            let shown = if slot == SlotKey::Kumo {
                Shown::Chat
            } else {
                Shown::Detail(slot)
            };
            show(c, shown);
            let source = typed(boxed(c, 1, slot), 1);
            let cleared = send(c, source, 1);
            assert_eq!(c.leave(typed(cleared, 1), "later".into()), None);
        };
        let mut c = Custody::default();
        setup(&mut c);
        let _ = c.veto(veto);
        assert!(c.claims.is_empty(), "{veto:?} ends the claim");
        assert_eq!(c.heard(refused(PAIR, 1, Some(target))), NOTHING);

        let mut c = Custody::default();
        setup(&mut c);
        let _ = home_write(c.heard(refused(PAIR, 1, Some(target))));
        assert_eq!(c.held(slot), Some(Why::NotSent));
        let _ = c.veto(veto);
        assert_eq!(c.held(slot), None, "{veto:?} and the held item");
    }
}

/// How the brain, or its loss, settles a turn whose run is 5.
#[derive(Clone, Copy, Debug)]
enum Settled {
    Kept,
    Unkept,
    Refused,
    Lost,
}

/// Esc, the box's Stop and a newer message never throw a turn's words away: they come home unless
/// the brain says it kept the turn, also when that word follows the run's end. A stopped turn holds
/// up no press meanwhile. Mutations: drop the claim at a stop, at a newer send, or at the end.
#[test]
fn a_stopped_or_replaced_turns_words_wait_for_the_brains_word() {
    let stop_for = Veto::StopFor {
        pair: PAIR,
        through: 1,
        hold: None,
    };
    for by in [Some(Veto::Stop), Some(stop_for), None] {
        for settled in [
            Settled::Kept,
            Settled::Unkept,
            Settled::Refused,
            Settled::Lost,
        ] {
            let case = format!("{by:?}, {settled:?}");
            let unnamed = matches!(settled, Settled::Refused);
            if by.is_none() && unnamed {
                continue;
            }
            let mut c = Custody::default();
            let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
            let cleared = send_words(&mut c, kumo, 1, "first".into());
            if !unnamed {
                let _ = c.heard(named(1, 5, MAIN));
            }
            if let Some(veto) = by {
                assert_eq!(c.veto(veto).0, NOTHING, "{case}");
            }
            let next = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
            let _ = c.sent(next, 2, "second".into());
            if !unnamed {
                let interrupted = ended(5, MAIN, End::Other);
                assert_eq!(
                    c.heard(interrupted),
                    NOTHING,
                    "{case}: the brain hasn't said"
                );
            }
            let told = match settled {
                Settled::Kept => c.heard(Heard::Kept {
                    pair: PAIR,
                    run: RunId(5),
                }),
                Settled::Unkept => c.heard(ended(5, MAIN, End::Unkept)),
                Settled::Refused => c.heard(refused(PAIR, 1, Some(MAIN))),
                Settled::Lost => c.lost(PAIR).0,
            };
            let expected = match settled {
                Settled::Kept => None,
                Settled::Unkept | Settled::Refused => Some("first"),
                Settled::Lost => Some("first\n\nsecond"),
            };
            assert_eq!(told.is_empty(), expected.is_none(), "{case}: {told:?}");
            let kept = c.slot(SlotKey::Kumo).and_then(|slot| slot.unsent.clone());
            let words = kept.map(|item| item.words.into_string());
            assert_eq!(words.as_deref(), expected, "{case}");
        }
    }
}

/// A clear or erase the user confirmed takes the words it covers, a stopped or replaced turn's still
/// waiting for the brain's word too, whether it was answered, the brain was lost first or the brain
/// says meanwhile that it never kept them. A task's words outlive a clear of Kumo's chat. Mutations:
/// cover only claims no one stopped; cover every slot on a clear; bring them home while it is
/// unanswered.
#[test]
fn a_clear_or_erase_takes_the_stopped_and_replaced_words_it_covers_and_no_others() {
    let stop = |c: &mut Custody, field| {
        let _ = c.veto(Veto::Stop);
        field
    };
    let replace = |c: &mut Custody, field: Source| send(c, typed(field, 1), 2);
    let ways: [fn(&mut Custody, Source) -> Source; 2] = [stop, replace];
    for (way, by) in ways.into_iter().zip(["stopped", "replaced"]) {
        for (slot, target) in [(SlotKey::Kumo, MAIN), (SlotKey::Task(A), A)] {
            for erase in [false, true] {
                for end in ["answered", "lost", "unkept"] {
                    let case = format!("{by}, {slot:?}, erase {erase}, {end}");
                    let mut c = Custody::default();
                    if slot != SlotKey::Kumo {
                        show(&mut c, Shown::Detail(slot));
                    }
                    let field = typed(boxed(&mut c, 1, slot), 1);
                    let field = send(&mut c, field, 1);
                    let _ = c.heard(named(1, 5, target));
                    let _ = way(&mut c, field);
                    assert_eq!(c.heard(ended(5, target, End::Other)), NOTHING, "{case}");
                    let covers = |at| erase || at == SlotKey::Kumo;
                    let unkept = ended(5, target, End::Unkept);
                    let told = match end {
                        "answered" => {
                            let veto = if erase { Veto::Erase } else { Veto::ClearMain };
                            let _ = c.veto(veto);
                            c.heard(unkept)
                        }
                        "lost" => {
                            c.forget_sent((!erase).then_some(SlotKey::Kumo));
                            c.lost(PAIR).0
                        }
                        _ => c.heard_under(unkept, None, covers),
                    };
                    assert_eq!(told.is_empty(), covers(slot), "{case}: {told:?}");
                }
            }
        }
    }
    let mut c = Custody::default();
    let field = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send(&mut c, field, 1);
    let refused = refused(PAIR, 1, Some(MAIN));
    assert_eq!(
        c.heard_under(refused, None, |_| true),
        NOTHING,
        "a refusal too"
    );
}

/// Words turned down under an unanswered clear or erase keep their New draft from counting as empty, and
/// come home once with the brain's reason when it no longer covers them. Mutations: call the draft idle;
/// forget the reason.
#[test]
fn turned_down_words_wait_for_the_clear_or_erase_that_covers_them() {
    let mut c = Custody::default();
    let new = new_sent(&mut c);
    let reason = Some(kumochi_protocol::message::ErrorKey::ModelUnavailable);
    let refused = refused(PAIR, 1, None);
    assert_eq!(c.heard_under(refused, reason, |_| true), NOTHING);
    assert_eq!(c.decided(|_| true), None);
    assert!(!c.idle(new), "its words may still come home");
    assert_eq!(c.decided(|_| false), Some((vec![home(new)], reason)));
    assert_eq!(parked(&c, new), "one");
    assert_eq!(c.decided(|_| false), None, "once");
}

/// A task the brain lists proves the turn that made it, and no later one sent there; what a run put out
/// proves its own. Another pair's proves nothing. Mutations: end every turn of a listed task; roll a
/// listed task back at the loss.
#[test]
fn a_listed_task_proves_only_the_turn_that_made_it() {
    let mut c = Custody::default();
    let new = c.new_draft();
    show(&mut c, Shown::Detail(new));
    let field = typed(boxed(&mut c, 1, new), 1);
    let cleared = send(&mut c, field, 1);
    assert_eq!(c.heard(named(1, 5, T)), [moved(new, SlotKey::Task(T))]);
    let _ = send(&mut c, typed(cleared, 1), 2);
    let _ = c.heard(named(2, 6, T));
    let lists = |of| move |pair, thread| (pair, thread) == (of, T);
    assert_eq!(c.shown_stored(|_, _, _| false, lists(PAIR + 1)), []);
    let made = [(PAIR, RunId(5), None)];
    assert_eq!(c.shown_stored(|_, _, _| false, lists(PAIR)), made);
    assert_eq!(c.shown_stored(|_, _, _| false, lists(PAIR)), [], "once");
    let ran = |pair, run, _| (pair, run) == (PAIR, RunId(6));
    let second = [(PAIR, RunId(6), None)];
    assert_eq!(c.shown_stored(ran, |_, _| false), second);
    assert_eq!(c.lost(PAIR).0, NOTHING);
}

/// Deleting a task takes the words of its stopped or replaced turn too, and of no other task's, whether
/// the brain then says it never kept them or is lost first. Mutation: spare a stopped turn's words.
#[test]
fn deleting_a_task_takes_its_stopped_and_replaced_words_and_no_others() {
    for replaced in [false, true] {
        for deleted in [A, B] {
            for lost in [false, true] {
                let mut c = Custody::default();
                show(&mut c, Shown::Detail(SlotKey::Task(A)));
                let field = typed(boxed(&mut c, 1, SlotKey::Task(A)), 1);
                let cleared = send(&mut c, field, 1);
                let _ = c.heard(named(1, 5, A));
                if replaced {
                    let _ = send(&mut c, typed(cleared, 1), 2);
                } else {
                    let _ = c.veto(Veto::Stop);
                }
                assert_eq!(c.heard(ended(5, A, End::Other)), NOTHING);
                assert_eq!(c.veto(Veto::Delete(deleted)).0, NOTHING);
                assert_eq!(c.idle(SlotKey::Task(A)), deleted == A, "nothing waits");
                let told = if lost {
                    c.lost(PAIR).0
                } else {
                    c.heard(ended(5, A, End::Unkept))
                };
                let case =
                    format!("replaced {replaced}, deleted {deleted:?}, lost {lost}: {told:?}");
                assert_eq!(told.is_empty(), deleted == A, "{case}");
            }
        }
    }
}

/// A New draft whose turn was stopped before it had a name stays New: no task opens for it, and its
/// words come home there. Mutation: name it all the same.
#[test]
fn a_new_turn_stopped_before_its_name_stays_new() {
    let mut c = Custody::default();
    let new = new_sent(&mut c);
    assert_eq!(c.veto(Veto::Stop).0, NOTHING);
    assert_eq!(c.heard(named(1, 5, T)), NOTHING);
    assert_eq!(c.heard(ended(5, T, End::Unkept)), [home(new)]);
    assert_eq!(parked(&c, new), "one");
}

/// A New draft stopped before its turn had a name can send again, and the second turn's name moves both
/// claims to its task. The brain keeping the first confirms nothing of that task: never kept, the second
/// turn's words go back to New. Deleting the first turn's task ends its claim, wherever it moved.
/// Mutations: confirm the task the claim moved to; forget which thread the first run named.
#[test]
fn a_kept_word_confirms_only_the_task_its_own_turn_made() {
    let sent_twice = || {
        let mut c = Custody::default();
        let new = c.new_draft();
        show(&mut c, Shown::Detail(new));
        let field = typed(boxed(&mut c, 1, new), 1);
        let cleared = send(&mut c, field, 1);
        assert_eq!(c.veto(Veto::Stop).0, NOTHING);
        let cleared = send(&mut c, typed(cleared, 1), 2);
        assert_eq!(c.leave(cleared, Content::default()), None);
        assert_eq!(c.heard(named(1, 5, A)), NOTHING);
        assert_eq!(c.heard(named(2, 6, B)), [moved(new, SlotKey::Task(B))]);
        (c, new)
    };
    let kept = |run| Heard::Kept {
        pair: PAIR,
        run: RunId(run),
    };
    let (mut c, new) = sent_twice();
    assert_eq!(c.heard(kept(5)), NOTHING);
    let told = c.heard(ended(6, B, End::Unkept));
    assert_eq!(told[0], moved(SlotKey::Task(B), new));
    assert_eq!(parked(&c, new), said(2).as_str());

    let (mut c, new) = sent_twice();
    assert_eq!(c.heard(kept(6)), NOTHING);
    let _ = c.lost(PAIR);
    assert!(c.slot(new).is_none(), "its own word confirms its task");
    let item = c.slot(SlotKey::Task(B)).and_then(|s| s.unsent.clone());
    assert_eq!(item.map(|item| item.words), Some(said(1)));

    let (mut c, _) = sent_twice();
    assert_eq!(c.heard(kept(6)), NOTHING);
    assert_eq!(c.veto(Veto::Delete(A)).0, NOTHING);
    assert_eq!(c.lost(PAIR).0, NOTHING, "deleted with its task");

    let new = Custody::default().new_draft();
    let mut c = heard_on(new);
    let told = c.adopted(G, PAIR, tail_in(9, A));
    assert_eq!(told, [moved(new, SlotKey::Task(A))]);
    c.stored(G, PAIR);
    assert_eq!(c.lost(PAIR).0, NOTHING, "a spoken turn's word too");

    for named in [true, false] {
        let mut c = heard_on(new);
        let next = GestureId(4);
        let _ = c.hold(next, PAIR).expect("it replaces the first");
        if named {
            assert_eq!(c.adopted(G, PAIR, tail_in(9, A)), NOTHING);
        }
        c.opened(next, PAIR);
        c.listens(next, PAIR, CLOUD, false);
        c.released(next, PAIR);
        assert_eq!(hears(&mut c, next, "again"), NOTHING);
        let promoted = [moved(new, SlotKey::Task(B))];
        assert_eq!(c.adopted(next, PAIR, tail_in(10, B)), promoted);
        c.stored(G, PAIR);
        let told = c.heard(ended(10, B, End::Unkept));
        assert_eq!(told[0], moved(SlotKey::Task(B), new), "named {named}");
        assert_eq!(parked(&c, new), "again", "named {named}");
    }
}

/// An unanswered clear or erase takes the sent words and the unsent item it covers before the pair
/// is lost, and leaves the box it may not have reached able to send. Mutations: cover every slot on
/// a clear; keep the claims; keep the item; forget the editors; drop every slot's item on a clear;
/// empty a parked draft.
#[test]
fn what_an_unanswered_clear_or_erase_covers_stays_gone_and_its_box_still_sends() {
    for (slot, target) in [(SlotKey::Kumo, MAIN), (SlotKey::Task(A), A)] {
        for covers in [None, Some(SlotKey::Kumo)] {
            for came_home in [false, true] {
                let case = format!("{slot:?} {covers:?} {came_home}");
                let gone = covers.is_none_or(|covers| covers == slot);
                let mut c = Custody::default();
                if slot != SlotKey::Kumo {
                    show(&mut c, Shown::Detail(slot));
                }
                let field = typed(boxed(&mut c, 1, slot), 1);
                let field = typed(send(&mut c, field, 1), 1);
                if came_home {
                    let offered = home_write(c.heard(refused(PAIR, 1, Some(target))));
                    let offered = offered.expect("offered to the field");
                    let _ = c.answered(offered.id, Answer::Declined(field));
                    assert_eq!(c.held(slot), Some(Why::NotSent), "{case}");
                }
                c.forget_sent(covers);
                let (told, _) = c.lost(PAIR);
                assert_eq!(told.is_empty(), gone || came_home, "{case}");
                assert_eq!(c.held(slot).is_some(), !gone && came_home, "{case}");
                if gone {
                    let _ = permit(c.press(typed(field, 2), Kind::Plain, &facts()));
                }
            }
        }
    }
    for covers in [None, Some(SlotKey::Kumo)] {
        let mut c = Custody::default();
        let field = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        assert_eq!(c.leave(field, "draft".into()), None);
        c.forget_sent(covers);
        let _ = c.lost(PAIR);
        assert_eq!(parked(&c, SlotKey::Kumo), "draft", "{covers:?}");
    }
}

#[test]
fn a_second_editor_takes_the_words_and_ends_the_firsts_pending_action() {
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    // The detail box enters before the card leaves: its takeover waits for the card's words.
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let Pressed::Asked(offer) = c.press(typed(card, 4), Kind::Plain, &working) else {
        panic!("asks first");
    };
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let pane = c.pane();
    let detail = EditorId(2);
    assert!(matches!(
        c.enter(detail, WINDOW, Field::Box, SlotKey::Task(A), pane),
        Entered::Deferred { writer, .. } if writer == card.editor
    ));
    assert_eq!(
        c.confirm(typed(card, 4), &offer, Kind::Plain, &working),
        Pressed::Stale
    );
    let took = c
        .leave(typed(card, 4), "card words".into())
        .expect("takeover");
    assert_eq!((took.editor, took.words.as_str()), (detail, "card words"));
    let applied = apply(&mut c, &took);
    let _ = permit(c.press(typed(applied, 1), Kind::Plain, &facts()));

    // The card leaves first.
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    assert_eq!(c.leave(typed(card, 3), "other words".into()), None);
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    assert_eq!(
        mount(&mut c, 2, WINDOW, Field::Box, SlotKey::Task(A)).1,
        "other words"
    );
}

#[test]
fn a_deferred_editor_takes_over_when_its_writer_hands_over_and_a_third_waits_its_turn() {
    let mut c = Custody::default();
    let first = typed(mount(&mut c, 1, PANEL, Field::Box, SlotKey::Kumo).0, 1);
    let pane = c.pane();
    for (id, host) in [(2, WINDOW), (3, Host(3))] {
        assert!(matches!(
            c.enter(EditorId(id), host, Field::Box, SlotKey::Kumo, pane),
            Entered::Deferred { writer, .. } if writer == first.editor
        ));
    }
    // Asked to hand over, the first posts its snapshot and, still mounted, enters again.
    let third = c.leave(first, "one".into()).expect("the newest takes over");
    assert_eq!((third.editor, third.words.as_str()), (EditorId(3), "one"));
    assert!(matches!(
        c.enter(first.editor, PANEL, Field::Box, SlotKey::Kumo, pane),
        Entered::Deferred { writer, .. } if writer == EditorId(3)
    ));
    let applied = apply(&mut c, &third);
    let back = c
        .leave(typed(applied, 1), "one two".into())
        .expect("the first takes over again");
    assert_eq!(
        (back.editor, back.words.as_str()),
        (first.editor, "one two")
    );
    let applied = apply(&mut c, &back);
    let second = c
        .leave(applied, "one two".into())
        .expect("the second was never orphaned");
    assert_eq!(
        (second.editor, second.words.as_str()),
        (EditorId(2), "one two")
    );
    let applied = apply(&mut c, &second);
    let _ = permit(c.press(typed(applied, 1), Kind::Plain, &facts()));
}

#[test]
fn a_tasks_draft_is_never_written_to_kumos_editor() {
    let mut c = Custody::default();
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let a = boxed(&mut c, 1, SlotKey::Task(A));
    assert_eq!(c.leave(typed(a, 1), "for A".into()), None);
    let pane = c.pane();
    assert_eq!(
        c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, pane),
        Entered::Stale
    );
    show(&mut c, Shown::Chat);
    assert_eq!(mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo).1, "");
    assert_eq!(parked(&c, SlotKey::Task(A)), "for A");
}

#[test]
fn carry_on_words_never_return_as_a_draft() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 2);
    let carry = permit(c.press_canned(SlotKey::Kumo, &facts()));
    assert_eq!(c.sent(carry, 1, said(1)), Sent::default());
    assert_eq!(c.heard(refused(PAIR, 1, Some(MAIN))), NOTHING);
    assert_eq!(c.held(SlotKey::Kumo), None);
    let _ = permit(c.press(kumo, Kind::Plain, &facts()));
}

/// A canned press holds its slot as any send does: a box press there is `Busy` until the run is
/// named, also on a slot no field ever entered. Mutation: skip the reservation for canned.
#[test]
fn a_canned_press_holds_its_slot_until_its_run_is_named() {
    let mut c = Custody::default();
    let carry = permit(c.press_canned(SlotKey::Task(A), &facts()));
    assert_eq!(carry.target(), Some(A));
    assert_eq!(
        c.press_canned(SlotKey::Task(A), &facts()),
        Pressed::Kept(Keep::Busy),
        "one press at a time"
    );
    assert_eq!(c.sent(carry, 1, said(1)), Sent::default());
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 1, SlotKey::Task(A)), 1);
    assert_eq!(c.press(a, Kind::Plain, &facts()), Pressed::Kept(Keep::Busy));
    assert_eq!(c.heard(named(1, 5, A)), NOTHING);
    let _ = permit(c.press(a, Kind::Plain, &facts()));
}

/// A canned press isn't the field's words, so the slot's unsent item and sent words still in its
/// field don't hold it, and it marks nothing sent: a plain press after it goes. Mutation: apply
/// `Held` to canned presses.
#[test]
fn a_canned_press_with_a_held_item_still_sends() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Plain, &facts()));
    let _clear = c.sent(sends, 1, "one".into());
    let _ = c.heard(refused(PAIR, 1, Some(MAIN)));
    assert_eq!(c.leave(kumo, "one".into()), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    let carry = permit(c.press_canned(SlotKey::Kumo, &facts()));
    assert_eq!(c.sent(carry, 2, said(2)), Sent::default());
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent), "the item stays");
}

/// A canned press that waits for its pair resumes once, by its ticket alone; a second resume, or
/// a box's resume with that ticket, is stale. Mutation: keep the intent after its resume.
#[test]
fn a_waiting_canned_press_resumes_once() {
    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    assert_eq!(c.press_canned(SlotKey::Kumo, &waits), Pressed::Waiting);
    let resumes = || {
        let mut c = c.clone();
        let [Told::Resume(ticket)] =
            <[Told; 1]>::try_from(c.heard(Heard::Ready { pair: PAIR })).expect("its pair opened")
        else {
            panic!("a resume");
        };
        (c, ticket)
    };
    let (mut boxed_c, ticket) = resumes();
    assert_eq!(
        boxed_c.resume(kumo, ticket, Kind::Plain, &facts()),
        Pressed::Stale,
        "a field can't present a canned press's ticket"
    );
    let (mut c, ticket) = resumes();
    let again = Ticket(ticket.0);
    let _ = permit(c.resume_canned(ticket, &facts()));
    assert_eq!(c.resume_canned(again, &facts()), Pressed::Stale);
}

/// A canned press's question is answered by its offer alone, once; a box can't answer it, and
/// declining it ends it. Mutation: confirm a canned offer from any source.
#[test]
fn a_canned_question_confirms_once() {
    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press_canned(SlotKey::Kumo, &working) else {
        panic!("it asks first");
    };
    let mut declined = c.clone();
    declined.decline_canned(&offer);
    assert_eq!(declined.confirm_canned(&offer, &working), Pressed::Stale);
    assert_eq!(
        c.confirm(kumo, &offer, Kind::Plain, &working),
        Pressed::Stale
    );
    let carry = permit(c.confirm_canned(&offer, &working));
    assert_eq!(carry.replaces(), Some(WORKING_B));
    assert_eq!(c.confirm_canned(&offer, &working), Pressed::Stale);
}

#[test]
fn a_waiting_pictured_send_is_never_resumed_plain() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    assert_eq!(c.press(kumo, Kind::Pictured, &waits), Pressed::Waiting);
    let [Told::Resume(ticket)] =
        <[Told; 1]>::try_from(c.heard(Heard::Ready { pair: PAIR })).expect("its pair opened")
    else {
        panic!("a resume");
    };
    assert_eq!(
        c.resume(kumo, ticket, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Changed)
    );
    assert!(c.pending.is_none(), "the wait ended");
}

#[test]
fn a_permit_reserves_its_slot_until_link_takes_or_refuses_its_frame() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let first = permit(c.press(kumo, Kind::Pictured, &facts()));
    // The screen check runs between the press and the frame: a second press can't start a send.
    assert_eq!(
        c.press(kumo, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Busy)
    );
    assert_eq!(c.unsent(first), None);
    assert!(c.claims.is_empty(), "nothing was sent");
    let again = permit(c.press(kumo, Kind::Pictured, &facts()));
    // The field closes before the frame goes: its words are the ones being sent.
    assert_eq!(c.leave(kumo, "pic".into()), None);
    assert_eq!(c.unsent(again), None);
    assert_eq!(
        parked(&c, SlotKey::Kumo),
        "pic",
        "a refused frame's words come back"
    );

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Pictured, &facts()));
    assert_eq!(c.leave(kumo, "pic".into()), None);
    assert_eq!(
        c.sent(sends, 1, "pic".into()),
        Sent::default(),
        "no field is left to clear"
    );
    assert_eq!(
        parked(&c, SlotKey::Kumo),
        "",
        "the sent words aren't parked too"
    );
    assert_eq!(
        c.heard(refused(PAIR, 1, Some(MAIN))),
        [Told::Home {
            slot: SlotKey::Kumo,
            why: Why::NotSent,
            write: None,
            from: Field::Box,
            kind: Kind::Pictured,
        }]
    );
    assert_eq!(parked(&c, SlotKey::Kumo), "pic");
}

#[test]
fn a_leave_before_the_clear_lands_keeps_the_returned_item() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Plain, &facts()));
    let _clear = c.sent(sends, 1, "one".into());
    let _ = c.heard(refused(PAIR, 1, Some(MAIN)));
    assert_eq!(c.leave(kumo, "one".into()), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(
        parked(&c, SlotKey::Kumo),
        "",
        "the field held only the sent words"
    );
}

#[test]
fn a_declined_clear_keeps_a_resend_from_doubling_the_words() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Plain, &facts()));
    let sent = c.sent(sends, 1, said(1));
    let clear = sent.clear.expect("clears");
    // A key typed between Enter and the clear: the field keeps the sent words and the key.
    let typed_on = typed(kumo, 1);
    assert_eq!(c.answered(clear.id, Answer::Declined(typed_on)), None);
    let _ = c.heard(named(1, 5, MAIN));
    assert_eq!(
        c.press(typed_on, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Sent)
    );
    // Moved to another host without an edit, the words are still the sent ones.
    assert_eq!(c.leave(typed_on, "one x".into()), None);
    let (moved, draft) = mount(&mut c, 2, WINDOW, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "one x");
    assert_eq!(
        c.press(moved, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Sent)
    );
    let _ = permit(c.press(typed(moved, 1), Kind::Plain, &facts()));
}

#[test]
fn an_applied_withdrawn_write_is_put_back_and_a_declined_one_changes_nothing() {
    for applies in [true, false] {
        let mut c = Custody::default();
        let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let cleared = send_words(&mut c, kumo, 1, "x".into());
        let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("offered");
        assert_eq!(c.veto(Veto::ClearMain).0, NOTHING);
        assert_eq!(c.held(SlotKey::Kumo), None);
        let field = if applies {
            let landed = at(EditorId(1), &offered);
            let resync = c
                .answered(offered.id, Answer::Applied(landed))
                .expect("the clear's words are taken back out");
            assert_eq!((resync.if_at, resync.words.as_str()), (Some(landed), ""));
            apply(&mut c, &resync)
        } else {
            let touched = typed(cleared, 1);
            assert_eq!(c.answered(offered.id, Answer::Declined(touched)), None);
            touched
        };
        let _ = permit(c.press(typed(field, 1), Kind::Plain, &facts()));
    }
}

/// A clear while a fill is out withdraws it: the spoken words it lands are taken back out, and a
/// declined one keeps nothing. Mutation: let a clear withdraw only a carry.
#[test]
fn a_clear_withdraws_a_fill_that_is_out() {
    for applies in [true, false] {
        let mut c = Custody::default();
        let kumo = boxed(&mut c, 1, SlotKey::Kumo);
        let fill = c
            .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
            .expect("offered");
        assert_eq!(c.veto(Veto::ClearMain).0, NOTHING);
        if applies {
            let landed = at(EditorId(1), &fill);
            let resync = c
                .answered(fill.id, Answer::Applied(landed))
                .expect("the cleared words are taken back out");
            assert_eq!((resync.if_at, resync.words.as_str()), (Some(landed), ""));
        } else {
            assert_eq!(c.answered(fill.id, Answer::Declined(typed(kumo, 1))), None);
        }
        assert_eq!(c.held(SlotKey::Kumo), None, "applies: {applies}");
    }
}

#[test]
fn custody_debug_prints_no_words() {
    const MARK: &str = "sentinel-c7f2";
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, kumo, 1, MARK.into());
    let told = c.heard(refused(PAIR, 1, Some(MAIN)));
    assert_eq!(c.leave(typed(cleared, 1), MARK.into()), None);
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let pressed = c.press(a, Kind::Plain, &facts());
    let sent = match pressed {
        Pressed::Send(permit) => c.sent(permit, 2, MARK.into()),
        other => panic!("{other:?}"),
    };
    let claimed = format!("{c:?}");
    assert!(claimed.contains("Claim"), "a claim holds the words");
    let (stopped, retired) = c.veto(Veto::Stop);
    let printed = format!("{claimed} {c:?} {told:?} {sent:?} {stopped:?} {retired:?}");
    assert!(!printed.contains(MARK), "Debug printed the words");
    let bytes = format!("{:?}", MARK.as_bytes());
    assert!(
        !printed.contains(&bytes[1..bytes.len() - 1]),
        "Debug printed the bytes"
    );
    assert!(printed.contains("Slot"), "the walk reached the slots");
}

#[test]
fn an_offer_needs_the_edit_count_it_was_made_at() {
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press(typed(card, 1), Kind::Plain, &working) else {
        panic!("asks first");
    };
    assert_eq!(
        c.confirm(typed(card, 2), &offer, Kind::Plain, &working),
        Pressed::Stale
    );
    assert_eq!(
        c.confirm(typed(card, 1), &offer, Kind::Plain, &working),
        Pressed::Stale
    );
}

/// A turn the brain kept is in the chat, whatever its answer then fails with: its words never come
/// home too, and the task it made stays. Mutation: leave the promotion unconfirmed.
#[test]
fn a_kept_turn_stays_in_its_chat_and_its_new_task_stays_made() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T));
    let kept = Heard::Kept {
        pair: PAIR,
        run: RunId(5),
    };
    assert_eq!(c.heard(kept), NOTHING);
    assert_eq!(c.heard(ended(5, T, End::Other)), NOTHING);
    assert_eq!(c.lost(PAIR).0, NOTHING, "the task was made");
    assert!(c.slot(first).is_none());
    assert_eq!(parked(&c, SlotKey::Task(T)), "");
}

/// Words back in `slot`, in no field.
fn home(slot: SlotKey) -> Told {
    Told::Home {
        slot,
        why: Why::NotSent,
        write: None,
        from: Field::Box,
        kind: Kind::Plain,
    }
}

/// A New draft named as task T, with a follow-up sent from the task as turn 2, and run 5 then
/// ended unkept: the rollback waits for turn 2.
fn unkept_behind_a_sibling(c: &mut Custody) -> SlotKey {
    let first = new_sent(c);
    let _ = c.heard(named(1, 5, T));
    show(c, Shown::Detail(SlotKey::Task(T)));
    let sibling = typed(boxed(c, 2, SlotKey::Task(T)), 1);
    let permit = permit(c.press(sibling, Kind::Plain, &facts()));
    assert_eq!(permit.target(), Some(T));
    let _ = c.sent(permit, 2, "two".into());
    assert_eq!(c.heard(ended(5, T, End::Unkept)), [home(SlotKey::Task(T))]);
    assert!(c.slot(first).is_none(), "turn 2 still addresses the task");
    first
}

#[test]
fn an_unkept_failure_keeps_a_new_task_a_sibling_still_addresses_and_rolls_back_after_esc() {
    let mut c = Custody::default();
    let _ = unkept_behind_a_sibling(&mut c);

    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T));
    assert_eq!(c.veto(Veto::Stop).0, NOTHING);
    assert_eq!(
        c.heard(ended(5, T, End::Unkept)),
        [moved(SlotKey::Task(T), first), home(first)],
        "Esc never throws the words away"
    );
    assert!(
        c.slot(SlotKey::Task(T)).is_none(),
        "the thread was never made"
    );
}

#[test]
fn a_rollback_deferred_for_a_sibling_runs_again_when_the_sibling_settles() {
    let mut c = Custody::default();
    let first = unkept_behind_a_sibling(&mut c);
    assert_eq!(
        c.heard(refused(PAIR, 2, Some(T))),
        [
            moved(SlotKey::Task(T), first),
            Told::Home {
                slot: first,
                why: Why::NotSent,
                write: None,
                from: Field::Box,
                kind: Kind::Plain,
            }
        ],
        "refused, the sibling's words come home to the New draft"
    );

    let mut c = Custody::default();
    let first = unkept_behind_a_sibling(&mut c);
    assert_eq!(c.veto(Veto::Stop).0, NOTHING, "its words may come home too");
    assert_eq!(
        c.heard(refused(PAIR, 2, Some(T))),
        [moved(SlotKey::Task(T), first), home(first)]
    );
    let words = c.slot(first).and_then(|slot| slot.unsent.clone());
    assert_eq!(words.expect("both wait").words, "one\n\ntwo");

    let mut c = Custody::default();
    let first = unkept_behind_a_sibling(&mut c);
    let _ = c.heard(named(2, 6, T));
    assert_eq!(
        c.heard(ended(6, T, End::Unkept)),
        [
            moved(SlotKey::Task(T), first),
            Told::Home {
                slot: first,
                why: Why::NotSent,
                write: None,
                from: Field::Box,
                kind: Kind::Plain,
            }
        ],
        "the sibling's own unkept end rolls the task back"
    );

    let mut c = Custody::default();
    let _ = unkept_behind_a_sibling(&mut c);
    let _ = c.heard(named(2, 6, T));
    let answering = Heard::Answering {
        pair: PAIR,
        run: RunId(6),
        thread: T,
    };
    assert_eq!(c.heard(answering), NOTHING, "answered, the thread exists");
    assert!(c.slot(SlotKey::Task(T)).is_some());
}

#[test]
fn a_lost_pair_detaches_an_unconfirmed_new_task_before_its_thread_is_reused() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T));
    let (told, _) = c.lost(PAIR);
    assert_eq!(
        told,
        [
            moved(SlotKey::Task(T), first),
            Told::Home {
                slot: first,
                why: Why::DeliveryUnknown,
                write: None,
                from: Field::Box,
                kind: Kind::Plain,
            }
        ]
    );
    let next = Facts {
        pair: Some(PAIR + 1),
        ..facts()
    };
    let second = c.new_draft();
    show(&mut c, Shown::Detail(second));
    let source = typed(boxed(&mut c, 2, second), 1);
    let sends = permit(c.press(source, Kind::Plain, &next));
    let _ = c.sent(sends, 1, said(1));
    let reused = Heard::Named {
        pair: PAIR + 1,
        turn: 1,
        run: RunId(5),
        thread: T,
    };
    assert_eq!(c.heard(reused), [moved(second, SlotKey::Task(T))]);
    assert_eq!(parked(&c, first), "one");
    assert_eq!(parked(&c, SlotKey::Task(T)), "");
}

#[test]
fn a_newer_send_leaves_an_earlier_turns_words_to_the_brains_word() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    let _ = c.heard(named(1, 5, MAIN));
    let refused_frame = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
    assert_eq!(c.unsent(refused_frame), None);
    let newer = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
    let sent = c.sent(newer, 2, "b".into());
    let _ = apply(&mut c, &sent.clear.expect("clears"));
    let kept = Heard::Kept {
        pair: PAIR,
        run: RunId(5),
    };
    assert_eq!(c.heard(kept), NOTHING, "its words are in the chat");
    assert_eq!(c.heard(ended(5, MAIN, End::Unkept)), NOTHING);
    let _ = home_write(c.heard(refused(PAIR, 2, Some(MAIN))));

    let mut c = Custody::default();
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 1, SlotKey::Task(A)), 1);
    let _ = send_words(&mut c, a, 1, "a".into());
    let _ = c.heard(named(1, 5, A));
    show(&mut c, Shown::Chat);
    let kumo = typed(boxed(&mut c, 2, SlotKey::Kumo), 1);
    let replacing = permit(c.press(kumo, Kind::Plain, &facts()));
    let _ = c.sent(replacing, 2, said(2));
    assert!(
        matches!(
            c.heard(ended(5, A, End::Unkept)).as_slice(),
            [Told::Home {
                slot: SlotKey::Task(A),
                ..
            }]
        ),
        "A's words still come home"
    );
}

#[test]
fn a_pictured_send_taken_after_the_field_typed_on_never_sends_its_words_twice() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Pictured, &facts()));
    let typed_on = typed(kumo, 3);
    assert_eq!(
        c.press(typed_on, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Busy)
    );
    let clear = c
        .sent(sends, 1, said(1))
        .clear
        .expect("the pressing field is asked");
    let later = typed(typed_on, 1);
    assert_eq!(c.answered(clear.id, Answer::Declined(later)), None);
    assert_eq!(
        c.press(later, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Sent)
    );
}

#[test]
fn a_lost_pair_releases_its_waiting_permit_and_the_words_it_held() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _waits = permit(c.press(kumo, Kind::Pictured, &facts()));
    assert_eq!(c.leave(kumo, "pic".into()), None);
    assert_eq!(
        c.lost(PAIR).0,
        [Told::Home {
            slot: SlotKey::Kumo,
            why: Why::NotSent,
            write: None,
            from: Field::Box,
            kind: Kind::Pictured,
        }]
    );
    let (again, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "pic");
    let _ = permit(c.press(typed(again, 1), Kind::Plain, &facts()));
}

#[test]
fn a_waiting_editor_that_unmounts_before_its_takeover_lands_leaves_the_words_parked() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let pane = c.pane();
    let second = EditorId(2);
    let Entered::Deferred {
        source: unapplied, ..
    } = c.enter(second, WINDOW, Field::Box, SlotKey::Kumo, pane)
    else {
        panic!("the first still writes");
    };
    let takeover = c.leave(first, "one".into()).expect("the second takes over");
    assert_eq!(c.leave(unapplied, Content::default()), None);
    assert_eq!(c.answered(takeover.id, Answer::Declined(unapplied)), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "one");
}

/// Parks "draft" in Kumo's box and enters a second editor there, before its takeover lands.
fn entering(c: &mut Custody) -> (Write, Source) {
    let first = typed(boxed(c, 1, SlotKey::Kumo), 1);
    assert_eq!(c.leave(first, "draft".into()), None);
    let Entered::Took { write, source } =
        c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, c.pane())
    else {
        panic!("the box is free");
    };
    (write, source)
}

#[test]
fn an_editor_that_unmounts_before_its_first_write_reaches_it_leaves_the_words_parked() {
    let mut c = Custody::default();
    let (_, unapplied) = entering(&mut c);
    assert_eq!(c.leave(unapplied, Content::default()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "draft");
    let (_, draft) = mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "draft", "no editor still writes the box");
}

#[test]
fn an_unanswered_takeover_leaves_its_words_parked_at_the_writes_own_source() {
    let mut c = Custody::default();
    let (take, _) = entering(&mut c);
    assert_eq!(c.leave(at(EditorId(2), &take), Content::default()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "draft");
}

#[test]
fn a_declined_takeover_stays_in_flight_and_its_words_go_back_with_the_leave() {
    let mut c = Custody::default();
    let (take, unapplied) = entering(&mut c);
    assert_eq!(c.answered(take.id, Answer::Declined(unapplied)), None);
    assert_eq!(c.press(unapplied, Kind::Plain, &facts()), Pressed::Stale);
    assert_eq!(c.leave(unapplied, "typed".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "draft\n\ntyped");
}

#[test]
fn an_applied_takeover_leaves_with_the_fields_snapshot() {
    let mut c = Custody::default();
    let (take, _) = entering(&mut c);
    let applied = apply(&mut c, &take);
    assert_eq!(c.leave(applied, "draft".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "draft");
}

#[test]
fn parked_sent_words_stay_marked_when_their_taker_unmounts_before_the_takeover_lands() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Pictured, &facts()));
    assert_eq!(c.leave(typed(kumo, 1), "pic x".into()), None);
    assert_eq!(c.sent(sends, 1, said(1)).clear, None);
    let Entered::Took { source, .. } =
        c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, c.pane())
    else {
        panic!("the box is free");
    };
    assert_eq!(c.leave(source, Content::default()), None);
    let (again, draft) = mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "pic x");
    assert_eq!(
        c.press(again, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Sent)
    );
}

#[test]
fn a_frame_taken_after_its_field_left_typed_on_marks_the_parked_words_sent() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Pictured, &facts()));
    assert_eq!(c.leave(typed(kumo, 1), "pic x".into()), None);
    assert_eq!(
        c.sent(sends, 1, said(1)).clear,
        None,
        "no field is left to clear"
    );
    let _ = c.heard(named(1, 5, MAIN));
    let (again, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "pic x");
    assert_eq!(
        c.press(again, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Sent)
    );
    let _ = permit(c.press(typed(again, 1), Kind::Plain, &facts()));
}

#[test]
fn two_returns_to_one_slot_join_in_its_item() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, kumo, 1, "one".into());
    let _ = c.heard(named(1, 5, MAIN));
    let pictured = typed(cleared, 1);
    let _waits = permit(c.press(pictured, Kind::Pictured, &facts()));
    assert_eq!(c.leave(pictured, "pic".into()), None);
    let _ = c.heard(ended(5, MAIN, End::Unkept));
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    let _ = c.lost(PAIR);
    let item = c.slot(SlotKey::Kumo).and_then(|slot| slot.unsent.clone());
    assert_eq!(
        item.map(|item| item.words.into_string()),
        Some("one\n\npic".to_owned())
    );
}

#[test]
fn restore_waits_while_the_field_holds_sent_words() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let sends = permit(c.press(kumo, Kind::Plain, &facts()));
    let clear = c.sent(sends, 1, "one".into()).clear.expect("clears");
    let typed_on = typed(kumo, 1);
    assert_eq!(c.answered(clear.id, Answer::Declined(typed_on)), None);
    let _ = c.heard(refused(PAIR, 1, Some(MAIN)));
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(
        c.restore(typed_on, "one x"),
        None,
        "the field already shows the words"
    );
    let restored = c
        .restore(typed(typed_on, 1), "x")
        .expect("restores once the user edits past them");
    assert_eq!(restored.words.as_str(), "one\n\nx");
}

#[test]
fn a_leave_after_a_withdrawn_write_landed_parks_what_it_replaced() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send_words(&mut c, kumo, 1, "x".into());
    let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("offered");
    assert_eq!(c.veto(Veto::ClearMain).0, NOTHING);
    // The write landed, and the field closed before its answer arrived.
    assert_eq!(c.leave(at(EditorId(1), &offered), "x".into()), None);
    assert_eq!(
        parked(&c, SlotKey::Kumo),
        "",
        "the cleared words stay cleared"
    );
}

#[test]
fn a_former_writer_waiting_again_cant_press_with_its_old_source() {
    let mut c = Custody::default();
    let first = boxed(&mut c, 1, SlotKey::Kumo);
    assert_eq!(c.leave(first, Content::default()), None);
    let (second, _) = mount(&mut c, 2, WINDOW, Field::Box, SlotKey::Kumo);
    let pane = c.pane();
    assert!(matches!(
        c.enter(first.editor, PANEL, Field::Box, SlotKey::Kumo, pane),
        Entered::Deferred { .. }
    ));
    assert_eq!(
        c.press(typed(first, 1), Kind::Plain, &facts()),
        Pressed::Stale
    );
    let _ = permit(c.press(typed(second, 1), Kind::Plain, &facts()));
}

#[test]
fn a_name_for_a_task_that_already_has_a_slot_keeps_the_new_draft() {
    let mut c = Custody::default();
    show(&mut c, Shown::Detail(SlotKey::Task(T)));
    let _task = boxed(&mut c, 2, SlotKey::Task(T));
    let first = new_sent(&mut c);
    assert_eq!(c.heard(named(1, 5, T)), NOTHING);
    assert!(c.slot(first).is_some(), "the New draft stays");
}

#[test]
fn a_retired_hold_never_blocks_a_typed_press() {
    let mut c = holding(2);
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let retired = c.intent(Shown::Detail(SlotKey::Task(A)));
    assert_eq!(retired.cancel(), Some((G, PAIR)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let _ = permit(c.press(a, Kind::Plain, &facts()));
    show(&mut c, Shown::Chat);
    let _ = permit(c.press(kumo, Kind::Plain, &facts()));
    assert_eq!(c.hold(GestureId(4), PAIR), Err(HoldRefused::Owed));
}

#[test]
fn leaving_a_holds_slot_retires_it_as_the_case_its_state_requires() {
    let expected = [
        (None, false, Follow::Nothing),
        (Some((G, PAIR)), false, Follow::Nothing),
        (Some((G, PAIR)), true, Follow::Nothing),
        (Some((G, PAIR)), false, Follow::Quiet(tail(9))),
    ];
    for (stage, (cancel, late, follow)) in (0..).zip(expected) {
        let mut c = holding(stage);
        let retired = c.intent(Shown::Overview);
        assert!(!c.speaks(G, PAIR), "stage {stage} no longer speaks");
        assert_eq!(
            (retired.gesture(), retired.cancel(), retired.late()),
            (Some(G), cancel, late),
            "stage {stage}"
        );
        assert_eq!(
            c.published(retired, Enqueued::Accepted),
            follow,
            "stage {stage}"
        );
    }
}

#[test]
fn the_speaker_follows_only_an_accepted_cancel_of_an_adopted_hold() {
    for (outcome, follow) in [
        (Enqueued::Accepted, Follow::Quiet(tail(9))),
        (Enqueued::Covered, Follow::Nothing),
        (Enqueued::Failed, Follow::Seal),
    ] {
        let mut c = holding(3);
        let (_, retired) = c.veto(Veto::Stop);
        assert_eq!(c.published(retired, outcome), follow, "{outcome:?}");
    }
    let mut c = holding(3);
    let (_, retired) = c.veto(Veto::Stop);
    let (_, none) = c.lost(PAIR);
    assert_eq!(none.gesture(), None, "already retired");
    assert_eq!(c.published(retired, Enqueued::Accepted), Follow::Nothing);
}

#[test]
fn a_released_retirement_expects_a_late_run_and_an_unreleased_one_does_not() {
    assert!(!holding(1).intent(Shown::Overview).late(), "open");
    assert!(holding(2).intent(Shown::Overview).late(), "released");
    assert!(
        !holding(3).intent(Shown::Overview).late(),
        "adopted names its run"
    );
}

#[test]
fn the_next_hold_waits_for_the_cancel_to_be_enqueued_or_the_pair_to_close() {
    let mut c = holding(1);
    let retired = c.intent(Shown::Detail(SlotKey::Task(A)));
    show(&mut c, Shown::Chat);
    assert_eq!(c.hold(GestureId(4), PAIR), Err(HoldRefused::Owed));
    assert_eq!(c.published(retired, Enqueued::Failed), Follow::Seal);
    assert_eq!(
        c.hold(GestureId(4), PAIR),
        Err(HoldRefused::Owed),
        "a failed enqueue seals the pair instead"
    );
    assert_eq!(
        c.hold(GestureId(4), PAIR + 1)
            .map(|replaced| replaced.gesture()),
        Ok(None)
    );

    let mut c = holding(1);
    assert_eq!(
        c.intent(Shown::Chat).gesture(),
        None,
        "the hold's own slot is still addressed"
    );
    let (_, retired) = c.veto(Veto::Stop);
    assert_eq!(c.published(retired, Enqueued::Accepted), Follow::Nothing);
    assert!(c.hold(GestureId(4), PAIR).is_ok());

    let mut c = holding(1);
    let (_, _retired) = c.veto(Veto::Stop);
    let _ = c.lost(PAIR);
    assert!(c.hold(GestureId(4), PAIR).is_ok());

    let mut c = holding(1);
    let (_, erased) = c.veto(Veto::Erase);
    assert_eq!(erased.cancel(), Some((G, PAIR)));
    assert_eq!(
        c.hold(GestureId(4), PAIR).map(|r| r.gesture()),
        Err(HoldRefused::Owed),
        "erase keeps the cancel owed"
    );
}

/// A hold released on the box's slot, whose words the brain heard.
fn heard_on(slot: SlotKey) -> Custody {
    let mut c = Custody::default();
    if slot != SlotKey::Kumo {
        show(&mut c, Shown::Detail(slot));
    }
    let _none = c.hold(G, PAIR).expect("admitted");
    c.opened(G, PAIR);
    c.listens(G, PAIR, CLOUD, false);
    c.released(G, PAIR);
    assert_eq!(hears(&mut c, G, "spoken"), NOTHING);
    c
}

fn hears(c: &mut Custody, gesture: GestureId, words: &str) -> Vec<Told> {
    c.words(gesture, PAIR, words.into(), |_| false)
}

/// Where spoken words came home, and what is parked there.
fn spoken(c: &Custody, told: &[Told]) -> Option<(SlotKey, Why, String)> {
    told.iter().find_map(|told| match told {
        Told::Spoken { slot, why, .. } => Some((*slot, *why, parked(c, *slot))),
        _ => None,
    })
}

/// A hold's words outlive the hold, however it ended: a Stop, an Esc, a move to another conversation
/// or a newer hold. The brain's word or its loss settles them, before or after it named the run, and
/// they go only to the conversation they were spoken in, New included. Mutations: drop them with the
/// hold; miss the run named after it; send them to the box's slot; promote a stopped New draft.
#[test]
fn a_holds_words_outlive_it_until_the_brain_settles_them() {
    let new = Custody::default().new_draft();
    for slot in [SlotKey::Kumo, SlotKey::Task(A), new] {
        for how in ["live", "esc", "stop", "left", "newer"] {
            for run in ["none", "before", "after"] {
                for word in ["not kept", "lost", "kept"] {
                    let case = format!("{slot:?}, {how}, run {run}, {word}");
                    let mut c = heard_on(slot);
                    let thread = match slot {
                        SlotKey::Kumo => MAIN,
                        _ => A,
                    };
                    if run == "before" {
                        let _ = c.adopted(G, PAIR, tail_in(9, thread));
                    }
                    let stop = Veto::StopFor {
                        pair: PAIR,
                        through: 0,
                        hold: Some(G),
                    };
                    match how {
                        "esc" => drop(c.veto(Veto::Stop)),
                        "stop" => drop(c.veto(stop)),
                        "left" => drop(c.intent(Shown::Detail(SlotKey::Task(B)))),
                        "newer" => drop(c.hold(GestureId(4), PAIR)),
                        _ => {}
                    }
                    if run == "after" {
                        let _ = c.adopted(G, PAIR, tail_in(9, thread));
                    }
                    let _ = c.heard(ended(9, thread, End::Other));
                    let told = match word {
                        "kept" => {
                            c.stored(G, PAIR);
                            c.lost(PAIR).0
                        }
                        "lost" => c.lost(PAIR).0,
                        _ if run == "none" => c.refused(G, PAIR, HoldStatus::Cancelled, |_| false),
                        _ => c.heard(ended(9, thread, End::Unkept)),
                    };
                    let why = if word == "lost" {
                        Why::DeliveryUnknown
                    } else {
                        Why::NotSent
                    };
                    let home = (word != "kept").then(|| (slot, why, "spoken".to_owned()));
                    assert_eq!(spoken(&c, &told), home, "{case}: {told:?}");
                    assert_eq!(spoken(&c, &c.clone().lost(PAIR).0), None, "{case}: once");
                }
            }
        }
    }
}

/// A clear, an erase or a delete takes the words of a stopped hold it covers and no others, answered
/// or not. Mutation: leave a hold's words out of any of them.
#[test]
fn a_clear_erase_or_delete_takes_the_spoken_words_it_covers_and_no_others() {
    type Way = fn(&mut Custody) -> Vec<Told>;
    for slot in [SlotKey::Kumo, SlotKey::Task(A)] {
        let kumo = slot == SlotKey::Kumo;
        let ways: [(&str, bool, Way); 7] = [
            ("clear", kumo, |c| {
                let _ = c.veto(Veto::ClearMain);
                c.lost(PAIR).0
            }),
            ("erase", true, |c| {
                let _ = c.veto(Veto::Erase);
                c.lost(PAIR).0
            }),
            ("delete", !kumo, |c| {
                let _ = c.veto(Veto::Delete(A));
                c.lost(PAIR).0
            }),
            ("clear unanswered, lost", kumo, |c| {
                c.forget_sent(Some(SlotKey::Kumo));
                c.lost(PAIR).0
            }),
            ("erase unanswered, lost", true, |c| {
                c.forget_sent(None);
                c.lost(PAIR).0
            }),
            ("clear unanswered, refused", kumo, |c| {
                c.refused(G, PAIR, HoldStatus::Cancelled, |at| at == SlotKey::Kumo)
            }),
            ("clear unanswered, not kept", kumo, |c| {
                let thread = if c.box_slot() == Some(SlotKey::Kumo) {
                    MAIN
                } else {
                    A
                };
                let _ = c.adopted(G, PAIR, tail_in(9, thread));
                let unkept = ended(9, thread, End::Unkept);
                c.heard_under(unkept, None, |at| at == SlotKey::Kumo)
            }),
        ];
        for (case, gone, way) in ways {
            let mut c = heard_on(slot);
            let _ = c.veto(Veto::Stop);
            let told = way(&mut c);
            assert_eq!(told.is_empty(), gone, "{slot:?}, {case}: {told:?}");
        }
    }
}

/// Words told after the brain refused the hold or never kept its turn, on the other pipe, still come
/// home with its reason. A hold that is over and has none holds nothing up, and is gone at the next
/// hold's words. Mutations: drop the claim at the refusal; keep the slot busy or its New draft named;
/// keep the claim for good.
#[test]
fn words_told_after_the_refusal_come_home_and_none_hold_nothing_up() {
    let listening = |c: &mut Custody, gesture| {
        let _ = c.hold(gesture, PAIR).expect("admitted");
        c.opened(gesture, PAIR);
        c.listens(gesture, PAIR, CLOUD, false);
        c.released(gesture, PAIR);
    };
    let mut c = Custody::default();
    listening(&mut c, G);
    assert!(!c.idle(SlotKey::Kumo));
    let _ = c.adopted(G, PAIR, tail(9));
    let reason = ErrorKey::ModelUnavailable;
    let unkept = ended(9, MAIN, End::Unkept);
    assert_eq!(c.heard_under(unkept, Some(reason), |_| false), NOTHING);
    assert!(c.idle(SlotKey::Kumo));
    let told = hears(&mut c, G, "late");
    let home = (SlotKey::Kumo, Why::NotSent, "late".to_owned());
    assert_eq!(spoken(&c, &told), Some(home));
    let back = Back::Turn(Some(reason));
    assert_eq!(c.given_back(SlotKey::Kumo), Some(back));

    let mut c = Custody::default();
    listening(&mut c, G);
    let failed = HoldStatus::Failed(HoldFailure::Busy);
    assert_eq!(c.refused(G, PAIR, failed, |_| false), NOTHING);
    c.status(G, PAIR, failed);
    listening(&mut c, GestureId(4));
    assert_eq!(hears(&mut c, GestureId(4), "next"), NOTHING);
    assert_eq!(c.claims.len(), 1, "the first hold's is gone");
    let empty = c.refused(GestureId(4), PAIR, HoldStatus::Empty, |_| false);
    assert_eq!(empty, NOTHING);
    assert!(c.claims.is_empty());

    let mut c = Custody::default();
    let new = c.new_draft();
    show(&mut c, Shown::Detail(new));
    let field = typed(boxed(&mut c, 1, new), 1);
    let _ = send(&mut c, field, 1);
    let _ = c.heard(named(1, 5, A));
    listening(&mut c, G);
    assert_eq!(c.refused(G, PAIR, failed, |_| false), NOTHING);
    let told = c.heard(ended(5, A, End::Unkept));
    let moved = Told::Moved {
        from: SlotKey::Task(A),
        to: new,
    };
    assert!(told.contains(&moved), "the task was never made: {told:?}");
}

/// A hold's claim takes its first words within the bound, holds up no press, and once its run is
/// named waits for that run's word. Mutations: hold up a press; take later words or longer ones; let a
/// late status settle a named run's.
#[test]
fn a_holds_claim_takes_its_words_once_and_waits_for_its_run() {
    let mut c = heard_on(SlotKey::Kumo);
    let field = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let permit = permit(c.press(field, Kind::Plain, &facts()));
    let _ = c.unsent(permit);
    assert_eq!(hears(&mut c, G, "again"), NOTHING);
    let _ = c.adopted(G, PAIR, tail(9));
    let late = c.refused(G, PAIR, HoldStatus::Cancelled, |_| false);
    assert_eq!(late, NOTHING);
    let told = c.lost(PAIR).0;
    let [Told::Spoken { write, .. }] = told.as_slice() else {
        panic!("the words come home once: {told:?}");
    };
    let write = write.as_ref().expect("the field is quiet");
    assert_eq!(write.words.as_str(), "spoken");

    for (over, home) in [(0, true), (1, false)] {
        let mut c = Custody::default();
        let _none = c.hold(G, PAIR).expect("admitted");
        c.opened(G, PAIR);
        c.listens(G, PAIR, CLOUD, false);
        let words = "a".repeat(MAX_TRANSCRIPT_BYTES + over);
        assert_eq!(hears(&mut c, G, &words), NOTHING);
        assert_eq!(!c.lost(PAIR).0.is_empty(), home, "{over} over the bound");
    }
}

/// A hold whose turn failed on this computer's model server comes home as that model's words.
/// Mutation: keep whom the hold was taken for.
#[test]
fn an_unkept_local_holds_words_stay_the_local_models() {
    for (end, local) in [(End::Unkept, false), (End::UnkeptLocal, true)] {
        let mut c = heard_on(SlotKey::Kumo);
        let _ = c.adopted(G, PAIR, tail(9));
        let _ = c.heard(ended(9, MAIN, end));
        assert_eq!(c.was_local(SlotKey::Kumo), local, "{end:?}");
    }
}

/// The loss is told once, and only of words the box will show. Mutations: tell it at every loss
/// event; tell it of another conversation's.
#[test]
fn a_loss_tells_the_peek_once_of_the_words_the_box_gets() {
    let mut c = heard_on(SlotKey::Kumo);
    let _ = c.veto(Veto::Stop);
    assert_eq!((c.spoken_lost(), c.spoken_lost()), (Some(false), None));
    let mut c = heard_on(SlotKey::Kumo);
    let _ = c.intent(Shown::Detail(SlotKey::Task(B)));
    assert_eq!(c.spoken_lost(), None);
}

#[test]
fn a_veto_retires_only_a_hold_it_covers() {
    let mut c = Custody::default();
    show(&mut c, Shown::Detail(SlotKey::Task(A)));
    let _none = c.hold(G, PAIR).expect("admitted");
    c.opened(G, PAIR);
    assert_eq!(c.veto(Veto::ClearMain).1.gesture(), None);
    assert_eq!(c.veto(Veto::Delete(B)).1.gesture(), None);
    assert_eq!(c.veto(Veto::Delete(A)).1.cancel(), Some((G, PAIR)));
}

#[test]
fn a_second_hold_replaces_the_first_only_once_admitted() {
    let mut c = holding(1);
    let replaced = c.hold(GestureId(4), PAIR).expect("admitted");
    assert_eq!(
        (replaced.gesture(), replaced.cancel()),
        (Some(G), Some((G, PAIR)))
    );
    c.opened(GestureId(4), PAIR);
    assert!(!c.speaks(G, PAIR), "the first was retired");
    assert!(c.speaks(GestureId(4), PAIR));
    assert_eq!(c.hold(GestureId(5), PAIR), Err(HoldRefused::Owed));
    assert!(
        c.speaks(GestureId(4), PAIR),
        "a refused hold leaves the live one untouched"
    );
    assert_eq!(c.published(replaced, Enqueued::Accepted), Follow::Nothing);
    let second = c.hold(GestureId(5), PAIR).expect("admitted");
    assert_eq!(second.gesture(), Some(GestureId(4)));

    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    assert_eq!(
        c.hold(G, PAIR).map(|replaced| replaced.gesture()),
        Err(HoldRefused::Nowhere)
    );
}

#[test]
fn a_negative_status_after_release_ends_the_hold_with_no_cancel() {
    let mut c = holding(2);
    c.status(G, PAIR, HoldStatus::Transcribing);
    c.status(GestureId(4), PAIR, HoldStatus::Empty);
    assert!(
        c.hold.is_some(),
        "a positive or foreign status ends nothing"
    );
    c.status(G, PAIR, HoldStatus::Failed(HoldFailure::Busy));
    let retired = c.intent(Shown::Overview);
    assert_eq!((retired.gesture(), retired.cancel()), (None, None));
    show(&mut c, Shown::Chat);
    assert!(c.hold(GestureId(4), PAIR).is_ok());
    let mut c = holding(3);
    c.status(G, PAIR, HoldStatus::Cancelled);
    assert_eq!(
        c.veto(Veto::Stop).1.cancel(),
        Some((G, PAIR)),
        "the run owns an adopted hold"
    );
}

#[test]
fn a_hold_is_named_by_its_gesture_and_its_pair() {
    let other = PAIR + 1;
    let mut c = holding(0);
    c.opened(G, other);
    assert!(!c.speaks(G, PAIR), "another pair's gesture opened nothing");
    c.opened(G, PAIR);
    assert!(!c.speaks(G, other));
    c.status(G, other, HoldStatus::Cancelled);
    c.released(G, other);
    assert!(c.speaks(G, PAIR), "another pair's events end nothing");
    c.released(G, PAIR);
    assert_eq!(c.adopted(G, other, tail(9)), NOTHING);
    assert_eq!(c.adopted(G, PAIR, tail(9)), NOTHING);
    let late = Heard::Answering {
        pair: other,
        run: RunId(9),
        thread: MAIN,
    };
    assert_eq!(c.heard(late), NOTHING);
    assert_eq!(
        c.clone().end(G, PAIR).cancel(),
        Some((G, PAIR)),
        "another pair's run 9 doesn't own this hold"
    );
    let own = Heard::Answering {
        pair: PAIR,
        run: RunId(9),
        thread: MAIN,
    };
    assert_eq!(c.heard(own), NOTHING);
    assert_eq!(c.end(G, PAIR).gesture(), None, "its own run took it");
}

#[test]
fn a_hold_ended_here_owes_what_its_stage_published_and_keeps_typed_claims() {
    // Staged: Link refused the recognition, or the key came up before it opened. Open: the
    // device failed. Any stage: Enter cancelled voice.
    for (stage, owes) in [(0, false), (1, true), (2, true), (3, true)] {
        let mut c = holding(stage);
        let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let _ = send_words(&mut c, kumo, 1, "one".into());
        assert_eq!(c.end(GestureId(4), PAIR).gesture(), None, "another hold");
        let ended = c.end(G, PAIR);
        assert_eq!(
            (ended.gesture(), ended.cancel().is_some()),
            (Some(G), owes),
            "stage {stage}"
        );
        assert!(!c.speaks(G, PAIR));
        assert_eq!(
            c.heard(refused(PAIR, 1, Some(MAIN))).len(),
            1,
            "stage {stage}: the typed claim stays"
        );
        let _ = c.published(ended, Enqueued::Accepted);
        assert!(c.hold(GestureId(4), PAIR).is_ok(), "stage {stage}");
    }
}

#[test]
fn a_spoken_turn_from_a_new_box_promotes_it_like_a_typed_one() {
    let mut c = Custody::default();
    let new = c.new_draft();
    show(&mut c, Shown::Detail(new));
    let _none = c.hold(G, PAIR).expect("admitted");
    c.opened(G, PAIR);
    c.released(G, PAIR);
    assert_eq!(
        c.adopted(G, PAIR, tail_in(9, T)),
        [moved(new, SlotKey::Task(T))]
    );
    show(&mut c, Shown::Detail(SlotKey::Task(T)));
    assert_eq!(
        c.heard(ended(9, T, End::Unkept)),
        [moved(SlotKey::Task(T), new)],
        "never stored, the task goes back to its New draft"
    );
}

/// The brain's word that it stored a spoken turn may come before the name of its run, on the other
/// pipe: the task is as real as when it comes after, also one a typed turn's name moved the draft to
/// first. Mutations: forget the word once the claim is gone; confirm only a promotion the hold made.
#[test]
fn a_task_stored_before_its_run_is_named_stays_when_the_brain_is_lost() {
    for early in [true, false] {
        let new = Custody::default().new_draft();
        let mut c = heard_on(new);
        if early {
            c.stored(G, PAIR);
        }
        let told = c.adopted(G, PAIR, tail_in(9, T));
        assert_eq!(told, [moved(new, SlotKey::Task(T))], "early {early}");
        if !early {
            c.stored(G, PAIR);
        }
        assert_eq!(c.lost(PAIR).0, NOTHING, "early {early}");

        let mut c = Custody::default();
        let new = c.new_draft();
        show(&mut c, Shown::Detail(new));
        let field = typed(boxed(&mut c, 1, new), 1);
        let _ = send(&mut c, field, 1);
        let _ = c.heard(named(1, 5, T));
        let _none = c.hold(G, PAIR).expect("admitted");
        c.opened(G, PAIR);
        c.listens(G, PAIR, CLOUD, false);
        c.released(G, PAIR);
        if early {
            c.stored(G, PAIR);
        }
        assert_eq!(c.adopted(G, PAIR, tail_in(9, T)), NOTHING);
        if !early {
            c.stored(G, PAIR);
        }
        let told = c.lost(PAIR).0;
        let back = |told: &Told| matches!(told, Told::Moved { .. });
        assert!(!told.iter().any(back), "early {early}: {told:?}");
    }
}

#[test]
fn a_refused_turn_refills_a_draft_whose_taker_unmounted_before_its_takeover_landed() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, kumo, 1, "one".into());
    assert_eq!(c.leave(cleared, Content::default()), None);
    for id in [2, 3] {
        let Entered::Took { source, .. } =
            c.enter(EditorId(id), PANEL, Field::Box, SlotKey::Kumo, c.pane())
        else {
            panic!("the box is free");
        };
        assert_eq!(c.leave(source, Content::default()), None);
    }
    assert_eq!(home_write(c.heard(refused(PAIR, 1, Some(MAIN)))), None);
    assert_eq!(c.held(SlotKey::Kumo), None);
    assert_eq!(mount(&mut c, 4, PANEL, Field::Box, SlotKey::Kumo).1, "one");

    // A field that hands back words it couldn't have typed still makes a new draft.
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, kumo, 1, "one".into());
    assert_eq!(c.leave(cleared, Content::default()), None);
    let Entered::Took { source, .. } =
        c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, c.pane())
    else {
        panic!("the box is free");
    };
    let taken = c.slot(SlotKey::Kumo).expect("slot").generation;
    assert_eq!(c.leave(source, "stray".into()), None);
    assert_ne!(c.slot(SlotKey::Kumo).expect("slot").generation, taken);
    assert_eq!(home_write(c.heard(refused(PAIR, 1, Some(MAIN)))), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
}

#[test]
fn an_item_is_held_only_once_no_write_carries_it_into_the_field() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, kumo, 1, "one".into());
    let carry = home_write(c.heard(refused(PAIR, 1, Some(MAIN))))
        .expect("the untouched field takes its words back");
    assert_eq!(c.held(SlotKey::Kumo), None);
    assert_eq!(
        c.answered(carry.id, Answer::Declined(typed(cleared, 1))),
        None
    );
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
}

#[test]
fn a_slot_is_idle_only_with_no_editor_draft_item_permit_or_claim() {
    let mut c = Custody::default();
    let new = c.new_draft();
    assert!(c.idle(new), "a slot never entered holds nothing");
    show(&mut c, Shown::Detail(new));
    let Entered::Took { write, .. } = c.enter(EditorId(1), PANEL, Field::Box, new, c.pane()) else {
        panic!("the new box is free");
    };
    assert!(!c.idle(new), "an editor writes it");
    let source = typed(apply(&mut c, &write), 1);
    let waits = permit(c.press(source, Kind::Pictured, &facts()));
    assert_eq!(c.leave(source, "pic".into()), None);
    assert!(!c.idle(new), "a permit holds its words");
    assert_eq!(c.unsent(waits).map(|w| w.words), None);
    assert_eq!(parked(&c, new), "pic");
    assert!(!c.idle(new), "the refused frame's words are parked");
    let other = c.new_draft();
    assert!(c.idle(other));
    assert!(c.idle(SlotKey::Task(A)), "a slot nobody made is idle");

    show(&mut c, Shown::Chat);
    let kumo = typed(boxed(&mut c, 2, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    assert_eq!(c.leave(cleared, Content::default()), None);
    assert!(!c.idle(SlotKey::Kumo), "a sent turn may still come home");

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    assert_eq!(c.leave(typed(cleared, 1), Content::default()), None);
    assert_eq!(home_write(c.heard(refused(PAIR, 1, Some(MAIN)))), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "");
    assert!(c.claims.is_empty());
    assert!(!c.idle(SlotKey::Kumo), "an unsent item alone keeps a slot");
}

#[test]
fn only_the_open_pair_keeps_its_claims_whatever_order_the_close_was_heard_in() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    assert_eq!(c.leave(cleared, Content::default()), None);
    assert_eq!(
        c.paired(Some(PAIR)).0,
        NOTHING,
        "the open pair keeps its claim"
    );
    let (told, retired) = c.paired(Some(PAIR + 1));
    assert_eq!(retired.gesture(), None);
    assert!(
        matches!(
            told.as_slice(),
            [Told::Home {
                slot: SlotKey::Kumo,
                why: Why::DeliveryUnknown,
                write: None,
                from: Field::Box,
                kind: Kind::Plain,
            }]
        ),
        "{told:?}"
    );
    assert_eq!(parked(&c, SlotKey::Kumo), "one");
    assert_eq!(c.paired(None).0, NOTHING, "lost once");
}

#[test]
fn a_new_pair_loses_the_old_pairs_reservation_pending_press_promotion_and_hold() {
    let other = Some(PAIR + 1);
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let waits = permit(c.press(kumo, Kind::Plain, &facts()));
    assert_eq!(c.leave(kumo, "draining".into()), None);
    assert_eq!(
        c.paired(other).0,
        [Told::Home {
            slot: SlotKey::Kumo,
            why: Why::NotSent,
            write: None,
            from: Field::Box,
            kind: Kind::Plain,
        }],
        "a reservation"
    );
    assert_eq!(c.unsent(waits), None, "released once");

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let wait = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    assert_eq!(c.press(kumo, Kind::Plain, &wait), Pressed::Waiting);
    let _ = c.paired(other);
    assert_eq!(
        c.heard(Heard::Ready { pair: PAIR }),
        NOTHING,
        "a pending press"
    );

    let mut c = Custody::default();
    let new = c.new_draft();
    show(&mut c, Shown::Detail(new));
    let _none = c.hold(G, PAIR).expect("admitted");
    c.opened(G, PAIR);
    c.released(G, PAIR);
    let _ = c.adopted(G, PAIR, tail_in(9, T));
    let ended = c.end(G, PAIR);
    let _ = c.published(ended, Enqueued::Accepted);
    assert_eq!(
        c.paired(other).0,
        [moved(SlotKey::Task(T), new)],
        "a provisional promotion, its hold and claim gone"
    );

    let mut c = holding(1);
    assert_eq!(c.paired(other).1.gesture(), Some(G), "a hold");
}

/// F6: words a permit held after their field left refill the draft only while nobody edited it
/// since that leave; once a later box typed in it and emptied it, a refused permit or frame
/// brings them back as the unsent item. Mutation: home them at the generation the refusal finds.
#[test]
fn a_left_press_s_words_never_refill_a_draft_edited_since() {
    for wire in [false, true] {
        let mut c = Custody::default();
        let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let sends = permit(c.press(kumo, Kind::Plain, &facts()));
        assert_eq!(c.leave(kumo, "pic".into()), None);
        let (second, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
        assert_eq!(draft, "");
        assert_eq!(c.leave(typed(second, 2), Content::default()), None);
        if wire {
            let _ = c.sent(sends, 1, "pic".into());
            let _ = c.heard(refused(PAIR, 1, Some(MAIN)));
        } else {
            assert_eq!(c.unsent(sends), None);
        }
        assert_eq!(parked(&c, SlotKey::Kumo), "", "wire: {wire}");
        assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent), "wire: {wire}");
    }
}

/// A card's words come home naming the card, also once its field closed, so the card can say
/// they weren't sent. Mutation: name the box for every claim.
#[test]
fn words_come_home_naming_the_field_that_sent_them() {
    let mut c = Custody::default();
    show(&mut c, Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let cleared = send(&mut c, typed(card, 1), 1);
    assert_eq!(c.leave(cleared, Content::default()), None);
    assert_eq!(
        c.heard(refused(PAIR, 1, Some(A))),
        [Told::Home {
            slot: SlotKey::Task(A),
            why: Why::NotSent,
            write: None,
            from: Field::Card,
            kind: Kind::Plain,
        }]
    );
    assert_eq!(parked(&c, SlotKey::Task(A)), "one");
}

/// Esc or a clear takes back a press waiting for its pair: the pair's ready resumes nothing. A
/// question's intent waits for its own answer. Mutation: withdraw nothing, or the question too.
#[test]
fn a_withdrawn_wait_never_resumes_and_a_question_stays() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    c.withdraw();
    assert_eq!(c.heard(Heard::Ready { pair: PAIR }), NOTHING);
    let asks = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press(kumo, Kind::Plain, &asks) else {
        panic!("the press asks first");
    };
    c.withdraw();
    assert!(matches!(
        c.confirm(kumo, &offer, Kind::Plain, &asks),
        Pressed::Send(_)
    ));
}

/// The box's Stop takes back only the waiting press it saw: a newer press waiting in its place
/// stays and resumes on the pair's ready. Mutation: `withdraw_of` closes any pending intent.
#[test]
fn a_stop_takes_back_only_the_wait_it_saw() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    let seen = c.waiting().expect("the press waits");
    let again = typed(kumo, 1);
    assert_eq!(c.press(again, Kind::Plain, &waits), Pressed::Waiting);
    let newer = c.waiting().expect("the newer press waits");
    assert_ne!(newer, seen);
    c.withdraw_of(seen);
    assert_eq!(c.waiting(), Some(newer), "the newer press still waits");
    assert_eq!(
        c.heard(Heard::Ready { pair: PAIR }),
        [Told::Resume(Ticket(newer))]
    );
}

/// A field's late edits reach only the draft it left, newest first and never an older one; an
/// editor that never left there changes nothing. Mutation: take a late edit from any editor, or
/// one no newer than the last taken.
#[test]
fn a_late_edit_goes_only_to_the_draft_its_field_left_in_order() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    assert_eq!(c.leave(first, "draft".into()), None);
    let unknown = Source {
        editor: EditorId(9),
        ..typed(first, 1)
    };
    assert_eq!(c.late(unknown, "other".into(), Typed::Before), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "draft");
    assert_eq!(
        c.late(typed(first, 2), "draft, late".into(), Typed::Before),
        None
    );
    assert_eq!(
        c.late(typed(first, 1), "draft, l".into(), Typed::Before),
        None
    );
    assert_eq!(
        c.late(typed(first, 2), "draft, lat".into(), Typed::Before),
        None
    );
    assert_eq!(parked(&c, SlotKey::Kumo), "draft, late");
    show(&mut c, Shown::Detail(SlotKey::Task(B)));
    let b = typed(boxed(&mut c, 2, SlotKey::Task(B)), 1);
    assert_eq!(c.leave(b, "b words".into()), None);
    assert_eq!(
        c.late(typed(first, 3), "draft, later".into(), Typed::Before),
        None
    );
    assert_eq!(parked(&c, SlotKey::Kumo), "draft, later");
    assert_eq!(parked(&c, SlotKey::Task(B)), "b words");
    show(&mut c, Shown::Chat);
    let (_, draft) = mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "draft, later");
}

/// Late edits after a hand-over go to the editor that took the words, as a write conditional on
/// its untouched takeover: applied, the next late edit follows; declined or past a send, they
/// go nowhere. Mutation: write them unconditionally, or to the slot once it moved on.
#[test]
fn a_late_edit_reaches_only_the_untouched_editor_that_took_its_words() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let Entered::Deferred { .. } =
        c.enter(EditorId(2), WINDOW, Field::Box, SlotKey::Kumo, c.pane())
    else {
        panic!("the window waits on the panel");
    };
    let take = c
        .leave(first, "hello".into())
        .expect("the window takes the words");
    let window = apply(&mut c, &take);
    let late = c
        .late(typed(first, 2), "hello, late".into(), Typed::Before)
        .expect("a late write");
    assert_eq!((late.editor, late.if_at), (EditorId(2), Some(window)));
    assert_eq!(late.words.as_str(), "hello, late");
    let window = apply(&mut c, &late);
    let later = c
        .late(typed(first, 3), "hello, later".into(), Typed::Before)
        .expect("a later write");
    assert_eq!(later.if_at, Some(window));
    let typed_on = typed(window, 1);
    assert_eq!(c.answered(later.id, Answer::Declined(typed_on)), None);
    let after = send(&mut c, typed_on, 1);
    assert_eq!(
        c.late(typed(first, 4), "hello, latest".into(), Typed::Before),
        None
    );
    assert_eq!(c.leave(typed(after, 1), "mine".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "mine");
}

#[test]
fn a_late_conflict_keeps_the_latest_whole_version_for_restore() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    assert_eq!(c.leave(first, "abc".into()), None);
    let window = typed(boxed(&mut c, 2, SlotKey::Kumo), 1);
    let late = c
        .late(typed(first, 2), "aBc".into(), Typed::Before)
        .unwrap();
    assert_eq!(c.late(typed(first, 3), "aBC".into(), Typed::Before), None);
    assert_eq!(c.answered(late.id, Answer::Conflict(window)), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(
        c.restore(window, "a日本c").unwrap().words.as_str(),
        "aBC\n\na日本c"
    );
}

/// Late edits that come while a late write is out wait for its answer, the newest whole field
/// only, and when it was typed: applied, they follow it as the next late write; declined, they're
/// dropped. Mutation: drop them, keep the first, or follow a declined write.
#[test]
fn late_edits_wait_for_the_late_write_out() {
    for applies in [true, false] {
        let mut c = Custody::default();
        let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let Entered::Deferred { .. } =
            c.enter(EditorId(2), WINDOW, Field::Box, SlotKey::Kumo, c.pane())
        else {
            panic!("the window waits on the panel");
        };
        let take = c
            .leave(first, "hi".into())
            .expect("the window takes the words");
        assert_eq!(take.late, None);
        let window = typed(apply(&mut c, &take), 1);
        let late = c
            .late(typed(first, 1), "hi f".into(), Typed::Before)
            .expect("a late write");
        assert_eq!(
            (late.if_at, late.late),
            (Some(at(EditorId(2), &take)), Some(Typed::Before))
        );
        assert_eq!(c.late(typed(first, 2), "hi fg".into(), Typed::Before), None);
        assert_eq!(c.late(typed(first, 3), "hi fgh".into(), Typed::After), None);
        if applies {
            let landed = typed(at(EditorId(2), &late), 1);
            let next = c
                .answered(late.id, Answer::Applied(landed))
                .expect("the newest late words follow");
            assert_eq!(
                (next.if_at, next.words.as_str(), next.late),
                (Some(landed), "hi fgh", Some(Typed::After))
            );
        } else {
            assert_eq!(c.answered(late.id, Answer::Declined(window)), None);
            assert_eq!(
                c.late(typed(first, 4), "hi fghi".into(), Typed::Before),
                None
            );
        }
    }
}

/// A taker that typed and leaves at the source a late write names parks its own field: late words
/// join typing only in the field. Mutation: park the late write's words.
#[test]
fn a_taker_that_typed_parks_its_own_words_over_a_late_write() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let Entered::Deferred { .. } =
        c.enter(EditorId(2), WINDOW, Field::Box, SlotKey::Kumo, c.pane())
    else {
        panic!("the window waits on the panel");
    };
    let take = c
        .leave(first, "hi".into())
        .expect("the window takes the words");
    apply(&mut c, &take);
    let late = c
        .late(typed(first, 1), "hi f".into(), Typed::Before)
        .expect("a late write");
    assert_eq!(c.late(typed(first, 2), "hi fg".into(), Typed::Before), None);
    let landed = typed(at(EditorId(2), &late), 1);
    let next = c.answered(late.id, Answer::Applied(landed));
    assert_eq!(next.and_then(|next| next.if_at), Some(landed));
    assert_eq!(c.leave(landed, "hi d f".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "hi d f");
}

/// A late edit that comes while a press waits to send goes nowhere, nor after the send: merged in,
/// it would bring back the sent words. Mutation: offer it over the press.
#[test]
fn a_late_edit_never_joins_a_pressed_draft() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let Entered::Deferred { .. } =
        c.enter(EditorId(2), WINDOW, Field::Box, SlotKey::Kumo, c.pane())
    else {
        panic!("the window waits on the panel");
    };
    let take = c
        .leave(first, "hi".into())
        .expect("the window takes the words");
    let window = typed(apply(&mut c, &take), 1);
    let permit = permit(c.press(window, Kind::Plain, &facts()));
    assert_eq!(c.late(typed(first, 1), "hi f".into(), Typed::Before), None);
    let clear = c.sent(permit, 1, "hi d".into()).clear;
    assert_eq!(clear.as_ref().and_then(|clear| clear.if_at), Some(window));
    apply(&mut c, &clear.expect("the field is cleared"));
    assert_eq!(c.late(typed(first, 2), "hi fg".into(), Typed::Before), None);
}

/// A late edit that comes while the takeover of its words is still out replaces them, then follows
/// the takeover as a conditional write once applied, and the next late edit follows that; an
/// editor that leaves before applying parks the late words. Mutation: keep the takeover's words
/// over the late ones, or leave the next late edit waiting on the takeover's generation.
#[test]
fn a_late_edit_overtakes_a_takeover_still_out() {
    for applies in [true, false] {
        let mut c = Custody::default();
        let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        assert_eq!(c.leave(first, "draft".into()), None);
        let Entered::Took { write, .. } =
            c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, c.pane())
        else {
            panic!("the box takes Kumo's slot");
        };
        assert_eq!(write.words.as_str(), "draft");
        assert_eq!(
            c.late(typed(first, 2), "draft, late".into(), Typed::Before),
            None
        );
        if applies {
            let fresh = at(EditorId(2), &write);
            let late = c
                .answered(write.id, Answer::Applied(fresh))
                .expect("a late write");
            assert_eq!(
                (late.if_at, late.words.as_str()),
                (Some(fresh), "draft, late")
            );
            let landed = apply(&mut c, &late);
            let next = c.late(typed(first, 3), "draft, later".into(), Typed::Before);
            assert_eq!(next.map(|write| write.if_at), Some(Some(landed)));
        } else {
            let unwritten = Source {
                editor: EditorId(2),
                basis: Gen::UNWRITTEN,
                edits: 0,
            };
            assert_eq!(c.leave(unwritten, Content::default()), None);
            assert_eq!(parked(&c, SlotKey::Kumo), "draft, late");
        }
    }
}

/// A leave that parked words other than the field's own (a carrying write's, at its source) or
/// handed them to a permit takes no late edit: the words coming home, the sent words and the
/// item stay where they are. Mutation: record every leave for late edits.
#[test]
fn a_late_edit_never_replaces_words_its_field_did_not_hold() {
    // Words coming home cross the leave: the carrying write's words are parked.
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, first, 1, "refused words".into());
    let carry = home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("a carrying write");
    assert_eq!(carry.if_at, Some(cleared));
    assert_eq!(c.leave(cleared, Content::default()), None);
    assert_eq!(c.late(typed(cleared, 1), "k".into(), Typed::Before), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "refused words");

    // A clear crosses the leave, with or without a box waiting to take the words.
    for waiting in [false, true] {
        let mut c = Custody::default();
        let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let permit = permit(c.press(first, Kind::Plain, &facts()));
        assert!(c.sent(permit, 1, "hello".into()).clear.is_some());
        if waiting {
            let window = c.enter(EditorId(2), WINDOW, Field::Box, SlotKey::Kumo, c.pane());
            assert!(matches!(window, Entered::Deferred { .. }));
        }
        let take = c.leave(first, "hello".into());
        assert_eq!(take.map(|take| take.words), waiting.then(Content::default));
        assert_eq!(
            c.late(typed(first, 1), "hello!".into(), Typed::Before),
            None
        );
        assert_eq!(parked(&c, SlotKey::Kumo), "");
    }

    // A pictured press's permit holds the words the field left with, before and after it's spent.
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let permit = permit(c.press(first, Kind::Pictured, &facts()));
    assert_eq!(c.leave(first, "hello".into()), None);
    assert_eq!(
        c.late(typed(first, 1), "hello!".into(), Typed::Before),
        None
    );
    assert_eq!(c.sent(permit, 1, "hello".into()), Sent::default());
    assert_eq!(
        c.late(typed(first, 2), "hello!!".into(), Typed::Before),
        None
    );
    assert_eq!(parked(&c, SlotKey::Kumo), "");

    // Restore's carrying write crosses the leave: the item and the field's words are parked.
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send_words(&mut c, first, 1, "pic".into());
    let carry = home_write(c.heard(refused(PAIR, 1, Some(MAIN)))).expect("a carrying write");
    let moved_on = typed(cleared, 1);
    assert_eq!(c.answered(carry.id, Answer::Declined(moved_on)), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    let restore = c.restore(moved_on, "abc").expect("a carrying write");
    assert_eq!(restore.if_at, Some(moved_on));
    assert_eq!(c.leave(moved_on, "abc".into()), None);
    assert_eq!(
        c.late(typed(moved_on, 1), "abcd".into(), Typed::Before),
        None
    );
    assert_eq!(parked(&c, SlotKey::Kumo), "pic\n\nabc");
}

/// A lost brain's spoken words come home without replacing a draft: into an idle slot's parked
/// draft, offered to a quiet writer, and otherwise after the slot's unsent item. Mutations: park
/// over words already parked; offer while a write is out.
#[test]
fn spoken_words_come_home_without_replacing_a_draft() {
    let mut c = Custody::default();
    assert_eq!(c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "spoken");
    assert_eq!(c.held(SlotKey::Kumo), None);
    assert_eq!(
        mount(&mut c, 1, PANEL, Field::Box, SlotKey::Kumo).1,
        "spoken"
    );

    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let fill = c
        .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
        .expect("offered");
    assert_eq!((fill.if_at, fill.words.as_str()), (Some(kumo), "spoken"));
    assert_eq!(
        c.held(SlotKey::Kumo),
        None,
        "no notice while the fill is out"
    );
    assert_eq!(c.spoken_home(SlotKey::Kumo, "again".into(), &CLOUD), None);
    assert_eq!(c.answered(fill.id, Answer::Declined(typed(kumo, 1))), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    let restored = c.restore(typed(kumo, 1), "mine").expect("restores");
    // The fill's words join the item only when declined, after what came home meanwhile.
    assert_eq!(restored.words, "again\n\nspoken\n\nmine");

    let mut c = Custody::default();
    let _ = boxed(&mut c, 1, SlotKey::Kumo);
    let fill = c
        .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
        .expect("offered");
    let filled = apply(&mut c, &fill);
    assert_eq!(
        c.held(SlotKey::Kumo),
        None,
        "an applied fill spends the item"
    );
    assert_eq!(c.leave(filled, "spoken".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "spoken");

    // A takeover still out: one write at a time, so the words wait as the item.
    let mut c = Custody::default();
    let entered = c.enter(EditorId(1), PANEL, Field::Box, SlotKey::Kumo, c.pane());
    assert!(matches!(entered, Entered::Took { .. }), "{entered:?}");
    assert_eq!(c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    assert_eq!(c.leave(kumo, "mine".into()), None);
    assert_eq!(c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "mine");
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
}

/// Spoken words given back are told apart from any other draft while they stand untouched: parked,
/// filled in, or left by a field that would have taken them, and across a leave and a takeover.
/// An edit, a send, a press that took them along and another draft end that; words that wait as
/// the item never begin it. Mutations: forget the generation or the edits; keep it past a send.
#[test]
fn given_back_words_are_known_until_they_are_edited_or_sent() {
    let parked_back = || {
        let mut c = Custody::default();
        assert_eq!(c.given_back(SlotKey::Kumo), None);
        assert_eq!(c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD), None);
        assert_eq!(c.given_back(SlotKey::Kumo), Some(Back::Hold), "parked");
        let (kumo, _) = mount(&mut c, 1, PANEL, Field::Box, SlotKey::Kumo);
        assert_eq!(c.given_back(SlotKey::Kumo), Some(Back::Hold), "taken over");
        (c, kumo)
    };

    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let fill = c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD);
    assert_eq!(
        c.given_back(SlotKey::Kumo),
        None,
        "not before the field took it"
    );
    let filled = apply(&mut c, &fill.expect("offered"));
    assert_eq!(c.given_back(SlotKey::Kumo), Some(Back::Hold), "filled");
    assert_ne!(filled, kumo);
    assert_eq!(c.leave(filled, "spoken".into()), None);
    assert_eq!(
        c.given_back(SlotKey::Kumo),
        Some(Back::Hold),
        "left untouched"
    );
    let (kumo, _) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(c.leave(typed(kumo, 1), "spoken on".into()), None);
    assert_eq!(c.given_back(SlotKey::Kumo), None, "edited");

    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let _ = c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD);
    assert_eq!(c.leave(kumo, Content::default()), None);
    assert_eq!(
        c.given_back(SlotKey::Kumo),
        Some(Back::Hold),
        "parked by the leave"
    );

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let fill = c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD);
    let fill = fill.expect("offered");
    assert_eq!(c.answered(fill.id, Answer::Declined(typed(kumo, 2))), None);
    assert_eq!(c.given_back(SlotKey::Kumo), None, "behind Restore");

    // A press counts the field's edits, sent or not.
    let (mut c, kumo) = parked_back();
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    let waiting = c.press(typed(kumo, 1), Kind::Plain, &waits);
    assert_eq!(waiting, Pressed::Waiting);
    assert_eq!(c.given_back(SlotKey::Kumo), None, "edited, then pressed");

    let (mut c, kumo) = parked_back();
    let pressed = permit(c.press(kumo, Kind::Plain, &facts()));
    assert_eq!(
        c.given_back(SlotKey::Kumo),
        Some(Back::Hold),
        "not sent yet"
    );
    let sent = c.sent(pressed, 1, "spoken".into());
    assert_eq!(c.given_back(SlotKey::Kumo), None, "sent");
    let _ = apply(&mut c, &sent.clear.expect("a clear"));
    assert_eq!(c.given_back(SlotKey::Kumo), None, "and cleared");

    let (mut c, kumo) = parked_back();
    let pressed = permit(c.press(kumo, Kind::Plain, &facts()));
    assert_eq!(c.leave(kumo, "spoken".into()), None);
    assert_eq!(c.given_back(SlotKey::Kumo), None, "gone with the press");
    let _ = c.sent(pressed, 1, "spoken".into());
    assert_eq!(c.given_back(SlotKey::Kumo), None, "and sent");
}

/// Spoken words the brain turned down keep its reason as typed ones do: once the field takes them,
/// when it leaves as they land, or behind Restore when it doesn't take them. Mutations: say a lost
/// hold's line of them; forget the reason of a fill the field refused.
#[test]
fn a_turned_down_holds_reason_stays_with_its_words() {
    let reason = Some(ErrorKey::ModelUnavailable);
    let turned = || {
        let mut c = Custody::default();
        let kumo = boxed(&mut c, 1, SlotKey::Kumo);
        let fill = c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD);
        c.turned_down(SlotKey::Kumo, reason);
        assert_eq!(c.given_back(SlotKey::Kumo), None, "not before they land");
        (c, kumo, fill.expect("offered"))
    };
    let back = Some(Back::Turn(reason));

    let (mut c, _, fill) = turned();
    let _ = apply(&mut c, &fill);
    assert_eq!(c.given_back(SlotKey::Kumo), back, "taken");

    let (mut c, kumo, _) = turned();
    assert_eq!(c.leave(kumo, Content::default()), None);
    assert_eq!(c.given_back(SlotKey::Kumo), back, "left as they landed");

    let (mut c, kumo, fill) = turned();
    let newer = Answer::Declined(typed(kumo, 1));
    assert_eq!(c.answered(fill.id, newer), None);
    assert_eq!(c.held_for(SlotKey::Kumo), reason, "behind Restore");

    let (mut c, kumo, _) = turned();
    assert_eq!(c.leave(typed(kumo, 1), "typed".into()), None);
    assert_eq!(c.held_for(SlotKey::Kumo), reason, "left with its own words");
}

/// A lost hold's picture is told of with its words wherever they went: parked, filled in, left as they
/// landed, behind Restore and once restored, or turned down for a reason; a later loss changes only its
/// own words' line. A hold with no picture never mentions one. Mutations: keep one record for every
/// conversation; forget it behind Restore, at a restore or with a reason; spend it for words that
/// joined later, or came after a clear.
#[test]
fn a_lost_picture_is_told_of_with_its_words_wherever_they_went() {
    const KUMO: SlotKey = SlotKey::Kumo;
    let speak = |c: &mut Custody, gesture, pictured| {
        let gesture = GestureId(gesture);
        let _none = c.hold(gesture, PAIR).expect("admitted");
        c.opened(gesture, PAIR);
        c.listens(gesture, PAIR, CLOUD, pictured);
        c.released(gesture, PAIR);
        assert_eq!(hears(c, gesture, "spoken"), NOTHING);
    };
    let lose = |c: &mut Custody, gesture, pictured| {
        speak(c, gesture, pictured);
        let told = c.lost(PAIR).0;
        let [Told::Spoken { write, .. }] = told.as_slice() else {
            panic!("the words come home: {told:?}");
        };
        write.clone()
    };
    let draft = |c: &Custody, slot| (c.given_back(slot), c.given_back_pictured(slot));
    let item = |c: &Custody| (c.held(KUMO).is_some(), c.held_pictured(KUMO));
    let nothing = (None, false);
    for pictured in [true, false] {
        let back = (Some(Back::Hold), pictured);

        let mut c = Custody::default();
        assert_eq!(lose(&mut c, 1, pictured), None);
        assert_eq!(draft(&c, KUMO), back, "parked");
        show(&mut c, Shown::Detail(SlotKey::Task(A)));
        assert_eq!(lose(&mut c, 2, !pictured), None);
        assert_eq!(draft(&c, KUMO), back, "after a loss elsewhere");
        let there = (Some(Back::Hold), !pictured);
        assert_eq!(draft(&c, SlotKey::Task(A)), there);
        show(&mut c, Shown::Chat);
        assert_eq!(lose(&mut c, 3, !pictured), None);
        assert_eq!(draft(&c, KUMO), back, "after a loss that waits behind it");
        assert_eq!(item(&c), (true, !pictured));

        let mut c = Custody::default();
        let field = boxed(&mut c, 1, KUMO);
        let fill = lose(&mut c, 1, pictured).expect("offered");
        assert_eq!(draft(&c, KUMO), nothing, "not before they land");
        let mut left = c.clone();
        let filled = apply(&mut c, &fill);
        assert_eq!(draft(&c, KUMO), back, "filled");
        assert_eq!(c.leave(typed(filled, 1), "edited".into()), None);
        assert_eq!(draft(&c, KUMO), nothing, "edited");
        assert_eq!(left.leave(field, Content::default()), None);
        assert_eq!(draft(&left, KUMO), back, "left as they landed");

        let mut c = Custody::default();
        let field = typed(boxed(&mut c, 1, KUMO), 1);
        let fill = lose(&mut c, 1, pictured).expect("offered");
        let newer = typed(field, 2);
        assert_eq!(c.answered(fill.id, Answer::Declined(newer)), None);
        assert_eq!((draft(&c, KUMO), item(&c)), (nothing, (true, pictured)));
        let restore = c.restore(newer, "typed").expect("restores");
        let mut joined = c.clone();
        let mut cleared = c.clone();
        let mut refused = c.clone();
        let _ = apply(&mut c, &restore);
        let restored = (pictured.then_some(Back::Restored), pictured);
        assert_eq!((draft(&c, KUMO), item(&c)), (restored, (false, false)));
        refused.turned_down(KUMO, None);
        let _ = apply(&mut refused, &restore);
        assert_eq!(draft(&refused, KUMO), (Some(Back::Turn(None)), pictured));
        assert_eq!(lose(&mut joined, 2, !pictured), None);
        let _ = apply(&mut joined, &restore);
        assert_eq!(draft(&joined, KUMO), restored, "only what it carried");
        assert_eq!(item(&joined), (true, !pictured), "and only what joined");
        let _ = cleared.veto(Veto::ClearMain);
        for gesture in [2, 3] {
            assert_eq!(lose(&mut cleared, gesture, !pictured), None);
        }
        let applied = Answer::Applied(at(restore.editor, &restore));
        assert!(cleared.answered(restore.id, applied).is_some(), "undone");
        assert_eq!(item(&cleared), (true, !pictured), "the same words, later");

        let mut c = Custody::default();
        speak(&mut c, 1, pictured);
        let _ = c.adopted(GestureId(1), PAIR, tail(9));
        let reason = Some(ErrorKey::ModelUnavailable);
        let _ = c.heard_under(ended(9, MAIN, End::Unkept), reason, |_| false);
        assert_eq!(draft(&c, KUMO), (Some(Back::Turn(reason)), pictured));
    }
}

/// The brain's reason for turning a turn down stays with its words: parked with no box mounted, left
/// by a field that would have taken them, or behind Restore until they reach the field, where it
/// ends like any other. Words that joined them there meanwhile have no part in it. Mutations: forget
/// the reason of words with no field; say it of the words that joined.
#[test]
fn a_turned_down_turns_reason_stays_with_its_words() {
    let reason = Some(ErrorKey::LocalUnsent);
    let back = Some(Back::Turn(reason));
    let turned = |c: &mut Custody| {
        let told = c.heard(refused(PAIR, 1, Some(MAIN)));
        c.turned_down(SlotKey::Kumo, reason);
        home_write(told)
    };
    let sent = || {
        let mut c = Custody::default();
        let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let kumo = send_words(&mut c, kumo, 1, "one".into());
        (c, kumo)
    };

    let (mut c, kumo) = sent();
    assert_eq!(c.leave(kumo, Content::default()), None);
    assert_eq!(turned(&mut c), None);
    assert_eq!(c.given_back(SlotKey::Kumo), back, "parked");
    let (kumo, words) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!((words.as_str(), c.given_back(SlotKey::Kumo)), ("one", back));
    assert_eq!(c.leave(typed(kumo, 1), "one more".into()), None);
    assert_eq!(c.given_back(SlotKey::Kumo), None, "edited");

    let (mut c, kumo) = sent();
    assert!(turned(&mut c).is_some());
    assert_eq!(c.given_back(SlotKey::Kumo), None, "not before they land");
    assert_eq!(c.leave(kumo, Content::default()), None);
    assert_eq!(c.given_back(SlotKey::Kumo), back, "left as they landed");

    let (mut c, kumo) = sent();
    let newer = typed(kumo, 1);
    let offered = turned(&mut c).expect("offered");
    assert_eq!(c.answered(offered.id, Answer::Declined(newer)), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(c.held_for(SlotKey::Kumo), reason);
    let restore = c.restore(newer, "two").expect("restores");
    assert_eq!(c.spoken_home(SlotKey::Kumo, "said".into(), &CLOUD), None);
    let _ = apply(&mut c, &restore);
    assert_eq!(c.given_back(SlotKey::Kumo), back, "restored");
    assert_eq!(
        c.held(SlotKey::Kumo),
        Some(Why::NotSent),
        "the spoken words wait"
    );
    assert_eq!(
        c.held_for(SlotKey::Kumo),
        None,
        "for no reason of the brain's"
    );
}

/// A box that leaves before it answers a fill keeps its own draft, and the spoken words wait as the
/// item: custody can't see the field, so the fill would have been declined. Mutation: treat the
/// fill as a carry, whose leave at its source parks its words.
#[test]
fn a_leave_before_a_fills_answer_keeps_the_fields_own_draft() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    assert_eq!(c.leave(first, "mine".into()), None);
    let (kumo, words) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(words, "mine");
    let fill = c
        .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
        .expect("offered");
    assert_eq!(fill.if_at, Some(kumo));
    assert_eq!(c.leave(kumo, "mine".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "mine");
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    let (kumo, words) = mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(words, "mine");
    let restored = c.restore(kumo, "mine").expect("restores");
    assert_eq!(restored.words, "spoken\n\nmine");

    // An empty field at the fill's source would have taken it: its leave parks the spoken words.
    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let _ = c
        .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
        .expect("offered");
    assert_eq!(c.leave(kumo, Content::default()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "spoken");
    assert_eq!(c.held(SlotKey::Kumo), None);

    // A field typed past the fill's source leaves its own words; the spoken ones wait as the item.
    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let _ = c
        .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
        .expect("offered");
    assert_eq!(c.leave(typed(kumo, 1), "x".into()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "x");
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
}

/// Words that come home while a fill is out are the item, and the fill applied to the field doesn't
/// spend them. Mutation: put the spoken words in the item while the fill is out.
#[test]
fn words_that_come_home_while_a_fill_is_out_outlive_it() {
    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let _ = send_words(&mut c, typed(kumo, 1), 1, "typed".into());
    let fill = c
        .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
        .expect("offered");
    let _ = c.paired(None);
    let filled = apply(&mut c, &fill);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::DeliveryUnknown));
    let restored = c.restore(filled, "spoken").expect("restores");
    assert_eq!(restored.words, "typed\n\nspoken");
}

/// A fill goes only to a quiet writer, at the edits custody counted: with an item held, a permit
/// out or sent words still in the field, the spoken words join the item instead. Mutations: drop
/// any of `spoken`'s quiet checks; condition the fill on no edits.
#[test]
fn a_fill_goes_only_to_a_quiet_writer_at_its_counted_edits() {
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 3);
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    let fill = c
        .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
        .expect("offered");
    assert_eq!(fill.if_at, Some(kumo));

    // An item held: the words join it, after it.
    let mut c = Custody::default();
    let entered = c.enter(EditorId(1), PANEL, Field::Box, SlotKey::Kumo, c.pane());
    let Entered::Took { write, .. } = entered else {
        panic!("{entered:?}");
    };
    assert_eq!(c.spoken_home(SlotKey::Kumo, "first".into(), &CLOUD), None);
    let kumo = apply(&mut c, &write);
    assert_eq!(c.spoken_home(SlotKey::Kumo, "second".into(), &CLOUD), None);
    let restored = c.restore(kumo, "").expect("restores");
    assert_eq!(restored.words, "first\n\nsecond");

    // A permit out: the words wait as the item.
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _permit = permit(c.press(kumo, Kind::Plain, &facts()));
    assert_eq!(c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));

    // Sent words still in the field, its clear declined: the words wait as the item.
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let pressed = permit(c.press(kumo, Kind::Plain, &facts()));
    let sent = c.sent(pressed, 1, said(1));
    let clear = sent.clear.expect("a plain send clears its field");
    assert_eq!(c.answered(clear.id, Answer::Declined(typed(kumo, 1))), None);
    assert_eq!(c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD), None);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
}

/// Spoken words parked in an idle slot move its generation, so a late edit from the field that left
/// empty can't replace them. Mutation: park them at the leave's generation.
#[test]
fn a_late_edit_never_replaces_parked_spoken_words() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    assert_eq!(c.leave(kumo, Content::default()), None);
    assert_eq!(c.spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD), None);
    assert_eq!(c.late(typed(kumo, 1), "x".into(), Typed::Before), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "spoken");
}

/// A carry spends only the item it carried: words that joined the item while it was out stay
/// held, whether the field applies it or leaves where it would have. Mutation: clear the whole
/// item when a carry lands or its field leaves at its source.
#[test]
fn words_that_join_an_item_while_a_carry_is_out_outlive_it() {
    let carrying = || {
        let mut c = Custody::default();
        let entered = c.enter(EditorId(1), PANEL, Field::Box, SlotKey::Kumo, c.pane());
        let Entered::Took { write, .. } = entered else {
            panic!("{entered:?}");
        };
        assert_eq!(c.spoken_home(SlotKey::Kumo, "first".into(), &CLOUD), None);
        let kumo = apply(&mut c, &write);
        let carry = c.restore(kumo, "").expect("restores");
        assert_eq!(c.spoken_home(SlotKey::Kumo, "second".into(), &CLOUD), None);
        (c, kumo, carry)
    };

    let (mut c, _, carry) = carrying();
    let filled = apply(&mut c, &carry);
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(
        c.restore(filled, "first").expect("restores").words,
        "second\n\nfirst"
    );

    let (mut c, kumo, _) = carrying();
    assert_eq!(c.leave(kumo, Content::default()), None);
    assert_eq!(parked(&c, SlotKey::Kumo), "first");
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
}

/// Every way a press's kind can change between its decision and its send. Mutations: check only a
/// pictured press; decide a confirm with the kind its question was asked under.
#[test]
fn a_press_that_changed_kind_while_it_waited_or_asked_is_kept() {
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    let asks = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    for (was, is) in [
        (Kind::Plain, Kind::Attached),
        (Kind::Attached, Kind::Plain),
        (Kind::Plain, Kind::Pictured),
        (Kind::Attached, Kind::Pictured),
    ] {
        let mut c = Custody::default();
        let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        assert_eq!(c.press(kumo, was, &waits), Pressed::Waiting);
        let ticket = Ticket(c.waiting().expect("it waits"));
        let resumed = c.resume(kumo, ticket, is, &facts());
        assert_eq!(resumed, Pressed::Kept(Keep::Changed), "{was:?} to {is:?}");
        assert_eq!(c.waiting(), None, "the wait ended");

        let Pressed::Asked(offer) = c.press(kumo, was, &asks) else {
            panic!("it asks first");
        };
        let confirmed = c.confirm(kumo, &offer, is, &asks);
        assert_eq!(confirmed, Pressed::Kept(Keep::Changed), "{was:?} to {is:?}");
        assert_eq!(c.waiting(), None, "the question ended");
    }
}

/// The brain holds one image a pair, whichever chat sent it. Mutation: look at the pressing slot's
/// claims alone.
#[test]
fn a_second_attached_send_on_the_pair_waits_until_the_first_is_named() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let first = permit(c.press(kumo, Kind::Attached, &facts()));
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let task = typed(mount(&mut c, 2, WINDOW, Field::Box, SlotKey::Task(A)).0, 1);
    let second = |c: &mut Custody, kind| c.press(task, kind, &facts());
    assert_eq!(second(&mut c, Kind::Attached), Pressed::Kept(Keep::Busy));
    let _ = c.sent(first, 1, "one".into());
    assert_eq!(second(&mut c, Kind::Attached), Pressed::Kept(Keep::Busy));
    let plain = permit(second(&mut c, Kind::Plain));
    assert_eq!(c.unsent(plain), None);
    let _ = c.heard(Heard::Named {
        pair: PAIR,
        turn: 1,
        run: RunId(9),
        thread: MAIN,
    });
    let _ = permit(second(&mut c, Kind::Attached));
}

/// A send waiting for speech to end still names the draft it was pressed in, not the one shown
/// since. Mutation: name the box's.
#[test]
fn a_permit_names_the_conversation_it_was_pressed_in() {
    let [first, second] = [1_000, 1_001].map(|id| SlotKey::New(NewId(id)));
    let mut c = Custody::default();
    let _ = c.intent(Shown::Detail(first));
    let source = typed(boxed(&mut c, 1, first), 1);
    let pressed = permit(c.press(source, Kind::Attached, &facts()));
    let _ = c.intent(Shown::Detail(second));
    let _ = boxed(&mut c, 2, second);
    assert_eq!(c.slot_of_permit(&pressed), Some(first));
    let _ = c.unsent(pressed);
}

/// Words home from an attached send say so, whichever way they came. Mutation: say `Plain`.
#[test]
fn words_home_from_an_attached_send_name_its_kind() {
    let home = |told: Vec<Told>| match told.as_slice() {
        [Told::Home { kind, .. }] => *kind,
        told => panic!("{told:?}"),
    };
    let sent = || {
        let mut c = Custody::default();
        let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
        let sends = permit(c.press(kumo, Kind::Attached, &facts()));
        let _ = c.sent(sends, 1, "one".into());
        c
    };
    assert_eq!(
        home(sent().heard(refused(PAIR, 1, Some(MAIN)))),
        Kind::Attached
    );
    assert_eq!(home(sent().lost(PAIR).0), Kind::Attached);

    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _held = permit(c.press(kumo, Kind::Attached, &facts()));
    assert_eq!(c.leave(kumo, "one".into()), None);
    assert_eq!(home(c.lost(PAIR).0), Kind::Attached);
}

#[test]
fn withdrawing_a_slot_ends_its_fields_press_and_no_other() {
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    c.withdraw_slot(SlotKey::Task(A));
    assert!(c.waiting().is_some(), "another conversation's");
    c.withdraw_slot(SlotKey::Kumo);
    assert_eq!(c.waiting(), None);
    assert_eq!(c.press_canned(SlotKey::Kumo, &waits), Pressed::Waiting);
    c.withdraw_slot(SlotKey::Kumo);
    assert!(c.waits_canned(), "a button's own words don't change");
}

/// A permit out when its field's image changes is recalled, and going back frees the slot for a
/// press that isn't. Mutation: end only what custody hasn't decided.
#[test]
fn withdrawing_a_slot_recalls_the_permit_its_field_was_given() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let first = permit(c.press(kumo, Kind::Plain, &facts()));
    c.withdraw_slot(SlotKey::Task(A));
    assert!(!c.recalled(&first), "another conversation's");
    c.withdraw_slot(SlotKey::Kumo);
    assert!(c.recalled(&first));
    assert_eq!(c.unsent(first), None);
    let second = permit(c.press(kumo, Kind::Plain, &facts()));
    assert!(!c.recalled(&second));
    assert_eq!(c.unsent(second), None);

    let canned = permit(c.press_canned(SlotKey::Kumo, &facts()));
    c.withdraw_slot(SlotKey::Kumo);
    assert!(!c.recalled(&canned), "a button's own words don't change");
}
