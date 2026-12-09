use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::message::{ControlToBrain, GestureId, Incarnation, RunId};

use super::{Barge, BargeStep, Cut, Entered, HeldHold, Input, PairRead, Steps, enter};
use crate::escape::{Interrupt, SpeechEscapeOwner, SpeechPress, SpeechStop};
use crate::link::output::{ActiveRun, Denied, TurnBlock};
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::runs::Runs;
use crate::strings::Text;
use crate::voice::Stamp;
use crate::voice::gates::Gates;
use crate::voice::owner::Ctx;

const R7: RunId = RunId(7);
const G1: GestureId = GestureId(1);
const G2: GestureId = GestureId(2);
const PRESS: SpeechPress = SpeechPress {
    session: 1,
    run: R7,
    owner: SpeechEscapeOwner::Outside,
};

/// A step, with a hold named by its gesture and the gesture its own generation was armed for.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Notice(Text),
    Stop(SpeechPress, SpeechStop),
    GoOn(Held),
    Drop(Held, Option<Text>),
}

#[derive(Debug, PartialEq, Eq)]
enum Held {
    Hold(GestureId, GestureId),
    Typed(u32),
}

fn held(input: Input<u32>) -> Held {
    match input {
        Input::Hold(HeldHold {
            gesture,
            token,
            pointer: None,
            ..
        }) => Held::Hold(gesture, token.gesture()),
        Input::Hold(_) => panic!("no hold here carries a pointer"),
        Input::Typed(typed) => Held::Typed(typed),
    }
}

fn seen(steps: Steps<u32>) -> Vec<Seen> {
    steps
        .into_iter()
        .map(|step| match step {
            BargeStep::Notice(text) => Seen::Notice(text),
            BargeStep::Stop(press, stop) => Seen::Stop(press, stop),
            BargeStep::GoOn(input) => Seen::GoOn(held(input)),
            BargeStep::Drop(input, notice) => Seen::Drop(held(input), notice),
        })
        .collect()
}

/// The wake while run 7 speaks: only its speech keeps the hold out, and its stop would go out.
fn speaking() -> PairRead {
    PairRead {
        current: true,
        refusal: None,
        block: Ok(TurnBlock::Speech),
        active: Ok(Some(ActiveRun::Live(R7))),
        interrupt: Interrupt::Stop(SpeechStop::Run),
        ready: false,
    }
}

/// The wake once run 7 is quiet: the pair takes the hold.
fn quiet() -> PairRead {
    PairRead {
        block: Ok(TurnBlock::Open),
        ready: true,
        ..speaking()
    }
}

/// Pair 1 speaking run 7, with a recording link and a drain no input has cut yet.
struct Pair {
    link: LinkHandle,
    controls: Receiver<ControlToBrain>,
    session: Session,
    runs: Runs,
    gates: Gates,
    barge: Barge<u32>,
    t0: Instant,
}

impl Pair {
    fn new() -> Self {
        let (mut link, _data) = LinkHandle::recording();
        let controls = link.record_controls();
        let gates = Gates::default();
        gates.follow(true);
        Self {
            link,
            controls,
            session: Session::detached(1, Incarnation(1)),
            runs: Runs::default(),
            gates,
            barge: Barge::default(),
            t0: Instant::now(),
        }
    }

    fn at(&self, millis: u64) -> Instant {
        self.t0 + Duration::from_millis(millis)
    }

    fn hold(&self, gesture: GestureId) -> Input<u32> {
        Input::Hold(HeldHold {
            gesture,
            token: CollectionGate::default().arm(gesture).expect("armed"),
            stamp: Stamp {
                target: (None, 0),
                session: 1,
                choice: self.link.choice_revision(),
            },
            qpc: u64::from(gesture.0) * 10,
            pointer: None,
            offer: None,
        })
    }

    /// A hold recognized over run 7's speech, its blockers read, at `at`.
    fn cut(&mut self, gesture: GestureId, fresh: u64, at: Instant) -> Vec<Seen> {
        let hold = self.hold(gesture);
        seen(
            self.barge
                .cut(&self.gates, at, 1, Some((R7, true)), fresh, hold),
        )
    }

    fn wake(&mut self, read: &PairRead, at: Instant) -> Vec<Seen> {
        let cx = Ctx {
            link: &self.link,
            session: Some(&self.session),
            runs: &mut self.runs,
        };
        seen(self.barge.resume(&cx, &self.gates, read, at))
    }

    fn sent(&self) -> Vec<ControlToBrain> {
        std::iter::from_fn(|| self.controls.try_recv().ok()).collect()
    }
}

/// A cut hold stops its run once, waits through wakes the pair won't take it on, and goes on
/// once, its held-back `KeyDown` sent first and its inhibit recognized; a stop the host couldn't
/// make ends it failed. Mutations: leave `stopped` false after the stop, stop another run, skip
/// the `KeyDown`, or skip the inhibit's warm or its recognition.
#[test]
fn a_cut_hold_stops_its_run_once_and_goes_on_only_once_the_pair_is_ready() {
    let mut p = Pair::new();
    let hold = p.hold(G1);
    let Input::Hold(HeldHold { token, .. }) = &hold else {
        panic!("a hold");
    };
    let token = token.clone();
    let preparing = p.barge.cut(&p.gates, p.t0, 1, Some((R7, true)), 1, hold);
    assert_eq!(seen(preparing), [Seen::Notice(Text::HoldPreparing)]);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    for millis in [25, 50, 75] {
        assert_eq!(p.wake(&speaking(), p.at(millis)), [], "{millis} ms");
    }
    assert_eq!(p.sent(), [], "nothing before the quiet");
    assert_eq!(
        p.wake(&quiet(), p.at(100)),
        [Seen::GoOn(Held::Hold(G1, G1))]
    );
    assert_eq!(
        p.sent(),
        [ControlToBrain::KeyDown {
            gesture: G1,
            t_qpc: 10
        }]
    );
    assert_eq!((p.gates.draining(1), p.barge.wake(p.at(100))), (None, None));
    assert_eq!(
        p.gates.recognize(p.link.output(), G1, &token),
        Ok(None),
        "the hold goes on holding its inhibit, recognized"
    );
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    assert_eq!(
        seen(p.barge.stop_failed(&p.gates)),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldFailed))]
    );
    assert_eq!(p.gates.draining(1), None);
}

/// The drain waits until its deadline exactly, then ends busy, its run no longer drained.
/// Mutations: `>` for `>=`, or leave the drained run set at the end.
#[test]
fn the_drain_ends_busy_exactly_at_its_deadline() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    let until = p.t0 + Duration::from_secs(3);
    let before = until
        .checked_sub(Duration::from_nanos(1))
        .expect("after the start");
    assert_eq!(p.wake(&speaking(), before), []);
    assert_eq!(p.barge.wake(before), Some(until));
    assert_eq!(p.gates.draining(1), Some(R7));
    assert_eq!(
        p.wake(&speaking(), until),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::TurnBusy))]
    );
    assert_eq!((p.gates.draining(1), p.barge.wake(until)), (None, None));
}

/// A reply that went quiet before the stop was decided lets the hold go on without one.
/// Mutation: read the stop before the pair's blockers.
#[test]
fn a_reply_quiet_before_the_stop_goes_on_without_one() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(p.wake(&quiet(), p.t0), [Seen::GoOn(Held::Hold(G1, G1))]);
    assert_eq!(
        p.sent(),
        [ControlToBrain::KeyDown {
            gesture: G1,
            t_qpc: 10
        }]
    );
}

/// A successor run is never stopped or followed, before the stop or after it.
/// Mutation: drop the successor check.
#[test]
fn a_successor_run_is_never_stopped() {
    let successor = PairRead {
        block: Ok(TurnBlock::Other),
        active: Ok(Some(ActiveRun::Live(RunId(8)))),
        interrupt: Interrupt::Gone,
        ready: true,
        ..speaking()
    };
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(
            &PairRead {
                block: Ok(TurnBlock::Speech),
                ..successor
            },
            p.t0
        ),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldFailed))]
    );
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    assert_eq!(
        p.wake(&successor, p.at(25)),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldFailed))]
    );
    assert_eq!((p.sent(), p.gates.draining(1)), (vec![], None));
}

/// Before the stop, a blocker other than the run's speech ends the hold; once the stop went
/// out, the drain waits for its quiet. Mutation: remove the stopped hold's `Other` arm.
#[test]
fn another_blocker_ends_an_unstopped_hold_but_a_stopped_one_waits() {
    let other = PairRead {
        block: Ok(TurnBlock::Other),
        ..speaking()
    };
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&other, p.t0),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldFailed))]
    );
    assert_eq!(p.gates.draining(1), None);
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    assert_eq!(p.wake(&other, p.at(25)), []);
    assert_eq!(
        (p.gates.draining(1), p.barge.gesture()),
        (Some(R7), Some(G1))
    );
}

/// A busy read is no answer: the drain waits and asks again about the same run, which a later
/// `Speech` read classifies and stops in one wake. Mutation: treat `Busy` as `Other`.
#[test]
fn a_busy_read_waits_and_asks_about_the_same_run() {
    let mut p = Pair::new();
    let hold = p.hold(G1);
    let preparing = p.barge.cut(&p.gates, p.t0, 1, Some((R7, false)), 1, hold);
    assert_eq!(seen(preparing), [Seen::Notice(Text::HoldPreparing)]);
    let busy = PairRead {
        block: Err(Denied::Busy),
        ..speaking()
    };
    assert_eq!(p.wake(&busy, p.t0), []);
    assert_eq!(
        (p.barge.press(), p.gates.draining(1)),
        (Some(PRESS), Some(R7))
    );
    assert_eq!(
        p.wake(&speaking(), p.at(25)),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
}

/// Esc ends only the waiting hold; a stopped drain keeps its run and deadline for a later
/// input. Mutation: ignore the gesture filter.
#[test]
fn esc_ends_only_the_waiting_hold() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    assert_eq!(seen(p.barge.drop_hold(&p.gates, Some(G2))), []);
    assert_eq!(seen(p.barge.drop_typed(&p.gates)), []);
    assert_eq!(p.barge.gesture(), Some(G1));
    assert_eq!(
        seen(p.barge.drop_hold(&p.gates, Some(G1))),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldCancelled))]
    );
    assert_eq!(
        (p.barge.gesture(), p.barge.press(), p.gates.draining(1)),
        (None, Some(PRESS), Some(R7))
    );
    assert_eq!(p.barge.wake(p.at(2990)), Some(p.at(3000)));
}

/// A hold turned off while it waits gives way before anything is stopped, and its unstopped
/// drain ends. Mutation: check the input's eligibility only after the stop.
#[test]
fn hold_to_talk_off_while_waiting_stops_nothing() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    let off = PairRead {
        refusal: Some(Some(Text::HoldDisabled)),
        ..speaking()
    };
    assert_eq!(
        p.wake(&off, p.t0),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldDisabled))]
    );
    assert_eq!((p.gates.draining(1), p.barge.wake(p.t0)), (None, None));
}

/// A fresher hold replaces the waiting one on the same stop and deadline; an input staler than
/// the newest, though fresher than the one replaced, is dropped silently. Mutations: reset the
/// deadline on replacement, keep the replaced input's place, or drop the replaced input unseen.
#[test]
fn the_fresher_input_wins_on_the_same_stop_and_deadline() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 4, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    assert_eq!(
        p.cut(G2, 6, p.at(1000)),
        [
            Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldCancelled)),
            Seen::Notice(Text::HoldPreparing)
        ]
    );
    assert_eq!(p.wake(&speaking(), p.at(1000)), [], "no second stop");
    assert_eq!(p.barge.wake(p.at(2990)), Some(p.at(3000)));
    let stale = p
        .barge
        .cut(&p.gates, p.at(1500), 1, None, 5, Input::Typed(5));
    assert_eq!(seen(stale), [Seen::Drop(Held::Typed(5), None)]);
    assert_eq!(
        (p.barge.gesture(), p.barge.typed_waits()),
        (Some(G2), false)
    );
}

/// A hold let go before the quiet never goes on: no `KeyDown`, no recognition.
/// Mutation: let `drop_hold` keep the input waiting.
#[test]
fn a_hold_let_go_before_the_quiet_never_goes_on() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    let _cancelled = p.barge.drop_hold(&p.gates, Some(G1));
    assert_eq!(p.wake(&quiet(), p.at(25)), []);
    assert_eq!((p.sent(), p.gates.draining(1)), (vec![], None));
}

/// Key-down cuts only the speech the pair presents, and recognition keeps the chord's own run
/// unless the pair then reads another blocker. Mutations: classify a busy key-down read, or keep
/// a cut whose re-read is `Other`.
#[test]
fn only_speech_its_own_key_down_saw_is_cut() {
    let stamp = Stamp {
        target: (None, 0),
        session: 1,
        choice: 0,
    };
    let cut = |classified| {
        Some(Entered::Cut(Cut {
            run: R7,
            classified,
            stamp,
            offer: None,
            fresh: 0,
        }))
    };
    let read = |entered, presented, block: Option<Result<TurnBlock, Denied>>, ready| {
        let block = |run| {
            assert_eq!(run, R7, "only the chord's own run is read");
            block.expect("a run to read")
        };
        enter(entered, stamp, None, presented, block, || ready)
    };
    let (speech, open, other) = (
        Ok(TurnBlock::Speech),
        Ok(TurnBlock::Open),
        Ok(TurnBlock::Other),
    );
    let busy = Err(Denied::Busy);
    assert_eq!(read(None, None, None, false), None);
    assert_eq!(read(None, None, None, true), Some(Entered::Ready));
    assert_eq!(read(None, Some(R7), Some(speech), false), cut(true));
    assert_eq!(read(None, Some(R7), Some(busy), false), cut(false));
    assert_eq!(
        read(None, Some(R7), Some(open), false),
        Some(Entered::Ready)
    );
    assert_eq!(read(None, Some(R7), Some(other), false), None);
    assert_eq!(read(cut(false), None, Some(speech), false), cut(true));
    assert_eq!(read(cut(false), None, Some(open), false), cut(false));
    assert_eq!(read(cut(false), None, Some(busy), false), cut(false));
    assert_eq!(read(cut(true), None, Some(other), true), None);
    let later = Stamp {
        session: 2,
        ..stamp
    };
    let Some(Entered::Cut(Cut {
        run,
        classified,
        stamp: seen,
        offer,
        fresh,
    })) = read(None, Some(R7), Some(speech), false)
    else {
        panic!("presented speech is cut");
    };
    assert_eq!(
        (run, classified, seen, offer, fresh),
        (R7, true, stamp, None, 0)
    );
    assert_eq!(
        enter(cut(true), later, None, None, |_| speech, || true),
        None
    );
}

/// The next wake is the recheck, or the deadline once that is sooner; none without a drain.
/// Mutation: drop the `min` with the deadline.
#[test]
fn wake_is_the_recheck_or_the_deadline() {
    let mut p = Pair::new();
    assert_eq!(p.barge.wake(p.t0), None);
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(p.barge.wake(p.t0), Some(p.at(25)));
    assert_eq!(p.barge.wake(p.at(2990)), Some(p.at(3000)));
}

/// A pair gone while the hold waits ends it cancelled, with its drain. Mutation: delete the
/// pair's currency check.
#[test]
fn a_pair_gone_while_waiting_ends_the_hold_cancelled() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    let gone = PairRead {
        current: false,
        ..quiet()
    };
    assert_eq!(
        p.wake(&gone, p.at(25)),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldCancelled))]
    );
    assert_eq!(
        (p.sent(), p.gates.draining(1), p.barge.wake(p.at(25))),
        (vec![], None, None)
    );
}

/// A hold turned off after its stop went out gives way, but the drain keeps its run, so a later
/// question joins it with no second stop and goes on once quiet. Mutation: end the drain anyway.
#[test]
fn a_refusal_after_the_stop_keeps_the_drain_for_a_later_input() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    let off = PairRead {
        refusal: Some(Some(Text::HoldDisabled)),
        ..speaking()
    };
    assert_eq!(
        p.wake(&off, p.at(25)),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldDisabled))]
    );
    assert_eq!(p.gates.draining(1), Some(R7));
    let question = p.barge.cut(&p.gates, p.at(50), 1, None, 2, Input::Typed(2));
    assert_eq!(seen(question), []);
    assert_eq!(p.wake(&speaking(), p.at(50)), [], "no second stop");
    assert_eq!(p.wake(&quiet(), p.at(75)), [Seen::GoOn(Held::Typed(2))]);
    assert_eq!((p.sent(), p.gates.draining(1)), (vec![], None));
}

/// The stop waits for its run's state to reach the UI, and a queue that no longer holds the run
/// ends the hold failed. Mutations: end on `Interrupt::Wait`, or wait on `Gone`.
#[test]
fn the_stop_waits_for_its_run_and_ends_once_the_queue_lost_it() {
    let mut p = Pair::new();
    let _preparing = p.cut(G1, 1, p.t0);
    let unseen = PairRead {
        interrupt: Interrupt::Wait,
        ..speaking()
    };
    assert_eq!(p.wake(&unseen, p.t0), []);
    assert_eq!(p.gates.draining(1), Some(R7));
    let lost = PairRead {
        active: Ok(None),
        interrupt: Interrupt::Gone,
        ..speaking()
    };
    assert_eq!(
        p.wake(&lost, p.at(25)),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldFailed))]
    );
    assert_eq!(p.gates.draining(1), None);
}

/// A question that cut speech waits without a notice, and goes on with no `KeyDown`; an edit or
/// a refusal without a notice drops it silently. Mutations: skip `drop_typed`'s drop, or give
/// a silent refusal a notice.
#[test]
fn a_waiting_question_goes_on_without_a_key_down_or_gives_way_silently() {
    let mut p = Pair::new();
    let question = p
        .barge
        .cut(&p.gates, p.t0, 1, Some((R7, true)), 1, Input::Typed(1));
    assert_eq!((seen(question), p.barge.typed_waits()), (vec![], true));
    assert_eq!(
        p.wake(&speaking(), p.t0),
        [Seen::Stop(PRESS, SpeechStop::Run)]
    );
    assert_eq!(p.wake(&quiet(), p.at(25)), [Seen::GoOn(Held::Typed(1))]);
    assert_eq!((p.sent(), p.gates.draining(1)), (vec![], None));
    let mut p = Pair::new();
    let _waits = p
        .barge
        .cut(&p.gates, p.t0, 1, Some((R7, true)), 1, Input::Typed(1));
    assert_eq!(
        seen(p.barge.drop_typed(&p.gates)),
        [Seen::Drop(Held::Typed(1), None)]
    );
    assert_eq!((p.barge.typed_waits(), p.gates.draining(1)), (false, None));
    let mut p = Pair::new();
    let _waits = p
        .barge
        .cut(&p.gates, p.t0, 1, Some((R7, true)), 1, Input::Typed(1));
    let edited = PairRead {
        refusal: Some(None),
        ..speaking()
    };
    assert_eq!(p.wake(&edited, p.t0), [Seen::Drop(Held::Typed(1), None)]);
    assert_eq!(p.gates.draining(1), None);
}

/// A hold whose held-back `KeyDown` can't go to its own pair ends failed instead of going on.
/// Mutation: go on without the send.
#[test]
fn a_hold_whose_key_down_is_refused_ends_failed() {
    let mut p = Pair::new();
    let Input::Hold(hold) = p.hold(G1) else {
        panic!("a hold");
    };
    let elsewhere = Input::Hold(HeldHold {
        stamp: Stamp {
            session: 2,
            ..hold.stamp
        },
        ..hold
    });
    let _preparing = p
        .barge
        .cut(&p.gates, p.t0, 1, Some((R7, true)), 1, elsewhere);
    assert_eq!(
        p.wake(&quiet(), p.t0),
        [Seen::Drop(Held::Hold(G1, G1), Some(Text::HoldFailed))]
    );
    assert_eq!((p.sent(), p.gates.draining(1)), (vec![], None));
}
