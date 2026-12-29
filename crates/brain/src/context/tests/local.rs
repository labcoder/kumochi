//! A local task's request: its own turns, answers and rounds, nothing a build adds.

use kumochi_protocol::message::{ChoiceRead, ConnectionKind};

use super::*;
use crate::context::local::build_local;
use crate::context::window::{Limits, Window};
use crate::dispatch::ToolOutput;

fn local() -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new("local-model").expect("slug"),
        effort: Effort::Low,
        connection: ConnectionKind::LocalChat,
    }
}

/// Saves `thread` on the local route.
fn on_local(world: &mut World, thread: ThreadId) {
    set(world, thread, ConnectionKind::LocalChat);
}

fn set(world: &mut World, thread: ThreadId, connection: ConnectionKind) {
    let choice = ModelChoice {
        connection,
        ..local()
    };
    let saved = world.store.set_model(thread, Some(&choice)).expect("saved");
    assert!(matches!(saved, ChoiceRead::Found { .. }), "{saved:?}");
}

/// Marks `run` as one stored for the server whose tag the test runs carry.
fn mark_local(world: &World, run: RunId, tag: u64) {
    world
        .store
        .conn_for_tests()
        .execute(
            "UPDATE runs SET cloud = 0, local_tag = ?2 WHERE id = ?1",
            rusqlite::params![i64::try_from(run.0).expect("small"), tag.to_be_bytes()],
        )
        .expect("marked");
}

/// [`World::run`] in `thread` for that server.
fn local_run(
    world: &mut World,
    thread: ThreadId,
    ask: &str,
    reply: Option<&str>,
) -> (ThreadId, RunId) {
    let (thread, run) = world.run(Some(thread), ask, reply);
    mark_local(world, run, 7);
    (thread, run)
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
    drawn(world, run, turn, &crate::drawing::Digest::default(), bound)
}

fn drawn(
    world: &World,
    run: &RunSnapshot,
    turn: (ThreadId, RunId),
    drawings: &crate::drawing::Digest,
    bound: usize,
) -> Result<Built, BuildError> {
    let limits = Limits {
        bound,
        ..Window::of(Some(262_144)).limits()
    };
    limited(world, run, turn, drawings, limits)
}

fn limited(
    world: &World,
    run: &RunSnapshot,
    turn: (ThreadId, RunId),
    drawings: &crate::drawing::Digest,
    limits: Limits,
) -> Result<Built, BuildError> {
    let reader = Connection::open(world.scratch.db()).expect("reader");
    build_local(
        Snapshot::begin(&reader).expect("snapshot"),
        run,
        turn.0,
        turn.1,
        None,
        drawings,
        limits,
    )
}

/// The current turn as a build with no drawings sends it.
fn asked(text: &str) -> InputItem {
    message(Role::User, &format!("{text}\nDrawings on screen: []"))
}

#[test]
fn a_local_task_sends_its_own_turns_and_answers_alone() {
    let mut world = world("ctx-local");
    let (task, _) = world.run(None, "first ask", Some("first answer"));
    on_local(&mut world, task);
    let (_, current) = local_run(&mut world, task, "second ask", None);
    let run = local_snapshot(task);
    let built = built(&world, &run, (task, current), BOUND).expect("built");
    assert_eq!(
        built.request.input,
        vec![
            message(Role::User, "first ask"),
            message(Role::Assistant, "first answer"),
            asked("second ask"),
        ]
    );
    assert_eq!(built.request.choice, Some(local()));
    assert_eq!(built.sources, vec![task]);
    let (other, asked) = world.run(None, "cloud ask", None);
    let cloud = world
        .build(
            &RunSnapshot {
                origin: Origin::Task(other),
                ..run
            },
            (other, asked),
            Supplied::default(),
            BOUND,
        )
        .expect("the cloud build");
    assert_eq!(built.request.instructions, cloud.request.instructions);
}

/// Stores a run of `task` whose local round on server 7 made draw call `call_0` and answered it
/// with `output`, then the task's next turn; returns that turn's run.
fn after_a_local_round(world: &mut World, task: ThreadId, output: ToolOutput) -> RunId {
    let drawn = local_round(world, task, output);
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
    local_run(world, task, "next", None).1
}

/// Stores that run up to its round's result and leaves it running.
fn local_round(world: &mut World, task: ThreadId, output: ToolOutput) -> RunId {
    let (_, high) = world.store.high_water().expect("ids");
    let drawn = RunId(high.0 + 1);
    world
        .store
        .begin_turn(task, None, drawn, "draw a box")
        .expect("turn");
    mark_local(world, drawn, 7);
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
            &[(CallId::new("call_0").expect("call"), output)],
        )
        .expect("a local round");
    drawn
}

/// Who each item of `built`'s request is from, in order.
fn roles(built: &Built) -> Vec<&'static str> {
    let role = |item: &InputItem| match item {
        InputItem::Message {
            role: Role::User, ..
        } => "user",
        InputItem::Message {
            role: Role::Assistant,
            text,
        } if text == "[No final reply was recorded.]" => "no reply",
        InputItem::Message {
            role: Role::Assistant,
            ..
        } => "assistant",
        InputItem::Native(_) => "call",
        InputItem::FunctionOutput { .. } => "result",
        _ => "other",
    };
    built.request.input.iter().map(role).collect()
}

/// An older turn stopped or failed before the model's last words, with a drawing's result or with
/// nothing at all, is closed by one line that says so, since some models' templates refuse a user's
/// message there. The active turn's own follow-up and an answered turn get none, and the line counts
/// toward the request's size. Mutations: close only a turn that drew; close the active one; add the
/// line after the size is checked.
#[test]
fn an_older_turn_with_no_last_words_is_closed_by_a_line_that_says_so() {
    let drawn = || ToolOutput::Text("drawn".to_owned());
    for end in [
        RunEnd::Interrupted(crate::store::Interruption::Stop),
        RunEnd::Failed(crate::store::Failure::Engine),
    ] {
        let mut world = world("ctx-local-no-reply");
        let (task, _) = world.run(None, "first ask", Some("first answer"));
        on_local(&mut world, task);
        let run = local_snapshot(task);
        let round = local_round(&mut world, task, drawn());
        let follow_up = built(&world, &run, (task, round), BOUND).expect("built");
        assert_eq!(
            roles(&follow_up),
            ["user", "assistant", "user", "assistant", "call", "result"],
            "the active turn is left as it is"
        );
        world.store.end_run(task, round, &[], end).expect("ended");
        let (_, silent) = local_run(&mut world, task, "second ask", None);
        let after_result = built(&world, &run, (task, silent), BOUND).expect("built");
        let closed = [
            "user",
            "assistant",
            "user",
            "assistant",
            "call",
            "result",
            "no reply",
            "user",
        ];
        assert_eq!(roles(&after_result), closed);
        let (_, current) = local_run(&mut world, task, "third ask", None);
        let after_silence = built(&world, &run, (task, current), BOUND).expect("built");
        assert_eq!(
            roles(&after_silence),
            [&closed[..], &["no reply", "user"]].concat()
        );

        let whole = crate::context::bound::request_bytes(&after_silence.request);
        let fits = built(&world, &run, (task, current), whole).expect("built");
        assert!(!fits.left_out);
        let short = built(&world, &run, (task, current), whole - 1).expect("built");
        assert!(short.left_out);
        assert!(crate::context::bound::request_bytes(&short.request) < whole);
    }
}

/// A local task's own stored round replays as its call and result between the round's text, and
/// the model is offered `draw` alone.
#[test]
fn a_local_task_replays_its_own_rounds_and_is_offered_draw_alone() {
    let mut world = world("ctx-local-rounds");
    let (task, _) = world.run(None, "first ask", None);
    on_local(&mut world, task);
    let current = after_a_local_round(&mut world, task, ToolOutput::Text("drawn".to_owned()));
    let built = built(&world, &local_snapshot(task), (task, current), BOUND).expect("built");
    // The store keeps the call's members in serde_json's map order, which a feature elsewhere
    // in the workspace can change, so the call is compared as the encoder reads it back.
    let mut input = built.request.input;
    let InputItem::Native(item) = input.remove(4) else {
        panic!("the round's call follows its text");
    };
    let call = crate::connections::chat::request::Call::stored(item.bytes()).expect("a call");
    let call = call.call();
    assert_eq!(
        (call.id, call.name, call.arguments),
        ("call_0", "draw", "{}")
    );
    assert_eq!(
        input,
        vec![
            message(Role::User, "first ask"),
            message(Role::Assistant, "[No final reply was recorded.]"),
            message(Role::User, "draw a box"),
            message(Role::Assistant, "Drawing."),
            InputItem::FunctionOutput {
                call: CallId::new("call_0").expect("call"),
                output: "drawn".to_owned(),
            },
            message(Role::Assistant, "Done."),
            asked("next"),
        ]
    );
    let offered: Vec<_> = built.request.tools.iter().map(|tool| tool.name).collect();
    assert_eq!(offered, ["draw"]);
    let properties = built.request.tools[0].parameters["properties"]
        .as_object()
        .expect("draw properties");
    assert_eq!(
        properties.keys().map(String::as_str).collect::<Vec<_>>(),
        ["alt", "links", "shapes"]
    );
}

/// A result that quotes history or recalls other threads, however its call pairs up, is never
/// sent to a local model; an error result is the task's own and is.
#[test]
fn a_local_tasks_history_or_recall_result_builds_nothing_but_an_error_does() {
    let quoted = ToolOutput::History(vec![crate::context::HistoryRef {
        thread: ThreadId(9),
        first: EventId(1),
        last: EventId(2),
    }]);
    let mut errored = world("ctx-local-results");
    let (task, _) = errored.run(None, "first ask", None);
    on_local(&mut errored, task);
    let recalled = Snapshot::begin(errored.store.conn_for_tests())
        .expect("snapshot")
        .select_recall(
            Origin::Task(task),
            &crate::recall::Query::Search {
                query: "ask".into(),
                task: None,
            },
        )
        .expect("selected");
    for (row, output) in [
        ("history", quoted),
        ("recall", ToolOutput::Recall(recalled)),
    ] {
        let mut world = world("ctx-local-results");
        let (task, _) = world.run(None, "first ask", None);
        on_local(&mut world, task);
        let current = after_a_local_round(&mut world, task, output);
        assert!(
            matches!(
                built(&world, &local_snapshot(task), (task, current), BOUND),
                Err(BuildError::LocalContent)
            ),
            "{row}"
        );
    }
    let error = ToolOutput::Error(crate::dispatch::ToolError::Reused);
    let stored = error.stored();
    let current = after_a_local_round(&mut errored, task, error);
    let built = built(&errored, &local_snapshot(task), (task, current), BOUND).expect("built");
    let answers: Vec<_> = built
        .request
        .input
        .iter()
        .filter_map(|item| match item {
            InputItem::FunctionOutput { call, output } => Some((call.as_str(), output.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(answers, [("call_0", stored.as_str())]);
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
        mark_local(&world, drawn, 7);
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
        let (_, next) = local_run(&mut world, task, "next", None);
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
fn a_local_model_answers_only_a_turn_stored_for_it() {
    let mut world = world("ctx-local-unbound");
    let main = world.main;
    let (task, cloud) = world.run(None, "ask", None);
    on_local(&mut world, task);
    assert!(matches!(
        built(&world, &local_snapshot(task), (task, cloud), BOUND),
        Err(BuildError::NoTurn)
    ));
    // Kumo's chat needs no choice of its own, and no task's run builds from it.
    let kumo = RunSnapshot {
        origin: Origin::Kumo,
        ..local_snapshot(main)
    };
    let (_, cloud) = world.run(Some(main), "ask", None);
    assert!(matches!(
        built(&world, &kumo, (main, cloud), BOUND),
        Err(BuildError::NoTurn)
    ));
    let (_, own) = local_run(&mut world, main, "ask", None);
    assert!(built(&world, &kumo, (main, own), BOUND).is_ok());
    assert!(matches!(
        built(&world, &local_snapshot(main), (main, own), BOUND),
        Err(BuildError::Origin)
    ));
}

/// In Kumo's chat and in a task alike, a local model reads its own turns and what was said in the
/// cloud's, a cloud model reads the cloud's alone, and neither reads another server's or one of
/// unknown origin. Mutations: read a task by its choice, not by its runs; or read any local tag.
#[test]
fn each_model_reads_only_the_turns_it_may() {
    for origin in [Origin::Kumo, Origin::Task(ThreadId(2))] {
        let mut world = world("ctx-local-readers");
        let thread = match origin {
            Origin::Kumo => world.main,
            Origin::Task(_) => world.run(None, "first cloud ask", None).0,
        };
        world.run(Some(thread), "cloud ask", Some("cloud answer"));
        local_run(&mut world, thread, "local ask", Some("local answer"));
        let (_, other) = world.run(Some(thread), "other ask", Some("other answer"));
        mark_local(&world, other, 9);
        let (_, unknown) = world.run(Some(thread), "unknown ask", Some("unknown answer"));
        world
            .store
            .conn_for_tests()
            .execute(
                "UPDATE runs SET cloud = 0 WHERE id = ?1",
                [unknown.0.cast_signed()],
            )
            .expect("unmarked");
        let run = RunSnapshot {
            origin,
            ..local_snapshot(thread)
        };
        let (_, current) = local_run(&mut world, thread, "now local", None);
        let input = built(&world, &run, (thread, current), BOUND)
            .expect("built")
            .request
            .input;
        assert_eq!(
            input[input.len() - 5..],
            [
                message(Role::User, "cloud ask"),
                message(Role::Assistant, "cloud answer"),
                message(Role::User, "local ask"),
                message(Role::Assistant, "local answer"),
                asked("now local"),
            ],
            "{origin:?}"
        );
        let local = format!("{:?}", input.iter().map(said).collect::<Vec<_>>());
        for kept in ["other", "unknown"] {
            assert!(!local.contains(kept), "{origin:?} {kept}: {local}");
        }
        let (_, current) = world.run(Some(thread), "now cloud", None);
        let cloud = world
            .build(
                &snapshot(origin, None),
                (thread, current),
                Supplied::default(),
                BOUND,
            )
            .expect("built");
        let sent = format!(
            "{:?}",
            cloud.request.input.iter().map(said).collect::<Vec<_>>()
        );
        assert!(
            sent.contains("cloud answer") && sent.contains("now cloud"),
            "{sent}"
        );
        for kept in ["local ask", "local answer", "now local", "other", "unknown"] {
            assert!(!sent.contains(kept), "{origin:?} {kept}: {sent}");
        }
    }
}

/// Only cloud runs count toward the point where a thread is summarized, since only they are in the
/// summary.
#[test]
fn local_runs_never_bring_a_summary_nearer() {
    let mut world = world("ctx-local-uncovered");
    let main = world.main;
    let (_, cloud) = world.run(Some(main), "cloud ask", Some("cloud answer"));
    local_run(&mut world, main, "local ask", Some("local answer"));
    let reader = Connection::open(world.scratch.db()).expect("reader");
    let snapshot = Snapshot::begin(&reader).expect("snapshot");
    let uncovered = snapshot.uncovered(main, None).expect("uncovered");
    let runs: Vec<_> = uncovered.iter().map(|part| part.run).collect();
    assert_eq!(runs, [cloud]);
}

/// What a message item says; the store's own Debug never prints it.
fn said(item: &InputItem) -> String {
    match item {
        InputItem::Message { text, .. } => text.clone(),
        _ => String::new(),
    }
}

/// Only the current turn says which drawings are on screen, as the cloud build's does. Mutation:
/// append the line to every run.
#[test]
fn only_the_current_turn_says_which_drawings_are_on_screen() {
    let mut world = world("ctx-local-drawings");
    let (task, _) = world.run(None, "first ask", Some("first answer"));
    on_local(&mut world, task);
    let (_, current) = local_run(&mut world, task, "second ask", None);
    let on_screen = crate::drawing::Digest::of(r#"[{"begin":{"name":"box"},"objects":[]}]"#);
    let built = drawn(
        &world,
        &local_snapshot(task),
        (task, current),
        &on_screen,
        BOUND,
    )
    .expect("built");
    assert_eq!(
        built.request.input,
        vec![
            message(Role::User, "first ask"),
            message(Role::Assistant, "first answer"),
            message(
                Role::User,
                r#"second ask
Drawings on screen: [{"begin":{"name":"box"},"objects":[]}]"#
            ),
        ]
    );
}

#[test]
fn older_runs_go_first_and_an_oversized_turn_has_no_room() {
    let mut world = world("ctx-local-bound");
    let (task, _) = world.run(None, "older", Some("older answer"));
    on_local(&mut world, task);
    let (_, current) = local_run(&mut world, task, "current", None);
    let run = local_snapshot(task);
    let whole = crate::context::bound::request_bytes(
        &built(&world, &run, (task, current), BOUND)
            .expect("built")
            .request,
    );
    let current_only = vec![asked("current")];
    let all = built(&world, &run, (task, current), whole).expect("built");
    assert_eq!((all.request.input.len(), all.left_out), (3, false));
    let short = built(&world, &run, (task, current), whole - 1).expect("built");
    assert_eq!(
        (&short.request.input, short.left_out),
        (&current_only, true)
    );
    let alone = crate::context::bound::request_bytes(&short.request);
    assert!(matches!(
        built(&world, &run, (task, current), alone - 1),
        Err(BuildError::TooLarge { room: None })
    ));
}

/// A context too small for the drawing tool gets chat without it: no tool, nothing about drawings,
/// and an instruction to say so when asked for one. One that holds it isn't told that.
#[test]
fn a_small_context_is_offered_no_drawing_and_told_to_say_so() {
    const TOLD: &str = "You can't draw for the user in this conversation";
    let mut world = world("ctx-local-small");
    let (task, _) = world.run(None, "ask", None);
    on_local(&mut world, task);
    let (_, current) = local_run(&mut world, task, "draw a cat", None);
    let run = local_snapshot(task);
    let drawings = crate::drawing::Digest::of(r#"[{"begin":{"name":"box"},"objects":[]}]"#);
    for (size, draws) in [(Some(1_024), false), (None, true), (Some(32_768), true)] {
        let limits = Window::of(size).limits();
        let bound = limits.bound;
        let built = limited(&world, &run, (task, current), &drawings, limits).expect("built");
        let request = &built.request;
        let last = request.input.last().map(said).expect("a turn");
        assert_eq!(
            (
                request
                    .tools
                    .iter()
                    .map(|tool| tool.name)
                    .collect::<Vec<_>>(),
                request.instructions.contains(TOLD),
                last.as_str(),
            ),
            if draws {
                (
                    vec!["draw"],
                    false,
                    r#"draw a cat
Drawings on screen: [{"begin":{"name":"box"},"objects":[]}]"#,
                )
            } else {
                (vec![], true, "draw a cat")
            },
            "{size:?}"
        );
        assert!(crate::context::bound::request_bytes(request) <= bound);
    }
}

/// Pictures take room from the words: the older turn goes first, then nothing is built at all.
/// Mutation: build beside the pictures as if they took none.
#[test]
fn pictures_push_out_older_turns_then_the_message_itself() {
    let mut world = world("ctx-local-pictures");
    let (task, _) = world.run(None, "first ask", Some("first answer"));
    on_local(&mut world, task);
    let (_, current) = local_run(&mut world, task, "second ask", None);
    let run = local_snapshot(task);
    let none = crate::drawing::Digest::default();
    let beside = |bound, pictures| {
        let limits = Limits {
            bound,
            draw: None,
            pictures,
            ..Window::of(None).limits()
        };
        limited(&world, &run, (task, current), &none, limits)
    };
    let whole = beside(BOUND, 0).expect("built").request;
    let need = crate::context::bound::request_bytes(&whole);
    for pictures in [1, 5] {
        let room = need + pictures * 768 * 3;
        let fits = beside(room, pictures).expect("fits");
        assert_eq!((fits.request.input.len(), fits.left_out), (3, false));
        let tight = beside(room - 1, pictures).expect("the message fits");
        assert_eq!((tight.request.input.len(), tight.left_out), (1, true));
    }
    assert!(matches!(
        beside(need, 5),
        Err(BuildError::TooLarge { room: None })
    ));
}

/// On a small context, one picture pushes out older turns, but the longest words that go without
/// it still go with it, for a hold's screenshot as for an attached image, with the same tool.
/// Mutation: refuse a message that doesn't fit beside its one picture.
#[test]
fn one_picture_never_refuses_a_message_that_fits_without_it() {
    let none = crate::drawing::Digest::default();
    for (size, screen) in [2_048, 4_096]
        .into_iter()
        .flat_map(|size| [(size, "pending_screen"), (size, "pending_image")])
    {
        let mut world = world("ctx-local-one-picture");
        let window = Window::of(Some(size)).limits();
        let mut sent = |words: usize, pictures| {
            let (task, _) = world.run(None, "first ask", Some("first answer"));
            on_local(&mut world, task);
            let (_, current) = local_run(&mut world, task, &"a".repeat(words), None);
            let id = i64::try_from(current.0).expect("small");
            (world.store.conn_for_tests())
                .execute(
                    "UPDATE runs SET screen = ?2 WHERE id = ?1",
                    rusqlite::params![id, screen],
                )
                .expect("held");
            let limits = Limits {
                pictures,
                ..window.clone()
            };
            let run = local_snapshot(task);
            limited(&world, &run, (task, current), &none, limits)
                .map(|built| (built.request.input.len(), built.request.tools.len()))
        };
        let most = (0..window.bound)
            .collect::<Vec<_>>()
            .partition_point(|&words| sent(words, 0).is_ok())
            - 1;
        assert_eq!(
            sent(most, 1).expect("still goes"),
            (1, 1),
            "{size} {screen}"
        );
        assert!(sent(most + 1, 1).is_err(), "{size} {screen}");
        assert!(sent(most, 2).is_err(), "{size} {screen}");
    }
}

/// An answer whose drawings were refused gets the tool for three more rounds, or fewer once they
/// don't fit beside it, then only words.
#[test]
fn an_answer_keeps_the_tool_for_three_refused_retries_while_they_fit() {
    const TOLD: &str = "You can't draw any more in this answer";
    let mut world = world("ctx-local-refused");
    let (task, _) = world.run(None, "ask", None);
    on_local(&mut world, task);
    let current = local_round(&mut world, task, ToolOutput::Text("drawn: []".to_owned()));
    let run = local_snapshot(task);
    let none = crate::drawing::Digest::default();
    let at = |refused_draws, bound| {
        let limits = Limits {
            bound,
            refused_draws,
            ..Window::of(None).limits()
        };
        limited(&world, &run, (task, current), &none, limits)
    };
    let offer = |built: &Built| {
        let request = &built.request;
        assert!(!request.instructions.contains("is too small"));
        (request.tools.len(), request.instructions.contains(TOLD))
    };
    for (refused, offered) in [
        (0, (1, false)),
        (1, (1, false)),
        (3, (1, false)),
        (4, (0, true)),
    ] {
        let built = at(refused, BOUND).expect("built");
        assert_eq!(offer(&built), offered, "{refused}");
    }

    // The oldest turn goes first, so what's left is the answer's own turn and round.
    let mut whole = at(1, BOUND).expect("built").request;
    whole.input.drain(..whole.input.len() - 4);
    let bound = crate::context::bound::request_bytes(&whole);
    assert_eq!(offer(&at(1, bound).expect("fits")), (1, false));
    assert!(matches!(
        at(0, bound - 1),
        Err(BuildError::TooLarge { room: None })
    ));
    let words = at(1, bound - 1).expect("words fit");
    assert_eq!(offer(&words), (0, true));
    assert!(crate::context::bound::request_bytes(&words.request) < bound);
}

/// The store stops reading at a run boundary by what it holds, which counts what a narration's row
/// keeps beside its text though no request carries that: older runs left unread are left out, even
/// when all that was read fits.
#[test]
fn a_history_read_that_stopped_early_left_older_turns_out() {
    let mut world = world("ctx-local-stopped");
    let (task, _) = world.run(None, "older", None);
    on_local(&mut world, task);
    let (_, narrated) = world.run(Some(task), "a drawing", None);
    let call = format!(r#"{{"draw_call":"{}"}}"#, "c".repeat(48));
    for _ in 0..64 {
        world
            .store
            .conn_for_tests()
            .execute(
                "INSERT INTO events (thread, run, kind, text, body, created_ms)
                 VALUES (?1, ?2, 'assistant_text', 'ok', ?3, 1)",
                rusqlite::params![
                    i64::try_from(task.0).expect("small"),
                    i64::try_from(narrated.0).expect("small"),
                    call
                ],
            )
            .expect("narrated");
    }
    let (_, current) = local_run(&mut world, task, "current", None);
    let run = local_snapshot(task);
    let all = built(&world, &run, (task, current), BOUND).expect("built");
    assert!(!all.left_out);
    let limits = Window::of(None).limits();
    let raw = 64 * (call.len() + "ok".len());
    let limits = Limits {
        bound: raw - 1,
        ..limits
    };
    let none = crate::drawing::Digest::default();
    let built = limited(&world, &run, (task, current), &none, limits).expect("built");
    let oldest = built.request.input.first().map(said);
    assert_eq!(
        (oldest.as_deref(), built.left_out),
        (Some("a drawing"), true)
    );
}

/// A run too big for the room ends the history there: no older run fills in behind it.
#[test]
fn no_older_run_is_kept_past_one_that_did_not_fit() {
    let mut world = world("ctx-local-gap");
    let (task, _) = world.run(None, "oldest", Some("oldest answer"));
    on_local(&mut world, task);
    local_run(&mut world, task, &"x".repeat(4096), None);
    let (_, current) = local_run(&mut world, task, "current", None);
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
    assert_eq!(short.request.input, vec![asked("current")]);
}

/// A local request builds only for the server its turn was stored for: never for another server or
/// the zero tag. The task's choice may have changed since. Mutations: drop the run's own check; or
/// ask the task's choice too.
#[test]
fn a_local_request_builds_only_for_the_server_its_turn_was_stored_for() {
    let mut world = world("ctx-local-bound");
    let (task, _) = world.run(None, "first ask", Some("first answer"));
    on_local(&mut world, task);
    let (_, current) = local_run(&mut world, task, "second ask", None);
    let at = |tag| RunSnapshot {
        connection: ConnectionTag(tag),
        ..local_snapshot(task)
    };
    for connection in [ConnectionKind::LocalChat, ConnectionKind::ChatGpt] {
        set(&mut world, task, connection);
        assert!(built(&world, &at(7), (task, current), BOUND).is_ok());
        for tag in [9, 0] {
            assert!(
                matches!(
                    built(&world, &at(tag), (task, current), BOUND),
                    Err(BuildError::NoTurn)
                ),
                "{tag}"
            );
        }
    }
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

/// A Kumo run's history result quotes a task's cloud turns and none of its others, and says no more
/// follow, even when the local one repeats a cloud one. Mutations: quote every run; let a local
/// repeat stand for the turn it repeats.
#[test]
fn kumo_quotes_only_the_cloud_turns_of_a_mixed_task() {
    let mut world = world("ctx-mixed-quote");
    let main = world.main;
    let (task, _) = world.run(None, "cloud ask", Some("cloud reply"));
    let asked = world.events(task)[0];
    let (_, local) = local_run(&mut world, task, "secret ask", Some("secret reply"));
    world
        .store
        .conn_for_tests()
        .execute(
            "UPDATE runs SET repeats = ?2, repeat = 'ask_again' WHERE id = ?1",
            rusqlite::params![
                i64::try_from(local.0).expect("small"),
                i64::try_from(asked.0).expect("small")
            ],
        )
        .expect("a repeat");
    let ids = world.events(task);
    let (_, kumo_run) = world.run(Some(main), "ask", None);
    let last = *world.events(main).last().expect("an event");
    let supplied = Supplied {
        summary: None,
        items: history(kumo_run, last, vec![whole(&ids, task)]),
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
    assert_eq!(quoted[0]["text"], "user: cloud ask\nassistant: cloud reply");
    assert_eq!(quoted[0]["events"], json!([ids[0].0, ids[1].0]));
    assert_eq!(quoted[0]["continue_from"], json!(null));
    assert!(
        !serde_json::to_string(&quoted)
            .expect("json")
            .contains("secret")
    );
}

/// Deleting a task Kumo's requests were told nothing of adds nothing to them either, while the user
/// still sees its note; deleting one with a cloud start is told as before, whatever came later.
/// Mutations: tell of every deletion; hold back a mixed task's.
#[test]
fn a_hidden_tasks_deletion_is_told_to_the_user_alone() {
    type Make = fn(&mut World) -> ThreadId;
    let began_local: Make = |world| {
        let (task, run) = world.run(None, "ask", None);
        mark_local(world, run, 7);
        world.run(Some(task), "cloud", None);
        task
    };
    let now_local: Make = |world| {
        let (task, _) = world.run(None, "ask", None);
        on_local(world, task);
        task
    };
    let mixed: Make = |world| {
        let (task, _) = world.run(None, "ask", None);
        local_run(world, task, "local", None).0
    };
    let cloud: Make = |world| world.run(None, "ask", None).0;
    for (make, told) in [
        (began_local, false),
        (now_local, false),
        (mixed, true),
        (cloud, true),
    ] {
        let mut world = world("ctx-hidden-deleted");
        let main = world.main;
        let task = make(&mut world);
        world.store.begin_delete(task).expect("hidden");
        world.store.finish_delete(task).expect("deleted");
        let (_, run) = world.run(Some(main), "ask", None);
        let built = world
            .build(
                &snapshot(Origin::Kumo, None),
                (main, run),
                Supplied::default(),
                BOUND,
            )
            .expect("built");
        let note = rendered_notes(&world).remove(0);
        assert_eq!(built.request.input.contains(&note), told);
        let page = kumochi_protocol::message::PageOf::Events {
            thread: main,
            before: None,
        };
        let page = world.store.pages().read_page(1, page, None);
        let page = page.expect("a page");
        assert!(format!("{page:?}").contains("TaskDeleted"), "{page:?}");
    }
}

/// A local round is stored only as its calls, each answered once and in order, since that is
/// the only shape its encoder sends back; anything else writes nothing.
#[test]
fn a_local_round_is_stored_only_as_its_calls_answered_in_order() {
    let call = |id: &str| {
        Opaque::new(
            format!(
                r#"{{"id":"{id}","type":"function","function":{{"name":"draw","arguments":"{{}}"}}}}"#
            )
            .into_bytes(),
        )
        .expect("small")
    };
    let answer = |id: &str| {
        (
            CallId::new(id).expect("call"),
            ToolOutput::Text("drawn".to_owned()),
        )
    };
    let not_a_call = Opaque::new(br#"{"type":"message"}"#.to_vec()).expect("small");
    let rows = [
        (
            "in order",
            vec![call("a"), call("b")],
            vec![answer("a"), answer("b")],
            true,
        ),
        (
            "reversed",
            vec![call("a"), call("b")],
            vec![answer("b"), answer("a")],
            false,
        ),
        ("unanswered", vec![call("a")], Vec::new(), false),
        ("stray", Vec::new(), vec![answer("a")], false),
        ("not a call", vec![not_a_call], Vec::new(), false),
    ];
    for (row, items, results, kept) in rows {
        let mut world = world("ctx-local-writer");
        let (task, _) = world.run(None, "ask", None);
        on_local(&mut world, task);
        let (_, high) = world.store.high_water().expect("ids");
        let run = RunId(high.0 + 1);
        world
            .store
            .begin_turn(task, None, run, "draw")
            .expect("turn");
        let written = world.store.append_round(
            (task, run),
            Route {
                kind: ConnectionKind::LocalChat,
                tag: ConnectionTag(7),
            },
            None,
            &items,
            &results,
        );
        assert_eq!(written.is_ok(), kept, "{row}");
        if !kept {
            assert!(matches!(written, Err(StoreError::RoundRecord)), "{row}");
        }
    }
}

/// A hold that says why its screen isn't there still fits once that line is added, however near the
/// limit its history comes, and a turn with no screen gives up no room. Mutations: keep no room for
/// the line; keep it for every turn.
#[test]
fn a_hold_without_its_screen_leaves_room_to_say_so() {
    use crate::context::{Attached, Screen, ScreenClass, bound::request_bytes};

    let mut world = world("ctx-local-screen-line");
    let (task, _) = world.run(None, "first ask", Some(&"older words ".repeat(40)));
    on_local(&mut world, task);
    let (_, current) = local_run(&mut world, task, "what is this?", None);
    let run = local_snapshot(task);
    let whole = built(&world, &run, (task, current), BOUND).expect("built");
    let size = request_bytes(&whole.request);
    let kept = built(&world, &run, (task, current), size).expect("built");
    assert_eq!(kept.request.input, whole.request.input, "it fits exactly");
    world
        .store
        .conn_for_tests()
        .execute(
            "UPDATE runs SET screen = 'model_cant_see' WHERE id = ?1",
            [i64::try_from(current.0).expect("small")],
        )
        .expect("marked");
    for bound in (size..size + 300).step_by(10) {
        for class in [
            ScreenClass::NotReady,
            ScreenClass::TooLarge,
            ScreenClass::Changed,
            ScreenClass::ModelCantSee,
        ] {
            let mut made = built(&world, &run, (task, current), bound).expect("built");
            made.request
                .add_screen(&Screen::PictureNotIncluded(class), false, Attached::Hold)
                .expect("the line");
            let sent = request_bytes(&made.request);
            assert!(sent <= bound, "{class:?}: {sent} over {bound}");
        }
    }
}
