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
        sent_on: None,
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
                local_default: crate::config::DefaultIntent::Unknown,
                audience: crate::coordinator::Audience::Any,
                local: Err(crate::coordinator::model_unavailable()),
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
            local_default: crate::config::DefaultIntent::Unknown,
            audience: crate::coordinator::Audience::Any,
            local: Err(crate::coordinator::model_unavailable()),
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
fn a_promoted_repeat_notes_the_task_it_stopped_after_its_ending() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(Input::Repeat {
        turn: 2,
        thread: ThreadId(1),
        event: EventId(5),
        how: RepeatHow::AskAgain,
        working: Some(working),
        sent_on: None,
    })
    .expect("the repeat is admitted");
    let effects = core
        .handle(Input::TurnStored { run: repeat_run })
        .expect("the store accepted it");
    let ending = effects
        .iter()
        .position(|effect| {
            matches!(
                effect,
                Effect::Store(StoreOp::EndRun { run, .. }) if *run == other
            )
        })
        .expect("the run's outcome is written");
    let note = effects
        .iter()
        .position(|effect| {
            matches!(
                effect,
                Effect::Store(StoreOp::NoteTaskStopped { thread, task, run })
                    if *thread == ThreadId(1) && *task == working.thread && *run == other
            )
        })
        .expect("Kumo's note follows the outcome");
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Store(StoreOp::NoteTaskStopped { .. })))
            .count(),
        1,
        "one note for the one stopped task"
    );
    assert!(ending < note, "{effects:?}");
}

/// The admitted repeat's ending and note, written through the store's own thread, leave exactly
/// one note in Kumo's chat for the task it stopped.
#[test]
fn an_admitted_repeats_note_is_persisted_once_after_the_stopped_runs_ending() {
    use rusqlite::Connection;
    use tokio::sync::mpsc;

    use crate::runtime::{Schedule, StoreThread};
    use crate::store::Store;
    use crate::test_support::{Scratch, custody};

    let mut core = Coordinator::ready_for_tests(ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    // A repeat goes from Kumo's chat, where its note of the stopped task is shown.
    core.handle(Input::Repeat {
        turn: 2,
        thread: ThreadId(1),
        event: EventId(5),
        how: RepeatHow::AskAgain,
        working: Some(working),
        sent_on: None,
    })
    .expect("the repeat is admitted");
    let effects = core
        .handle(Input::TurnStored { run: repeat_run })
        .expect("the store accepted it");

    // The store the ops land in: the stopped run is live there, as the coordinator ended it.
    let scratch = Scratch::new("repeat-note-persisted");
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("recovered");
    assert_eq!(store.main_thread().expect("main"), ThreadId(1));
    store
        .begin_turn(working.thread, Some("task"), working.run, "work")
        .expect("the task's turn");
    let (acks, _replies) = mpsc::unbounded_channel();
    let custody = custody(&store);
    let thread = StoreThread::spawn(store, custody, acks, Schedule::default()).expect("thread");
    let mut handed = Vec::new();
    for op in effects.into_iter().filter_map(|effect| match effect {
        Effect::Store(op) => Some(op),
        _ => None,
    }) {
        let what = match &op {
            StoreOp::EndRun { run, .. } if *run == other => "ending",
            StoreOp::NoteTaskStopped { .. } => "note",
            _ => continue,
        };
        handed.push(what);
        assert!(thread.send(op));
    }
    assert_eq!(handed, ["ending", "note"]);
    thread.close().blocking_recv().expect("closed");
    let conn = Connection::open(scratch.db()).expect("raw open");
    let mut notes = conn
        .prepare("SELECT thread, body FROM events WHERE kind = 'task_stopped'")
        .expect("query");
    let notes: Vec<(i64, String)> = notes
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("notes");
    let expected = format!(r#"{{"thread":{},"run":{}}}"#, working.thread.0, other.0);
    assert_eq!(
        notes,
        [(i64::try_from(ThreadId(1).0).expect("id"), expected)]
    );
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

/// The note belongs to the stopped run's ending, so it is queued with that outcome even when the
/// repeat never promotes.
/// Mutation: queue the note in `promote_repeat` instead of `settle`.
#[test]
fn a_stop_while_the_repeat_waits_is_noted_with_its_ending() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    let effects = core
        .handle(Input::Stop {
            run: other,
            revealed: Vec::new(),
        })
        .expect("the live run is stopped");
    let ending = effects
        .iter()
        .position(
            |effect| matches!(effect, Effect::Store(StoreOp::EndRun { run, .. }) if *run == other),
        )
        .expect("its outcome is written");
    let note = effects
        .iter()
        .position(|effect| {
            matches!(
                effect,
                Effect::Store(StoreOp::NoteTaskStopped { thread, task, run })
                    if *thread == T && *task == working.thread && *run == other
            )
        })
        .expect("the note goes with the ending, before any promotion");
    assert!(ending < note, "{effects:?}");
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
    assert_eq!(core.ending_runs(), 0, "and no ending either");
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

/// The Kumo to task case: a repeat sent to a task while Kumo's own run is live is admitted
/// behind it, and the typed turn after it is refused by the repeat gate alone.
#[test]
fn admitting_a_repeat_leaves_the_live_run_current_and_a_refused_turn_changes_nothing() {
    let main = ThreadId(1);
    let mut core = Coordinator::ready_for_tests(main, T, R, Vec::new());
    core.handle(Input::Turn {
        turn: 1,
        thread: Some(main),
        text: "kumo".into(),
    })
    .expect("a turn starts");
    let other = core.current_run().expect("a live run");
    let before = core.owner_generation();
    core.handle(Input::Repeat {
        turn: 2,
        thread: T,
        event: EventId(5),
        how: RepeatHow::AskAgain,
        working: None,
        sent_on: None,
    })
    .expect("the repeat is admitted");
    assert_ne!(core.owner_generation(), before, "the owner changed");
    assert_eq!(core.current_run(), Some(other), "but not the live run");
    assert!(core.owner_admitting(), "the repeat is admitting");
    let admitted = core.owner_generation();
    // Only the repeat gate refuses this typed turn: Kumo's run needs no replacement consent.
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
    assert_eq!(core.current_run(), Some(other), "still unchanged");
    assert_eq!(
        core.owner_generation(),
        admitted,
        "a refused turn is no owner change"
    );
    assert!(core.owner_admitting(), "the refused turn left the repeat");
}

#[test]
fn a_failed_delete_still_settles_the_doomed_repeats_row() {
    let mut core = Coordinator::ready_for_tests(ThreadId(1), T, R, Vec::new());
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
            Effect::Store(StoreOp::EndRun {
                run,
                end: RunEnd::Interrupted(Interruption::Deleted),
                ..
            }) if *run == repeat_run
        )),
        "the row keeps an outcome: {effects:?}"
    );
    core.handle(Input::Deleted {
        thread: T,
        outcome: Deleted::NotHidden,
        last_run: None,
    })
    .expect("the delete failed");
    core.handle(Input::RunStored { run: repeat_run })
        .expect("its outcome is stored even though the thread stayed");
    assert_eq!(core.current_run(), Some(other), "the live run is untouched");
}

#[test]
fn a_deleted_repeat_never_fences_a_live_runs_pending_done() {
    let mut core = Coordinator::ready_for_tests(ThreadId(1), T, R, Vec::new());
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
    // The live run finishes while the delete is in flight: its Done queues behind it.
    core.handle(Input::Stop {
        run: other,
        revealed: Vec::new(),
    })
    .expect("the live run is stopped");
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
        "the fence stops below the run whose Done is pending: {last:?} against {other:?}"
    );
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
        sent_on: None,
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

#[test]
fn a_delete_never_fences_below_a_run_it_already_named() {
    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    let repeat_run = RunId(other.0 + 1);
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(Input::TurnStored { run: repeat_run })
        .expect("the repeat is promoted and named");
    assert_eq!(core.current_run(), Some(repeat_run));
    core.handle(Input::Delete {
        thread: T,
        after_turns: 0,
        resend: false,
    })
    .expect("the delete is sent");
    // The named repeat ends, and its ending is stored and released before the delete's own
    // answer arrives.
    core.handle(Input::RunStored { run: repeat_run })
        .expect("the named run is stored");
    let effects = core
        .handle(Input::Deleted {
            thread: T,
            outcome: Deleted::Removed,
            last_run: Some(RunId(9)),
        })
        .expect("the thread is removed");
    let last = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Control(ControlToShell::ThreadDeleted { last_run, .. }) => *last_run,
            _ => None,
        })
        .expect("the delete is answered");
    assert!(
        last >= repeat_run,
        "the fence keeps the run the delete already named: {last:?} against {repeat_run:?}"
    );
}

/// A repeat admitted under A keeps A's identity when B replaces it under the same tag before
/// promotion: the promoted run's arrival is A's, so its engine refuses B. Mutation: drop
/// `arrived.set_local(repeat.local)` and the run picks up B's identity.
#[test]
fn a_repeat_keeps_the_identity_it_arrived_under() {
    use kumochi_protocol::message::{
        ConnectionKind, Effort, EffortSet, ModelInfo, ModelName, ModelSlug,
    };

    use crate::connections::local::endpoint::LoopbackEndpoint;
    use crate::context::ConnectionTag;
    use crate::coordinator::{Availability, LocalArrival, Ready};

    let mut core =
        Coordinator::ready_for_tests(kumochi_protocol::message::ThreadId(1), T, R, Vec::new());
    let server = ModelSlug::new("local-model").expect("slug");
    let ready = || {
        Input::Engines(
            ConnectionKind::LocalChat,
            Availability::Ready(Ready {
                connection: ConnectionTag(5),
                models: vec![ModelInfo {
                    slug: server.clone(),
                    display_name: ModelName::new("local model").expect("name"),
                    supported_efforts: EffortSet::new([Effort::Low]),
                }],
                trusted_draw: false,
                images: Some(Vec::new()),
            }),
        )
    };
    let arrival = |endpoint: &str| LocalArrival {
        tag: 5,
        endpoint: LoopbackEndpoint::for_tests(endpoint),
        model: kumochi_protocol::message::LocalModelId::new("local-model").expect("id"),
        screen: false,
        served: Some(crate::coordinator::Served::plain("local-model")),
    };
    let a = arrival("127.0.0.1:1");
    core.handle(ready()).expect("A is ready");
    core.set_local_arrival(Some(a.clone()));
    // A live run keeps the repeat waiting in the owner until its begin is answered.
    let other = other_run(&mut core);
    core.handle(Input::TurnStored { run: other })
        .expect("the other turn is stored");
    let working = core.working_task().expect("another thread works");
    core.handle(repeat_turn(2, Some(working)))
        .expect("the repeat is admitted");
    core.handle(ready()).expect("B replaces A");
    core.set_local_arrival(Some(arrival("127.0.0.1:2")));
    core.handle(Input::TurnStored {
        run: RunId(other.0 + 1),
    })
    .expect("promoted");
    let live = core.current.live().expect("the repeat is live");
    assert_eq!(
        live.arrived.local(),
        Some(a),
        "the run kept the identity it arrived under, so its engine refuses B"
    );
}
