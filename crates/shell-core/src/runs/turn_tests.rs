use kumochi_protocol::message::{
    CallOutcome, DataToShell, PageEventKind, Phase, RunId, ThreadId, Tool, Work,
};

use super::{Entry, Tally, Turn};
use crate::runs::Runs;

fn text(delta: &str) -> DataToShell {
    DataToShell::AssistantText {
        run: RunId(1),
        delta: delta.into(),
    }
}

fn work(work: Work) -> DataToShell {
    DataToShell::Work {
        run: RunId(1),
        work,
    }
}

fn call(call: u32, outcome: Option<CallOutcome>) -> Entry {
    Entry::Call {
        call,
        tool: Tool::Draw,
        outcome,
    }
}

#[test]
fn work_anchors_at_the_delivered_byte_whatever_the_text_retention_keeps() {
    // 5,200 bytes of two-byte characters: past the presence's 4,096-byte tail.
    let long = "é".repeat(2_600);
    for mut runs in [Runs::default(), Runs::for_chat_history()] {
        runs.apply_state(RunId(1), ThreadId(1), Phase::Answering, None);
        for message in [
            text(&long),
            work(Work::Note("rejected".into())),
            work(Work::CallStarted {
                call: 0,
                tool: Tool::Draw,
            }),
            text("Fertig"),
        ] {
            runs.apply_data(message, 1);
        }
        let shown = runs.shown().expect("the run shows");
        let anchors: Vec<_> = shown.turn.groups().iter().map(|(at, _)| *at).collect();
        assert_eq!(
            (anchors.as_slice(), shown.turn.reply()),
            (&[5_200][..], 5_206)
        );
    }
    let mut runs = Runs::for_chat_history();
    runs.apply_state(RunId(1), ThreadId(1), Phase::Answering, None);
    for message in [
        text(&long),
        work(Work::Note("rejected".into())),
        text("Fertig"),
    ] {
        runs.apply_data(message, 1);
    }
    let shown = runs.shown().expect("the run shows");
    assert_eq!(
        [shown.part(0), shown.part(1)],
        [(long.as_str(), false), ("Fertig", false)]
    );
}

#[test]
fn a_note_runs_until_another_frame_and_calls_end_by_their_number() {
    let mut turn = Turn::default();
    for frame in [
        Work::CallStarted {
            call: 0,
            tool: Tool::Draw,
        },
        Work::Note("first ".into()),
        Work::Note("half".into()),
        Work::CallStarted {
            call: 1,
            tool: Tool::Draw,
        },
        Work::CallEnded {
            call: 0,
            outcome: CallOutcome::Error,
        },
        Work::Note("second".into()),
        Work::CallEnded {
            call: 1,
            outcome: CallOutcome::Done,
        },
        Work::CallEnded {
            call: 7,
            outcome: CallOutcome::Done,
        },
        Work::Note("third".into()),
    ] {
        turn.work(frame);
    }
    turn.text(3);
    turn.work(Work::Note("after".into()));

    let groups = turn.groups();
    assert_eq!(groups.len(), 2);
    assert_eq!(
        groups[0].1.entries(),
        [
            call(0, Some(CallOutcome::Error)),
            Entry::Note("first half".into()),
            call(1, Some(CallOutcome::Done)),
            Entry::Note("second".into()),
            Entry::Note("third".into()),
        ]
    );
    assert_eq!(
        (groups[1].0, groups[1].1.entries()),
        (3, &[Entry::Note("after".into())][..])
    );
    assert!(turn.ends_with_work());
}

#[test]
fn a_turn_never_formats_its_notes() {
    const SECRET: &str = "note-sentinel-7c1e";
    let mut runs = Runs::for_chat_history();
    runs.apply_state(RunId(1), ThreadId(1), Phase::Answering, None);
    runs.apply_data(work(Work::Note(SECRET.into())), 1);
    let formatted = format!("{runs:?} {:?}", runs.shown());
    assert!(!formatted.contains(SECRET));
    let bytes = format!("{:?}", SECRET.as_bytes());
    assert!(!formatted.contains(bytes.trim_matches(['[', ']'])));
    assert!(formatted.contains("Note(18)"), "{formatted}");
}

#[test]
fn a_turn_that_ends_stops_the_calls_still_running() {
    for phase in [Phase::Done, Phase::Interrupted, Phase::Failed] {
        let mut runs = Runs::for_chat_history();
        runs.apply_state(RunId(1), ThreadId(1), Phase::Answering, None);
        for frame in [
            Work::CallStarted {
                call: 0,
                tool: Tool::Draw,
            },
            Work::CallStarted {
                call: 1,
                tool: Tool::Draw,
            },
            Work::CallEnded {
                call: 0,
                outcome: CallOutcome::Error,
            },
        ] {
            runs.apply_data(work(frame), 1);
        }
        runs.apply_state(RunId(1), ThreadId(1), phase, None);
        let shown = runs.shown().expect("the run shows");
        assert_eq!(
            shown.turn.groups()[0].1.entries(),
            [
                call(0, Some(CallOutcome::Error)),
                call(1, Some(CallOutcome::Stopped))
            ],
            "{phase:?}"
        );
    }
}

#[test]
fn a_call_whose_start_arrives_after_the_terminal_state_shows_stopped() {
    for phase in [Phase::Done, Phase::Interrupted, Phase::Failed] {
        let mut runs = Runs::for_chat_history();
        runs.apply_state(RunId(1), ThreadId(1), Phase::Answering, None);
        runs.apply_data(text("Drawing it."), 1);
        runs.apply_state(RunId(1), ThreadId(1), phase, None);
        runs.apply_data(
            work(Work::CallStarted {
                call: 0,
                tool: Tool::Draw,
            }),
            1,
        );
        let shown = runs.shown().expect("the run shows");
        assert_eq!(
            shown.turn.groups()[0].1.entries(),
            [call(0, Some(CallOutcome::Stopped))],
            "{phase:?}"
        );
    }
}

#[test]
fn a_call_that_arrives_before_any_text_of_an_ended_turn_shows_stopped() {
    let started = || {
        work(Work::CallStarted {
            call: 0,
            tool: Tool::Draw,
        })
    };
    for phase in [Phase::Done, Phase::Interrupted, Phase::Failed] {
        let mut answered = Runs::for_chat_history();
        answered.apply_state(RunId(1), ThreadId(1), Phase::Answering, None);
        answered.apply_state(RunId(1), ThreadId(1), phase, None);
        answered.apply_data(started(), 1);
        let mut held = Runs::for_chat_history();
        held.apply_data(started(), 1);
        held.apply_state(RunId(1), ThreadId(1), phase, None);
        for (case, runs) in [("named", answered), ("held", held)] {
            let shown = runs.shown().expect("the run shows");
            assert_eq!(
                shown.turn.groups()[0].1.entries(),
                [call(0, Some(CallOutcome::Stopped))],
                "{case} {phase:?}"
            );
        }
    }
}

#[test]
fn the_rows_change_on_each_frame_but_a_continued_note_or_growing_text() {
    let mut turn = Turn::default();
    let mut seen = turn.rows();
    let mut changes = Vec::new();
    let mut step = |turn: &mut Turn, apply: &dyn Fn(&mut Turn)| {
        apply(turn);
        changes.push(std::mem::replace(&mut seen, turn.rows()) != turn.rows());
    };
    step(&mut turn, &|t| t.text(5));
    step(&mut turn, &|t| {
        t.work(Work::CallStarted {
            call: 0,
            tool: Tool::Draw,
        });
    });
    step(&mut turn, &|t| t.work(Work::Note("a".into())));
    step(&mut turn, &|t| t.work(Work::Note("b".into())));
    step(&mut turn, &|t| t.text(3));
    step(&mut turn, &|t| t.text(3));
    step(&mut turn, &|t| {
        t.work(Work::CallEnded {
            call: 0,
            outcome: CallOutcome::Done,
        });
    });
    step(&mut turn, &|t| {
        t.work(Work::CallStarted {
            call: 1,
            tool: Tool::Draw,
        });
    });
    step(&mut turn, &Turn::end);
    step(&mut turn, &Turn::end);
    assert_eq!(
        changes,
        [
            false, true, true, false, true, false, true, true, true, false
        ]
    );
}

#[test]
fn an_opened_row_has_something_to_list_only_with_a_note_or_a_call() {
    let lists = |steps, calls, notes| {
        Tally {
            steps,
            calls,
            notes,
            ..Tally::default()
        }
        .lists()
    };
    assert_eq!(
        [
            lists(0, 0, 0),
            lists(3, 0, 0),
            lists(0, 1, 0),
            lists(0, 0, 1),
            lists(3, 1, 1)
        ],
        [false, false, true, true, true]
    );
}

/// The last drawing call decides whether the picture is a prefix: a redraw after a failed one
/// completes it, and a stop after a good one cuts it. Another tool's calls never decide. Mutation:
/// set the flag with `|=` instead of assigning it.
#[test]
fn the_last_drawing_call_decides_whether_the_steps_are_unfinished() {
    use CallOutcome::{Done, Error, Stopped};
    let calls = |calls: &[(Tool, CallOutcome)]| {
        let stored = {
            let mut tally = Tally::default();
            tally.count(&PageEventKind::SceneStep);
            for (call, &(tool, outcome)) in (0..).zip(calls) {
                tally.count(&PageEventKind::ToolCall {
                    call,
                    tool,
                    outcome,
                });
            }
            tally.drawing_unfinished
        };
        let mut turn = Turn::default();
        for (call, &(tool, outcome)) in (0..).zip(calls) {
            turn.work(Work::CallStarted { call, tool });
            turn.work(Work::CallEnded { call, outcome });
        }
        let live = turn
            .groups()
            .first()
            .is_some_and(|(_, group)| group.tally().drawing_unfinished);
        (stored, live)
    };
    let draw = Tool::Draw;
    assert_eq!(
        [
            calls(&[(draw, Stopped)]),
            calls(&[(draw, Error)]),
            calls(&[(draw, Done)]),
            calls(&[(draw, Error), (draw, Done)]),
            calls(&[(draw, Done), (draw, Stopped)]),
            calls(&[(draw, Stopped), (Tool::Other, Done)]),
            calls(&[(draw, Done), (Tool::Other, Stopped)]),
        ],
        [
            (true, true),
            (true, true),
            (false, false),
            (false, false),
            (true, true),
            (true, true),
            (false, false),
        ]
    );
}

/// A turn that ends stops its running drawing call, which leaves the picture unfinished.
#[test]
fn a_drawing_call_the_turn_ends_on_leaves_its_steps_unfinished() {
    let mut turn = Turn::default();
    turn.work(Work::CallStarted {
        call: 0,
        tool: Tool::Draw,
    });
    assert!(!turn.groups()[0].1.tally().drawing_unfinished);
    turn.end();
    assert!(turn.groups()[0].1.tally().drawing_unfinished);
}
