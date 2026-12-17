//! A stored message sent again (docs/development/runs.md, "Repeating a message"): admitted as a
//! typed turn, with its words left to the store.

use kumochi_protocol::message::{
    ClearChatOutcome, ControlToShell, Deleted, ErrorKey, EventId, Phase, RepeatHow, RunId,
    RunOrigin, ThreadId, UserError, WorkingTask,
};

use super::{R, T, WALL_CLOCK, state};
use crate::coordinator::{ClearMainKey, Coordinator, Effect, Input, StoreOp};
use crate::store::{Interruption, RunEnd};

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
            reason: None,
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
            reason: None,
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

#[test]
fn a_repeat_behind_a_live_run_writes_its_begin_first_and_leaves_the_run_current() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    assert_eq!(
        core.handle(repeat_turn(2, Some(working))),
        Ok(vec![Effect::Store(StoreOp::BeginRepeat {
            thread: T,
            run: repeat_run,
            repeats: (EventId(5), RepeatHow::AskAgain),
            local_default: crate::config::DefaultIntent::Other,
            local: None,
            replaced: None,
        })]),
        "the begin is written while the other run keeps running"
    );
    assert_eq!(
        core.current_run(),
        Some(other),
        "the other run is untouched"
    );
}

#[test]
fn the_store_accepting_the_repeat_ends_the_live_run_before_it_names_the_repeat() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    let effects = core
        .handle(Input::TurnStored { run: repeat_run })
        .expect("the store accepted it");
    let ended = effects
        .iter()
        .position(|effect| {
            matches!(
                effect,
                Effect::Control(ControlToShell::RunState {
                    run,
                    phase: Phase::Interrupted,
                    ..
                }) if *run == other
            )
        })
        .expect("the live run ended");
    let named = effects
        .iter()
        .position(|effect| {
            matches!(
                effect,
                Effect::Control(ControlToShell::RunState {
                    run,
                    phase: Phase::Thinking,
                    origin: Some(RunOrigin::Typed { turn: 2 }),
                    ..
                }) if *run == repeat_run
            )
        })
        .expect("the repeat is named");
    assert!(ended < named, "{effects:?}");
    assert_eq!(core.current_run(), Some(repeat_run));
}

#[test]
fn a_refused_repeat_is_answered_with_its_turn_and_reason_and_leaves_the_live_run_current() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    let reason: UserError = ErrorKey::NotRepeatable.into();
    assert_eq!(
        core.handle(Input::TurnRefused {
            run: repeat_run,
            reason: reason.clone(),
        }),
        Ok(vec![Effect::Control(ControlToShell::TurnRefused {
            turn: 2,
            thread: Some(T),
            reason: Some(reason),
        })]),
        "the shell hears about the turn it sent, never a run it wasn't told about"
    );
    assert_eq!(core.current_run(), Some(other), "the live run is untouched");
    assert!(!core.owner_admitting(), "the repeat is gone");
}

#[test]
fn a_stopped_live_run_still_lets_the_admitted_repeat_start() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(Input::Stop {
        run: other,
        revealed: Vec::new(),
    })
    .expect("the live run is stopped");
    core.handle(Input::TurnStored { run: repeat_run })
        .expect("the store accepted it");
    assert_eq!(core.current_run(), Some(repeat_run));
}

const ERASE: crate::coordinator::EraseKey = crate::coordinator::EraseKey {
    epoch: 1,
    request: 3,
    models: crate::erase::Models::Keep,
};

#[test]
fn an_erase_is_refused_while_a_repeat_waits_for_the_store() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(Input::Stop {
        run: other,
        revealed: Vec::new(),
    })
    .expect("the live run is stopped");
    core.handle(Input::RunStored { run: other })
        .expect("its ending is stored");
    assert_eq!(core.current_run(), None, "only the repeat is left");
    assert!(!core.fence_erase(ERASE), "a repeat waiting for the store");
}

#[test]
fn a_delete_of_the_repeats_thread_answers_its_stored_begin_and_never_builds_it() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(Input::Delete {
        thread: T,
        after_turns: 0,
        resend: false,
    })
    .expect("the delete is sent");
    let effects = core
        .handle(Input::TurnStored { run: repeat_run })
        .expect("the store accepted the begin");
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Control(ControlToShell::TurnRefused {
                turn: 2,
                thread: Some(thread),
                ..
            }) if *thread == T
        )),
        "{effects:?}"
    );
    assert_eq!(core.current_run(), Some(other), "the live run is untouched");
}

#[test]
fn a_typed_turn_is_refused_while_a_repeat_admits() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    let working = core.working_task().expect("another thread works");
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    assert_eq!(
        core.handle(Input::Turn {
            turn: 3,
            thread: Some(T),
            text: "typed".into(),
        }),
        Ok(vec![Effect::Control(ControlToShell::TurnRefused {
            turn: 3,
            thread: Some(T),
            reason: None,
        })]),
    );
    assert_eq!(core.current_run(), Some(other));
}

#[test]
fn clearing_the_main_chat_is_busy_while_a_repeat_admits_there() {
    let main = ThreadId(1);
    let mut core = Coordinator::ready_for_tests(main, T, R, Vec::new());
    other_run(&mut core);
    let working = core.working_task().expect("another thread works");
    core.handle(Input::Repeat {
        turn: 2,
        thread: main,
        event: EventId(5),
        how: RepeatHow::AskAgain,
        working: Some(working),
    })
    .expect("the repeat is admitted");
    let key = ClearMainKey {
        epoch: 1,
        request: 4,
    };
    assert_eq!(
        core.clear_main(key, 0),
        [Effect::Control(ControlToShell::MainChatCleared {
            request: key.request,
            thread: main,
            outcome: ClearChatOutcome::Busy,
        })],
        "the repeat would be promoted into the cleared chat"
    );
}

#[test]
fn a_deleted_thread_holding_the_last_unwritten_ending_still_promotes_the_repeat() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    let other_thread = core.working_task().expect("another thread works").thread;
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(Input::Delete {
        thread: other_thread,
        after_turns: 0,
        resend: false,
    })
    .expect("the delete is sent");
    core.handle(Input::TurnStored { run: repeat_run })
        .expect("the store accepted the begin");
    assert_eq!(
        core.current_run(),
        None,
        "the stopped run's outcome is unwritten"
    );
    core.handle(Input::Deleted {
        thread: other_thread,
        outcome: Deleted::Hidden,
        last_run: Some(other),
    })
    .expect("the thread is hidden");
    assert_eq!(
        core.current_run(),
        Some(repeat_run),
        "the repeat starts once nothing blocks it, even when the blocker was dropped"
    );
}

#[test]
fn a_shell_loss_after_the_repeat_s_begin_was_sent_keeps_its_turn_ending() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(Input::ShellLost).expect("the shell is lost");
    let effects = core
        .handle(Input::TurnStored { run: repeat_run })
        .expect("the store answered the begin later");
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Store(StoreOp::EndRun {
                run,
                end: RunEnd::Interrupted(Interruption::ShellLost),
                ..
            }) if *run == repeat_run
        )),
        "{effects:?}"
    );
}

#[test]
fn a_deleted_repeats_thread_never_fences_the_live_run_it_did_not_name() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(Input::Delete {
        thread: T,
        after_turns: 0,
        resend: false,
    })
    .expect("the delete is sent");
    core.handle(Input::TurnStored { run: repeat_run })
        .expect("the store accepted the begin");
    let effects = core
        .handle(Input::Deleted {
            thread: T,
            outcome: Deleted::Hidden,
            last_run: Some(repeat_run),
        })
        .expect("the thread is hidden");
    let last = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Control(ControlToShell::ThreadDeleted { last_run, .. }) => *last_run,
            _ => None,
        })
        .expect("the delete is answered");
    assert!(
        last < other,
        "the fence stops below the live run: {last:?} against {other:?}"
    );
    assert_eq!(core.current_run(), Some(other), "the live run is untouched");
}
