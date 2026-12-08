use std::cell::Cell;

use kumochi_shell_core::presence::geometry::Position;

use super::*;

type TestSlot = Slot<u8, u8>;

fn slot() -> TestSlot {
    Cell::new(None)
}

fn hide(opening: u64) -> TypingAsk {
    TypingAsk::Hide {
        opening,
        restore: false,
    }
}

fn restore(opening: u64) -> TypingAsk {
    TypingAsk::Hide {
        opening,
        restore: true,
    }
}

fn claimed(slot: &TestSlot, opening: u64, took: Option<u8>) -> Option<TypingEvent> {
    claim(slot, opening, || false, || took)
}

#[test]
fn an_opening_claims_once_and_a_refusal_stays() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    let tries = Cell::new(0);
    let counted = || {
        tries.set(tries.get() + 1);
        None
    };
    assert_eq!(
        claim(&slot, 1, || false, counted),
        Some(TypingEvent::Refused(1))
    );
    assert_eq!(claimed(&slot, 1, Some(7)), Some(TypingEvent::Shown(1)));
    assert_eq!(tries.get(), 1);
    assert_eq!(claimed(&slot, 2, Some(7)), Some(TypingEvent::Shown(2)));
    assert_eq!(
        served(&slot, 1).map(|s| (s.claim, s.held)),
        Some((Claim::Tried, None))
    );
}

#[test]
fn a_claim_that_reads_back_holds_and_is_activated() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    assert_eq!(claimed(&slot, 1, Some(7)), Some(TypingEvent::Activated(1)));
    assert_eq!(
        served(&slot, 1).map(|s| (s.claim, s.held)),
        Some((Claim::Tried, Some(7)))
    );
}

#[test]
fn a_busy_dock_asks_again_and_changes_nothing() {
    let slot = slot();
    assert!(!serve(&slot, 1, || true, 0));
    assert_eq!(slot.get(), None);
    assert!(serve(&slot, 1, || false, 0));
    let before = slot.get();
    let tries = Cell::new(0);
    let counted = || {
        tries.set(tries.get() + 1);
        Some(7)
    };
    assert_eq!(claim(&slot, 1, || true, counted), None);
    assert_eq!(tries.get(), 0);
    assert_eq!(slot.get(), before);
    claimed(&slot, 1, Some(7));
    let before = slot.get();
    assert_eq!(stop(&slot, &restore(1), || true, |_| tries.set(9)), None);
    assert_eq!(tries.get(), 0);
    assert_eq!(slot.get(), before);
}

#[test]
fn a_new_opening_waits_while_the_last_one_holds_what_it_took() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    claimed(&slot, 1, Some(7));
    assert!(!serve(&slot, 2, || false, 0));
    assert_eq!(slot.get().map(|s| s.opening), Some(1));
}

#[test]
fn a_refused_opening_lets_the_next_one_be_served() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    claimed(&slot, 1, None);
    assert!(serve(&slot, 2, || false, 5));
    assert_eq!(
        slot.get(),
        Some(Serving {
            opening: 2,
            claim: Claim::Ready,
            held: None,
            extra: 5
        })
    );
}

#[test]
fn asks_made_inside_a_claim_wait_for_it() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    let during = claim(
        &slot,
        1,
        || false,
        || {
            assert!(
                !serve(&slot, 2, || false, 0),
                "no new opening while claiming"
            );
            assert_eq!(stop(&slot, &hide(1), || false, |_| {}), None);
            assert_eq!(stop(&slot, &hide(2), || false, |_| {}), Some(false));
            Some(7)
        },
    );
    assert_eq!(during, Some(TypingEvent::Activated(1)));
}

#[test]
fn what_a_claim_changes_in_the_slot_is_kept() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    claim(
        &slot,
        1,
        || false,
        || {
            let mut serving = slot.get().expect("served");
            serving.extra = 9;
            slot.set(Some(serving));
            Some(7)
        },
    );
    assert_eq!(
        slot.get(),
        Some(Serving {
            opening: 1,
            claim: Claim::Tried,
            held: Some(7),
            extra: 9
        })
    );
}

#[test]
fn a_claim_never_marks_an_opening_that_replaced_it() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    let replaced = Serving {
        opening: 2,
        claim: Claim::Ready,
        held: None,
        extra: 3,
    };
    let event = claim(
        &slot,
        1,
        || false,
        || {
            slot.set(Some(replaced));
            Some(7)
        },
    );
    assert_eq!(event, Some(TypingEvent::Activated(1)));
    assert_eq!(slot.get(), Some(replaced));
}

#[test]
fn the_field_confirms_once_while_the_claim_still_holds() {
    let slot = slot();
    assert!(serve(&slot, 3, || false, 0));
    assert!(!confirm(&slot, 3, |_| true), "not before the claim");
    claimed(&slot, 3, Some(7));
    assert!(!confirm(&slot, 4, |_| true));
    let asked = Cell::new(None);
    assert!(!confirm(&slot, 3, |held| {
        asked.set(Some(held));
        false
    }));
    assert_eq!(asked.get(), Some(7));
    assert!(confirm(&slot, 3, |_| true));
    assert_eq!(
        served(&slot, 3).map(|s| s.claim),
        Some(Claim::FieldConfirmed)
    );
    assert!(!confirm(&slot, 3, |_| true));
}

#[test]
fn a_refused_claim_never_confirms() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    claimed(&slot, 1, None);
    assert!(!confirm(&slot, 1, |_| true));
}

#[test]
fn a_hide_stops_only_its_own_opening() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    claimed(&slot, 1, Some(7));
    let before = slot.get();
    let open = TypingAsk::Open {
        opening: 1,
        position: Position::TopCenter,
    };
    let given = Cell::new(0);
    assert_eq!(stop(&slot, &open, || false, |_| given.set(1)), Some(false));
    assert_eq!(
        stop(&slot, &restore(2), || false, |_| given.set(2)),
        Some(false)
    );
    assert_eq!(given.get(), 0);
    assert_eq!(slot.get(), before);
    assert_eq!(stop(&slot, &restore(1), || false, |_| {}), Some(true));
    assert_eq!(slot.get(), None);
    assert_eq!(stop(&slot, &restore(1), || false, |_| {}), Some(false));
    assert!(serve(&slot, 2, || false, 0), "a new opening after the stop");
}

#[test]
fn a_restoring_hide_gives_back_what_the_claim_took_and_only_then() {
    let slot = slot();
    let given = Cell::new(Vec::new());
    let record = |held| {
        let mut all = given.take();
        all.push(held);
        given.set(all);
    };
    assert!(serve(&slot, 1, || false, 0));
    claimed(&slot, 1, Some(7));
    assert_eq!(stop(&slot, &hide(1), || false, record), Some(true));
    assert!(serve(&slot, 2, || false, 0));
    claimed(&slot, 2, None);
    assert_eq!(stop(&slot, &restore(2), || false, record), Some(true));
    assert!(serve(&slot, 3, || false, 0));
    claimed(&slot, 3, Some(8));
    assert_eq!(stop(&slot, &restore(3), || false, record), Some(true));
    assert_eq!(given.take(), vec![8]);
    assert_eq!(slot.get(), None);
}

#[test]
fn asks_made_while_giving_back_wait_for_it() {
    let slot = slot();
    assert!(serve(&slot, 1, || false, 0));
    claimed(&slot, 1, Some(7));
    let stopped = stop(
        &slot,
        &restore(1),
        || false,
        |held| {
            assert_eq!(held, 7);
            assert_eq!(stop(&slot, &restore(1), || false, |_| {}), None);
            assert_eq!(served(&slot, 1).map(|s| s.claim), Some(Claim::Claiming));
        },
    );
    assert_eq!(stopped, Some(true));
    assert_eq!(slot.get(), None);
}
