use std::time::{Duration, Instant};

use kumochi_protocol::message::{GestureId, Incarnation, NoticeRevision, RunId, ThreadId};

use super::{After, Authority, CutView, Gate, Gates, QUIET_WAIT, RECHECK, RECHECKS, Stage};
use crate::link::policy::{SpeakerStops, Told};
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::runs::Runs;
use crate::strings::Text;
use crate::voice::owner::{Ctx, Owner};
use crate::voice::{Offer, State};

const G1: GestureId = GestureId(1);
const G2: GestureId = GestureId(2);
const NS: Duration = Duration::from_nanos(1);

fn push(gates: &Gates, gate: Gate) {
    gates.list.borrow_mut().push(gate);
}

#[test]
fn a_recheck_wakes_at_exactly_ten_ms_and_not_a_nanosecond_before() {
    let gates = Gates::default();
    let t0 = Instant::now();
    push(&gates, Gate::new(G1, 1, 1, None, Authority::Acquiring));
    gates.retain(|gate| gate.recheck(t0));
    let wake = t0 + Duration::from_millis(10);
    assert_eq!(gates.deadline(t0), Some(wake));
    assert_eq!(
        gates.deadline(t0 + Duration::from_nanos(9_999_999)),
        Some(wake)
    );
    assert_eq!(gates.deadline(wake), None, "due at the step that read it");
}

#[test]
fn the_third_recheck_is_the_last() {
    let t0 = Instant::now();
    let mut gate = Gate::new(G1, 1, 1, None, Authority::Acquiring);
    assert!(gate.recheck(t0));
    assert!(gate.recheck(t0));
    assert!(gate.recheck(t0));
    assert!(!gate.recheck(t0), "the budget is spent");
    assert_eq!(gate.rechecks, 0);
}

#[test]
fn an_admitted_hold_waits_two_seconds_for_quiet_once_and_the_earliest_wake_comes_first() {
    let gates = Gates::default();
    let t0 = Instant::now();
    let mic = CollectionGate::default().arm(G1).expect("a fresh gesture");
    push(
        &gates,
        Gate {
            stage: Stage::Recognized,
            mic: Some(mic),
            ..Gate::new(G1, 1, 1, None, Authority::None)
        },
    );
    assert!(gates.admit(G1, t0));
    assert!(!gates.admit(G1, t0 + NS), "the deadline is set once");
    let quiet = t0 + Duration::from_secs(2);
    assert_eq!(gates.deadline(t0), Some(quiet));
    assert_eq!(
        gates.deadline(t0 + Duration::from_nanos(1_999_999_999)),
        Some(quiet)
    );
    assert_eq!(gates.deadline(quiet), None);
    assert_eq!(gates.deadline(quiet + Duration::from_secs(1)), None);
    push(&gates, Gate::new(G2, 1, 1, None, Authority::Acquiring));
    gates.retain(|gate| gate.gesture != G2 || gate.recheck(t0));
    assert_eq!(gates.deadline(t0), Some(t0 + Duration::from_millis(10)));
}

/// An admitted hold stops waiting for quiet at exactly two seconds, and not a nanosecond
/// before. Mutation: `due`'s `>=` becoming `>`.
#[test]
fn an_admitted_hold_ends_at_exactly_two_seconds_of_waiting_for_quiet() {
    let (link, _data) = LinkHandle::recording();
    let token = link.output().acquire(G1).expect("a quiet owner");
    let gates = Gates::default();
    let t0 = Instant::now();
    push(
        &gates,
        Gate {
            stage: Stage::Recognized,
            mic: Some(CollectionGate::default().arm(G1).expect("a fresh gesture")),
            bound: true,
            ..Gate::new(G1, 1, 1, None, Authority::Held(token))
        },
    );
    assert!(gates.admit(G1, t0));
    let (mut state, mut runs, stops) = (State::default(), Runs::default(), SpeakerStops::default());
    let owner = Owner {
        state: &mut state,
        gates: &gates,
    };
    let cx = Ctx {
        link: &link,
        session: None,
        runs: &mut runs,
    };
    let early = t0 + Duration::from_nanos(1_999_999_999);
    assert!(owner.dispatch(&cx, &stops, early).is_empty());
    assert!(matches!(
        owner.dispatch(&cx, &stops, t0 + QUIET_WAIT).as_slice(),
        [After::End(G1, Text::HoldCancelled)]
    ));
}

fn step(
    gates: &Gates,
    link: &LinkHandle,
    stops: &SpeakerStops<Session>,
    now: Instant,
) -> Vec<After> {
    let (mut state, mut runs) = (State::default(), Runs::default());
    let owner = Owner {
        state: &mut state,
        gates,
    };
    let cx = Ctx {
        link,
        session: None,
        runs: &mut runs,
    };
    owner.dispatch(&cx, stops, now)
}

/// `gesture`'s key-down on the link's own generation and choice.
fn warm(gates: &Gates, link: &LinkHandle, gesture: GestureId) {
    gates.warm(
        link.output(),
        gesture,
        link.link_generation(),
        link.choice_revision(),
    );
}

/// A press that ends as a tap gives its inhibit back once, after any stop or Esc still undecided
/// and a busy owner's recheck, so the next press can take it. Mutations: leave the gate native in
/// `disengaged`; retire past `held_back` or a queued stop; drop the busy retire's wake.
#[test]
fn a_tap_gives_its_inhibit_back_once_nothing_is_undecided() {
    let (link, _data) = LinkHandle::recording();
    link.output().begin_quiet(link.link_generation());
    let gates = Gates::default();
    gates.follow(true);
    let mut stops = SpeakerStops::default();
    let t0 = Instant::now();
    warm(&gates, &link, G1);
    assert_eq!(gates.held(G1), Some(true));
    gates.disengaged();

    let esc = gates.hold_back();
    assert!(
        step(&gates, &link, &stops, t0).is_empty(),
        "an undecided Esc"
    );
    drop(esc);
    stops.push(Session::detached(1, Incarnation(1)), RunId(5), Told::Brain);
    assert!(step(&gates, &link, &stops, t0).is_empty(), "a queued stop");
    let stops = SpeakerStops::default();
    link.output().refuse(1);
    assert!(step(&gates, &link, &stops, t0).is_empty(), "a busy owner");
    assert_eq!(gates.deadline(t0), Some(t0 + RECHECK));
    assert!(
        link.output().acquire(G2).is_err(),
        "the inhibit is still held"
    );

    assert!(matches!(
        step(&gates, &link, &stops, t0 + RECHECK).as_slice(),
        [After::Retired(G1)]
    ));
    assert!(step(&gates, &link, &stops, t0 + RECHECK).is_empty(), "once");
    warm(&gates, &link, G2);
    assert_eq!(gates.held(G2), Some(true));
}

/// A second press takes the first's inhibit over, at once or on a busy owner's recheck, and one
/// kept out for good gives it back. Mutations: acquire afresh in `warm_with`; drop the token of a
/// busy transfer; leave the refused gate out of `Ending`.
#[test]
fn a_second_press_takes_the_first_s_inhibit_over() {
    for refusals in [0, 1, u32::from(RECHECKS) + 2] {
        let (link, _data) = LinkHandle::recording();
        link.output().begin_quiet(link.link_generation());
        let gates = Gates::default();
        gates.follow(true);
        let stops = SpeakerStops::default();
        let mut now = Instant::now();
        warm(&gates, &link, G1);
        link.output().refuse(refusals);
        warm(&gates, &link, G2);
        assert_eq!(gates.held(G1), None, "one gate has it");
        assert_eq!(gates.held(G2), Some(refusals == 0));
        let mut ended = Vec::new();
        for _ in 0..refusals {
            now += RECHECK;
            ended.extend(step(&gates, &link, &stops, now));
        }
        if refusals <= 1 {
            assert!(ended.is_empty());
            assert_eq!(gates.held(G2), Some(true));
            gates.disengaged();
            ended.extend(step(&gates, &link, &stops, now));
        } else {
            assert!(matches!(ended.remove(0), After::End(G2, Text::TurnBusy)));
        }
        assert!(matches!(ended.as_slice(), [After::Retired(G2)]));
        assert!(link.output().acquire(G2).is_ok(), "free again");
    }
}

/// A key-down a busy owner refused takes the inhibit on its recheck, unless the press ended, hold
/// to talk went off or the choice changed meanwhile. Mutation: skip that check in `step`.
#[test]
fn a_busy_key_down_takes_the_inhibit_only_while_its_press_still_stands() {
    for (ends, off, stale) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let (link, _data) = LinkHandle::recording();
        link.output().begin_quiet(link.link_generation());
        let gates = Gates::default();
        gates.follow(true);
        let stands = !(ends || off || stale);
        link.output().refuse(1);
        gates.warm(
            link.output(),
            G1,
            link.link_generation(),
            link.choice_revision() + u64::from(stale),
        );
        assert_eq!(gates.held(G1), Some(false));
        if ends {
            gates.disengaged();
        }
        gates.follow(!off);
        let after = step(&gates, &link, &SpeakerStops::default(), Instant::now());
        assert!(after.is_empty());
        assert_eq!(gates.held(G1), stands.then_some(true));
        assert_eq!(link.output().acquire(G2).is_ok(), !stands);
    }
}

/// The view the raw chord holds reads what the gates' owner published, for its pair only: run A
/// presented and drained under pair 1, then run B under pair 2; a reader still on pair 1 never
/// sees B, and nothing once cleared. Mutations: drop the pair filter on the drained run, or read
/// the drain before the presentation.
#[test]
fn the_cut_view_reads_what_the_owner_published_for_its_pair_only() {
    let (a, b) = (RunId(7), RunId(8));
    let view = CutView::default();
    let gates = Gates::sharing(view.clone());
    let cut = |session| view.at_down(session, 1).0;
    let (one, two) = (
        Session::detached(1, Incarnation(1)),
        Session::detached(2, Incarnation(1)),
    );
    one.present_for_tests(Some(a));
    two.present_for_tests(Some(b));
    assert_eq!(cut(1), None, "nothing published");
    gates.present(Some(one.presentation()));
    assert_eq!(cut(1), Some(a));
    gates.drain(Some((1, a)));
    one.present_for_tests(None);
    assert_eq!(cut(1), Some(a), "drained once quiet");
    gates.drain(Some((1, RunId(6))));
    one.present_for_tests(Some(a));
    assert_eq!(cut(1), Some(a), "presented before drained");
    gates.present(Some(two.presentation()));
    gates.drain(Some((2, b)));
    assert_eq!((cut(1), cut(2)), (None, Some(b)));
    assert_eq!((gates.presenting(1), gates.draining(1)), (None, None));
    gates.present(None);
    gates.drain(None);
    assert_eq!(cut(2), None);
}

#[test]
fn a_chord_reads_the_offer_for_its_pair_and_choice_independently_of_speech() {
    let view = CutView::default();
    let gates = Gates::sharing(view.clone());
    let offer = Offer {
        session: 1,
        choice: 4,
        target: (Some(ThreadId(9)), 5),
        revision: NoticeRevision::FIRST,
        epoch: 1,
    };
    let run = Some(RunId(7));
    gates.drain(Some((1, RunId(7))));
    gates.publish(Some(Offer { epoch: 0, ..offer }));
    assert_eq!(view.at_down(1, 4), (run, Some(offer)));
    assert_eq!(view.at_down(2, 4), (None, None));
    assert_eq!(view.at_down(1, 5), (run, None));
    gates.drain(None);
    assert_eq!(view.at_down(1, 4), (None, Some(offer)));
    let pair = Session::detached(1, Incarnation(1));
    pair.present_for_tests(run);
    gates.present(Some(pair.presentation()));
    assert_eq!(view.at_down(1, 4), (run, Some(offer)));
    gates.publish(None);
    assert_eq!(view.at_down(1, 4), (run, None));
    gates.publish(Some(offer));
    assert_eq!(view.at_down(1, 4), (run, Some(Offer { epoch: 3, ..offer })));
}
