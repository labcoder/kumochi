use std::time::Instant;

use kumochi_protocol::message::{
    ControlToBrain, GestureId, HoldFailure, HoldStatus, Incarnation, Phase, RunId, ThreadId,
    WorkingTask,
};

use super::{Ctx, Facts, Owner, Step, Steps};
use crate::custody::Enqueued;
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::presence::wanted::Ending;
use crate::runs::{Applied, HoldState, Runs};
use crate::strings::Text;
use crate::voice::gates::Gates;
use crate::voice::{Source, Stamp, State};

/// The brain hears nothing, or the speech input isn't ready: the hold ends with that sentence,
/// which reads as a failure. Mutation: give one of the four texts the Dropped ending.
#[test]
fn the_brain_s_empty_and_not_loaded_holds_end_failed() {
    const G1: GestureId = GestureId(1);
    let not_loaded = HoldStatus::Failed(HoldFailure::NotLoaded);
    for (status, speech, text) in [
        (HoldStatus::Empty, Text::VoiceReady, Text::HoldEmpty),
        (not_loaded, Text::VoiceNotInstalled, Text::VoiceNotInstalled),
        (not_loaded, Text::VoiceUnloaded, Text::VoiceUnloaded),
        (
            not_loaded,
            Text::VoiceStatusUnknown,
            Text::VoiceStatusUnknown,
        ),
    ] {
        let (link, _data) = LinkHandle::recording();
        let session = Session::detached(1, Incarnation(1));
        let stamp = Stamp {
            target: (None, 0),
            session: 1,
            choice: link.choice_revision(),
        };
        let mut state = State::default();
        let token = CollectionGate::default().arm(G1).expect("armed");
        state.begin(token, stamp, session.clone(), false, None, false);
        let (gates, mut runs) = (Gates::default(), Runs::default());
        let mut owner = Owner {
            state: &mut state,
            gates: &gates,
        };
        let cx = Ctx {
            link: &link,
            session: Some(&session),
            runs: &mut runs,
        };
        let _steps = owner.status(cx, 1, G1, status, || speech, Instant::now());
        assert_eq!((state.pending.is_none(), state.status), (true, Some(text)));
        assert_eq!(super::ending(text), Some(Ending::Failed), "{text:?}");
    }
}

/// The longest call: a recognition that ends the pending hold it replaces, then waits on the
/// panels; its ticket then begins. Mutation: `STEPS = 3` overflows it.
#[test]
fn a_recognition_that_replaces_a_pending_hold_fits_its_steps_in_order() {
    let (mut link, _data) = LinkHandle::recording();
    let _controls = link.record_controls();
    let session = Session::detached(1, Incarnation(1));
    let mut runs = Runs::default();
    runs.met(session.incarnation());
    runs.connected(session.generation());
    runs.settings(ThreadId(1));
    runs.apply_scenes(&[]).expect("valid");
    let stamp = Stamp {
        target: (runs.thread(), runs.revision()),
        session: 1,
        choice: link.choice_revision(),
    };
    let mut state = State::default();
    let earlier = CollectionGate::default().arm(GestureId(1)).expect("armed");
    state.begin(earlier, stamp, session.clone(), false, None, false);
    let gates = Gates::default();
    gates.follow(true);
    gates.warm(link.output(), GestureId(2), 1, stamp.choice);
    gates.recognized(GestureId(2), true);
    link.track_input(GestureId(2));
    let mut owner = Owner {
        state: &mut state,
        gates: &gates,
    };
    let steps = owner.recognized(
        Ctx {
            link: &link,
            session: Some(&session),
            runs: &mut runs,
        },
        Facts {
            hold_to_talk: None,
            view: true,
            show_pending: false,
            warns: false,
        },
        GestureId(2),
        CollectionGate::default().arm(GestureId(2)),
        stamp,
        0,
        None,
    );
    let Ok(
        [
            Step::StopLine,
            Step::MarksDropped(GestureId(1)),
            Step::Cancelled(GestureId(1), 1, Enqueued::Covered),
            Step::Notice {
                release: true,
                text: Text::HoldCancelled,
            },
            Step::TurnEnded(None),
            Step::Dismiss(ticket),
        ],
    ) = <[Step; 6]>::try_from(steps.into_iter().collect::<Vec<_>>())
    else {
        panic!("the replaced hold's end, then the panels");
    };
    assert_eq!(ticket.gesture, GestureId(2));
    let cx = Ctx {
        link: &link,
        session: Some(&session),
        runs: &mut runs,
    };
    let Ok([Step::Begin(ticket)]) = <[Step; 1]>::try_from(
        owner
            .dismissed(&cx, ticket, true, Instant::now(), || true)
            .into_iter()
            .collect::<Vec<_>>(),
    ) else {
        panic!("an admitted hold begins");
    };
    let steps = owner.begin(cx, ticket, None, crate::runs::ScreenTarget::Unsettled);
    assert!(matches!(
        steps.into_iter().collect::<Vec<_>>().as_slice(),
        [
            Step::MarksChanged,
            Step::TurnBegan,
            Step::Notice {
                release: false,
                text: Text::HoldPreparing,
            },
        ]
    ));
}

/// A hold while another task works: a host with the peek's warning starts the warned hold that
/// names that task; one without refuses it with the notice. Mutations: drop the `warns` filter,
/// or begin the ticket as an unwarned hold.
#[test]
fn only_a_warning_host_starts_the_hold_that_stops_the_working_task() {
    const G: GestureId = GestureId(2);
    let working = WorkingTask {
        thread: ThreadId(2),
        run: RunId(7),
    };
    for warns in [false, true] {
        let (mut link, _data) = LinkHandle::recording();
        let controls = link.record_controls();
        let session = Session::detached(1, Incarnation(1));
        let mut runs = Runs::default();
        runs.met(session.incarnation());
        runs.connected(session.generation());
        runs.settings(ThreadId(1));
        runs.apply_scenes(&[]).expect("valid");
        runs.apply_state(working.run, working.thread, Phase::Thinking, None);
        let stamp = Stamp {
            target: (runs.thread(), runs.revision()),
            session: 1,
            choice: link.choice_revision(),
        };
        let mut state = State::default();
        let gates = Gates::default();
        gates.follow(true);
        gates.warm(link.output(), G, 1, stamp.choice);
        gates.recognized(G, true);
        link.track_input(G);
        let mut owner = Owner {
            state: &mut state,
            gates: &gates,
        };
        let facts = Facts {
            hold_to_talk: None,
            view: true,
            show_pending: false,
            warns,
        };
        let cx = Ctx {
            link: &link,
            session: Some(&session),
            runs: &mut runs,
        };
        let steps: Vec<_> = owner
            .recognized(
                cx,
                facts,
                G,
                CollectionGate::default().arm(G),
                stamp,
                0,
                None,
            )
            .into_iter()
            .collect();
        if !warns {
            assert!(matches!(
                steps.as_slice(),
                [Step::Notice {
                    text: Text::AnotherTaskWorking,
                    ..
                }]
            ));
            assert_eq!(runs.hold_replacement(), None);
            continue;
        }
        let Ok([Step::Dismiss(ticket)]) = <[Step; 1]>::try_from(steps) else {
            panic!("a warned hold waits on the panels");
        };
        let cx = Ctx {
            link: &link,
            session: Some(&session),
            runs: &mut runs,
        };
        let Ok([Step::Begin(ticket)]) = <[Step; 1]>::try_from(
            owner
                .dismissed(&cx, ticket, true, Instant::now(), || true)
                .into_iter()
                .collect::<Vec<_>>(),
        ) else {
            panic!("an admitted hold begins");
        };
        let _steps = owner.begin(cx, ticket, None, crate::runs::ScreenTarget::Unsettled);
        assert_eq!(runs.hold_replacement(), Some(working));
        let sent: Vec<_> = std::iter::from_fn(|| controls.try_recv().ok()).collect();
        assert!(sent.contains(&ControlToBrain::TaskHoldRecognized {
            gesture: G,
            thread: Some(ThreadId(1)),
            selection: runs.revision(),
            working,
            screen: None,
        }));
    }
}

/// A stamp is current only under the choice it saw. Mutation: compare the stamp's own choice in
/// `Ctx::current`.
#[test]
fn a_stamp_from_another_choice_is_not_current() {
    let (link, _data) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let mut runs = Runs::default();
    let cx = Ctx {
        link: &link,
        session: Some(&session),
        runs: &mut runs,
    };
    let seen = Stamp {
        target: (None, 0),
        session: 1,
        choice: link.choice_revision(),
    };
    assert!(cx.current(seen));
    assert!(!cx.current(Stamp {
        choice: seen.choice + 1,
        ..seen
    }));
}

type Path = fn(&mut Owner<'_>, &mut Ctx<'_>) -> Vec<Step>;

fn run(owner: &mut Owner<'_>, cx: &mut Ctx<'_>, hold: HoldState) -> Vec<Step> {
    let applied = Applied {
        hold: Some(hold),
        ..Applied::default()
    };
    let steps = owner.run(cx, RunId(1), ThreadId(1), Phase::Answering, &applied);
    steps.into_iter().collect()
}

/// Every path that clears a waiting hold ends its turn exactly once. Session loss ends it
/// through `end`, the one push it reaches. Mutation: skip `TurnEnded` in `end`.
#[test]
fn every_path_that_clears_the_pending_hold_ends_its_turn_once() {
    const G1: GestureId = GestureId(1);
    let rows: [(&str, bool, Path); 9] = [
        ("end", false, |owner, cx| {
            let mut steps = Steps::default();
            owner.end(cx, Text::HoldFailed, None, &mut steps);
            steps.into_iter().collect()
        }),
        ("cancel", false, |owner, cx| {
            owner.cancel(cx).0.into_iter().collect()
        }),
        ("gesture cancel", false, |owner, cx| {
            let mut steps = Steps::default();
            assert!(owner.cancel_gesture(cx, G1, &mut steps));
            steps.into_iter().collect()
        }),
        ("revoked", false, |owner, cx| {
            let (_, steps) = owner.revoked(cx, G1).expect("the pending hold's press");
            steps.into_iter().collect()
        }),
        ("quit", false, |owner, cx| {
            owner.quit(cx, || {}).into_iter().collect()
        }),
        ("session loss", false, |owner, cx| {
            let lost = owner.lose(cx, |_| false).into_iter();
            lost.chain(owner.cancel(cx).0).collect()
        }),
        ("run refused", false, |owner, cx| {
            run(owner, cx, HoldState::Refused(G1))
        }),
        ("run before stop", false, |owner, cx| {
            run(owner, cx, HoldState::Adopted(G1))
        }),
        ("run answered", true, |owner, cx| {
            run(owner, cx, HoldState::Ended(G1))
        }),
    ];
    for (name, sent, path) in rows {
        let (link, _data) = LinkHandle::recording();
        let session = Session::detached(1, Incarnation(1));
        let stamp = Stamp {
            target: (None, 0),
            session: 1,
            choice: link.choice_revision(),
        };
        let mut state = State::default();
        let token = CollectionGate::default().arm(G1).expect("armed");
        state.begin(token, stamp, session.clone(), false, None, false);
        if sent {
            state
                .pending
                .as_mut()
                .expect("begun")
                .set_source(Source::Sent);
        }
        let (gates, mut runs) = (Gates::default(), Runs::default());
        let mut owner = Owner {
            state: &mut state,
            gates: &gates,
        };
        let mut cx = Ctx {
            link: &link,
            session: Some(&session),
            runs: &mut runs,
        };
        let steps = path(&mut owner, &mut cx);
        let ended: Vec<_> = steps
            .iter()
            .filter_map(|step| match step {
                Step::TurnEnded(answered) => Some(*answered),
                _ => None,
            })
            .collect();
        // Only the run that took the hold over is named, as the one whose speech may follow.
        let answered = (name == "run answered").then_some(RunId(1));
        assert_eq!(
            (name, ended, state.pending.is_none()),
            (name, vec![answered], true)
        );
        let also = match name {
            "run before stop" => steps.iter().any(|step| matches!(step, Step::EndSession(_))),
            "run answered" => steps.iter().any(|step| matches!(step, Step::Dock)),
            _ => true,
        };
        assert!(also, "{name}'s own step");
    }
}

/// An answered hold's peek waits only on speech its run has bound and was announced or may still
/// be: a reply that showed before any speech was announced, stopped speech, a run that ended or a
/// gone pair end it, `Spoken` only once done with all of it heard. Mutations: wait on a reply
/// that announced no speech; linger `Spoken` without reading `heard`; wait past `Failed`.
#[test]
fn an_answered_hold_waits_only_on_speech_its_run_may_still_play() {
    use crate::speaker::Frontier;
    use kumochi_protocol::message::SegmentId;
    let playing = Frontier {
        run: RunId(2),
        started: Some(SegmentId(0)),
        finished: None,
        silent: false,
        heard: false,
        unspoken: [0; crate::speaker::SEGMENT_WORDS],
    };
    let stopped = Frontier {
        silent: true,
        ..playing
    };
    let heard = Frontier {
        heard: true,
        ..stopped
    };
    let (done, failed) = (Some(Phase::Done), Some(Phase::Failed));
    let dropped = Some(Ending::Dropped);
    for (name, level, speaks, ended, want) in [
        ("announced, playing", Some(playing), Some(true), None, None),
        ("not shown yet", Some(playing), None, None, None),
        ("all heard, not done", Some(heard), Some(true), None, None),
        (
            "shown unannounced",
            Some(playing),
            Some(false),
            None,
            dropped,
        ),
        ("stopped", Some(stopped), Some(true), None, dropped),
        ("pair gone", None, Some(true), None, dropped),
        (
            "done, all heard",
            Some(heard),
            Some(true),
            done,
            Some(Ending::Spoken),
        ),
        (
            "done, not all heard",
            Some(playing),
            Some(true),
            done,
            dropped,
        ),
        (
            "failed, all heard",
            Some(heard),
            Some(true),
            failed,
            dropped,
        ),
        (
            "interrupted",
            Some(playing),
            Some(true),
            Some(Phase::Interrupted),
            dropped,
        ),
    ] {
        assert_eq!(
            (name, super::answered_ending(level, speaks, ended)),
            (name, want)
        );
    }
}
