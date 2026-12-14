//! The words custody may still bring home, kept by turn apart from the selection.

use kumochi_protocol::message::{
    AudioSession, Deleted, ErrorKey, Incarnation, Phase, RunId, RunOrigin, ThreadId,
};

use super::Runs;

const MAIN: ThreadId = ThreadId(1);
const TASK: ThreadId = ThreadId(2);

fn connected() -> Runs {
    let mut runs = Runs::default();
    runs.met(Incarnation(1));
    runs.connected(PAIR);
    runs.settings(MAIN);
    runs.apply_scenes(&[]).expect("valid");
    runs
}

/// Sends `text` to the selection and claims it; returns its turn.
fn claimed(runs: &mut Runs, text: &str) -> u32 {
    runs.submit_claimed(text, AudioSession::QueuedRequired, None, |_| true)
        .expect("sent")
}

fn named(runs: &mut Runs, turn: u32, run: u64, thread: ThreadId) {
    runs.apply_state(
        RunId(run),
        thread,
        Phase::Thinking,
        Some(RunOrigin::Typed { turn }),
    );
}

const PAIR: u64 = 1;

fn text(runs: &mut Runs, turn: u32) -> Option<String> {
    runs.returned(PAIR, turn)
        .map(|text| text.as_str().to_owned())
}

#[test]
fn the_older_of_two_named_turns_still_has_its_words_when_it_fails() {
    let mut runs = connected();
    let kumo = claimed(&mut runs, "for kumo");
    named(&mut runs, kumo, 10, MAIN);
    assert!(runs.select_thread(Some(TASK)));
    let task = claimed(&mut runs, "for the task");
    named(&mut runs, task, 11, TASK);
    // The pump reads the words before it applies the failure.
    assert_eq!(text(&mut runs, kumo).as_deref(), Some("for kumo"));
    let _ = runs.apply_run_state(
        RunId(10),
        MAIN,
        Phase::Failed,
        Some(ErrorKey::SignInNeeded.into()),
        None,
    );
    assert_eq!(text(&mut runs, kumo), None, "given back once");
    assert_eq!(text(&mut runs, task).as_deref(), Some("for the task"));
}

#[test]
fn a_refused_turn_has_its_words_after_a_switch_and_a_newer_send_elsewhere() {
    let mut runs = connected();
    let first = claimed(&mut runs, "first");
    assert!(runs.select_thread(Some(TASK)));
    let second = claimed(&mut runs, "second");
    runs.refused(first, Some(MAIN));
    assert_eq!(text(&mut runs, first).as_deref(), Some("first"));
    assert_eq!(text(&mut runs, second).as_deref(), Some("second"));
    assert_eq!(text(&mut runs, first), None);
}

#[test]
fn answering_any_end_a_stop_a_delete_and_a_lost_pair_let_the_words_go() {
    for end in [
        Phase::Answering,
        Phase::Done,
        Phase::Interrupted,
        Phase::Failed,
    ] {
        let mut runs = connected();
        let turn = claimed(&mut runs, "words");
        named(&mut runs, turn, 10, MAIN);
        runs.apply_state(RunId(10), MAIN, end, None);
        assert_eq!(text(&mut runs, turn), None, "{end:?}");
    }

    let mut runs = connected();
    let turn = claimed(&mut runs, "words");
    let _ = runs.stop();
    assert_eq!(text(&mut runs, turn), None, "Esc");

    let mut runs = connected();
    let turn = claimed(&mut runs, "words");
    runs.disconnected();
    assert_eq!(text(&mut runs, turn), None, "a lost pair");

    let mut runs = connected();
    let turn = claimed(&mut runs, "words");
    runs.dispose(turn);
    assert_eq!(text(&mut runs, turn), None, "disposed");
}

#[test]
fn only_a_delete_the_brain_kept_lets_a_tasks_words_go() {
    for (outcome, kept) in [
        (Deleted::NotHidden, true),
        (Deleted::Hidden, false),
        (Deleted::Removed, false),
    ] {
        let mut runs = connected();
        assert!(runs.select_thread(Some(TASK)));
        let turn = claimed(&mut runs, "for the task");
        assert!(runs.select_thread(Some(MAIN)));
        let other = claimed(&mut runs, "for kumo");
        named(&mut runs, turn, 10, TASK);
        assert!(runs.confirm_delete(TASK));
        let _ = runs.deleted(TASK, outcome, None);
        assert_eq!(text(&mut runs, turn).is_some(), kept, "{outcome:?}");
        assert_eq!(text(&mut runs, other).as_deref(), Some("for kumo"));
    }
}

#[test]
fn a_turn_that_never_went_is_not_claimed() {
    let mut runs = connected();
    assert_eq!(
        runs.submit_claimed("words", AudioSession::QueuedRequired, None, |_| false),
        Err(super::Refused::Offline)
    );
    assert_eq!(text(&mut runs, 1), None);
}

#[test]
fn claimed_words_never_show_under_debug() {
    let mut runs = connected();
    let _ = claimed(&mut runs, "SENTINEL-7f3a");
    let shown = format!("{runs:?}");
    assert!(!shown.contains("SENTINEL"), "{shown}");
    assert!(!shown.as_bytes().windows(8).any(|w| w == b"SENTINEL"));
}

#[test]
fn a_new_pair_never_answers_with_an_old_pairs_words() {
    let mut runs = connected();
    let turn = claimed(&mut runs, "old pair");
    runs.connected(PAIR + 1);
    runs.settings(MAIN);
    assert_eq!(runs.returned(PAIR, turn), None, "cleared on connect");
    let again = claimed(&mut runs, "new pair");
    assert_eq!(again, turn, "turn numbers restart on each pair");
    assert_eq!(runs.returned(PAIR, again), None, "keyed by pair too");
    assert_eq!(
        runs.returned(PAIR + 1, again)
            .map(|t| t.as_str().to_owned())
            .as_deref(),
        Some("new pair")
    );
}

#[test]
fn a_refused_send_and_stop_it_has_its_words() {
    use kumochi_protocol::message::WorkingTask;

    let mut runs = connected();
    let working = WorkingTask {
        thread: ThreadId(8),
        run: RunId(2),
    };
    runs.apply_state(working.run, working.thread, Phase::Thinking, None);
    assert!(runs.select_thread(Some(TASK)));
    let offer = runs
        .offer_task_replacement("stop it")
        .expect("admitted")
        .expect("a task works");
    let turn = runs
        .submit_claimed("stop it", AudioSession::QueuedRequired, Some(offer), |_| {
            true
        })
        .expect("sent");
    runs.refused(turn, Some(TASK));
    assert_eq!(text(&mut runs, turn).as_deref(), Some("stop it"));
}

#[test]
fn a_cleared_main_chat_lets_its_words_go() {
    use kumochi_protocol::message::{ClearChatOutcome, ControlToBrain};

    let mut runs = connected();
    let turn = claimed(&mut runs, "for kumo");
    let mut request = 0;
    runs.confirm_clear_main_chat(|control| {
        if let ControlToBrain::ClearMainChat { request: sent, .. } = control {
            request = sent;
        }
        true
    })
    .expect("a clear starts");
    let _ = runs.main_chat_cleared(
        PAIR,
        request,
        MAIN,
        ClearChatOutcome::CleanupPending { last_run: None },
    );
    assert_eq!(text(&mut runs, turn), None);
}
