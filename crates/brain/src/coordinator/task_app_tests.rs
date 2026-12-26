//! The app a typed turn's new task is linked to: only that turn's store write carries it.

use kumochi_protocol::message::{AppName, ThreadId};

use super::{T, admit, fresh};
use crate::coordinator::{Coordinator, Effect, Input, StoreOp};

const APP: &str = "zqxapp Notes";

fn app(name: &str) -> AppName {
    AppName::new(name).expect("a name")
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

/// Takes `input` as the runtime does, with a name for typed turn `named`, and gives the app each
/// turn it stores carries.
fn begun(core: &mut Coordinator, named: Option<u32>, input: Input) -> Vec<Option<AppName>> {
    core.name_app(named.map(|turn| (turn, app(APP))));
    let effects = core.handle(input).expect("never stale");
    apps(effects)
}

/// The app of each turn `effects` store.
fn apps(effects: Vec<Effect>) -> Vec<Option<AppName>> {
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
    begun(core, None, typed(2, None, "next"))
}

/// Mutation: write no name, or let a turn with no name keep the last one.
#[test]
fn a_new_task_takes_the_app_that_came_with_its_turn_and_no_later_one_does() {
    for first in [typed(1, None, "hi"), local(1)] {
        let mut core = fresh();
        assert_eq!(begun(&mut core, Some(1), first), vec![Some(app(APP))]);
        assert_eq!(begun_next(&mut core), vec![None]);
    }
}

/// A name with a turn that starts no task, a refused one, or another turn's number is dropped with
/// that turn, even when the next one does start a task. Mutation, one each: skip the new task's
/// check, the number's, or let a turn with no name keep the last one.
#[test]
fn an_app_whose_turn_starts_no_task_leaves_nothing_behind() {
    let ask = Input::Ask {
        turn: 1,
        scene: kumochi_protocol::message::SceneId(9),
        element: kumochi_scene::Handle::new(1, 0).expect("a handle"),
    };
    for (row, named, first, stored) in [
        ("an open task", 1, typed(1, Some(T), "hi"), vec![None]),
        ("a blank turn", 1, typed(1, None, " \n"), vec![]),
        ("the next number", 2, typed(1, None, "hi"), vec![None]),
        ("an older number", 0, typed(1, None, "hi"), vec![None]),
        ("an ask about a drawing", 1, ask, vec![]),
    ] {
        let mut core = fresh();
        assert_eq!(begun(&mut core, Some(named), first), stored, "{row}");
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
        core.name_app(Some((1, app(APP))));
        end(&mut core);
        let effects = core.handle(typed(1, None, "hi")).expect("never stale");
        assert_eq!(apps(effects), vec![None]);
    }
}

#[test]
fn an_apps_name_is_never_in_debug() {
    let mut core = fresh();
    core.name_app(Some((1, app(APP))));
    let shown = format!(
        "{:?}",
        core.handle(typed(1, None, "hi")).expect("never stale")
    );
    crate::test_support::assert_no_preview(&shown, APP);
    assert!(shown.contains("AppName(len=12)"), "{shown}");
}
