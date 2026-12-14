use kumochi_protocol::message::{
    Content, GestureId, HoldFailure, HoldStatus, RunId, ThreadId, WorkingTask,
};

use super::*;
use crate::presence::typing::Admission;
use crate::runs::RunTail;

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
const G: GestureId = GestureId(3);

fn facts() -> Facts<'static> {
    Facts {
        pair: Some(PAIR),
        admission: Admission::Proceed,
        main: Some(MAIN),
        turn: 1,
        working: None,
        needs_you: &[A],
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
        Entered::Took(write) => (at(editor, &write), write.words.into_string()),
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

/// Presses from `source`, has Link accept the frame as `turn`, and applies the clear.
fn send(c: &mut Custody, source: Source, turn: u32) -> Source {
    let permit = permit(c.press(source, Kind::Plain, &facts()));
    let sent = c.sent(permit, turn);
    let clear = sent.clear.expect("a plain send clears its field");
    assert_eq!(clear.if_at, Some(source));
    let cleared = at(source.editor, &clear);
    c.took(cleared);
    cleared
}

fn words(text: &'static str) -> impl FnOnce(u64, u32) -> Option<Content> {
    move |_, _| Some(text.into())
}

fn none(_: u64, _: u32) -> Option<Content> {
    panic!("no text is read for this event")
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

fn home_write(told: Told) -> Option<Write> {
    match told {
        Told::Home { write, .. } => write,
        other => panic!("expected words home, got {other:?}"),
    }
}

fn parked(c: &Custody, slot: SlotKey) -> String {
    c.slot(slot).expect("slot").parked.as_str().to_owned()
}

fn tail(run: u64) -> RunTail {
    RunTail {
        run: RunId(run),
        thread: MAIN,
        control_closed: false,
        data_ended: false,
    }
}

/// A hold on Kumo's box, moved to `stage` (0 staged, 1 open, 2 released, 3 adopted by run 9).
fn holding(stage: u8) -> Custody {
    let mut c = Custody::default();
    c.hold(G, PAIR).expect("admitted");
    if stage >= 1 {
        c.opened(G);
    }
    if stage >= 2 {
        c.released(G);
    }
    if stage >= 3 {
        c.adopted(G, tail(9));
    }
    c
}

#[test]
fn an_offer_closes_when_another_editor_mounts_on_its_host_and_not_on_a_stale_mount() {
    let mut c = Custody::default();
    let _ = c.intent(Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press(typed(card, 2), Kind::Plain, &working) else {
        panic!("a send that stops B asks first");
    };
    let stale = c.pane();
    let _ = c.intent(Shown::Chat);
    assert_eq!(
        c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, stale),
        Entered::Stale
    );
    mount(&mut c, 3, WINDOW, Field::Box, SlotKey::Kumo);
    assert!(
        c.pending.is_some(),
        "neither a stale mount nor another host closes it"
    );
    let _ = c.intent(Shown::Detail(SlotKey::Task(B)));
    mount(&mut c, 4, PANEL, Field::Box, SlotKey::Task(B));
    assert_eq!(c.confirm(typed(card, 2), &offer, &working), Pressed::Stale);
}

#[test]
fn a_card_press_needs_the_overview_as_the_intent() {
    let mut c = Custody::default();
    let _ = c.intent(Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let _ = c.intent(Shown::Detail(SlotKey::Task(B)));
    assert_eq!(
        c.press(typed(card, 1), Kind::Plain, &facts()),
        Pressed::Stale
    );
    let _ = c.intent(Shown::Overview);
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
    let _ = c.intent(Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press(typed(card, 1), Kind::Plain, &working) else {
        panic!("asks first");
    };
    let new = c.new_draft();
    let _ = c.intent(Shown::Detail(new));
    let sends = permit(c.confirm(typed(card, 1), &offer, &working));
    assert_eq!(
        (sends.target(), sends.replaces()),
        (Some(A), Some(WORKING_B))
    );
    let _ = c.sent(sends, 1);
    assert_eq!(c.confirm(typed(card, 1), &offer, &working), Pressed::Stale);
    assert_eq!(c.claims.len(), 1);
}

#[test]
fn a_box_press_for_a_slot_the_intent_left_keeps_its_words() {
    let mut c = Custody::default();
    let kumo = boxed(&mut c, 1, SlotKey::Kumo);
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    assert_eq!(
        c.press(typed(kumo, 5), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(c.leave(typed(kumo, 5), "hello".into()), None);
    let _ = c.intent(Shown::Chat);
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
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    assert_eq!(
        c.heard(Heard::Ready { pair: PAIR + 1 }, none),
        Told::Nothing
    );
    let Told::Resume(ticket) = c.heard(Heard::Ready { pair: PAIR }, none) else {
        panic!("its own pair opened");
    };
    let id = ticket.0;
    assert_eq!(
        c.resume(kumo, Ticket(id + 100), Kind::Plain, &facts()),
        Pressed::Stale
    );
    let _ = permit(c.resume(kumo, ticket, Kind::Plain, &facts()));
    assert_eq!(
        c.resume(kumo, Ticket(id), Kind::Plain, &facts()),
        Pressed::Stale
    );

    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    let Told::Resume(edited) = c.heard(Heard::Ready { pair: PAIR }, none) else {
        panic!("its own pair opened");
    };
    let id = edited.0;
    assert_eq!(
        c.resume(typed(kumo, 1), Ticket(id), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(
        c.resume(kumo, edited, Kind::Plain, &facts()),
        Pressed::Stale
    );

    let kumo = typed(kumo, 2);
    assert_eq!(c.press(kumo, Kind::Plain, &waits), Pressed::Waiting);
    let Told::Resume(moved) = c.heard(Heard::Ready { pair: PAIR }, none) else {
        panic!("its own pair opened");
    };
    let _ = c.intent(Shown::Overview);
    assert_eq!(c.resume(kumo, moved, Kind::Plain, &facts()), Pressed::Stale);
}

#[test]
fn a_stale_edit_or_press_never_touches_a_newer_generation() {
    let mut c = Custody::default();
    let first = typed(boxed(&mut c, 1, SlotKey::Kumo), 2);
    let after = send(&mut c, first, 1);
    let _ = c.heard(named(1, 5, MAIN), none);
    assert_eq!(c.press(first, Kind::Plain, &facts()), Pressed::Stale);
    assert_eq!(
        c.press(typed(first, 1), Kind::Plain, &facts()),
        Pressed::Stale
    );
    assert_eq!(c.leave(typed(after, 1), "draft".into()), None);
    let _ = c.intent(Shown::Detail(SlotKey::Task(B)));
    let b = boxed(&mut c, 2, SlotKey::Task(B));
    assert_eq!(c.leave(b, Content::default()), None);
    let _ = c.intent(Shown::Chat);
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
    let _ = c.intent(Shown::Overview);
    let pane = c.pane();
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let _ = c.veto(Veto::Delete(A));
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
    let cleared = send(&mut c, first, 1);
    let touched = typed(cleared, 1);
    let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)), words("a")))
        .expect("the untouched field is offered the words");
    assert_eq!(offered.if_at, Some(cleared));
    let captured = touched;
    assert_eq!(
        c.press(captured, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    let restored = c.restore(captured, "b").expect("restores");
    assert_eq!(restored.words, "a\n\nb");
    let applied = at(EditorId(1), &restored);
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
        let _ = c.intent(Shown::Chat);
        let kumo = typed(boxed(&mut c, u64::from(turn), SlotKey::Kumo), 1);
        c.hold(G, PAIR).expect("admitted");
        let after = send(&mut c, kumo, turn);
        let retired = c.intent(shown);
        assert_eq!(retired.gesture(), Some(G));
        assert_eq!(c.leave(after, Content::default()), None);
        let told = c.heard(refused(PAIR, turn, Some(MAIN)), words("hi"));
        assert_eq!(
            told,
            Told::Home {
                slot: SlotKey::Kumo,
                why: Why::NotSent,
                write: None
            }
        );
        assert_eq!(parked(&c, SlotKey::Kumo), "hi");
        c.slots.clear();
    }
}

#[test]
fn a_refusal_for_another_target_spends_no_claim() {
    let mut c = Custody::default();
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 1, SlotKey::Task(A)), 1);
    let _ = send(&mut c, a, 4);
    assert_eq!(c.heard(refused(PAIR, 4, Some(B)), none), Told::Nothing);
    assert_eq!(c.heard(refused(PAIR, 4, None), none), Told::Nothing);
    assert_eq!(c.heard(refused(PAIR + 1, 4, Some(A)), none), Told::Nothing);
    let _ = home_write(c.heard(refused(PAIR, 4, Some(A)), words("x")));
}

#[test]
fn a_second_refusal_returns_nothing() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send(&mut c, kumo, 1);
    let _ = home_write(c.heard(refused(PAIR, 1, Some(MAIN)), words("x")));
    assert_eq!(c.heard(refused(PAIR, 1, Some(MAIN)), none), Told::Nothing);
}

#[test]
fn words_return_to_the_field_only_at_the_untouched_spent_generation() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    assert_eq!(c.leave(cleared, Content::default()), None);
    assert_eq!(
        home_write(c.heard(refused(PAIR, 1, Some(MAIN)), words("one"))),
        None
    );
    assert_eq!(c.held(SlotKey::Kumo), None);
    assert_eq!(mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo).1, "one");

    // Send, edit, clear, unmount, refusal: the empty snapshot still counts its edits.
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    assert_eq!(c.leave(typed(cleared, 2), Content::default()), None);
    assert_eq!(
        home_write(c.heard(refused(PAIR, 1, Some(MAIN)), words("two"))),
        None
    );
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    let (fresh, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "");
    assert_eq!(
        c.press(typed(fresh, 1), Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    let restored = c.restore(typed(fresh, 1), "").expect("restores");
    assert_eq!(restored.words, "two");
    let _ = permit(c.press(at(EditorId(2), &restored), Kind::Plain, &facts()));
}

#[test]
fn a_held_unsent_item_refuses_the_next_send_and_is_never_evicted() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)), words("kept")))
        .expect("offered to the field");
    // A second press before the field took the offer: from the exact source it is moot; from a
    // moved-on field it meets the held item.
    assert_eq!(c.press(cleared, Kind::Plain, &facts()), Pressed::Stale);
    let moved = typed(cleared, 1);
    assert_eq!(
        c.press(moved, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    assert!(!c.stands(&offered), "the declined write can't land later");
    assert_eq!(c.restore(cleared, ""), None);
    assert_eq!(c.leave(moved, "mine".into()), None);
    let _ = c.intent(Shown::Overview);
    let _ = c.veto(Veto::Stop);
    let _ = c.intent(Shown::Chat);
    let (again, draft) = mount(&mut c, 2, PANEL, Field::Box, SlotKey::Kumo);
    assert_eq!(draft, "mine");
    assert_eq!(c.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(
        c.press(again, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Held)
    );
    let restored = c.restore(again, "mine").expect("restores");
    assert_eq!(restored.words, "kept\n\nmine");
    let _ = permit(c.press(at(EditorId(2), &restored), Kind::Plain, &facts()));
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
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let _ = send(&mut c, a, 2);
    let _ = c.intent(Shown::Chat);
    let _ = c.heard(named(1, 5, MAIN), none);
    let _ = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
}

#[test]
fn a_retired_hold_never_blocks_a_typed_press() {
    let mut c = holding(2);
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let retired = c.intent(Shown::Detail(SlotKey::Task(A)));
    assert_eq!(retired.cancel(), Some((G, PAIR)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let _ = permit(c.press(a, Kind::Plain, &facts()));
    let _ = c.intent(Shown::Chat);
    let _ = permit(c.press(kumo, Kind::Plain, &facts()));
    assert_eq!(c.hold(GestureId(4), PAIR), Err(HoldRefused::Owed));
}

#[test]
fn a_named_turn_keeps_its_claim_until_answering_or_its_end() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    let _ = c.heard(named(1, 5, MAIN), none);
    let _ = c.heard(named(1, 6, MAIN), none);
    assert_eq!(
        c.claims[0].run,
        Some(RunId(5)),
        "a duplicate name changes nothing"
    );
    let _ = c.heard(
        Heard::Ended {
            pair: PAIR + 1,
            run: RunId(5),
            thread: MAIN,
            end: End::SignIn,
        },
        none,
    );
    assert_eq!(
        home_write(c.heard(ended(5, MAIN, End::SignIn), words("x")))
            .map(|write| write.words.into_string()),
        Some("x".to_owned())
    );

    let mut c = Custody::default();
    let kumo2 = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let _ = send(&mut c, kumo2, 1);
    let _ = c.heard(named(1, 5, MAIN), none);
    let answering = Heard::Answering {
        pair: PAIR,
        run: RunId(5),
        thread: MAIN,
    };
    assert_eq!(c.heard(answering, none), Told::Nothing);
    assert_eq!(c.heard(ended(5, MAIN, End::SignIn), none), Told::Nothing);
    let _ = cleared;
}

/// A New draft `n` sent as turn 1 from editor 1 and left, so its slot is parked and empty.
fn new_sent(c: &mut Custody) -> SlotKey {
    let new = c.new_draft();
    let _ = c.intent(Shown::Detail(new));
    let source = typed(boxed(c, 1, new), 1);
    let cleared = send(c, source, 1);
    assert_eq!(c.leave(cleared, Content::default()), None);
    new
}

#[test]
fn an_unkept_new_turn_returns_to_the_provisional_slot_that_sent_it() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T), none);
    let second = c.new_draft();
    let _ = c.intent(Shown::Detail(second));
    let (other, _) = mount(&mut c, 2, PANEL, Field::Box, second);
    let told = c.heard(ended(5, T, End::Unkept), words("one"));
    assert_eq!(
        told,
        Told::Home {
            slot: first,
            why: Why::NotSent,
            write: None
        }
    );
    assert_eq!(parked(&c, first), "one");
    assert!(
        c.slot(SlotKey::Task(T)).is_none(),
        "the thread was never made"
    );
    assert_eq!(c.leave(typed(other, 1), "two".into()), None);
    assert_eq!(parked(&c, second), "two");
}

#[test]
fn a_name_promotes_only_the_new_slot_that_sent_it() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let second = c.new_draft();
    let _ = c.intent(Shown::Detail(second));
    let (other, _) = mount(&mut c, 2, PANEL, Field::Box, second);
    let _ = c.heard(named(1, 5, T), none);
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
    let kumo = send(&mut c, kumo, 1);
    assert_eq!(c.leave(kumo, Content::default()), None);
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let a = send(&mut c, a, 2);
    let _ = c.heard(named(2, 6, A), none);
    let waits = Facts {
        admission: Admission::Wait,
        ..facts()
    };
    assert_eq!(c.press(typed(a, 1), Kind::Plain, &waits), Pressed::Waiting);
    let (told, retired) = c.lost(PAIR, |turn| Some(format!("t{turn}").into()));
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
    let cleared = send(&mut c, kumo, 1);
    let (told, _) = c.lost(PAIR, |_| Some("old".into()));
    let restored = home_write(told.into_iter().next().expect("one")).expect("offered");
    let next = Facts {
        pair: Some(PAIR + 1),
        ..facts()
    };
    let fresh = typed(at(cleared.editor, &restored), 1);
    let sends = permit(c.press(fresh, Kind::Plain, &next));
    assert_eq!(sends.pair(), PAIR + 1);
    let _ = c.sent(sends, 1);
    assert_eq!(c.heard(refused(PAIR, 1, Some(MAIN)), none), Told::Nothing);
    assert_eq!(c.heard(named(1, 5, MAIN), none), Told::Nothing);
    assert_eq!(c.claims[0].run, None, "an old pair's name binds nothing");
}

#[test]
fn esc_delete_clear_and_erase_end_a_claim_before_any_return() {
    let vetoes = [
        (Veto::Stop, SlotKey::Kumo, true),
        (Veto::Delete(A), SlotKey::Task(A), false),
        (Veto::ClearMain, SlotKey::Kumo, false),
        (Veto::Erase, SlotKey::Kumo, false),
    ];
    for (veto, slot, keeps_item) in vetoes {
        let target = if slot == SlotKey::Kumo { MAIN } else { A };
        let setup = |c: &mut Custody| {
            let shown = if slot == SlotKey::Kumo {
                Shown::Chat
            } else {
                Shown::Detail(slot)
            };
            let _ = c.intent(shown);
            let source = typed(boxed(c, 1, slot), 1);
            let cleared = send(c, source, 1);
            assert_eq!(c.leave(typed(cleared, 1), "later".into()), None);
        };
        let mut c = Custody::default();
        setup(&mut c);
        let _ = c.veto(veto);
        assert!(c.claims.is_empty(), "{veto:?} ends the claim");
        assert_eq!(c.heard(refused(PAIR, 1, Some(target)), none), Told::Nothing);

        let mut c = Custody::default();
        setup(&mut c);
        let _ = home_write(c.heard(refused(PAIR, 1, Some(target)), words("x")));
        assert_eq!(c.held(slot), Some(Why::NotSent));
        let _ = c.veto(veto);
        assert_eq!(
            c.held(slot).is_some(),
            keeps_item,
            "{veto:?} and the held item"
        );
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
    let _ = c.intent(Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let Pressed::Asked(offer) = c.press(typed(card, 4), Kind::Plain, &working) else {
        panic!("asks first");
    };
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let pane = c.pane();
    let detail = EditorId(2);
    assert_eq!(
        c.enter(detail, WINDOW, Field::Box, SlotKey::Task(A), pane),
        Entered::Deferred
    );
    assert_eq!(c.confirm(typed(card, 4), &offer, &working), Pressed::Stale);
    let took = c
        .leave(typed(card, 4), "card words".into())
        .expect("takeover");
    assert_eq!((took.editor, took.words.as_str()), (detail, "card words"));
    let _ = permit(c.press(typed(at(detail, &took), 1), Kind::Plain, &facts()));

    // The card leaves first.
    let mut c = Custody::default();
    let _ = c.intent(Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    assert_eq!(c.leave(typed(card, 3), "other words".into()), None);
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    assert_eq!(
        mount(&mut c, 2, WINDOW, Field::Box, SlotKey::Task(A)).1,
        "other words"
    );
}

#[test]
fn a_tasks_draft_is_never_written_to_kumos_editor() {
    let mut c = Custody::default();
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let a = boxed(&mut c, 1, SlotKey::Task(A));
    assert_eq!(c.leave(typed(a, 1), "for A".into()), None);
    let pane = c.pane();
    assert_eq!(
        c.enter(EditorId(2), PANEL, Field::Box, SlotKey::Kumo, pane),
        Entered::Stale
    );
    let _ = c.intent(Shown::Chat);
    assert_eq!(mount(&mut c, 3, PANEL, Field::Box, SlotKey::Kumo).1, "");
    assert_eq!(parked(&c, SlotKey::Task(A)), "for A");
}

#[test]
fn carry_on_words_never_return_as_a_draft() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 2);
    let carry = permit(c.press(kumo, Kind::Canned, &facts()));
    assert_eq!(c.sent(carry, 1), Sent::default());
    assert_eq!(c.heard(refused(PAIR, 1, Some(MAIN)), none), Told::Nothing);
    assert_eq!(c.held(SlotKey::Kumo), None);
    let _ = permit(c.press(kumo, Kind::Plain, &facts()));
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
    let Told::Resume(ticket) = c.heard(Heard::Ready { pair: PAIR }, none) else {
        panic!("its pair opened");
    };
    assert_eq!(
        c.resume(kumo, ticket, Kind::Plain, &facts()),
        Pressed::Kept(Keep::Unpictured)
    );
    assert!(c.pending.is_none(), "the wait ended");
}

#[test]
fn a_frame_link_refused_spends_nothing() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    drop(permit(c.press(kumo, Kind::Plain, &facts())));
    let again = permit(c.press(kumo, Kind::Plain, &facts()));
    assert!(c.claims.is_empty(), "nothing was sent");
    let _ = c.sent(again, 1);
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
        assert!(!c.speaks(G), "stage {stage} no longer speaks");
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
        (Enqueued::NotNeeded, Follow::Nothing),
    ] {
        let mut c = holding(3);
        let retired = c.veto(Veto::Stop);
        assert_eq!(c.published(retired, outcome), follow, "{outcome:?}");
    }
    let mut c = holding(3);
    let retired = c.veto(Veto::Stop);
    let _ = c.lost(PAIR, |_| None);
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
    let _ = c.intent(Shown::Chat);
    assert_eq!(c.hold(GestureId(4), PAIR), Err(HoldRefused::Owed));
    let _ = c.published(retired, Enqueued::NotNeeded);
    assert_eq!(c.hold(GestureId(4), PAIR), Err(HoldRefused::Owed));
    assert_eq!(c.hold(GestureId(4), PAIR + 1), Ok(()));

    let mut c = holding(1);
    let retired = c.intent(Shown::Chat);
    assert_eq!(
        retired.gesture(),
        None,
        "the hold's own slot is still addressed"
    );
    let retired = c.veto(Veto::Stop);
    assert_eq!(c.published(retired, Enqueued::Accepted), Follow::Nothing);
    assert_eq!(c.hold(GestureId(4), PAIR), Ok(()));

    let mut c = holding(1);
    let _retired = c.veto(Veto::Stop);
    let _ = c.lost(PAIR, |_| None);
    assert_eq!(c.hold(GestureId(4), PAIR), Ok(()));
}

#[test]
fn a_refused_second_hold_leaves_the_first_untouched() {
    let mut c = holding(1);
    assert_eq!(c.hold(GestureId(4), PAIR), Err(HoldRefused::Busy));
    assert!(c.speaks(G), "the first hold still speaks");
    let mut c = Custody::default();
    let _ = c.intent(Shown::Overview);
    assert_eq!(c.hold(G, PAIR), Err(HoldRefused::Nowhere));
}

#[test]
fn a_negative_status_after_release_ends_the_hold_with_no_cancel() {
    let mut c = holding(2);
    c.status(G, HoldStatus::Transcribing);
    c.status(GestureId(4), HoldStatus::Empty);
    assert!(
        c.hold.is_some(),
        "a positive or foreign status ends nothing"
    );
    c.status(G, HoldStatus::Failed(HoldFailure::Busy));
    let retired = c.intent(Shown::Overview);
    assert_eq!((retired.gesture(), retired.cancel()), (None, None));
    let _ = c.intent(Shown::Chat);
    assert_eq!(c.hold(GestureId(4), PAIR), Ok(()));
    let mut c = holding(3);
    c.status(G, HoldStatus::Cancelled);
    assert_eq!(
        c.veto(Veto::Stop).cancel(),
        Some((G, PAIR)),
        "the run owns an adopted hold"
    );
}

#[test]
fn custody_debug_prints_no_words() {
    const MARK: &str = "sentinel-c7f2";
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    let told = c.heard(refused(PAIR, 1, Some(MAIN)), |_, _| Some(MARK.into()));
    assert_eq!(c.leave(typed(cleared, 1), MARK.into()), None);
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 2, SlotKey::Task(A)), 1);
    let pressed = c.press(a, Kind::Plain, &facts());
    let sent = match pressed {
        Pressed::Send(permit) => c.sent(permit, 2),
        other => panic!("{other:?}"),
    };
    let retired = c.veto(Veto::Stop);
    let printed = format!("{c:?} {told:?} {sent:?} {retired:?}");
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
    let _ = c.intent(Shown::Overview);
    let (card, _) = mount(&mut c, 1, PANEL, Field::Card, SlotKey::Task(A));
    let working = Facts {
        working: Some(WORKING_B),
        ..facts()
    };
    let Pressed::Asked(offer) = c.press(typed(card, 1), Kind::Plain, &working) else {
        panic!("asks first");
    };
    assert_eq!(c.confirm(typed(card, 2), &offer, &working), Pressed::Stale);
    assert_eq!(c.confirm(typed(card, 1), &offer, &working), Pressed::Stale);
}

#[test]
fn a_sign_in_failure_restores_the_words_and_keeps_a_new_task_that_may_be_stored() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T), none);
    assert_eq!(
        c.heard(ended(5, T, End::SignIn), words("one")),
        Told::Home {
            slot: SlotKey::Task(T),
            why: Why::NotSent,
            write: None
        }
    );
    assert!(c.slot(first).is_none(), "the named task stays");
    assert_eq!(parked(&c, SlotKey::Task(T)), "one");
}

#[test]
fn an_unkept_failure_keeps_a_new_task_a_sibling_still_addresses_and_rolls_back_after_esc() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T), none);
    let _ = c.intent(Shown::Detail(SlotKey::Task(T)));
    let sibling = typed(boxed(&mut c, 2, SlotKey::Task(T)), 1);
    let permit = permit(c.press(sibling, Kind::Plain, &facts()));
    assert_eq!(permit.target(), Some(T));
    assert_eq!(c.sent(permit, 2).disposed, Some(1));
    assert_eq!(c.heard(ended(5, T, End::Unkept), none), Told::Nothing);
    assert!(c.slot(first).is_none(), "turn 2 still addresses the task");

    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T), none);
    let _ = c.veto(Veto::Stop);
    assert_eq!(c.heard(ended(5, T, End::Unkept), none), Told::Nothing);
    assert!(
        c.slot(first).is_some(),
        "the address rolls back though Esc dropped the words"
    );
    assert!(
        c.slot(SlotKey::Task(T)).is_none(),
        "the thread was never made"
    );
}

#[test]
fn a_lost_pair_detaches_an_unconfirmed_new_task_before_its_thread_is_reused() {
    let mut c = Custody::default();
    let first = new_sent(&mut c);
    let _ = c.heard(named(1, 5, T), none);
    let (told, _) = c.lost(PAIR, |_| Some("one".into()));
    assert_eq!(
        told,
        [Told::Home {
            slot: first,
            why: Why::DeliveryUnknown,
            write: None
        }]
    );
    let next = Facts {
        pair: Some(PAIR + 1),
        ..facts()
    };
    let second = c.new_draft();
    let _ = c.intent(Shown::Detail(second));
    let source = typed(boxed(&mut c, 2, second), 1);
    let sends = permit(c.press(source, Kind::Plain, &next));
    let _ = c.sent(sends, 1);
    let reused = Heard::Named {
        pair: PAIR + 1,
        turn: 1,
        run: RunId(5),
        thread: T,
    };
    let _ = c.heard(reused, none);
    assert_eq!(parked(&c, first), "one");
    assert_eq!(parked(&c, SlotKey::Task(T)), "");
}

#[test]
fn a_newer_send_disposes_only_its_own_slots_named_turn_once_link_takes_it() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    let _ = c.heard(named(1, 5, MAIN), none);
    drop(permit(c.press(typed(cleared, 1), Kind::Plain, &facts())));
    assert_eq!(c.claims.len(), 1, "a send Link refused disposes nothing");
    let newer = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
    let sent = c.sent(newer, 2);
    assert_eq!(sent.disposed, Some(1));
    c.took(at(EditorId(1), &sent.clear.expect("clears")));
    assert_eq!(c.heard(ended(5, MAIN, End::SignIn), none), Told::Nothing);
    let _ = home_write(c.heard(refused(PAIR, 2, Some(MAIN)), words("b")));

    let mut c = Custody::default();
    let _ = c.intent(Shown::Detail(SlotKey::Task(A)));
    let a = typed(boxed(&mut c, 1, SlotKey::Task(A)), 1);
    let _ = send(&mut c, a, 1);
    let _ = c.heard(named(1, 5, A), none);
    let _ = c.intent(Shown::Chat);
    let kumo = typed(boxed(&mut c, 2, SlotKey::Kumo), 1);
    let replacing = permit(c.press(kumo, Kind::Plain, &facts()));
    assert_eq!(c.sent(replacing, 2).disposed, None);
    assert!(
        matches!(
            c.heard(ended(5, A, End::SignIn), words("a")),
            Told::Home {
                slot: SlotKey::Task(A),
                ..
            }
        ),
        "A's words still come home"
    );
}

#[test]
fn a_clear_or_erase_withdraws_an_unsettled_write_and_its_item() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)), words("x"))).expect("offered");
    assert!(c.stands(&offered), "offered");
    let _ = c.veto(Veto::ClearMain);
    assert!(!c.stands(&offered), "withdrawn");
    assert_eq!(c.held(SlotKey::Kumo), None);
    let _ = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
}
#[test]
fn the_view_applies_a_write_only_while_it_stands() {
    let mut c = Custody::default();
    let kumo = typed(boxed(&mut c, 1, SlotKey::Kumo), 1);
    let cleared = send(&mut c, kumo, 1);
    let offered = home_write(c.heard(refused(PAIR, 1, Some(MAIN)), words("x"))).expect("offered");
    let _ = c.veto(Veto::ClearMain);
    assert!(!c.stands(&offered), "the clear withdrew it");
    let applied_anyway = at(EditorId(1), &offered);
    c.took(applied_anyway);
    assert_eq!(
        c.press(applied_anyway, Kind::Plain, &facts()),
        Pressed::Stale
    );
    let _ = permit(c.press(typed(cleared, 1), Kind::Plain, &facts()));
}
