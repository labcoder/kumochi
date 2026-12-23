//! The app a typed turn's new task is linked to: only that turn's store write carries it.

use kumochi_protocol::message::{AppName, ThreadId};

use super::{T, admit, fresh};
use crate::coordinator::{Coordinator, Effect, Input, StoreOp};

const APP: &str = "zqxapp Notes";

fn app(name: &str) -> AppName {
    AppName::new(name).expect("a name")
}

/// `turn` as the reader queues it with a name for typed turn `named`.
fn linked(named: u32, name: &str, turn: Input) -> Input {
    Input::Linked {
        app: (named, app(name)),
        turn: Box::new(turn),
    }
}

fn typed(turn: u32, thread: Option<ThreadId>, text: &str) -> Input {
    Input::Turn {
        turn,
        thread,
        text: text.into(),
    }
}

fn local(turn: u32) -> Input {
    Input::LocalTurn {
        turn,
        thread: None,
        working: None,
        sent_on: None,
        text: "hi".into(),
    }
}

/// Takes `input` as the runtime does, and gives the app each turn it stores carries.
fn begun(core: &mut Coordinator, input: Input) -> Vec<Option<AppName>> {
    let input = core.name_app(input);
    let effects = core.handle(input).expect("never stale");
    effects
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Store(StoreOp::BeginTurn { app, .. }) => Some(app),
            _ => None,
        })
        .collect()
}

/// Starts another new task as typed turn 2, once the first turn's run, if it began one, is over.
fn begun_next(core: &mut Coordinator) -> Vec<Option<AppName>> {
    if let Some(run) = core.current_run() {
        admit(core, run);
        core.handle(Input::Stop {
            run,
            revealed: Vec::new(),
        })
        .expect("current");
    }
    begun(core, typed(2, None, "next"))
}

/// Mutation: write the name on any turn, or keep it once its turn is stored.
#[test]
fn a_new_task_takes_the_app_that_came_with_its_turn_and_no_later_one_does() {
    for first in [typed(1, None, "hi"), local(1)] {
        let mut core = fresh();
        assert_eq!(
            begun(&mut core, linked(1, APP, first)),
            vec![Some(app(APP))]
        );
        assert_eq!(begun_next(&mut core), vec![None]);
    }
}

/// A name with a turn that starts no task, a refused one, or another turn's number is dropped with
/// that turn, even when the next one does start a task. Mutation, one each: skip the new task's
/// check, the number's, or the drop after a turn.
#[test]
fn an_app_whose_turn_starts_no_task_leaves_nothing_behind() {
    for (row, first, stored) in [
        (
            "an open task",
            linked(1, APP, typed(1, Some(T), "hi")),
            vec![None],
        ),
        (
            "a blank turn",
            linked(1, APP, typed(1, None, " \n")),
            vec![],
        ),
        (
            "the next number",
            linked(2, APP, typed(1, None, "hi")),
            vec![None],
        ),
        (
            "an older number",
            linked(0, APP, typed(1, None, "hi")),
            vec![None],
        ),
        (
            "an ask about a drawing",
            linked(
                1,
                APP,
                Input::Ask {
                    turn: 1,
                    scene: kumochi_protocol::message::SceneId(9),
                    element: kumochi_scene::Handle::new(1, 0).expect("a handle"),
                },
            ),
            vec![],
        ),
    ] {
        let mut core = fresh();
        assert_eq!(begun(&mut core, first), stored, "{row}");
        assert_eq!(begun_next(&mut core), vec![None], "{row}");
    }
}

/// A name whose turn the pair's end cut off is gone for the next pair's turns, which count from 1
/// again. Mutation: keep it across pairs.
#[test]
fn an_app_never_outlives_its_pair() {
    let ends: [fn(&mut Coordinator); 2] = [
        |core| {
            core.handle(Input::ShellLost).expect("never stale");
        },
        Coordinator::begin_session,
    ];
    for end in ends {
        let mut core = fresh();
        let _unhandled = core.name_app(linked(1, APP, typed(1, None, "hi")));
        end(&mut core);
        assert_eq!(begun(&mut core, typed(1, None, "hi")), vec![None]);
    }
}

#[test]
fn an_apps_name_is_never_in_debug() {
    let mut core = fresh();
    let input = linked(1, APP, typed(1, None, "hi"));
    let queued = format!("{input:?}");
    let input = core.name_app(input);
    let effects = format!("{:?}", core.handle(input).expect("never stale"));
    for shown in [queued, effects] {
        crate::test_support::assert_no_preview(&shown, APP);
        assert!(shown.contains("AppName(len=12)"), "{shown}");
    }
}
