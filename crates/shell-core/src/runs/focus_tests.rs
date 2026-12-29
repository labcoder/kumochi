//! A run's `Focus`, as [`Runs`] fences it.

use kumochi_protocol::message::{GestureId, Incarnation, Phase, RunId, RunOrigin, ThreadId};

use super::{HoldState, Runs, ScreenTarget, Target};

const KUMO: ThreadId = ThreadId(1);
const TASK: ThreadId = ThreadId(9);

fn submit(runs: &mut Runs, typed: &str) {
    runs.submit(typed, |_| true).expect("sent");
}

/// Connected to Kumo, with `turns` typed turns sent from Kumo's thread.
fn typed(turns: usize) -> Runs {
    let mut runs = Runs::default();
    runs.met(Incarnation(1));
    runs.connected(1);
    runs.settings(KUMO);
    for _ in 0..turns {
        submit(&mut runs, "go there");
    }
    runs
}

fn named(runs: &mut Runs, run: u64, origin: Option<RunOrigin>) {
    runs.apply_state(RunId(run), KUMO, Phase::Thinking, origin);
}

#[test]
fn the_newest_typed_run_moves_the_input_and_a_stopped_one_does_not() {
    let mut runs = typed(1);
    named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
    let revision = runs.revision();
    assert!(runs.focus(RunId(1), TASK));
    assert_eq!(runs.target(), Target::Task(TASK));
    assert_eq!(runs.revision(), revision + 1);

    let mut runs = typed(1);
    named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
    assert!(runs.stop().run.is_some());
    assert!(!runs.focus(RunId(1), TASK));
    assert_eq!(runs.target(), Target::Kumo);
}

#[test]
fn with_two_turns_pending_only_the_run_answering_the_last_moves_the_input() {
    let mut runs = typed(2);
    named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
    assert!(!runs.focus(RunId(1), TASK), "a turn was sent after its own");
    assert_eq!(runs.target(), Target::Kumo);
    named(&mut runs, 2, Some(RunOrigin::Typed { turn: 2 }));
    assert!(!runs.focus(RunId(1), TASK), "no longer the newest run");
    assert!(runs.focus(RunId(2), TASK));
    assert_eq!(runs.target(), Target::Task(TASK));
}

#[test]
fn a_newer_turn_the_brain_refused_still_makes_the_old_focus_stale() {
    let mut runs = typed(1);
    named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
    submit(&mut runs, "a newer turn");
    assert!(!runs.focus(RunId(1), TASK));
    assert_eq!(runs.target(), Target::Kumo);
    runs.refused(2, Some(KUMO), None);
    let revision = runs.revision();
    assert!(!runs.focus(RunId(1), TASK));
    assert_eq!(runs.target(), Target::Kumo);
    assert_eq!(runs.revision(), revision);
    submit(&mut runs, "again");
    named(&mut runs, 2, Some(RunOrigin::Typed { turn: 3 }));
    assert!(runs.focus(RunId(2), TASK));
    assert_eq!(runs.target(), Target::Task(TASK));
}

#[test]
fn a_manual_switch_or_an_unsolicited_run_keeps_the_input_where_it_is() {
    let mut runs = typed(1);
    named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
    assert!(runs.select_thread(Some(ThreadId(7))));
    assert!(!runs.focus(RunId(1), TASK));
    assert_eq!(runs.target(), Target::Task(ThreadId(7)));

    let mut runs = typed(0);
    named(&mut runs, 1, None);
    assert!(
        !runs.focus(RunId(1), TASK),
        "no turn of this connection named it"
    );
    assert_eq!(runs.target(), Target::Kumo);
}

#[test]
fn a_reconnect_fences_the_last_connections_run_and_its_numbering_restarts() {
    let mut runs = typed(1);
    named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
    runs.disconnected();
    runs.met(Incarnation(1));
    runs.connected(2);
    runs.settings(KUMO);
    assert!(!runs.focus(RunId(1), TASK), "the same brain's old run");
    submit(&mut runs, "again");
    named(&mut runs, 2, Some(RunOrigin::Typed { turn: 1 }));
    assert!(runs.focus(RunId(2), TASK), "turn 1 of the new connection");

    let mut runs = typed(1);
    named(&mut runs, 3, Some(RunOrigin::Typed { turn: 1 }));
    runs.disconnected();
    runs.met(Incarnation(2));
    runs.connected(2);
    runs.settings(KUMO);
    assert!(!runs.focus(RunId(3), TASK), "a new brain hasn't named it");
    submit(&mut runs, "again");
    named(&mut runs, 3, Some(RunOrigin::Typed { turn: 1 }));
    assert!(
        runs.focus(RunId(3), TASK),
        "the new brain's run reusing the id"
    );
}

const SPOKEN: Option<RunOrigin> = Some(RunOrigin::Hold {
    gesture: GestureId(1),
});

fn hold(runs: &mut Runs, gesture: u32) {
    let begun = runs.begin_screen_hold(GestureId(gesture), 0, ScreenTarget::Unsettled, None);
    assert!(begun.is_ok(), "the hold began");
}

/// Mutation: let only a typed turn's run move the input, or drop the hold that asked.
#[test]
fn a_spoken_request_moves_the_input_and_its_own_hold_goes_on() {
    let mut runs = typed(0);
    hold(&mut runs, 1);
    named(&mut runs, 1, SPOKEN);
    assert!(runs.focus(RunId(1), TASK));
    assert_eq!(runs.target(), Target::Task(TASK));
    assert_eq!(runs.pending_hold_cancel(), None, "the move cancels nothing");
    let applied = runs.apply_state(RunId(1), KUMO, Phase::Answering, None);
    assert_eq!(applied.hold, Some(HoldState::Ended(GestureId(1))));
}

/// Anything the person did since outdates the request. Mutation: drop any one of the checks.
#[test]
fn nothing_moves_once_the_person_did_something_else() {
    type Did = fn(&mut Runs);
    let since: [(&str, Did); 5] = [
        ("a tab change", Runs::tab_changed),
        ("a later message", |runs| submit(runs, "and another")),
        ("a later hold", |runs| hold(runs, 2)),
        ("another task", |runs| {
            assert!(runs.select_thread(Some(ThreadId(7))));
        }),
        ("Esc", |runs| assert!(runs.stop().run.is_some())),
    ];
    for (what, did) in since {
        for spoken in [false, true] {
            let mut runs = typed(usize::from(!spoken));
            if spoken {
                hold(&mut runs, 1);
                named(&mut runs, 1, SPOKEN);
                runs.apply_state(RunId(1), KUMO, Phase::Answering, None);
            } else {
                named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
            }
            did(&mut runs);
            let before = runs.target();
            assert!(!runs.focus(RunId(1), TASK), "{what}, spoken: {spoken}");
            assert_eq!(runs.target(), before, "{what}, spoken: {spoken}");
        }
    }
}

/// A tab changed before the request says nothing about it. Mutation: never move after one.
#[test]
fn a_tab_change_before_the_request_leaves_it_alone() {
    let mut runs = typed(0);
    runs.tab_changed();
    submit(&mut runs, "go there");
    named(&mut runs, 1, Some(RunOrigin::Typed { turn: 1 }));
    assert!(runs.focus(RunId(1), TASK));

    let mut runs = typed(0);
    runs.tab_changed();
    hold(&mut runs, 1);
    named(&mut runs, 1, SPOKEN);
    assert!(runs.focus(RunId(1), TASK));
}
