use std::time::{Duration, Instant};

use super::*;
use crate::presence::exclusion::machine::Slot;
use crate::presence::role::{Report, Role};

const ANSWER: Duration = Duration::from_secs(1);
const A: Position = Position::TopLeft;
const B: Position = Position::BottomRight;
const C: Position = Position::Center;
const DONE: Outcome = Outcome::Done;

/// A dock binding confirmed at `now`, and a dock with nothing asked.
fn bound(now: Instant) -> (Binding, Dock) {
    let mut binding = Binding::new(Slot::Dock);
    let bind = binding
        .bind(Report::wired(&[Role::Surfaces]), now + ANSWER)
        .expect("wired");
    assert_eq!(binding.receipt(bind.answer(DONE), now), None, "bound");
    (binding, Dock::new(ANSWER))
}

fn just_before(at: Instant) -> Instant {
    at.checked_sub(Duration::from_nanos(1))
        .expect("the instant is after the clock's start")
}

#[test]
fn a_deferred_place_uses_the_latest_position_once_and_keeps_its_original_deadline() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let waiting = dock.want(A, &mut binding, now).expect("asked");
    assert_eq!(dock.pick(B, &mut binding, now), None);
    let ready = just_before(now + ANSWER);
    let place = dock.resume(waiting, &mut binding, ready).expect("ready");
    assert_eq!(place.op, Op::Place(B));
    assert_eq!(dock.due(), Some(now + ANSWER));
    assert_eq!(dock.resume(waiting, &mut binding, ready), None);
    assert_eq!(dock.receipt(place.answer(DONE), &mut binding, ready), None);
    assert_eq!(dock.shown(), Shown::At(B));
}

#[test]
fn readiness_just_before_expiry_survives_the_undo_for_one_full_attempt() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let waiting = dock.want(A, &mut binding, now).expect("asked");
    let due = now + ANSWER;
    assert_eq!(dock.want(B, &mut binding, now), None);
    let resumed = dock
        .resume(waiting, &mut binding, just_before(due))
        .expect("ready");
    assert_eq!(resumed.op, Op::Place(B));
    assert_eq!(dock.due(), Some(due));
    let hide = dock
        .receipt(resumed.answer(DONE), &mut binding, due)
        .expect("undo");
    assert_eq!(hide.op, Op::Hide);
    let after = due + ANSWER;
    let fresh = dock
        .receipt(hide.answer(DONE), &mut binding, after)
        .expect("one fresh attempt");
    assert_eq!(fresh.op, Op::Place(B));
    assert_ne!(fresh.id, resumed.id);
    assert_eq!(dock.due(), Some(after + ANSWER));
    let last = dock
        .overdue(&mut binding, after + ANSWER)
        .expect("undo again");
    assert_eq!(last.op, Op::Hide);
    assert_eq!(
        dock.receipt(last.answer(DONE), &mut binding, after + ANSWER),
        None
    );
    assert_eq!(dock.resume(waiting, &mut binding, after + ANSWER), None);
    assert_eq!(dock.shown(), Shown::Hidden);
}

#[test]
fn a_resumed_move_cannot_retry_after_a_new_want_or_a_lost_surface() {
    for gone in [false, true] {
        let now = Instant::now();
        let (mut binding, mut dock) = bound(now);
        let waiting = dock.want(A, &mut binding, now).expect("asked");
        let due = now + ANSWER;
        dock.resume(waiting, &mut binding, just_before(due))
            .expect("ready");
        let hide = dock.overdue(&mut binding, due).expect("undo");
        if gone {
            let lost = hide.answer(Outcome::Failed(Failure::Gone));
            assert_eq!(dock.receipt(lost, &mut binding, due), None);
        } else {
            assert_eq!(dock.want(B, &mut binding, due), None);
            let next = dock
                .receipt(hide.answer(DONE), &mut binding, due)
                .expect("new want");
            assert_eq!(next.op, Op::Place(B));
            let undo = dock.overdue(&mut binding, due + ANSWER).expect("undo B");
            assert_eq!(
                dock.receipt(undo.answer(DONE), &mut binding, due + ANSWER),
                None
            );
        }
    }
}

#[test]
fn late_readiness_waits_behind_an_undo_held_by_a_pull() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let waiting = dock.want(A, &mut binding, now).expect("asked");
    dock.hold();
    let due = now + ANSWER;
    assert_eq!(dock.overdue(&mut binding, due), None);
    assert_eq!(dock.resume(waiting, &mut binding, due), None);
    let hide = dock.release_hold(&mut binding, due).expect("undo first");
    assert_eq!(hide.op, Op::Hide);
    let fresh = dock
        .receipt(hide.answer(DONE), &mut binding, due)
        .expect("ready");
    assert_eq!(fresh.op, Op::Place(A));
}

#[test]
fn late_readiness_retries_once_after_the_undo_but_never_over_a_newer_want() {
    for newer in [false, true] {
        let now = Instant::now();
        let (mut binding, mut dock) = bound(now);
        let waiting = dock.pick(A, &mut binding, now).expect("asked");
        let late = now + ANSWER;
        let hide = dock.overdue(&mut binding, late).expect("undo");
        assert!(dock.failed());
        assert_eq!(dock.receipt(waiting.answer(DONE), &mut binding, late), None);
        if newer {
            assert_eq!(dock.want(B, &mut binding, late), None);
        }
        assert_eq!(dock.resume(waiting, &mut binding, late), None);
        let next = dock
            .receipt(hide.answer(DONE), &mut binding, late)
            .expect("fresh placement");
        assert_ne!(next.id, waiting.id);
        assert_eq!(next.op, Op::Place(if newer { B } else { A }));
        assert_eq!(dock.receipt(next.answer(DONE), &mut binding, late), None);
        assert!(!dock.failed());
        assert_eq!(dock.resume(waiting, &mut binding, late), None);
    }
}

#[test]
fn resuming_a_deferred_place_never_releases_a_pull_or_shows_after_retirement() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let waiting = dock.want(A, &mut binding, now).expect("asked");
    dock.hold();
    assert_eq!(dock.resume(waiting, &mut binding, now), None);
    assert_eq!(dock.want(B, &mut binding, now), None);
    let next = dock.release_hold(&mut binding, now).expect("let go");
    assert_eq!(next.op, Op::Place(B));
    dock.stop();
    assert_eq!(dock.resume(next, &mut binding, now), None);
}

#[test]
fn a_display_refresh_cannot_replace_the_answer_to_a_newer_move() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    assert_eq!(dock.refreshed(Shown::At(A), &mut binding, now), None);
    let request = dock.want(B, &mut binding, now).expect("new move");
    assert_eq!(dock.refreshed(Shown::Uncertain, &mut binding, now), None);
    assert_eq!(
        (dock.shown(), dock.due()),
        (Shown::At(A), Some(now + ANSWER))
    );
    assert_eq!(dock.receipt(request.answer(DONE), &mut binding, now), None);
    assert_eq!(dock.shown(), Shown::At(B));
}

#[test]
fn a_dock_dropped_from_its_place_is_asked_back_there_once() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let placed = dock.want(A, &mut binding, now).expect("asked");
    assert_eq!(dock.receipt(placed.answer(DONE), &mut binding, now), None);
    let back = dock
        .refreshed(Shown::Uncertain, &mut binding, now)
        .expect("nobody asked it hidden: its place is asked again");
    assert_eq!(
        (back.op, dock.shown(), dock.due()),
        (Op::Place(A), Shown::Uncertain, Some(now + ANSWER))
    );
    let failed = back.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, now), None);
    assert_eq!(
        dock.refreshed(Shown::Uncertain, &mut binding, now),
        None,
        "a place that failed is not asked a second time"
    );
    assert_eq!(dock.shown(), Shown::Uncertain);
}

#[test]
fn a_dock_dropped_while_held_or_wanted_elsewhere_goes_to_the_newest_want() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let placed = dock.want(A, &mut binding, now).expect("asked");
    assert_eq!(dock.receipt(placed.answer(DONE), &mut binding, now), None);
    dock.hold();
    assert_eq!(
        dock.refreshed(Shown::Uncertain, &mut binding, now),
        None,
        "the pull holds it"
    );
    let back = dock.release_hold(&mut binding, now).expect("let go");
    assert_eq!(back.op, Op::Place(A));
    assert_eq!(dock.receipt(back.answer(DONE), &mut binding, now), None);

    dock.hold();
    assert_eq!(dock.want(B, &mut binding, now), None);
    assert_eq!(dock.refreshed(Shown::Uncertain, &mut binding, now), None);
    let newer = dock.release_hold(&mut binding, now).expect("let go");
    assert_eq!(
        newer.op,
        Op::Place(B),
        "the newer want, not the place it left"
    );
}

#[test]
fn a_dock_never_placed_or_stopped_is_not_asked_back() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    assert_eq!(dock.refreshed(Shown::Uncertain, &mut binding, now), None);
    assert_eq!(
        dock.shown(),
        Shown::Uncertain,
        "never placed: no place to go back to"
    );

    let (mut binding, mut dock) = bound(now);
    let placed = dock.want(A, &mut binding, now).expect("asked");
    assert_eq!(dock.receipt(placed.answer(DONE), &mut binding, now), None);
    dock.stop();
    assert_eq!(dock.refreshed(Shown::Uncertain, &mut binding, now), None);
    assert_eq!(
        dock.shown(),
        Shown::At(A),
        "stopped: nothing is asked or recorded"
    );
}

#[test]
fn only_the_answer_to_the_request_out_says_where_the_dock_is() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.want(A, &mut binding, now).expect("asked at once");
    assert_eq!(a.op, Op::Place(A));
    assert_eq!(
        dock.want(B, &mut binding, now),
        None,
        "waits for the answer out"
    );
    let b = dock
        .receipt(a.answer(DONE), &mut binding, now)
        .expect("the newer want goes on the answer");
    assert_eq!((b.op, dock.shown()), (Op::Place(B), Shown::At(A)));
    assert_eq!(dock.receipt(a.answer(DONE), &mut binding, now), None);
    assert_eq!(
        (dock.shown(), dock.due()),
        (Shown::At(A), Some(now + ANSWER)),
        "the older answer again changes nothing"
    );
    assert_eq!(dock.receipt(b.answer(DONE), &mut binding, now), None);
    assert_eq!((dock.shown(), dock.due()), (Shown::At(B), None));
}

#[test]
fn an_answer_at_its_deadline_is_late_and_a_hide_goes_out_behind_it() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.want(A, &mut binding, now).expect("asked");
    let due = now + ANSWER;
    let hide = dock
        .receipt(a.answer(DONE), &mut binding, due)
        .expect("due: the hide goes out");
    assert_eq!(
        (hide.op, dock.shown(), dock.due()),
        (Op::Hide, Shown::Uncertain, None)
    );
    assert_eq!(dock.receipt(a.answer(DONE), &mut binding, due), None);
    assert_eq!(dock.shown(), Shown::Uncertain, "the late answer is dropped");
    assert_eq!(dock.receipt(hide.answer(DONE), &mut binding, due), None);
    assert_eq!((dock.shown(), dock.due()), (Shown::Hidden, None));
}

#[test]
fn an_overdue_place_sends_the_newer_want_instead_of_a_hide() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.want(A, &mut binding, now).expect("asked");
    assert_eq!(dock.want(B, &mut binding, now), None, "waits");
    let due = now + ANSWER;
    let b = dock.overdue(&mut binding, due).expect("the newer want");
    assert_eq!(
        (b.op, dock.shown(), dock.due()),
        (Op::Place(B), Shown::Uncertain, Some(due + ANSWER))
    );
    assert_eq!(dock.receipt(a.answer(DONE), &mut binding, due), None);
    assert_eq!(dock.shown(), Shown::Uncertain, "A's late answer is dropped");
}

#[test]
fn a_hide_out_is_never_due_and_its_answer_counts_whenever_it_comes() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    dock.want(A, &mut binding, now).expect("asked");
    let due = now + ANSWER;
    let hide = dock.overdue(&mut binding, due).expect("a hide behind it");
    assert_eq!(
        (hide.op, dock.due()),
        (Op::Hide, None),
        "an undo has no deadline"
    );
    let later = due + ANSWER * 100;
    assert_eq!(dock.overdue(&mut binding, later), None, "not failed");
    assert_eq!(
        dock.want(B, &mut binding, later),
        None,
        "a place waits behind it"
    );
    assert_eq!(
        dock.overdue(&mut binding, later),
        None,
        "nothing asked again"
    );
    let b = dock
        .receipt(hide.answer(DONE), &mut binding, later)
        .expect("then the place goes");
    assert_eq!((dock.shown(), b.op), (Shown::Hidden, Op::Place(B)));
}

#[test]
fn an_answer_just_before_its_deadline_counts() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.want(A, &mut binding, now).expect("asked");
    let late = just_before(now + ANSWER);
    assert_eq!(dock.overdue(&mut binding, late), None, "not yet due");
    assert_eq!(dock.receipt(a.answer(DONE), &mut binding, late), None);
    assert_eq!((dock.shown(), dock.due()), (Shown::At(A), None));
}

#[test]
fn asking_shows_nothing_and_only_a_confirmed_place_says_where() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.want(A, &mut binding, now).expect("asked");
    assert_eq!(dock.shown(), Shown::Hidden, "asked, not yet shown");
    let failed = a.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, now), None);
    assert_eq!(dock.shown(), Shown::Uncertain);
    let again = dock.want(A, &mut binding, now).expect("asked again");
    assert_eq!(dock.receipt(again.answer(DONE), &mut binding, now), None);
    assert_eq!(dock.shown(), Shown::At(A));
    assert_eq!(dock.want(A, &mut binding, now), None, "already there");
}

#[test]
fn a_pick_that_didn_t_happen_is_told_until_asked_again() {
    let now = Instant::now();
    let due = now + ANSWER;

    let (mut binding, mut dock) = bound(now);
    let a = dock.pick(A, &mut binding, now).expect("asked");
    assert!(!dock.failed(), "asked, not failed");
    let failed = a.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, now), None);
    assert!(dock.failed());
    let again = dock.pick(B, &mut binding, now).expect("asked again");
    assert!(!dock.failed(), "a new pick");
    assert_eq!(dock.receipt(again.answer(DONE), &mut binding, now), None);
    assert!(!dock.failed());

    dock.pick(A, &mut binding, now).expect("asked");
    let hide = dock.overdue(&mut binding, due).expect("a hide behind it");
    assert!(dock.failed(), "unanswered");
    assert_eq!(dock.receipt(hide.answer(DONE), &mut binding, due), None);
    assert!(dock.failed(), "hiding it isn't moving it");
    assert_eq!(dock.refreshed(Shown::At(A), &mut binding, due), None);
    assert!(!dock.failed(), "it got there after all");
}

#[test]
fn a_placement_nobody_picked_is_never_told() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let saved = dock.want(A, &mut binding, now).expect("asked");
    let failed = saved.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, now), None);
    assert!(!dock.failed(), "the saved place");

    let picked = dock.pick(B, &mut binding, now).expect("asked");
    assert_eq!(dock.receipt(picked.answer(DONE), &mut binding, now), None);
    let back = dock
        .refreshed(Shown::Uncertain, &mut binding, now)
        .expect("asked back");
    let failed = back.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, now), None);
    assert!(!dock.failed(), "recovery of a pick that had arrived");

    // Already there, so nothing is asked, and nothing of the pick is left to fail.
    assert_eq!(dock.refreshed(Shown::At(B), &mut binding, now), None);
    assert_eq!(dock.pick(B, &mut binding, now), None);
    let back = dock
        .refreshed(Shown::Uncertain, &mut binding, now)
        .expect("asked back");
    let failed = back.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, now), None);
    assert!(!dock.failed());
}

#[test]
fn only_the_newest_pick_s_failure_is_told() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.pick(A, &mut binding, now).expect("asked");
    assert_eq!(dock.pick(B, &mut binding, now), None, "behind A");
    let failed = a.answer(Outcome::Failed(Failure::Os));
    let b = dock.receipt(failed, &mut binding, now).expect("B goes");
    assert!(!dock.failed(), "A is no longer the pick");

    // The saved setting coming back asks for B again while B is out: the second try decides.
    assert_eq!(dock.want(B, &mut binding, now), None);
    let failed = b.answer(Outcome::Failed(Failure::Os));
    let again = dock
        .receipt(failed, &mut binding, now)
        .expect("tried again");
    assert!(!dock.failed(), "still trying");
    let failed = again.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, now), None);
    assert!(dock.failed());

    let (mut binding, mut dock) = bound(now);
    let a = dock.pick(A, &mut binding, now).expect("asked");
    assert_eq!(dock.pick(B, &mut binding, now), None);
    let gone = a.answer(Outcome::Failed(Failure::Gone));
    assert_eq!(dock.receipt(gone, &mut binding, now), None);
    assert!(dock.failed(), "B can never go");
}

#[test]
fn a_failed_hide_leaves_the_dock_uncertain_and_asked_again() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    dock.want(A, &mut binding, now).expect("asked");
    let due = now + ANSWER;
    let hide = dock.overdue(&mut binding, due).expect("a hide behind it");
    let failed = hide.answer(Outcome::Failed(Failure::Os));
    assert_eq!(dock.receipt(failed, &mut binding, due), None);
    assert_eq!(dock.shown(), Shown::Uncertain, "not hidden");
    let again = dock
        .want(A, &mut binding, due)
        .expect("an uncertain dock is asked again");
    assert_eq!(again.op, Op::Place(A));
}

#[test]
fn a_refusal_or_a_gone_window_stops_the_dock_for_good() {
    for failure in [Failure::Refused, Failure::Gone] {
        let now = Instant::now();
        let (mut binding, mut dock) = bound(now);
        let a = dock.want(A, &mut binding, now).expect("asked");
        let failed = a.answer(Outcome::Failed(failure));
        assert_eq!(dock.receipt(failed, &mut binding, now), None);
        assert_eq!((dock.shown(), dock.due()), (Shown::Uncertain, None));
        assert_eq!(
            dock.want(B, &mut binding, now),
            None,
            "{failure:?}: stopped"
        );
        assert_eq!(dock.receipt(a.answer(DONE), &mut binding, now), None);
        assert_eq!(
            dock.shown(),
            Shown::Uncertain,
            "{failure:?}: a good answer after doesn't revive it"
        );
        assert_eq!(
            dock.want(B, &mut binding, now),
            None,
            "{failure:?}: still stopped"
        );
    }
}

#[test]
fn one_request_is_out_and_the_newest_want_goes_next() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.want(A, &mut binding, now).expect("asked");
    assert_eq!(dock.want(B, &mut binding, now), None);
    assert_eq!(dock.want(C, &mut binding, now), None);
    let c = dock
        .receipt(a.answer(DONE), &mut binding, now)
        .expect("the newest");
    assert_eq!(c.op, Op::Place(C));
    assert_eq!(
        dock.receipt(c.answer(DONE), &mut binding, now),
        None,
        "B was replaced"
    );
}

#[test]
fn only_a_bound_window_is_asked_and_never_under_a_used_id() {
    let now = Instant::now();
    let mut binding = Binding::new(Slot::Dock);
    assert_eq!(binding.ask(Op::Hide), None, "never bound");
    let bind = binding
        .bind(Report::wired(&[Role::Surfaces]), now + ANSWER)
        .expect("wired");
    assert_eq!(binding.ask(Op::Hide), None, "the bind is out");
    assert_eq!(binding.receipt(bind.answer(DONE), now), None);
    let place = binding.ask(Op::Place(A)).expect("bound");
    let hide = binding.ask(Op::Hide).expect("bound");
    let retire = binding.retire().expect("bound");
    let ids = [bind.id, place.id, hide.id, retire.id];
    for (index, id) in ids.iter().enumerate() {
        assert!(
            !ids[index + 1..].contains(id),
            "{id:?} is used once: {ids:?}"
        );
    }
    assert_eq!((place.surface, hide.surface), (bind.surface, bind.surface));
    assert_eq!(binding.ask(Op::Hide), None, "retiring");
}

#[test]
fn a_stop_ends_the_request_out_and_nothing_is_asked_after() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    let a = dock.want(A, &mut binding, now).expect("asked");
    dock.stop();
    assert_eq!(dock.due(), None, "nothing waits");
    assert_eq!(dock.receipt(a.answer(DONE), &mut binding, now), None);
    assert_eq!(dock.shown(), Shown::Hidden, "its answer counts for nothing");
    assert_eq!(dock.want(B, &mut binding, now), None);
}

#[test]
fn a_held_dock_places_only_its_newest_want_once_let_go() {
    let now = Instant::now();
    let (mut binding, mut dock) = bound(now);
    assert_eq!(dock.refreshed(Shown::At(A), &mut binding, now), None);
    dock.hold();
    assert_eq!(dock.want(B, &mut binding, now), None, "the pull holds it");
    dock.hold();
    assert_eq!(dock.want(C, &mut binding, now), None);
    let placed = dock.release_hold(&mut binding, now).expect("let go");
    assert_eq!((placed.op, dock.due()), (Op::Place(C), Some(now + ANSWER)));
    assert_eq!(dock.release_hold(&mut binding, now), None, "let go once");
}
