use std::time::{Duration, Instant};

use kumochi_protocol::message::{GestureId, Incarnation, NoticeRevision, RunId, ThreadId};

use super::{After, Authority, CutView, Gate, Gates, QUIET_WAIT, Stage};
use crate::link::policy::SpeakerStops;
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
