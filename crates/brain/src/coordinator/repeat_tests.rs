//! A stored message sent again (docs/development/runs.md, "Repeating a message"): admitted as a
//! typed turn, with its words left to the store.

use kumochi_protocol::message::{
    ControlToShell, EventId, Phase, RepeatHow, RunId, RunOrigin, WorkingTask,
};

use super::{R, T, WALL_CLOCK, state};
use crate::coordinator::{Coordinator, Effect, Input, StoreOp};

fn repeat(working: Option<WorkingTask>) -> Input {
    repeat_turn(1, working)
}

fn repeat_turn(turn: u32, working: Option<WorkingTask>) -> Input {
    Input::Repeat {
        turn,
        thread: T,
        event: EventId(5),
        how: RepeatHow::AskAgain,
        working,
    }
}

#[test]
fn a_repeat_starts_a_run_whose_turn_the_store_writes_from_the_event() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let run = RunId(R.0 + 1);
    let mut thinking = state(run, T, Phase::Thinking);
    if let Effect::Control(ControlToShell::RunState { origin, .. }) = &mut thinking {
        *origin = Some(RunOrigin::Typed { turn: 1 });
    }
    assert_eq!(
        core.handle(repeat(None)),
        Ok(vec![
            Effect::Store(StoreOp::BeginRepeat {
                thread: T,
                run,
                repeats: (EventId(5), RepeatHow::AskAgain),
                local_default: crate::config::DefaultIntent::Other,
                local: None,
                replaced: None,
            }),
            thinking,
            Effect::ArmDeadline {
                run,
                after: WALL_CLOCK,
            },
        ])
    );
}

#[test]
fn a_second_repeat_in_the_thread_is_refused_and_leaves_the_answering_one_alone() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let run = RunId(R.0 + 1);
    let first = core.handle(repeat(None)).expect("first");
    assert!(
        matches!(first[..], [Effect::Store(StoreOp::BeginRepeat { run: begun, .. }), _, _] if begun == run),
        "{first:?}"
    );
    assert_eq!(
        core.handle(repeat_turn(2, None)),
        Ok(vec![Effect::Control(ControlToShell::TurnRefused {
            turn: 2,
            thread: Some(T),
        })])
    );
}

#[test]
fn a_repeat_claiming_a_task_it_cant_replace_is_refused_before_it_gets_a_run() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let working = WorkingTask { thread: T, run: R };
    assert_eq!(
        core.handle(repeat(Some(working))),
        Ok(vec![Effect::Control(ControlToShell::TurnRefused {
            turn: 1,
            thread: Some(T),
        })])
    );
}

/// The run another thread is answering, started on a fresh thread.
fn other_run(core: &mut Coordinator) -> RunId {
    let effects = core
        .handle(Input::Turn {
            turn: core.turns_read + 1,
            thread: None,
            text: "another".into(),
        })
        .expect("a turn starts");
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Control(ControlToShell::RunState {
                run,
                phase: Phase::Thinking,
                ..
            }) => Some(*run),
            _ => None,
        })
        .expect("the turn named its run")
}

/// The repeat's run and the write it queued, from the turn's effects.
fn repeat_run(effects: &[Effect]) -> RunId {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Store(StoreOp::BeginRepeat { run, replaced, .. }) => {
                assert_eq!(
                    *replaced, None,
                    "the store ends nothing before it admits the repeat"
                );
                Some(*run)
            }
            _ => None,
        })
        .expect("the repeat's turn is written")
}

#[test]
fn a_repeat_the_store_refuses_ends_no_other_threads_run() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    let working = core.working_task().expect("another thread works");
    let effects = core
        .handle(repeat_turn(2, Some(working)))
        .expect("admitted");
    let run = repeat_run(&effects);
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::Control(ControlToShell::RunState { run, .. }) if *run == other
        )),
        "the other run stays current until the store admits the repeat: {effects:?}"
    );
    assert_eq!(core.current_run(), Some(other));

    let reason: kumochi_protocol::message::UserError =
        kumochi_protocol::message::ErrorKey::NotRepeatable.into();
    assert_eq!(
        core.handle(Input::TurnRefused { run, reason }),
        Ok(vec![Effect::Control(ControlToShell::TurnRefused {
            turn: 2,
            thread: Some(T),
        })])
    );
    assert_eq!(
        core.current_run(),
        Some(other),
        "the refused repeat stopped nothing"
    );
    assert!(
        core.pending.is_none(),
        "nothing waits for the store after it"
    );
}

#[test]
fn a_repeat_admitted_by_the_store_ends_the_other_run_then_starts() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    let working = core.working_task().expect("another thread works");
    let effects = core
        .handle(repeat_turn(2, Some(working)))
        .expect("admitted");
    let run = repeat_run(&effects);
    assert_eq!(
        core.current_run(),
        Some(other),
        "nothing ends before the store answers"
    );

    let effects = core.handle(Input::TurnStored { run }).expect("stored");
    assert_eq!(
        &effects[..4],
        &[
            Effect::Revoke { run: other },
            Effect::Control(ControlToShell::RunState {
                run: other,
                thread: working.thread,
                phase: Phase::Interrupted,
                error: None,
                origin: None,
            }),
            Effect::Data(kumochi_protocol::message::DataToShell::RunEnd { run: other }),
            Effect::Control(ControlToShell::RunState {
                run,
                thread: T,
                phase: Phase::Thinking,
                error: None,
                origin: Some(RunOrigin::Typed { turn: 2 }),
            }),
        ],
        "the replaced run ends before the repeat is named: {effects:?}"
    );
    assert!(effects.contains(&Effect::ArmDeadline {
        run,
        after: WALL_CLOCK,
    }));
    assert_eq!(core.current_run(), Some(run));
}
