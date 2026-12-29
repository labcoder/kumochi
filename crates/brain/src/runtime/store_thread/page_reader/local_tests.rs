//! A local task on the page reader: its first build reads its own plain text and nothing a build
//! adds, and no title or summary is read for it.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    AssistantName, ChoiceRead, ConnectionKind, Effort, ModelChoice, ModelSlug, RunId, ThreadId,
};

use crate::config::tuning::ContextTuning;
use crate::context::bound::request_bytes;
use crate::context::{BOUND, ConnectionTag, InputItem, Origin, Role, Route, RunSnapshot};
use crate::coordinator::{
    BuildContext, BuildKey, CompactContext, JobKey, JobKind, ReadJob, Unbuilt,
};
use crate::recall::control::Control;
use crate::store::{EventKind, NewEvent, RunEnd, Store};
use crate::test_support::Scratch;

const TASK: ThreadId = ThreadId(2);

fn on(connection: ConnectionKind) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new("local-model").expect("slug"),
        effort: Effort::Low,
        connection,
    }
}

/// Task 2 answered once, on `connection`, and asked again as run 2.
fn task_on(scratch: &Scratch, connection: ConnectionKind) -> Store {
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("recovered");
    store
        .begin_turn(TASK, Some("task"), RunId(1), "first ask")
        .expect("turn");
    store
        .end_run(
            TASK,
            RunId(1),
            &[NewEvent {
                kind: EventKind::AssistantText,
                text: Some("first answer"),
                body: None,
            }],
            RunEnd::Done,
        )
        .expect("ended");
    assert!(matches!(
        store.set_model(TASK, Some(&on(connection))).expect("saved"),
        ChoiceRead::Found { .. }
    ));
    store
        .begin_turn(TASK, None, RunId(2), "second ask")
        .expect("turn");
    if connection == ConnectionKind::LocalChat {
        store
            .conn_for_tests()
            .execute(
                "UPDATE runs SET cloud = 0, local_tag = x'0000000000000007' WHERE id = 2",
                [],
            )
            .expect("stored for the server");
    }
    store
}

fn snapshot() -> RunSnapshot {
    RunSnapshot {
        origin: Origin::Task(TASK),
        assistant: AssistantName::new("Kumo").expect("name"),
        user: None,
        choice: None,
        connection: ConnectionTag(7),
        help_instructions: None,
    }
}

fn control() -> Control {
    Control::new(Instant::now() + Duration::from_secs(60))
}

/// A picture route that names the task's model, which a cloud build would picture.
fn build(control: Control, connection: ConnectionKind) -> BuildContext {
    let mut arrived = crate::coordinator::Arrived::of(connection, ConnectionTag(7));
    if connection == ConnectionKind::LocalChat {
        arrived.set_local(
            Some(crate::coordinator::LocalArrival {
                tag: 7,
                endpoint: crate::connections::local::endpoint::LoopbackEndpoint::for_tests(
                    "127.0.0.1:1",
                ),
                model: kumochi_protocol::message::LocalModelId::new("gemma4:12b").expect("id"),
                screen: false,
                served: Some(crate::coordinator::Served::plain("gemma4:12b")),
            }),
            Some(ConnectionTag(7)),
        );
    }
    BuildContext {
        control,
        key: BuildKey {
            run: RunId(2),
            round: 1,
            attempt: 1,
        },
        thread: TASK,
        origin: Origin::Task(TASK),
        snapshot: Some(snapshot()),
        first: true,
        arrived,
        drawings: crate::drawing::Digest::default(),
        picture_models: vec![(
            Route {
                kind: connection,
                tag: ConnectionTag(0),
            },
            vec![ModelSlug::new("local-model").expect("slug")],
        )],
        key_results: Vec::new(),
        refused_draws: 0,
        pictures: 0,
    }
}

fn message(role: Role, text: &str) -> InputItem {
    InputItem::Message {
        role,
        text: text.to_owned(),
    }
}

#[test]
fn a_local_tasks_build_is_its_own_text_alone() {
    let scratch = Scratch::new("page-local-build");
    let store = task_on(&scratch, ConnectionKind::LocalChat);
    let side = store.side();
    let built = super::context::read(
        Some(&side),
        build(control(), ConnectionKind::LocalChat),
        ContextTuning::default(),
        || (),
    );
    let built = built.result.expect("built");
    assert_eq!(
        built.request.input,
        vec![
            message(Role::User, "first ask"),
            message(Role::Assistant, "first answer"),
            message(Role::User, "second ask\nDrawings on screen: []"),
        ]
    );
    let offered: Vec<_> = built.request.tools.iter().map(|tool| tool.name).collect();
    assert_eq!(offered, ["draw"]);
    assert_eq!(built.request.choice, Some(on(ConnectionKind::LocalChat)));
    assert_eq!(built.sources, vec![TASK]);
}

/// A run's pictures reach the bound of its local request. Mutation: drop the count on the way.
#[test]
fn a_local_build_whose_pictures_fill_the_context_is_too_large() {
    let scratch = Scratch::new("page-local-pictures");
    let store = task_on(&scratch, ConnectionKind::LocalChat);
    let side = store.side();
    let mut asked = build(control(), ConnectionKind::LocalChat);
    asked.pictures = 40;
    let built = super::context::read(Some(&side), asked, ContextTuning::default(), || ());
    assert!(matches!(
        built.result,
        Err(Unbuilt::TooLarge { room: None })
    ));
}

/// A cancel that lands once the read began still ends a local task's build.
#[test]
fn a_local_build_cancelled_mid_read_builds_nothing() {
    let scratch = Scratch::new("page-local-cancel");
    let store = task_on(&scratch, ConnectionKind::LocalChat);
    let side = store.side();
    let control = control();
    let cancel = control.clone();
    let built = super::context::read(
        Some(&side),
        build(control, ConnectionKind::LocalChat),
        ContextTuning::default(),
        move || cancel.cancel(),
    );
    assert!(matches!(built.result, Err(Unbuilt::Failed)));
}

/// The same task on a cloud route gets the usual build: its local time and its tools.
#[test]
fn the_same_task_on_a_cloud_route_builds_as_usual() {
    let scratch = Scratch::new("page-cloud-build");
    let store = task_on(&scratch, ConnectionKind::AnthropicKey);
    let side = store.side();
    let built = super::context::read(
        Some(&side),
        build(control(), ConnectionKind::AnthropicKey),
        ContextTuning::default(),
        || (),
    )
    .result
    .expect("built");
    assert_ne!(built.request.tools.len(), 0);
    assert_ne!(
        built.request.input.last(),
        Some(&message(Role::User, "second ask"))
    );
}

/// A cloud message may fill the whole bound with no picture or with one, as before several could go,
/// and only several keep 1 KiB of it for the lines added once the request is built. Mutations:
/// reserve it for every build; reserve it for one picture; reserve it for none.
#[test]
fn only_several_pictures_take_room_from_a_cloud_message() {
    const HELD: usize = 1024;
    for connection in [
        ConnectionKind::ChatGpt,
        ConnectionKind::AnthropicKey,
        ConnectionKind::ClaudeCode,
    ] {
        let built = |words: usize, counts: &[usize]| -> Vec<_> {
            let scratch = Scratch::new("page-cloud-pictures");
            let mut store = Store::open(&scratch.db()).expect("store");
            store.recover().expect("recovered");
            store
                .begin_turn(TASK, Some("task"), RunId(2), &"a".repeat(words))
                .expect("turn");
            store.set_model(TASK, Some(&on(connection))).expect("saved");
            let side = store.side();
            let read = |&pictures| {
                let mut asked = build(control(), connection);
                asked.pictures = pictures;
                let built =
                    super::context::read(Some(&side), asked, ContextTuning::default(), || ());
                match built.result {
                    Ok(built) => Some(request_bytes(&built.request)),
                    Err(Unbuilt::TooLarge { room: None }) => None,
                    Err(other) => panic!("{connection:?} {pictures}: {other:?}"),
                }
            };
            counts.iter().map(read).collect()
        };
        let around = built(1, &[0])[0].expect("built") - 1;
        let most = BOUND - around;
        for (words, fits) in [
            (most + 1, [false, false, false, false]),
            (most, [true, true, false, false]),
            (most - HELD + 1, [true, true, false, false]),
            (most - HELD, [true, true, true, true]),
        ] {
            assert_eq!(
                built(words, &[0, 1, 2, 5]),
                fits.map(|fits| fits.then_some(around + words)),
                "{connection:?} {}",
                words + around
            );
        }
    }
}

#[test]
fn no_title_or_summary_is_read_for_a_local_task() {
    for (connection, titled) in [
        (ConnectionKind::AnthropicKey, true),
        (ConnectionKind::LocalChat, false),
    ] {
        let scratch = Scratch::new("page-local-jobs");
        let store = task_on(&scratch, connection);
        let side = store.side();
        let read = ReadJob {
            control: control(),
            key: JobKey {
                thread: TASK,
                serial: 1,
            },
            kind: JobKind::Title,
            origin: Origin::Task(TASK),
            snapshot: Some(snapshot()),
            picture_models: Vec::new(),
            compact_at: 0,
        };
        let job = super::context::read_job(Some(&side), read, ContextTuning::default(), || ());
        assert_eq!(
            job.result.expect("read").is_some(),
            titled,
            "{connection:?}"
        );
        let compact = CompactContext {
            control: control(),
            key: build(control(), connection).key,
            thread: TASK,
            snapshot: Some(RunSnapshot {
                choice: Some(on(connection)),
                ..snapshot()
            }),
            room: 1000,
        };
        let compact = super::context::read_compact(Some(&side), compact, || ());
        assert_eq!(
            compact
                .result
                .is_err_and(|failed| failed == Unbuilt::Failed),
            !titled,
            "{connection:?}"
        );
    }
}

/// A task on a cloud model gets a title and a summary from its cloud turns alone: a turn stored for a
/// local server, one of unknown origin and a message with no run are in neither request, and with no
/// cloud turn there is none. Mutations: title or summarize a task from any of its runs.
#[test]
fn a_cloud_job_reads_a_mixed_tasks_cloud_turns_alone() {
    let first = |marks: &str| format!("UPDATE runs SET {marks} WHERE id = 1");
    let words = |kind: &str| {
        format!(
            "INSERT INTO events (thread, kind, text, created_ms) VALUES (2, '{kind}', 'first', 0)"
        )
    };
    let local = "cloud = 0, local_tag = x'0000000000000007'";
    let all = format!("UPDATE runs SET {local}");
    for (change, reads) in [
        (first("cloud = 1"), Some("first")),
        (first(local), Some("second")),
        (first("cloud = 0"), Some("second")),
        (words("user"), None),
        (words("assistant_text"), None),
        (all, None),
    ] {
        for kind in [JobKind::Title, JobKind::Compact] {
            let scratch = Scratch::new("page-local-turn-jobs");
            let mut store = task_on(&scratch, ConnectionKind::AnthropicKey);
            store
                .end_run(TASK, RunId(2), &[], RunEnd::Done)
                .expect("ended");
            if reads.is_none() {
                store
                    .conn_for_tests()
                    .execute("UPDATE runs SET cloud = 0", [])
                    .expect("no cloud turn");
            }
            store
                .conn_for_tests()
                .execute(&change, [])
                .expect("changed");
            let side = store.side();
            let read = ReadJob {
                control: control(),
                key: JobKey {
                    thread: TASK,
                    serial: 1,
                },
                kind,
                origin: Origin::Task(TASK),
                snapshot: Some(snapshot()),
                picture_models: Vec::new(),
                compact_at: 0,
            };
            let tuning = ContextTuning {
                raw_runs: 0,
                ..ContextTuning::default()
            };
            let job = super::context::read_job(Some(&side), read, tuning, || ());
            let ask = job.result.expect("read");
            let sent = ask.map(|ask| {
                let input = &ask.built.request.input;
                let said = input.iter().filter_map(|item| match item {
                    InputItem::Message { text, .. } => Some(text.as_str()),
                    _ => None,
                });
                said.collect::<Vec<_>>().join("\n")
            });
            assert_eq!(sent.is_some(), reads.is_some(), "{change} {kind:?}");
            if let (Some(sent), Some(reads)) = (sent, reads) {
                assert!(sent.contains(&format!("{reads} ask")), "{kind:?}: {sent}");
                if reads == "second" {
                    assert!(!sent.contains("first"), "{kind:?}: {sent}");
                }
            }
        }
    }
}

/// A run under way keeps the model its turn had when the task's choice changes: a cloud run still
/// builds and compacts on its cloud model, with nothing of a local turn, and a local one still builds
/// for its server. Nothing written after the switch goes into the cloud run's later rounds: the line that
/// says so, a local turn and its answer, or a new title. Mutations: refuse a cloud read of a task set to
/// a local model; or a local one of a task set to a cloud model; or let a cloud model read every run.
#[test]
fn a_run_under_way_keeps_its_model_when_the_task_changes_its_own() {
    use ConnectionKind::{AnthropicKey, LocalChat};
    for (ran_on, now) in [(AnthropicKey, LocalChat), (LocalChat, AnthropicKey)] {
        let scratch = Scratch::new("page-local-switched");
        let mut store = task_on(&scratch, ran_on);
        store
            .conn_for_tests()
            .execute(
                "UPDATE runs SET cloud = 0, local_tag = x'0000000000000009' WHERE id = 1",
                [],
            )
            .expect("another server's first turn");
        let set = store.set_model(TASK, Some(&on(now))).expect("set");
        assert!(matches!(set, ChoiceRead::Found { .. }), "{now:?}: {set:?}");
        if now == LocalChat {
            store
                .begin_turn(TASK, None, RunId(3), "later ask")
                .expect("a local turn");
            let answer = NewEvent {
                kind: EventKind::AssistantText,
                text: Some("later answer"),
                body: None,
            };
            store
                .end_run(TASK, RunId(3), &[answer], RunEnd::Done)
                .expect("ended");
            store
                .conn_for_tests()
                .execute_batch(
                    "UPDATE runs SET cloud = 0, local_tag = x'0000000000000007' WHERE id = 3;
                     UPDATE threads SET title = 'later title' WHERE id = 2;",
                )
                .expect("written after the switch");
        }
        let side = store.side();
        let later = BuildContext {
            first: false,
            snapshot: Some(RunSnapshot {
                choice: Some(on(ran_on)),
                ..snapshot()
            }),
            ..build(control(), ran_on)
        };
        let built = super::context::read(Some(&side), later, ContextTuning::default(), || ());
        let request = built.result.expect("built").request;
        assert_eq!(request.choice, Some(on(ran_on)));
        let input = &request.input;
        let [InputItem::Message { text, .. }] = &input[..] else {
            panic!("{ran_on:?}: its own turn alone: {}", input.len());
        };
        assert!(text.contains("second ask"), "{ran_on:?}: {text}");
        for sent in [text, request.instructions.as_str()] {
            for after in ["later", "local-model"] {
                assert!(!sent.contains(after), "{ran_on:?}: {sent}");
            }
        }
        let compact = CompactContext {
            control: control(),
            key: build(control(), ran_on).key,
            thread: TASK,
            snapshot: Some(RunSnapshot {
                choice: Some(on(ran_on)),
                ..snapshot()
            }),
            room: 1000,
        };
        let compact = super::context::read_compact(Some(&side), compact, || ());
        assert_eq!(compact.result.is_ok(), ran_on == AnthropicKey);
    }
}
