use kumochi_protocol::message::{GestureId, ModelName, ScreenChoice, ScreenClass};

use super::*;
use crate::strings::Text;

#[path = "runs/offer_tests.rs"]
mod offer_tests;

fn ready() -> Runs {
    let mut runs = Runs::default();
    runs.met(Incarnation(1));
    runs.connected(1);
    runs.settings(ThreadId(1));
    runs
}

#[test]
fn only_a_warned_hold_can_name_the_working_task_and_a_stale_warning_spends_the_gesture() {
    let mut runs = ready();
    let working = WorkingTask {
        thread: ThreadId(2),
        run: RunId(7),
    };
    runs.apply_state(working.run, working.thread, Phase::Thinking, None);
    assert_eq!(runs.hold_warning(), Some(working));
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy),
    );
    let current = WorkingTask {
        run: RunId(8),
        ..working
    };
    runs.apply_state(current.run, current.thread, Phase::Thinking, None);
    for warning in [working, current] {
        assert_eq!(
            runs.begin_warned_screen_hold(GestureId(2), 0, ScreenTarget::Unsettled, None, warning),
            Err(Refused::Busy),
        );
    }
    assert_eq!(
        runs.begin_warned_screen_hold(GestureId(3), 0, ScreenTarget::Unsettled, None, current),
        Ok(ControlToBrain::TaskHoldRecognized {
            gesture: GestureId(3),
            thread: Some(ThreadId(1)),
            selection: 1,
            working: current,
            screen: None,
        }),
    );
    assert_eq!(runs.hold_replacement(), Some(current));
    runs.cancel_hold();
    assert_eq!(runs.hold_replacement(), None);
    assert_eq!(runs.stoppable(), Some(RunId(8)));
}

/// A warned hold's run, once the brain names it, records that the hold stopped the working task
/// for Kumo's chat; a cancelled one records nothing. Mutation: skip the record on adoption.
#[test]
fn an_adopted_warned_hold_records_the_task_it_stopped() {
    let mut runs = ready();
    let working = WorkingTask {
        thread: ThreadId(2),
        run: RunId(7),
    };
    runs.apply_state(working.run, working.thread, Phase::Thinking, None);
    runs.begin_warned_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None, working)
        .expect("warned");
    runs.cancel_hold();
    assert!(runs.take_hold_cancel().is_some());
    assert_eq!(runs.stopped_by(working.run), None);
    runs.begin_warned_screen_hold(GestureId(2), 0, ScreenTarget::Unsettled, None, working)
        .expect("warned");
    assert_eq!(
        runs.stopped_by(working.run),
        None,
        "recognition stops nothing"
    );
    state(&mut runs, 8, 1, 2, Phase::Thinking);
    assert_eq!(runs.stopped_by(working.run), Some(Target::Kumo));
}

#[test]
fn owned_stop_registration_is_released_without_allocating_on_duplicate_or_raw_end() {
    let mut runs = ready();
    state(&mut runs, 7, 1, 1, Phase::Thinking);
    let tail = RunTail {
        run: RunId(7),
        thread: ThreadId(1),
        control_closed: false,
        data_ended: false,
    };
    let (stop, counts, bytes) = crate::allocation::usage(|| runs.stop_owned(tail));
    assert_eq!(
        stop,
        Some(ControlToBrain::Stop {
            run: RunId(7),
            revealed: Vec::new()
        })
    );
    assert_eq!(counts, [1, 0]);
    assert!(bytes[0] > 0);
    assert_eq!(bytes[1], 0);
    let (stop, duplicate_counts, duplicate_bytes) =
        crate::allocation::usage(|| runs.stop_owned(tail));
    assert_eq!(stop, None);
    assert_eq!((duplicate_counts, duplicate_bytes), ([0, 0], [0, 0]));
    let (credit, raw_counts, raw_bytes) =
        crate::allocation::usage(|| runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4));
    assert_eq!(credit, 4);
    assert_eq!((raw_counts, raw_bytes), ([0, 0], [0, 0]));
    let ((applied, notice), released_counts, released_bytes) = crate::allocation::usage(|| {
        runs.apply_run_state(RunId(7), ThreadId(1), Phase::Failed, None, None)
    });
    assert!(!applied.visible);
    assert_eq!(applied.restore, None);
    assert_eq!(notice, None);
    assert_eq!(released_counts, [0, 1]);
    assert_eq!(released_bytes, [0, bytes[0]]);
    assert!(runs.pending_stops.is_empty());
    println!(
        "owned_stop_allocation register_count={} register_bytes={} release_count={} release_bytes={} duplicate_allocations=0 raw_end_allocations=0",
        counts[0], bytes[0], released_counts[1], released_bytes[1]
    );
}

#[test]
fn owned_stops_preserve_pending_turns_and_retire_only_after_both_input_authorities() {
    let mut runs = ready();
    state(&mut runs, 7, 1, 1, Phase::Thinking);
    runs.submit("pending typed words", |_| true)
        .expect("queued");
    let tail = RunTail {
        run: RunId(7),
        thread: ThreadId(1),
        control_closed: false,
        data_ended: false,
    };
    assert_eq!(runs.stop_owned(tail), stop(7));
    state(&mut runs, 8, 2, 2, Phase::Thinking);
    let second = RunTail {
        run: RunId(8),
        thread: ThreadId(2),
        ..tail
    };
    assert_eq!(runs.stop_owned(second), stop(8));
    assert_eq!(runs.pending_stops.len(), 2);
    assert_eq!(text(&mut runs, 7), 19);
    assert_eq!(text(&mut runs, 8), 19);
    assert!(runs.shown().is_none());
    assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 4);
    assert_eq!(runs.stop_owned(tail), None);
    assert!(runs.pending_stops[&RunId(7)].data_ended);
    let applied = state(&mut runs, 7, 1, 1, Phase::Done);
    assert!(!applied.visible);
    assert_eq!(runs.pending_stops.len(), 1);
    assert_eq!(runs.owned_disposition(RunId(8)), RunDisposition::Stopped);
    assert_eq!(runs.submitted.len(), 1);
    let typed = runs.apply_state(
        RunId(9),
        ThreadId(1),
        Phase::Thinking,
        Some(RunOrigin::Typed { turn: 1 }),
    );
    assert!(typed.visible);
    assert_eq!(typed.stop, None);
    assert_eq!(runs.stoppable(), Some(RunId(9)));
    assert_eq!(text(&mut runs, 9), 19);
    assert_eq!(runs.shown().expect("unowned answer").text, "answer");
    runs.disconnected();
    assert!(runs.pending_stops.is_empty());
    runs.connected(2);
    assert_eq!(runs.owned_disposition(RunId(8)), RunDisposition::Live);
}

#[test]
fn accepted_deletion_closes_only_its_thread_in_either_pipe_order() {
    for outcome in [Deleted::Hidden, Deleted::Removed] {
        for raw_first in [false, true] {
            for last_run in [None, Some(RunId(7))] {
                let mut runs = ready();
                for (run, thread) in [(7, 1), (8, 2)] {
                    state(&mut runs, run, thread, 1, Phase::Thinking);
                    runs.stop_owned(RunTail {
                        run: RunId(run),
                        thread: ThreadId(thread),
                        control_closed: false,
                        data_ended: false,
                    });
                }
                assert_eq!(runs.deleted(ThreadId(1), outcome, last_run), 0);
                assert!(!runs.pending_stops[&RunId(7)].control_closed);
                assert!(runs.confirm_delete(ThreadId(1)));
                assert_eq!(runs.deleted(ThreadId(1), Deleted::NotHidden, last_run), 0);
                assert!(!runs.pending_stops[&RunId(7)].control_closed);
                assert!(runs.confirm_delete(ThreadId(1)));
                if raw_first {
                    assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 4);
                }
                assert_eq!(runs.deleted(ThreadId(1), outcome, last_run), 0);
                if !raw_first {
                    assert_eq!(runs.owned_disposition(RunId(7)), RunDisposition::Stopped);
                    assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 4);
                }
                assert_eq!(runs.owned_disposition(RunId(7)), RunDisposition::Live);
                assert_eq!(runs.pending_stops.len(), 1);
                assert!(!runs.pending_stops[&RunId(8)].control_closed);
                assert_eq!(runs.deleted(ThreadId(2), outcome, None), 0);
                assert!(!runs.pending_stops[&RunId(8)].control_closed);
            }
        }
    }
}

#[test]
fn prebind_end_is_reported_and_completed_receipts_allocate_no_pending_stop() {
    let mut runs = ready();
    assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 0);
    let applied = state(&mut runs, 7, 1, 1, Phase::Done);
    assert_eq!(applied.credit, 4);
    assert!(applied.input_ended);
    let (stop, counts, bytes) = crate::allocation::usage(|| {
        runs.stop_owned(RunTail {
            run: RunId(7),
            thread: ThreadId(1),
            control_closed: true,
            data_ended: true,
        })
    });
    assert_eq!((stop, counts, bytes), (None, [0, 0], [0, 0]));
    assert_eq!(runs.owned_disposition(RunId(7)), RunDisposition::Live);
    assert!(!state(&mut runs, 8, 1, 2, Phase::Thinking).input_ended);
}

#[test]
fn automatic_hold_stop_folds_prebind_end_and_retires_on_its_two_authorities() {
    for deleted in [None, Some(Deleted::Hidden), Some(Deleted::Removed)] {
        for (prebind, raw_first) in [(true, true), (false, true), (false, false)] {
            let mut runs = ready();
            recognized(&mut runs, 1);
            runs.cancel_hold();
            assert_eq!(runs.take_hold_cancel(), cancel(1));
            assert!(runs.select_thread(Some(ThreadId(2))));
            recognized(&mut runs, 2);
            if prebind {
                assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 0);
            }
            let applied = state(&mut runs, 7, 1, 1, Phase::Thinking);
            assert_eq!(applied.stop, stop(7));
            assert!(!applied.visible);
            assert_eq!(applied.credit, if prebind { 4 } else { 0 });
            assert_eq!(applied.input_ended, prebind);
            assert_eq!(runs.pending_stops.len(), 1);
            assert_eq!(runs.pending_stops[&RunId(7)].data_ended, prebind);
            assert!(!runs.pending_stops[&RunId(7)].control_closed);
            assert_eq!(runs.hold.expect("newer pending hold").gesture, GestureId(2));
            assert!(state(&mut runs, 8, 2, 2, Phase::Thinking).visible);
            assert_eq!(runs.hold.expect("newer named hold").run, Some(RunId(8)));
            if raw_first && !prebind {
                assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 4);
            }
            if let Some(outcome) = deleted {
                assert_eq!(runs.deleted(ThreadId(1), outcome, None), 0);
                assert!(!runs.pending_stops[&RunId(7)].control_closed);
                assert!(runs.confirm_delete(ThreadId(1)));
                assert_eq!(runs.deleted(ThreadId(1), Deleted::NotHidden, None), 0);
                assert!(!runs.pending_stops[&RunId(7)].control_closed);
                assert!(runs.confirm_delete(ThreadId(1)));
                assert_eq!(runs.deleted(ThreadId(1), outcome, None), 0);
            } else {
                let terminal = runs.apply_state(RunId(7), ThreadId(1), Phase::Done, None);
                assert!(!terminal.visible);
                assert_eq!(terminal.stop, None);
            }
            if !raw_first {
                assert!(runs.pending_stops[&RunId(7)].control_closed);
                assert!(!runs.pending_stops[&RunId(7)].data_ended);
                assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 4);
            }
            assert!(runs.pending_stops.is_empty());
            assert_eq!(
                runs.hold.expect("newer hold survives closure").run,
                Some(RunId(8))
            );
            assert_eq!(runs.stoppable(), Some(RunId(8)));
            assert_eq!(state(&mut runs, 7, 1, 1, Phase::Thinking).stop, None);
            assert!(runs.pending_stops.is_empty());
        }
    }
}

#[test]
fn historical_automatic_hold_stop_cannot_recreate_retired_input_ownership() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert_eq!(state(&mut runs, 7, 1, 1, Phase::Thinking).stop, stop(7));
    assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(7) }, 4), 4);
    runs.apply_state(RunId(7), ThreadId(1), Phase::Done, None);
    assert!(runs.pending_stops.is_empty());
    recognized(&mut runs, 2);
    assert!(state(&mut runs, 8, 1, 2, Phase::Thinking).visible);
    runs.apply_state(RunId(8), ThreadId(1), Phase::Answering, None);
    assert_eq!(runs.apply_data(DataToShell::RunEnd { run: RunId(8) }, 4), 4);
    runs.apply_state(RunId(8), ThreadId(1), Phase::Done, None);
    recognized(&mut runs, 3);
    runs.apply_state(RunId(9), ThreadId(1), Phase::Thinking, None);
    let old = state(&mut runs, 8, 1, 2, Phase::Thinking);
    assert_eq!(old.stop, stop(8));
    assert!(!old.input_ended);
    assert!(!old.visible);
    assert!(runs.pending_stops.is_empty());
    assert_eq!(runs.hold.expect("newer pending hold").gesture, GestureId(3));
    assert_eq!(state(&mut runs, 8, 1, 2, Phase::Thinking).stop, None);
    assert!(runs.pending_stops.is_empty());
}

fn recognized(runs: &mut Runs, gesture: u32) {
    let thread = runs.thread();
    let selection = runs.revision();
    assert_eq!(
        runs.begin_screen_hold(GestureId(gesture), 0, ScreenTarget::Unsettled, None),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(gesture),
            thread,
            selection,
        })
    );
}

fn state(runs: &mut Runs, run: u64, thread: u64, gesture: u32, phase: Phase) -> Applied {
    runs.apply_state(
        RunId(run),
        ThreadId(thread),
        phase,
        Some(RunOrigin::Hold {
            gesture: GestureId(gesture),
        }),
    )
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the expected control has the reducer's optional type"
)]
fn cancel(gesture: u32) -> Option<ControlToBrain> {
    Some(ControlToBrain::GestureCancel {
        gesture: GestureId(gesture),
    })
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the expected control has the reducer's optional type"
)]
fn stop(run: u64) -> Option<ControlToBrain> {
    Some(ControlToBrain::Stop {
        run: RunId(run),
        revealed: Vec::new(),
    })
}

fn text(runs: &mut Runs, run: u64) -> u32 {
    runs.apply_data(
        DataToShell::AssistantText {
            run: RunId(run),
            delta: "answer".into(),
        },
        19,
    )
}

#[test]
fn exact_origin_binds_new_once_and_next_hold_uses_real_thread() {
    let mut runs = ready();
    assert!(runs.select_thread(None));
    recognized(&mut runs, 7);
    let unrequested = state(&mut runs, 1, 8, 99, Phase::Thinking);
    assert!(!unrequested.visible);
    assert_eq!(unrequested.stop, stop(1));
    assert_eq!(runs.target(), Target::New);
    assert_eq!(text(&mut runs, 2), 0);
    let applied = state(&mut runs, 2, 9, 7, Phase::Thinking);
    assert_eq!(applied.credit, 19);
    assert!(applied.visible);
    assert_eq!(applied.stop, None);
    assert_eq!(runs.target(), Target::Task(ThreadId(9)));
    assert_eq!(
        runs.shown().map(|shown| shown.text.as_str()),
        Some("answer")
    );
    assert!(!runs.focus(RunId(2), ThreadId(8)));
    assert!(state(&mut runs, 2, 8, 7, Phase::Thinking).visible);
    assert_eq!(runs.target(), Target::Task(ThreadId(9)));
    state(&mut runs, 2, 9, 7, Phase::Answering);
    recognized(&mut runs, 8);
    assert_eq!(runs.turns_sent, 0);
    assert_eq!(runs.kept(), Vec::<usize>::new());
    assert!(runs.submitted.is_empty());
    assert_eq!(state(&mut runs, 3, 10, 7, Phase::Thinking).stop, stop(3));
    assert_eq!(
        runs.hold.as_ref().map(|hold| hold.gesture),
        Some(GestureId(8))
    );
}

#[test]
fn exact_target_mismatch_never_binds_or_shows() {
    let mut runs = ready();
    assert!(runs.select_thread(Some(ThreadId(9))));
    recognized(&mut runs, 1);
    assert_eq!(text(&mut runs, 1), 0);
    let applied = state(&mut runs, 1, 8, 1, Phase::Thinking);
    assert_eq!(applied.stop, stop(1));
    assert_eq!(applied.credit, 19);
    assert!(!applied.visible);
    assert_eq!(runs.target(), Target::Task(ThreadId(9)));
    assert_eq!(runs.shown(), None);
    assert_eq!(runs.take_hold_cancel(), cancel(1));
}

#[test]
fn cancelled_old_first_state_cannot_take_over_a_newer_pending_or_named_hold() {
    let mut runs = ready();
    assert!(runs.select_thread(None));
    recognized(&mut runs, 1);
    assert!(runs.working());
    assert_eq!(runs.stop().run, None);
    assert!(!runs.working());
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    recognized(&mut runs, 2);
    assert_eq!(text(&mut runs, 1), 0);
    let old = state(&mut runs, 1, 8, 1, Phase::Thinking);
    assert_eq!(old.stop, stop(1));
    assert_eq!(old.credit, 19);
    assert!(!old.visible);
    assert_eq!(runs.target(), Target::New);
    assert_eq!(runs.shown(), None);
    assert_eq!(
        runs.hold.as_ref().map(|hold| hold.gesture),
        Some(GestureId(2))
    );
    assert!(state(&mut runs, 2, 9, 2, Phase::Thinking).visible);
    assert_eq!(state(&mut runs, 1, 8, 1, Phase::Done).stop, None);
    assert_eq!(runs.target(), Target::Task(ThreadId(9)));
    assert_eq!(runs.live.map(|live| live.run), Some(RunId(2)));
    assert_eq!(text(&mut runs, 1), 19);
    assert_eq!(runs.shown(), None);
}

#[test]
fn a_fenced_first_state_ends_its_hold_without_a_stop() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    assert_eq!(state(&mut runs, 5, 1, 9, Phase::Thinking).stop, stop(5));
    assert_eq!(runs.take_hold_cancel(), None);

    let fenced = state(&mut runs, 4, 1, 1, Phase::Thinking);
    assert_eq!(fenced.stop, None);
    assert!(!fenced.visible);
    assert!(runs.hold.is_none());
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert_eq!(runs.take_hold_cancel(), None);
}

#[test]
fn cancellation_after_newer_named_run_still_fences_older_first_state() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    recognized(&mut runs, 2);
    state(&mut runs, 2, 1, 2, Phase::Thinking);
    assert_eq!(state(&mut runs, 1, 1, 1, Phase::Thinking).stop, stop(1));
    assert_eq!(text(&mut runs, 1), 19);
    assert_eq!(runs.shown(), None);
    assert_eq!(runs.live.map(|live| live.run), Some(RunId(2)));
}

#[test]
fn selection_away_and_back_cancels_pending_and_thinking_holds() {
    for named in [false, true] {
        let mut runs = ready();
        assert!(runs.select_thread(Some(ThreadId(9))));
        recognized(&mut runs, 1);
        if named {
            state(&mut runs, 1, 9, 1, Phase::Thinking);
        }
        assert!(runs.select_thread(Some(ThreadId(8))));
        assert!(runs.select_thread(Some(ThreadId(9))));
        assert_eq!(runs.take_hold_cancel(), cancel(1));
        assert_eq!(runs.take_hold_cancel(), None);
        assert!(!state(&mut runs, 1, 9, 1, Phase::Answering).visible);
        assert_eq!(text(&mut runs, 1), 19);
        assert_eq!(runs.shown(), None);
        assert_eq!(runs.target(), Target::Task(ThreadId(9)));
    }
}

/// A selection that retires a hold names exactly that gesture's cancel, once; a refused
/// selection neither retires it nor owes one.
#[test]
fn a_selection_names_its_retired_holds_cancel_once_and_a_refusal_owes_none() {
    let mut runs = ready();
    assert!(runs.select_thread(Some(ThreadId(9))));
    recognized(&mut runs, 1);
    state(&mut runs, 5, 9, 1, Phase::Thinking);
    assert_eq!(runs.pending_hold_cancel(), None);
    assert!(runs.confirm_delete(ThreadId(8)));
    assert!(
        !runs.select_thread(Some(ThreadId(8))),
        "a delete slot refuses"
    );
    assert_eq!(runs.pending_hold_cancel(), None);
    assert_eq!(runs.take_hold_cancel(), None);
    assert!(runs.hold.is_some(), "the refused selection left it");
    assert!(runs.select_thread(Some(ThreadId(7))));
    assert_eq!(runs.pending_hold_cancel(), Some(GestureId(1)));
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert_eq!(runs.pending_hold_cancel(), None);
    assert_eq!(runs.take_hold_cancel(), None);
}

#[test]
fn delete_cancels_without_a_typed_delete_watermark_or_resurrection() {
    let mut runs = ready();
    assert!(runs.select_thread(Some(ThreadId(9))));
    recognized(&mut runs, 1);
    assert!(runs.confirm_delete(ThreadId(9)));
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert_eq!(runs.deleted(ThreadId(9), Deleted::Removed, None), 0);
    assert_eq!(runs.turns_sent, 0);
    assert_eq!(runs.gone, []);
    assert!(!runs.holds(ThreadId(9)));
    assert_eq!(state(&mut runs, 1, 9, 1, Phase::Thinking).stop, stop(1));
    assert_eq!(runs.target(), Target::Kumo);
    assert_eq!(text(&mut runs, 1), 19);
    assert_eq!(runs.shown(), None);
}

#[test]
fn deleting_newly_bound_hold_thread_cancels_its_named_correlation() {
    let mut runs = ready();
    assert!(runs.select_thread(None));
    recognized(&mut runs, 1);
    state(&mut runs, 1, 9, 1, Phase::Thinking);
    assert!(runs.confirm_delete(ThreadId(9)));
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert!(!state(&mut runs, 1, 9, 1, Phase::Answering).visible);
    assert_eq!(runs.target(), Target::Kumo);
    assert_eq!(runs.gone, []);
}

#[test]
fn hold_failure_cannot_restore_a_typed_submission_or_offer_retry() {
    let mut runs = ready();
    assert_eq!(runs.submit("previous", |_| true), Ok(()));
    recognized(&mut runs, 1);
    let (applied, notice) = runs.apply_run_state(
        RunId(1),
        ThreadId(1),
        Phase::Failed,
        Some(ErrorKey::SessionEnded.into()),
        Some(RunOrigin::Hold {
            gesture: GestureId(1),
        }),
    );
    assert_eq!(applied.restore, None);
    assert_eq!(
        notice.map(|error| error.key()),
        Some(ErrorKey::SessionEnded)
    );
    assert_eq!(runs.submitted.len(), 1);
    assert_eq!(runs.submitted[0].turn, 1);
    assert_eq!(runs.kept(), Vec::<usize>::new());
    assert!(!runs.retry_ready(RunId(1)));
    assert_eq!(runs.take_hold_cancel(), None);
}

#[test]
fn typed_supersession_requires_cancellation_to_be_drained_before_send() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    assert_eq!(
        runs.submit("newer", |_| panic!("cancel must go first")),
        Err(Refused::Busy)
    );
    assert_eq!(runs.turns_sent, 0);
    assert_eq!(
        runs.submit("newer", |_| panic!("the owed cancel still blocks the send")),
        Err(Refused::Busy)
    );
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    let mut sent = None;
    assert_eq!(
        runs.submit("newer", |message| {
            sent = Some(message);
            true
        }),
        Ok(())
    );
    assert_eq!(
        sent,
        Some(DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(1)),
            text: "newer".into(),
        })
    );
    runs.apply_state(
        RunId(2),
        ThreadId(1),
        Phase::Thinking,
        Some(RunOrigin::Typed { turn: 1 }),
    );
    assert!(!state(&mut runs, 1, 1, 1, Phase::Thinking).visible);
    assert_eq!(
        runs.live.map(|live| live.typed),
        Some(Some((1, runs.revision())))
    );
    assert_eq!(runs.kept(), [5]);
}

#[test]
fn busy_new_typed_target_and_gesture_high_water_are_preserved() {
    let mut runs = ready();
    assert!(runs.select_thread(None));
    assert_eq!(runs.submit("pending", |_| true), Ok(()));
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    runs.refused(1, None, None);
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    recognized(&mut runs, 2);
    assert_eq!(
        runs.begin_screen_hold(GestureId(3), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    runs.cancel_hold();
    assert_eq!(
        runs.begin_screen_hold(GestureId(3), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    assert_eq!(runs.take_hold_cancel(), cancel(2));
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    recognized(&mut runs, u32::MAX);
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), cancel(u32::MAX));
    assert_eq!(
        runs.begin_screen_hold(GestureId(0), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    assert_eq!(
        runs.begin_screen_hold(GestureId(u32::MAX), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
}

#[test]
fn queued_enter_does_not_supersede_an_unadopted_hold() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    assert_eq!(
        runs.submit_with_audio("newer", AudioSession::QueuedRequired, |_| {
            panic!("the hold owns the queued turn slot")
        }),
        Err(Refused::Busy)
    );
    assert_eq!(
        runs.take_hold_cancel(),
        None,
        "no queued gesture was cancelled"
    );
    assert_eq!(
        state(&mut runs, 5, 1, 1, Phase::Thinking).hold,
        Some(HoldState::Adopted(GestureId(1)))
    );
}

#[test]
fn a_refused_enter_preserves_the_thinking_holds_stop_and_answering() {
    refused_turn_keeps_thinking_hold(CompetingTurn::Enter);
}

#[test]
fn a_refused_repeat_preserves_the_thinking_holds_stop_and_answering() {
    refused_turn_keeps_thinking_hold(CompetingTurn::Repeat);
}

#[derive(Clone, Copy)]
enum CompetingTurn {
    Enter,
    Repeat,
}

fn refused_turn_keeps_thinking_hold(other: CompetingTurn) {
    use crate::presence::typing::Admission;
    use kumochi_protocol::message::{EventId, RepeatHow};

    let gesture = GestureId(1);
    let run = RunId(5);
    let thread = ThreadId(1);
    for stop_it in [true, false] {
        let mut runs = ready();
        recognized(&mut runs, gesture.0);
        let thinking = state(&mut runs, run.0, thread.0, gesture.0, Phase::Thinking);
        assert_eq!(thinking.hold, Some(HoldState::Adopted(gesture)));
        assert_eq!(runs.stoppable(), Some(run));
        let mut attempted = false;
        let send = |_| {
            attempted = true;
            Err(crate::link::SendDenied::Offline)
        };
        let busy = match other {
            CompetingTurn::Enter => {
                runs.submit_with_audio("competing draft", AudioSession::QueuedRequired, send)
                    == Err(Refused::Busy)
            }
            CompetingTurn::Repeat => {
                let event = EventId(7);
                assert!(
                    runs.ask_repeat(event, RepeatHow::TryAgain),
                    "the row was offered"
                );
                runs.decide_repeat(
                    Admission::Proceed,
                    |offered| (offered == event).then_some(RepeatHow::TryAgain),
                    None,
                    send,
                ) == RepeatDecision::Refused(RepeatRefusal::Busy)
            }
        };
        assert_eq!(
            runs.stoppable(),
            Some(run),
            "refusal must not fence the held run"
        );
        assert_eq!(
            runs.take_hold_cancel(),
            None,
            "refusal owes no gesture cancel"
        );
        assert!(
            busy && !attempted,
            "the hold owns admission before any send"
        );
        assert_eq!(runs.newest_submission(), 0);

        if stop_it {
            assert_eq!(
                runs.stop_owned(RunTail {
                    run,
                    thread,
                    control_closed: false,
                    data_ended: false,
                }),
                stop(run.0)
            );
            runs.cancel_hold();
            assert_eq!(runs.take_hold_cancel(), cancel(gesture.0));
        } else {
            let answering = runs
                .apply_run_state(run, thread, Phase::Answering, None, None)
                .0;
            assert_eq!(answering.hold, Some(HoldState::Ended(gesture)));
            assert!(answering.visible, "the hold's answer reaches ordinary Runs");
            assert_eq!(runs.stop().run, stop(run.0));
        }
        assert_eq!(runs.take_hold_cancel(), None);
    }
}

#[test]
fn answering_uses_ordinary_stop_and_explicit_model_cancel_fences_thinking() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    state(&mut runs, 1, 1, 1, Phase::Thinking);
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert!(!state(&mut runs, 1, 1, 1, Phase::Answering).visible);
    recognized(&mut runs, 2);
    state(&mut runs, 2, 1, 2, Phase::Answering);
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), None);
    assert_eq!(runs.stop().run, stop(2));
}

#[test]
fn disconnected_holds_cannot_revive_and_outer_debug_has_no_content() {
    let mut runs = ready();
    assert_eq!(runs.submit("PRIVATE_HOLD_SENTINEL", |_| true), Ok(()));
    recognized(&mut runs, 1);
    assert_eq!(
        runs.apply_data(
            DataToShell::AssistantText {
                run: RunId(1),
                delta: "PRIVATE_HOLD_SENTINEL".into(),
            },
            19
        ),
        0
    );
    assert_eq!(runs.held.len(), 1);
    let debug = format!("{runs:?}");
    assert!(!debug.contains("PRIVATE_HOLD_SENTINEL"));
    assert!(!debug.contains(&format!("{:?}", b"PRIVATE_HOLD_SENTINEL")));
    runs.disconnected();
    assert_eq!(
        runs.begin_screen_hold(GestureId(2), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Offline)
    );
    runs.connected(2);
    runs.settings(ThreadId(1));
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    assert!(
        !state(&mut runs, 1, 1, 1, Phase::Thinking).visible,
        "its words went with the lost link"
    );
    assert_eq!(state(&mut runs, 2, 1, 1, Phase::Thinking).stop, stop(2));
    assert_eq!(
        runs.begin_screen_hold(GestureId(2), 0, ScreenTarget::Unsettled, None),
        Err(Refused::Busy)
    );
    recognized(&mut runs, 3);
    assert_eq!(runs.turns_sent, 0);
    assert_eq!(runs.take_hold_cancel(), None);
}

#[test]
fn a_hold_refused_its_lease_says_the_screen_wasnt_ready_until_it_ends() {
    use kumochi_protocol::message::{HeldScreen, ScreenClass};
    let mut runs = ready();
    runs.hold_screen_refused(GestureId(1));
    assert_eq!(runs.hold_screen_line(), None);
    recognized(&mut runs, 1);
    runs.hold_screen_refused(GestureId(2));
    assert_eq!(runs.hold_screen_line(), None);
    runs.hold_screen_refused(GestureId(1));
    let line = Some(ScreenLine::NotIncluded(ScreenClass::NotReady));
    assert_eq!(runs.hold_screen_line(), line);
    // The brain was sent a voice-only hold, so no screen outcome is this hold's to show.
    assert!(!runs.hold_screen(GestureId(1), HeldScreen::Attached));
    assert_eq!(runs.hold_screen_line(), line);
    runs.cancel_hold();
    assert_eq!(runs.hold_screen_line(), None);
}

#[test]
fn the_screen_holds_state_lasts_one_connection() {
    use kumochi_protocol::message::{
        ConnectionKind, ModelName, ModelSlug, NoticeRevision, ScreenHolds, ScreenOff,
    };
    let model = ModelName::new("GPT-5.5").expect("valid");
    let revision = NoticeRevision::FIRST.next();
    let on = ScreenHolds::On {
        model: model.clone(),
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("fixture").expect("valid"),
        revision,
    };
    let mut runs = ready();
    let default = on_luna(&model);
    assert_eq!(runs.screen_notice(default), ScreenNotice::NotReady);
    runs.set_screen_holds(on.clone());
    assert_eq!(runs.screen_notice(default), ScreenNotice::On(&model));
    runs.set_screen_holds(ScreenHolds::Off(ScreenOff::TurnedOff));
    assert_eq!(runs.screen_notice(default), ScreenNotice::TurnedOff);
    runs.set_screen_holds(on.clone());
    runs.disconnected();
    assert_eq!(runs.screen_notice(default), ScreenNotice::NotReady);
    runs.set_screen_holds(on);
    runs.connected(2);
    runs.settings(ThreadId(1));
    assert_eq!(runs.screen_notice(default), ScreenNotice::NotReady);
    let selection = runs.revision();
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 8, default, Some(revision)),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(1),
            thread: Some(ThreadId(1)),
            selection,
        })
    );
}

#[test]
fn the_standing_notice_gives_way_in_order_and_names_only_the_newest_default() {
    use kumochi_protocol::message::{ModelName, ScreenHolds, ScreenOff};
    let luna = ModelName::new("GPT-6 Luna").expect("valid");
    let sol = ModelName::new("GPT-6 Sol").expect("valid");
    let on = |model: &ModelName, choice: &ModelChoice| {
        Some(ScreenHolds::On {
            model: model.clone(),
            connection: choice.connection,
            slug: choice.model.clone(),
            revision: kumochi_protocol::message::NoticeRevision::FIRST.next(),
        })
    };
    let off = |why| Some(ScreenHolds::Off(why));
    // (stored state, what the target runs on) and the notice.
    for (stored, target, notice) in [
        (None, on_luna(&luna), ScreenNotice::NotReady),
        (None, ScreenTarget::OwnModel, ScreenNotice::OwnModel),
        (
            off(ScreenOff::Unsupported),
            ScreenTarget::OwnModel,
            ScreenNotice::Hidden,
        ),
        (
            off(ScreenOff::TurnedOff),
            ScreenTarget::OwnModel,
            ScreenNotice::TurnedOff,
        ),
        (
            off(ScreenOff::ModelCantSee),
            ScreenTarget::OwnModel,
            ScreenNotice::OwnModel,
        ),
        (
            off(ScreenOff::NotReady),
            ScreenTarget::OwnModel,
            ScreenNotice::OwnModel,
        ),
        (
            on(&luna, &LUNA),
            ScreenTarget::OwnModel,
            ScreenNotice::OwnModel,
        ),
        (on(&luna, &LUNA), on_luna(&luna), ScreenNotice::On(&luna)),
        // The same slug on another route is another model.
        (
            on(&luna, &LUNA),
            ScreenTarget::Model {
                connection: KEYED.connection,
                slug: &KEYED.model,
                name: Some(&luna),
                own: false,
            },
            ScreenNotice::NotReady,
        ),
        (on(&sol, &SOL), on_luna(&luna), ScreenNotice::NotReady),
        (
            on(&luna, &LUNA),
            ScreenTarget::Unsettled,
            ScreenNotice::NotReady,
        ),
        (
            off(ScreenOff::ModelCantSee),
            on_luna(&luna),
            ScreenNotice::ModelCantSee(&luna),
        ),
        (
            off(ScreenOff::ModelCantSee),
            ScreenTarget::Unsettled,
            ScreenNotice::NotReady,
        ),
        (
            off(ScreenOff::ModelCantSee),
            ScreenTarget::Model {
                connection: LUNA.connection,
                slug: &LUNA.model,
                name: None,
                own: false,
            },
            ScreenNotice::NotReady,
        ),
        (
            off(ScreenOff::NotReady),
            on_luna(&luna),
            ScreenNotice::NotReady,
        ),
    ] {
        let mut runs = ready();
        if let Some(stored) = stored.clone() {
            runs.set_screen_holds(stored);
        }
        assert_eq!(runs.screen_notice(target), notice, "{stored:?} {target:?}");
    }
}

/// A listed own model can't borrow a standing offer, even one for the same route and slug
/// left over from when it was the default. An unnamed refusal can't be attributed to it either.
#[test]
fn an_own_model_needs_its_own_offer() {
    use kumochi_protocol::message::{ScreenHolds, ScreenOff};

    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    let own = ScreenTarget::Model {
        connection: LUNA.connection,
        slug: &LUNA.model,
        name: Some(&luna),
        own: true,
    };
    assert_eq!(runs.screen_notice(own), ScreenNotice::NotReady);
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 1, own, seen(&runs)),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(1),
            thread: Some(ThreadId(1)),
            selection: 1,
        })
    );
    runs.set_screen_holds(ScreenHolds::Off(ScreenOff::ModelCantSee));
    assert_eq!(runs.screen_notice(own), ScreenNotice::NotReady);
    runs.set_screen_holds(ScreenHolds::Off(ScreenOff::TurnedOff));
    assert_eq!(runs.screen_notice(own), ScreenNotice::TurnedOff);
    runs.set_screen_holds(ScreenHolds::Off(ScreenOff::Unsupported));
    assert_eq!(runs.screen_notice(own), ScreenNotice::Hidden);
}

/// A hold carries only the offer its caller says its first input was seen under: none is voice
/// only whatever is stored, and the one it began with goes to its release though a newer one is
/// stored by then.
#[test]
fn a_hold_carries_only_the_offer_its_first_input_was_seen_under() {
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, NoticeRevision, ScreenHolds};
    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    let on = on_luna(&luna);
    let notice = |message: Option<ControlToBrain>| match message {
        Some(
            ControlToBrain::ScreenHoldRecognized { notice, .. }
            | ControlToBrain::ScreenRelease { notice, .. },
        ) => notice,
        other => panic!("not a screen hold's control: {other:?}"),
    };
    assert!(matches!(
        runs.begin_screen_hold(GestureId(2), 1, on, None),
        Ok(ControlToBrain::VoiceHoldRecognized { .. })
    ));
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), cancel(2));
    let first = Some(NoticeRevision::FIRST.next());
    let begun = runs.begin_screen_hold(GestureId(3), 1, on, first).ok();
    assert_eq!(notice(begun), first);
    runs.set_screen_holds(ScreenHolds::On {
        model: luna.clone(),
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("fixture").expect("valid"),
        revision: NoticeRevision::FIRST.next().next(),
    });
    let released = runs.screen_release(GestureId(3), on, release());
    assert_eq!(notice(released), first);
}

fn release() -> HoldRelease {
    use kumochi_protocol::geometry::{PhysicalPoint, PointerPath};
    HoldRelease {
        pointer: PhysicalPoint([-2_345_678, 8_765_432]),
        ink: crate::runs::HoldInk::Opaque(PointerPath(vec![PhysicalPoint([
            3_456_789, -9_876_543,
        ])])),
        lease: kumochi_protocol::message::LeaseGeneration(434_343),
        t_qpc: 616_161_616,
        excluded_qpc: 717_171_717,
    }
}

/// Stores the brain's word that a hold shows the screen to the model it returns; with that
/// model as the default and a thread on the default, the standing notice is `On`.
fn shown_to_luna(runs: &mut Runs) -> kumochi_protocol::message::ModelName {
    use kumochi_protocol::message::{ModelName, ScreenHolds};
    let model = ModelName::new("GPT-6 Luna").expect("valid");
    runs.set_screen_holds(ScreenHolds::On {
        model: model.clone(),
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("fixture").expect("valid"),
        revision: kumochi_protocol::message::NoticeRevision::FIRST.next(),
    });
    model
}

#[test]
fn a_hold_that_shows_the_screen_at_release_is_admitted_as_any_hold_is() {
    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    let begin = |runs: &mut Runs, gesture, t_qpc| {
        runs.begin_screen_hold(GestureId(gesture), t_qpc, on_luna(&luna), seen(runs))
    };
    assert_eq!(
        begin(&mut runs, 1, 515_151_515),
        Ok(ControlToBrain::ScreenHoldRecognized {
            gesture: GestureId(1),
            thread: Some(ThreadId(1)),
            selection: 1,
            t_qpc: 515_151_515,
            notice: Some(kumochi_protocol::message::NoticeRevision::FIRST.next()),
        })
    );
    // It predicts nothing, so it has no line unless something refuses its screen.
    assert_eq!(runs.hold_screen_line(), None);
    assert_eq!(runs.hold_screen_text(), None);
    assert!(!format!("{runs:?}").contains("515151515"));
    // One hold at a time, a cancel delivered before the next, and each gesture used once.
    assert_eq!(begin(&mut runs, 2, 1), Err(Refused::Busy));
    runs.cancel_hold();
    assert_eq!(begin(&mut runs, 3, 1), Err(Refused::Busy));
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert_eq!(begin(&mut runs, 3, 1), Err(Refused::Busy));
    runs.disconnected();
    assert_eq!(begin(&mut runs, 4, 1), Err(Refused::Offline));
    runs.connected(2);
    runs.settings(ThreadId(1));
    shown_to_luna(&mut runs);
    assert_eq!(begin(&mut runs, 4, 1), Err(Refused::Busy));
    // A typed turn waiting on a new thread refuses it, as it refuses a voice hold.
    assert!(runs.select_thread(None));
    assert_eq!(runs.submit("pending", |_| true), Ok(()));
    assert_eq!(begin(&mut runs, 5, 1), Err(Refused::Busy));
    runs.refused(1, None, None);
    // Its first Hold-origin state binds the new thread, as a voice hold's does.
    let selection = runs.revision();
    assert_eq!(
        begin(&mut runs, 6, 2),
        Ok(ControlToBrain::ScreenHoldRecognized {
            gesture: GestureId(6),
            thread: None,
            selection,
            t_qpc: 2,
            notice: Some(kumochi_protocol::message::NoticeRevision::FIRST.next()),
        })
    );
    assert!(state(&mut runs, 1, 9, 6, Phase::Thinking).visible);
    assert_eq!(runs.target(), Target::Task(ThreadId(9)));
}

#[test]
fn a_hold_begun_while_the_notice_is_not_on_is_voice_only_and_never_releases_the_screen() {
    use kumochi_protocol::message::{ModelName, ScreenHolds, ScreenOff};
    let luna = ModelName::new("GPT-6 Luna").expect("valid");
    let sol = ModelName::new("GPT-6 Sol").expect("valid");
    let on = ScreenHolds::On {
        model: luna.clone(),
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("fixture").expect("valid"),
        revision: kumochi_protocol::message::NoticeRevision::FIRST.next(),
    };
    let off = |why| Some(ScreenHolds::Off(why));
    // (what the brain said, what the target runs on)
    for (stored, target) in [
        // Nothing said yet on this connection, as after a disconnect.
        (None, on_luna(&luna)),
        (Some(on.clone()), ScreenTarget::OwnModel),
        // The default just changed, so the stored `On` names the model before it.
        (Some(on.clone()), on_sol(&sol)),
        (Some(on.clone()), ScreenTarget::Unsettled),
        (off(ScreenOff::Unsupported), on_luna(&luna)),
        (off(ScreenOff::TurnedOff), on_luna(&luna)),
        (off(ScreenOff::ModelCantSee), on_luna(&luna)),
        (off(ScreenOff::NotReady), on_luna(&luna)),
    ] {
        let mut runs = ready();
        if let Some(stored) = stored.clone() {
            runs.set_screen_holds(stored);
        }
        assert_eq!(
            runs.begin_screen_hold(GestureId(1), 515_151_515, target, seen(&runs)),
            Ok(ControlToBrain::VoiceHoldRecognized {
                gesture: GestureId(1),
                thread: Some(ThreadId(1)),
                selection: 1,
            }),
            "{stored:?} {target:?}"
        );
        // The notice coming on afterwards changes nothing: this hold is voice only.
        runs.set_screen_holds(on.clone());
        assert!(
            !runs.releases_screen(GestureId(1), on_luna(&luna)),
            "{stored:?} {target:?}"
        );
        assert_eq!(
            runs.screen_release(GestureId(1), on_luna(&luna), release()),
            None,
            "{stored:?} {target:?}"
        );
    }
}

#[test]
fn only_the_current_hold_of_that_kind_builds_one_screen_release_while_the_notice_is_on() {
    use kumochi_protocol::geometry::{PhysicalPoint, PointerPath, ReleasePointer};
    use kumochi_protocol::message::LeaseGeneration;
    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    let on = on_luna(&luna);
    // No hold and a voice hold build none.
    assert!(!runs.releases_screen(GestureId(1), on));
    assert_eq!(runs.screen_release(GestureId(1), on, release()), None);
    recognized(&mut runs, 1);
    assert!(!runs.releases_screen(GestureId(1), on));
    assert_eq!(runs.screen_release(GestureId(1), on, release()), None);
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), cancel(1));

    runs.begin_screen_hold(GestureId(3), 1, on, seen(&runs))
        .expect("held");
    // Another gesture's release builds none, and refuses nothing of this hold.
    for other in [2, 4] {
        assert!(!runs.releases_screen(GestureId(other), on), "{other}");
        assert_eq!(
            runs.screen_release(GestureId(other), on, release()),
            None,
            "{other}"
        );
    }
    assert!(runs.releases_screen(GestureId(3), on));
    let message = runs.screen_release(GestureId(3), on, release());
    assert_eq!(
        message,
        Some(ControlToBrain::ScreenRelease {
            gesture: GestureId(3),
            lease: LeaseGeneration(434_343),
            t_qpc: 616_161_616,
            excluded_qpc: 717_171_717,
            pointer: ReleasePointer(PhysicalPoint([-2_345_678, 8_765_432])),
            path: PointerPath(vec![PhysicalPoint([3_456_789, -9_876_543])]),
            notice: Some(kumochi_protocol::message::NoticeRevision::FIRST.next()),
        })
    );
    let (model, sent) = (format!("{runs:?}"), format!("{message:?}"));
    for part in ["2345678", "8765432", "3456789", "9876543"] {
        assert!(!model.contains(part) && !sent.contains(part), "{part}");
    }
    for part in ["434343", "616161616", "717171717"] {
        assert!(!model.contains(part), "{part}");
    }
    // One for each hold, and the hold itself goes on.
    assert!(!runs.releases_screen(GestureId(3), on));
    assert_eq!(runs.screen_release(GestureId(3), on, release()), None);
    assert!(state(&mut runs, 1, 1, 3, Phase::Thinking).visible);
}

#[test]
fn a_refusal_lands_once_on_a_hold_that_shows_the_screen_at_release_in_that_flow_s_words() {
    use kumochi_protocol::message::{HeldScreen, ScreenClass, ScreenHolds, ScreenOff};
    for (class, text) in [
        (ScreenClass::Changed, Text::ShowScreenChanged),
        (
            ScreenClass::TooLarge,
            Text::ScreenNotIncludedPictureTooLarge,
        ),
        (ScreenClass::NotReady, Text::ScreenNotIncludedNotReady),
        (ScreenClass::ModelCantSee, Text::ScreenNotIncludedModel),
    ] {
        let mut runs = ready();
        let luna = shown_to_luna(&mut runs);
        runs.begin_screen_hold(GestureId(1), 1, on_luna(&luna), seen(&runs))
            .expect("held");
        // Another gesture's outcome isn't this hold's.
        assert!(!runs.hold_screen(GestureId(2), HeldScreen::NotIncluded(class)));
        assert_eq!(runs.hold_screen_text(), None);
        assert!(runs.hold_screen(GestureId(1), HeldScreen::NotIncluded(class)));
        assert_eq!(runs.hold_screen_text(), Some(text), "{class:?}");
        // The first refusal stands.
        assert!(!runs.hold_screen(
            GestureId(1),
            HeldScreen::NotIncluded(ScreenClass::NothingThere)
        ));
        assert_eq!(runs.hold_screen_text(), Some(text), "{class:?}");
        // It came after the release, so the run that answers the hold keeps it, and no other.
        assert!(state(&mut runs, 1, 1, 1, Phase::Answering).visible);
        assert_eq!(runs.hold_screen_text(), None, "{class:?}");
        let kept = runs.answer_screen_reason(RunId(1));
        assert_eq!(kept, Some((GestureId(1), text)), "{class:?}");
        assert_eq!(runs.answer_screen_reason(RunId(2)), None, "another answer");
        // Another brain can give the run's number to a new run, which never had this line.
        runs.met(Incarnation(9));
        assert_eq!(runs.answer_screen_reason(RunId(1)), None, "{class:?}");
    }

    // A picture that was taken leaves no line: history's icon speaks for it.
    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    runs.begin_screen_hold(GestureId(1), 1, on_luna(&luna), seen(&runs))
        .expect("held");
    assert!(runs.hold_screen(GestureId(1), HeldScreen::Screen));
    assert_eq!(runs.hold_screen_line(), None);
    // The brain's word lands once, whatever it was: a refusal after it changes nothing.
    assert!(!runs.hold_screen(GestureId(1), HeldScreen::NotIncluded(ScreenClass::Changed)));
    assert_eq!(runs.hold_screen_line(), None);

    // The setting switched off while the keys were down has its own words.
    runs.set_screen_holds(ScreenHolds::Off(ScreenOff::TurnedOff));
    assert!(!runs.releases_screen(GestureId(1), on_luna(&luna)));
    assert_eq!(
        runs.hold_screen_text(),
        Some(Text::ScreenNotIncludedTurnedOff)
    );

    // A hold that began as voice only has no line for an outcome to land on.
    let mut runs = ready();
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 1, ScreenTarget::Unsettled, seen(&runs)),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(1),
            thread: Some(ThreadId(1)),
            selection: 1,
        })
    );
    assert!(!runs.hold_screen(GestureId(1), HeldScreen::NotIncluded(ScreenClass::Changed)));
    assert_eq!(runs.hold_screen_line(), None);
}

#[test]
fn a_release_the_notice_refuses_is_refused_for_good() {
    use kumochi_protocol::message::{HeldScreen, ModelName, ScreenClass, ScreenHolds, ScreenOff};
    let luna = ModelName::new("GPT-6 Luna").expect("valid");
    let sol = ModelName::new("GPT-6 Sol").expect("valid");
    let on = ScreenHolds::On {
        model: luna.clone(),
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("fixture").expect("valid"),
        revision: kumochi_protocol::message::NoticeRevision::FIRST.next(),
    };
    let off = |why| Some(ScreenHolds::Off(why));
    // What changed while the keys were down: (what the brain says now, what the target runs on
    // now).
    // The last column is what the hold's line then says.
    let not_ready = Some(ScreenLine::NotIncluded(ScreenClass::NotReady));
    for (now, target, line) in [
        (None, ScreenTarget::OwnModel, not_ready),
        (
            None,
            ScreenTarget::Model {
                connection: LUNA.connection,
                slug: &LUNA.model,
                name: Some(&luna),
                own: true,
            },
            not_ready,
        ),
        // The default just changed, so the stored `On` names the model before it.
        (None, on_sol(&sol), not_ready),
        (None, ScreenTarget::Unsettled, not_ready),
        // No icon shows on a system that can't capture, so no line does.
        (off(ScreenOff::Unsupported), on_luna(&luna), None),
        (
            off(ScreenOff::TurnedOff),
            on_luna(&luna),
            Some(ScreenLine::TurnedOff),
        ),
        (
            off(ScreenOff::ModelCantSee),
            on_luna(&luna),
            Some(ScreenLine::NotIncluded(ScreenClass::ModelCantSee)),
        ),
        (off(ScreenOff::NotReady), on_luna(&luna), not_ready),
    ] {
        // Refused by the question the shell asks first, or by the builder.
        for asked in [true, false] {
            let mut runs = ready();
            runs.set_screen_holds(on.clone());
            runs.begin_screen_hold(GestureId(1), 1, on_luna(&luna), seen(&runs))
                .expect("held");
            if let Some(now) = now.clone() {
                runs.set_screen_holds(now);
            }
            let refused = if asked {
                !runs.releases_screen(GestureId(1), target)
            } else {
                runs.screen_release(GestureId(1), target, release())
                    .is_none()
            };
            assert!(refused, "{now:?} {target:?} {asked}");
            assert_eq!(runs.hold_screen_line(), line, "{now:?} {target:?} {asked}");
            // On again: still nothing, and the line still says why.
            runs.set_screen_holds(on.clone());
            assert!(
                !runs.releases_screen(GestureId(1), on_luna(&luna)),
                "{now:?} {target:?} {asked}"
            );
            assert_eq!(
                runs.screen_release(GestureId(1), on_luna(&luna), release()),
                None,
                "{now:?} {target:?} {asked}"
            );
            assert_eq!(runs.hold_screen_line(), line, "{now:?} {target:?} {asked}");
            // The brain's later word can't replace the reason the shell gave.
            assert_eq!(
                runs.hold_screen(
                    GestureId(1),
                    HeldScreen::NotIncluded(ScreenClass::NothingThere)
                ),
                line.is_none(),
                "{now:?} {target:?} {asked}"
            );
            // The hold itself goes on, as voice.
            assert!(state(&mut runs, 1, 1, 1, Phase::Thinking).visible);
        }
    }
}

#[test]
fn a_hold_that_ended_before_its_release_builds_no_screen_release() {
    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    let on = on_luna(&luna);
    // A release before the hold is listening reaches the model as a cancel.
    runs.begin_screen_hold(GestureId(1), 1, on, seen(&runs))
        .expect("held");
    runs.cancel_hold();
    assert!(!runs.releases_screen(GestureId(1), on));
    assert_eq!(runs.screen_release(GestureId(1), on, release()), None);
    assert_eq!(runs.take_hold_cancel(), cancel(1));
    assert_eq!(runs.screen_release(GestureId(1), on, release()), None);
    // The voice hold after it inherits nothing.
    recognized(&mut runs, 2);
    for gesture in [1, 2] {
        assert!(!runs.releases_screen(GestureId(gesture), on), "{gesture}");
        assert_eq!(
            runs.screen_release(GestureId(gesture), on, release()),
            None,
            "{gesture}"
        );
    }
    runs.cancel_hold();
    assert_eq!(runs.take_hold_cancel(), cancel(2));
    // A changed selection cancels the hold.
    runs.begin_screen_hold(GestureId(3), 1, on, seen(&runs))
        .expect("held");
    assert!(runs.releases_screen(GestureId(3), on));
    assert!(runs.select_thread(None));
    assert_eq!(runs.screen_release(GestureId(3), on, release()), None);
    assert_eq!(runs.take_hold_cancel(), cancel(3));
    // A lost connection cancels it and takes the brain's word with it; the word alone,
    // said again on the next connection, brings nothing back.
    runs.begin_screen_hold(GestureId(4), 1, on, seen(&runs))
        .expect("held");
    assert!(runs.releases_screen(GestureId(4), on));
    runs.disconnected();
    assert_eq!(runs.screen_release(GestureId(4), on, release()), None);
    runs.connected(2);
    runs.settings(ThreadId(1));
    shown_to_luna(&mut runs);
    assert_eq!(runs.screen_release(GestureId(4), on, release()), None);
    // A hold whose run is answering is over.
    runs.begin_screen_hold(GestureId(5), 1, on, seen(&runs))
        .expect("held");
    state(&mut runs, 1, 1, 5, Phase::Thinking);
    assert!(runs.releases_screen(GestureId(5), on));
    state(&mut runs, 1, 1, 5, Phase::Answering);
    assert!(!runs.releases_screen(GestureId(5), on));
    assert_eq!(runs.screen_release(GestureId(5), on, release()), None);
}

#[test]
fn a_recognition_fence_keeps_turns_and_the_hold_and_holds_back_its_runs_late_work() {
    let mut runs = ready();
    runs.apply_state(RunId(5), ThreadId(1), Phase::Answering, None);
    runs.submit("pending typed words", |_| true)
        .expect("queued");
    recognized(&mut runs, 1);
    assert_eq!(runs.fence_run(RunId(4)), None, "not the stoppable run");
    assert_eq!(runs.fence_run(RunId(5)), stop(5));
    assert_eq!(runs.submitted.len(), 1, "the turn stays");
    assert_eq!(runs.take_hold_cancel(), None, "the hold stays");
    assert_eq!(runs.owned_disposition(RunId(5)), RunDisposition::Stopped);
    assert_eq!(runs.owned_disposition(RunId(6)), RunDisposition::Live);
    runs.apply_data(DataToShell::RunEnd { run: RunId(5) }, 4);
    runs.apply_state(RunId(5), ThreadId(1), Phase::Done, None);
    assert!(runs.pending_stops.is_empty(), "both endings retire it");
}

#[test]
fn a_run_fenced_before_its_run_state_takes_its_thread_from_it() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    assert_eq!(runs.fence_run(RunId(6)), stop(6), "no RunState yet");
    assert_eq!(runs.owned_disposition(RunId(6)), RunDisposition::Stopped);
    assert_eq!(runs.owned_disposition(RunId(7)), RunDisposition::Live);
    let applied = runs.apply_state(RunId(6), ThreadId(2), Phase::Answering, None);
    assert!(!applied.visible, "its late RunState shows nothing");
    runs.apply_data(DataToShell::RunEnd { run: RunId(6) }, 4);
    assert!(runs.confirm_delete(ThreadId(2)));
    runs.deleted(ThreadId(2), Deleted::Hidden, None);
    assert!(
        runs.pending_stops.is_empty(),
        "its thread's delete closed it"
    );
}

#[test]
fn presenter_first_runs_retire_their_stops_whichever_ending_comes_first() {
    let mut runs = ready();
    for (run, end_first) in [(6, true), (7, false), (8, true), (9, false)] {
        let run = RunId(run);
        if end_first {
            runs.apply_data(DataToShell::RunEnd { run }, 4);
        }
        assert_eq!(runs.fence_run(run), stop(run.0), "no RunState yet");
        if !end_first {
            runs.apply_data(DataToShell::RunEnd { run }, 4);
        }
        assert_eq!(runs.owned_disposition(run), RunDisposition::Stopped);
        runs.apply_state(run, ThreadId(1), Phase::Done, None);
        assert!(runs.pending_stops.is_empty(), "run {} retired", run.0);
    }
}

/// The offer a first input sees now: the stored `On`'s revision.
fn seen(runs: &Runs) -> Option<kumochi_protocol::message::NoticeRevision> {
    match runs.screen_holds() {
        Some(kumochi_protocol::message::ScreenHolds::On { revision, .. }) => Some(*revision),
        _ => None,
    }
}

/// The default the fixtures' `On` speaks for, by its route and slug.
static LUNA: std::sync::LazyLock<ModelChoice> = std::sync::LazyLock::new(|| ModelChoice {
    model: kumochi_protocol::message::ModelSlug::new("fixture").expect("valid"),
    effort: kumochi_protocol::message::Effort::Low,
    connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
});

/// Another default, as after the user moved it.
static SOL: std::sync::LazyLock<ModelChoice> = std::sync::LazyLock::new(|| ModelChoice {
    model: kumochi_protocol::message::ModelSlug::new("sol").expect("valid"),
    ..LUNA.clone()
});

/// Another route for [`LUNA`]'s slug.
static KEYED: std::sync::LazyLock<ModelChoice> = std::sync::LazyLock::new(|| ModelChoice {
    connection: kumochi_protocol::message::ConnectionKind::AnthropicKey,
    ..LUNA.clone()
});

/// A target on the default [`LUNA`], named `name` in the shell's catalog.
fn on_luna(name: &ModelName) -> ScreenTarget<'_> {
    ScreenTarget::Model {
        connection: LUNA.connection,
        slug: &LUNA.model,
        name: Some(name),
        own: false,
    }
}

/// A target on the default [`SOL`], named `name` in the shell's catalog.
fn on_sol(name: &ModelName) -> ScreenTarget<'_> {
    ScreenTarget::Model {
        connection: SOL.connection,
        slug: &SOL.model,
        name: Some(name),
        own: false,
    }
}

/// S2. The brain's `On` for one slug isn't `On` for another default that shares its name: the
/// notice matches by route and slug. Mutation: match `On` by display name.
#[test]
fn an_on_for_another_slug_with_the_default_s_name_is_not_ready() {
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenHolds};
    let terra = ModelName::new("Terra").expect("valid");
    let terra_2 = ModelChoice {
        model: ModelSlug::new("terra-2").expect("valid"),
        ..LUNA.clone()
    };
    let mut runs = ready();
    runs.set_screen_holds(ScreenHolds::On {
        model: terra.clone(),
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("terra-1").expect("valid"),
        revision: kumochi_protocol::message::NoticeRevision::FIRST.next(),
    });
    let target = ScreenTarget::Model {
        connection: terra_2.connection,
        slug: &terra_2.model,
        name: Some(&terra),
        own: false,
    };
    assert_eq!(runs.screen_notice(target), ScreenNotice::NotReady);
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 1, target, seen(&runs)),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(1),
            thread: Some(ThreadId(1)),
            selection: 1,
        })
    );
}

/// An `On` for the default's route and slug is `On`, naming the brain's model, whether or not the
/// shell's own catalog lists the default yet. Mutation: require the catalog name in `screen_notice`.
#[test]
fn an_on_for_the_default_s_route_and_slug_names_the_brain_s_model_without_a_catalog_name() {
    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    let target = ScreenTarget::Model {
        connection: LUNA.connection,
        slug: &LUNA.model,
        name: None,
        own: false,
    };
    assert_eq!(runs.screen_notice(target), ScreenNotice::On(&luna));
}

/// S3. A target whose model isn't settled names no model: its notice is `NotReady`, and a screen
/// hold it refuses says the screen wasn't ready. Mutation: read `Unsettled` under an `On` as
/// `ModelCantSee` of the `On`'s model.
#[test]
fn an_unsettled_target_names_no_model_and_says_the_screen_wasn_t_ready() {
    let mut runs = ready();
    let luna = shown_to_luna(&mut runs);
    assert_eq!(
        runs.screen_notice(ScreenTarget::Unsettled),
        ScreenNotice::NotReady
    );
    runs.begin_screen_hold(GestureId(1), 1, on_luna(&luna), seen(&runs))
        .expect("held");
    assert!(!runs.releases_screen(GestureId(1), ScreenTarget::Unsettled));
    assert_eq!(
        runs.hold_screen_line(),
        Some(ScreenLine::NotIncluded(ScreenClass::NotReady))
    );
    assert_eq!(
        runs.hold_screen_text(),
        Some(Text::screen_not_included(ScreenClass::NotReady))
    );
}

/// The box's Stop names the moving run only with proof it was pressed for it: shown, a typed
/// turn sent by the press, or the hold it was pressed for; a turn sent after the press is never
/// proof. Mutation: drop the typed `turn <= newest` bound.
#[test]
fn a_stop_names_a_typed_run_only_for_a_turn_sent_by_its_press() {
    let mut runs = ready();
    runs.submit("first", |_| true).expect("sent");
    let typed = |turn| Some(RunOrigin::Typed { turn });
    runs.apply_state(RunId(5), ThreadId(1), Phase::Thinking, typed(1));
    assert_eq!(
        runs.stoppable_for(None, 1, None),
        Some(RunId(5)),
        "turn 1 was sent"
    );
    assert_eq!(
        runs.stoppable_for(None, 0, None),
        None,
        "pressed before turn 1"
    );
    assert_eq!(
        runs.stoppable_for(Some(RunId(5)), 0, None),
        Some(RunId(5)),
        "shown"
    );
    runs.apply_state(RunId(5), ThreadId(1), Phase::Done, None);
    runs.submit("second", |_| true).expect("sent");
    runs.apply_state(RunId(6), ThreadId(1), Phase::Thinking, typed(2));
    assert_eq!(runs.stoppable(), Some(RunId(6)));
    assert_eq!(
        runs.stoppable_for(Some(RunId(5)), 1, None),
        None,
        "turn 2 came after"
    );
    assert_eq!(runs.stoppable_for(None, 2, None), Some(RunId(6)));
}

/// Design v3: a Stop that showed R4, delivered once G1's adopted run R7 moves, stops R7 for G1
/// and never R4; no hold, or another, is no proof, and an unheld run is no hold's. Mutation:
/// prove a hold's run by `held == hold`, so an unheld run matches a press with no hold.
#[test]
fn a_stop_pressed_for_a_hold_names_its_adopted_run_and_not_the_shown_one() {
    let mut runs = ready();
    recognized(&mut runs, 1);
    let _ = state(&mut runs, 7, 1, 1, Phase::Thinking);
    assert_eq!(runs.stoppable(), Some(RunId(7)));
    let shown = Some(RunId(4));
    assert_eq!(
        runs.stoppable_for(shown, 0, Some(GestureId(1))),
        Some(RunId(7))
    );
    assert_eq!(
        runs.stoppable_for(shown, 0, Some(GestureId(2))),
        None,
        "another hold"
    );
    assert_eq!(runs.stoppable_for(shown, 0, None), None, "no hold");

    let mut runs = ready();
    runs.apply_state(RunId(8), ThreadId(1), Phase::Thinking, None);
    assert_eq!(runs.stoppable(), Some(RunId(8)));
    assert_eq!(
        runs.stoppable_for(shown, 0, None),
        None,
        "an unheld run, no hold"
    );
}

/// G1's retirement cancels and takes only G1's hold and debt: G2's hold, and then its owed
/// cancel, stay. Mutations: `cancel_hold_of` cancels any hold; `take_hold_cancel_of` takes any
/// debt.
#[test]
fn a_gesture_s_cancel_leaves_another_hold_and_its_debt() {
    let mut runs = ready();
    recognized(&mut runs, 2);
    runs.cancel_hold_of(GestureId(1));
    assert_eq!(
        runs.hold.map(|hold| hold.gesture),
        Some(GestureId(2)),
        "G2 still holds"
    );
    assert_eq!(runs.take_hold_cancel_of(GestureId(1)), None);
    runs.cancel_hold_of(GestureId(2));
    assert_eq!(runs.hold.map(|hold| hold.gesture), None);
    assert_eq!(
        runs.take_hold_cancel_of(GestureId(1)),
        None,
        "G2's debt isn't G1's"
    );
    assert_eq!(runs.take_hold_cancel_of(GestureId(2)), cancel(2));
    assert_eq!(runs.take_hold_cancel(), None);
}

/// A hold on a model that can't be sent images says so from its start, though it's voice only,
/// while the user's setting is on; every other voice hold has no line. It goes with the hold: it
/// could be read from the start, so the answer doesn't keep it. Mutations: keep it; leave the line
/// empty; show one for every refusal.
#[test]
fn a_hold_on_a_model_that_cant_see_says_so_from_its_start() {
    use kumochi_protocol::message::{ModelName, ScreenHolds, ScreenOff};
    let luna = ModelName::new("GPT-6 Luna").expect("valid");
    for (stored, text) in [
        (
            ScreenHolds::Off(ScreenOff::ModelCantSee),
            Some(Text::ScreenNotIncludedModel),
        ),
        (ScreenHolds::TypedOff(ScreenOff::ModelCantSee), None),
        (ScreenHolds::Off(ScreenOff::TurnedOff), None),
        (ScreenHolds::Off(ScreenOff::NotReady), None),
        (ScreenHolds::Off(ScreenOff::Unsupported), None),
    ] {
        let mut runs = ready();
        runs.set_screen_holds(stored.clone());
        assert_eq!(
            runs.begin_screen_hold(GestureId(1), 1, on_luna(&luna), seen(&runs)),
            Ok(ControlToBrain::VoiceHoldRecognized {
                gesture: GestureId(1),
                thread: Some(ThreadId(1)),
                selection: 1,
            }),
            "{stored:?}"
        );
        assert_eq!(runs.hold_screen_text(), text, "{stored:?}");
        assert!(state(&mut runs, 1, 1, 1, Phase::Answering).visible);
        assert_eq!(runs.hold_screen_text(), None, "it goes with the hold");
        let kept = runs.answer_screen_reason(RunId(1));
        assert_eq!(
            kept, None,
            "it stood from the start, so it was read: {stored:?}"
        );
    }
}

/// A hold whose model can't see says what an armed one does once the user turns sharing off: that
/// they did, whether a broadcast or an ordered answer brings it, and it stays that way if they turn
/// it on again. Once a run has the hold its turn is stored with the first reason, so that stays, and
/// a hold with no line gets none. Mutations: leave the old reason; take the state's own word for a
/// hold already sent; give every hold the line.
#[test]
fn turning_sharing_off_takes_the_reason_of_a_hold_whose_model_cant_see() {
    use kumochi_protocol::message::{HeldScreen, ModelName, ScreenHolds, ScreenOff};
    let luna = ModelName::new("GPT-6 Luna").expect("valid");
    let blind = || ScreenHolds::Off(ScreenOff::ModelCantSee);
    let off = || ScreenHolds::Off(ScreenOff::TurnedOff);
    let begun = |runs: &mut Runs, target| {
        let offer = seen(runs);
        runs.begin_screen_hold(GestureId(1), 1, target, offer)
            .expect("held");
    };

    let mut runs = ready();
    runs.set_screen_holds(blind());
    begun(&mut runs, on_luna(&luna));
    assert_eq!(runs.hold_screen_text(), Some(Text::ScreenNotIncludedModel));
    runs.set_screen_holds(off());
    let turned_off = Some(Text::ScreenNotIncludedTurnedOff);
    assert_eq!(runs.hold_screen_text(), turned_off);
    runs.set_screen_holds(blind());
    let late = HeldScreen::NotIncluded(ScreenClass::ModelCantSee);
    assert!(!runs.hold_screen(GestureId(1), late));
    assert_eq!(runs.hold_screen_text(), turned_off);
    // Turned off under the hold, it wasn't there from the start: the answer keeps it.
    assert!(state(&mut runs, 1, 1, 1, Phase::Answering).visible);
    let kept = runs.answer_screen_reason(RunId(1));
    assert_eq!(kept, turned_off.map(|text| (GestureId(1), text)));

    let now = std::time::Instant::now();
    let mut runs = ready();
    let own = ScreenTarget::Model {
        connection: LUNA.connection,
        slug: &LUNA.model,
        name: Some(&luna),
        own: true,
    };
    let ask = |runs: &mut Runs, state| {
        runs.screen_ask_for::<false>(own, now, |_| true);
        assert!(runs.screen_answered(1, own, state, now));
    };
    ask(&mut runs, blind());
    begun(&mut runs, own);
    assert_eq!(runs.hold_screen_text(), Some(Text::ScreenNotIncludedModel));
    runs.observe_screen_target(ScreenTarget::Unsettled);
    ask(&mut runs, off());
    assert_eq!(runs.hold_screen_text(), turned_off);

    let mut runs = ready();
    runs.set_screen_holds(blind());
    begun(&mut runs, on_luna(&luna));
    assert!(state(&mut runs, 1, 1, 1, Phase::Thinking).visible);
    runs.set_screen_holds(off());
    assert_eq!(runs.hold_screen_text(), Some(Text::ScreenNotIncludedModel));

    let mut runs = ready();
    runs.set_screen_holds(blind());
    begun(&mut runs, ScreenTarget::Unsettled);
    runs.set_screen_holds(off());
    assert_eq!(runs.hold_screen_text(), None);
}
