//! A local task's request: its own turns, answers and rounds, nothing a build adds.

use kumochi_protocol::message::{ChoiceRead, ConnectionKind};

use super::*;
use crate::context::local::build_local;
use crate::dispatch::ToolOutput;

fn local() -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new("local-model").expect("slug"),
        effort: Effort::Low,
        connection: ConnectionKind::LocalChat,
    }
}

/// Saves `thread` on the local route and binds it to the server whose tag the test runs carry.
fn on_local(world: &mut World, thread: ThreadId) {
    assert!(matches!(
        world
            .store
            .set_model(thread, Some(&local()))
            .expect("saved"),
        ChoiceRead::Found { .. }
    ));
    bind(world, thread, Some(&ConnectionTag(7).0.to_be_bytes()));
}

fn bind(world: &World, thread: ThreadId, tag: Option<&[u8]>) {
    world
        .store
        .conn_for_tests()
        .execute(
            "UPDATE threads SET local_tag = ?2 WHERE id = ?1",
            rusqlite::params![i64::try_from(thread.0).expect("small"), tag],
        )
        .expect("bound");
}

fn local_snapshot(task: ThreadId) -> RunSnapshot {
    RunSnapshot {
        choice: Some(local()),
        ..snapshot(Origin::Task(task), Some("Oscar"))
    }
}

fn built(
    world: &World,
    run: &RunSnapshot,
    turn: (ThreadId, RunId),
    bound: usize,
) -> Result<Built, BuildError> {
    let reader = Connection::open(world.scratch.db()).expect("reader");
    build_local(
        Snapshot::begin(&reader).expect("snapshot"),
        run,
        turn.0,
        turn.1,
        bound,
    )
}

#[test]
fn a_local_task_sends_its_own_turns_and_answers_alone() {
    let mut world = world("ctx-local");
    let (task, _) = world.run(None, "first ask", Some("first answer"));
    on_local(&mut world, task);
    let (_, current) = world.run(Some(task), "second ask", None);
    let run = local_snapshot(task);
    let built = built(&world, &run, (task, current), BOUND).expect("built");
    assert_eq!(
        built.request.input,
        vec![
            message(Role::User, "first ask"),
            message(Role::Assistant, "first answer"),
            message(Role::User, "second ask"),
        ]
    );
    assert_eq!(built.request.choice, Some(local()));
    assert_eq!(built.sources, vec![task]);
    let cloud = world
        .build(&run, (task, current), Supplied::default(), BOUND)
        .expect("the cloud build");
    assert_eq!(built.request.instructions, cloud.request.instructions);
}

/// A local task's own stored round replays as its call and result between the round's text, and
/// the model is offered `draw` alone.
#[test]
fn a_local_task_replays_its_own_rounds_and_is_offered_draw_alone() {
    let mut world = world("ctx-local-rounds");
    let (task, _) = world.run(None, "first ask", None);
    on_local(&mut world, task);
    let (_, high) = world.store.high_water().expect("ids");
    let drawn = RunId(high.0 + 1);
    world
        .store
        .begin_turn(task, None, drawn, "draw a box")
        .expect("turn");
    let call = br#"{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{}"}}"#;
    world
        .store
        .append_round(
            (task, drawn),
            Route {
                kind: ConnectionKind::LocalChat,
                tag: ConnectionTag(7),
            },
            Some("Drawing."),
            &[Opaque::new(call.to_vec()).expect("small")],
            &[(
                CallId::new("call_0").expect("call"),
                ToolOutput::Text("drawn".to_owned()),
            )],
        )
        .expect("a local round");
    world
        .store
        .end_run(
            task,
            drawn,
            &[NewEvent {
                kind: EventKind::AssistantText,
                text: Some("Done."),
                body: None,
            }],
            RunEnd::Done,
        )
        .expect("ended");
    let (_, current) = world.run(Some(task), "next", None);
    let built = built(&world, &local_snapshot(task), (task, current), BOUND).expect("built");
    let stored =
        br#"{"function":{"arguments":"{}","name":"draw"},"id":"call_0","type":"function"}"#;
    assert_eq!(
        built.request.input,
        vec![
            message(Role::User, "first ask"),
            message(Role::User, "draw a box"),
            message(Role::Assistant, "Drawing."),
            InputItem::Native(Opaque::new(stored.to_vec()).expect("small")),
            InputItem::FunctionOutput {
                call: CallId::new("call_0").expect("call"),
                output: "drawn".to_owned(),
            },
            message(Role::Assistant, "Done."),
            message(Role::User, "next"),
        ]
    );
    let offered: Vec<_> = built.request.tools.iter().map(|tool| tool.name).collect();
    assert_eq!(offered, ["draw"]);
}

/// A repair note, or a stored round from another route, another server or in a shape the chat
/// encoder can't send back, may carry more than the task's own words.
#[test]
fn a_local_task_holding_what_it_cannot_carry_builds_nothing() {
    let local_call =
        r#"{"id":"call_1","type":"function","function":{"name":"draw","arguments":"{}"}}"#;
    let round = |connection: u64, kind: &str, item: &str| {
        format!(r#"{{"connection":{connection},"kind":"{kind}","item":{item}}}"#)
    };
    for (row, kind, body) in [
        ("repair note", EventKind::Note, None),
        (
            "a ChatGPT round",
            EventKind::OutputItem,
            Some(round(
                7,
                "chatgpt",
                r#"{"type":"function_call","call_id":"call_1","name":"draw","arguments":"{}"}"#,
            )),
        ),
        (
            "another server's round",
            EventKind::OutputItem,
            Some(round(9, "local_chat", local_call)),
        ),
        (
            "not a call",
            EventKind::OutputItem,
            Some(round(7, "local_chat", r#"{"type":"message"}"#)),
        ),
    ] {
        let mut world = world("ctx-local-content");
        let (task, _) = world.run(None, "ask", None);
        on_local(&mut world, task);
        let (_, high) = world.store.high_water().expect("ids");
        let drawn = RunId(high.0 + 1);
        world
            .store
            .begin_turn(task, None, drawn, "draw")
            .expect("turn");
        world
            .store
            .end_run(
                task,
                drawn,
                &[NewEvent {
                    kind,
                    text: Some("drawn"),
                    body: body.as_deref(),
                }],
                RunEnd::Done,
            )
            .expect("ended");
        let (_, next) = world.run(Some(task), "next", None);
        assert!(
            matches!(
                built(&world, &local_snapshot(task), (task, next), BOUND),
                Err(BuildError::LocalContent)
            ),
            "{row}"
        );
    }
}

#[test]
fn only_a_live_task_on_its_own_local_route_builds() {
    let mut world = world("ctx-local-unbound");
    let main = world.main;
    let (inherits, inherits_run) = world.run(None, "ask", None);
    let (cloud, cloud_run) = world.run(None, "ask", None);
    assert!(matches!(
        world
            .store
            .set_model(
                cloud,
                Some(&ModelChoice {
                    connection: ConnectionKind::ChatGpt,
                    ..local()
                })
            )
            .expect("saved"),
        ChoiceRead::Found { .. }
    ));
    for (thread, run) in [(inherits, inherits_run), (cloud, cloud_run)] {
        assert!(matches!(
            built(&world, &local_snapshot(thread), (thread, run), BOUND),
            Err(BuildError::Unbound)
        ));
    }
    on_local(&mut world, main);
    let (_, kumo) = world.run(Some(main), "ask", None);
    let mut run = local_snapshot(main);
    run.origin = Origin::Kumo;
    assert!(matches!(
        built(&world, &run, (main, kumo), BOUND),
        Err(BuildError::Origin)
    ));
}

#[test]
fn older_runs_go_first_and_an_oversized_turn_has_no_room() {
    let mut world = world("ctx-local-bound");
    let (task, _) = world.run(None, "older", Some("older answer"));
    on_local(&mut world, task);
    let (_, current) = world.run(Some(task), "current", None);
    let run = local_snapshot(task);
    let whole = crate::context::bound::request_bytes(
        &built(&world, &run, (task, current), BOUND)
            .expect("built")
            .request,
    );
    let current_only = vec![message(Role::User, "current")];
    let short = built(&world, &run, (task, current), whole - 1).expect("built");
    assert_eq!(short.request.input, current_only);
    let alone = crate::context::bound::request_bytes(&short.request);
    assert!(matches!(
        built(&world, &run, (task, current), alone - 1),
        Err(BuildError::TooLarge { room: None })
    ));
}

/// A run too big for the room ends the history there: no older run fills in behind it.
#[test]
fn no_older_run_is_kept_past_one_that_did_not_fit() {
    let mut world = world("ctx-local-gap");
    let (task, _) = world.run(None, "oldest", Some("oldest answer"));
    on_local(&mut world, task);
    world.run(Some(task), &"x".repeat(4096), None);
    let (_, current) = world.run(Some(task), "current", None);
    let run = local_snapshot(task);
    let whole = crate::context::bound::request_bytes(
        &built(&world, &run, (task, current), BOUND)
            .expect("built")
            .request,
    );
    // One byte short of the newer two runs, with room left that the oldest alone would fit.
    let oldest = [
        message(Role::User, "oldest"),
        message(Role::Assistant, "oldest answer"),
    ]
    .iter()
    .map(crate::context::bound::item_bytes)
    .sum::<usize>();
    let short = built(&world, &run, (task, current), whole - oldest - 1).expect("built");
    assert_eq!(short.request.input, vec![message(Role::User, "current")]);
}

/// A local task builds only for the server it's bound to: never for another server's run, the
/// zero tag, or while it's unbound.
#[test]
fn a_local_task_builds_only_for_the_server_it_is_bound_to() {
    let mut world = world("ctx-local-bound");
    let (task, _) = world.run(None, "first ask", Some("first answer"));
    on_local(&mut world, task);
    let (_, current) = world.run(Some(task), "second ask", None);
    let at = |tag| RunSnapshot {
        connection: ConnectionTag(tag),
        ..local_snapshot(task)
    };
    assert!(built(&world, &at(7), (task, current), BOUND).is_ok());
    for tag in [9, 0] {
        assert!(
            matches!(
                built(&world, &at(tag), (task, current), BOUND),
                Err(BuildError::Unbound)
            ),
            "{tag}"
        );
    }
    bind(&world, task, None);
    assert!(matches!(
        built(&world, &at(7), (task, current), BOUND),
        Err(BuildError::Unbound)
    ));
}

/// A Kumo run's history result never quotes a local task, by an old reference or any other, while
/// a cloud task beside it is still quoted.
#[test]
fn kumo_never_quotes_a_local_tasks_history() {
    let mut world = world("ctx-local-quote");
    let main = world.main;
    let (task, _) = world.run(None, "secret of the local task", None);
    let task_ids = world.events(task);
    on_local(&mut world, task);
    let (cloud, _) = world.run(None, "cloud ask", None);
    let cloud_ids = world.events(cloud);
    let (_, kumo_run) = world.run(Some(main), "ask", None);
    let last = *world.events(main).last().expect("an event");
    let supplied = Supplied {
        summary: None,
        items: history(
            kumo_run,
            last,
            vec![whole(&task_ids, task), whole(&cloud_ids, cloud)],
        ),
        ..Supplied::default()
    };
    let built = world
        .build(
            &snapshot(Origin::Kumo, None),
            (main, kumo_run),
            supplied,
            BOUND,
        )
        .expect("built");
    let quoted = quoted(&built);
    assert_eq!(quoted[0], json!({ "task": task.0, "note": UNAVAILABLE }));
    assert_eq!(quoted[1]["text"], "user: cloud ask");
    assert_eq!(built.sources, [main, cloud]);
    assert!(!format!("{:?}", built.request).contains("secret"));
    assert!(
        !serde_json::to_string(&quoted)
            .expect("json")
            .contains("secret")
    );
}
