//! A local task on the page reader: its first build reads its own plain text and nothing a build
//! adds, and no title or summary is read for it.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    AssistantName, ChoiceRead, ConnectionKind, Effort, ModelChoice, ModelSlug, RunId, ThreadId,
};

use crate::config::tuning::ContextTuning;
use crate::context::{ConnectionTag, InputItem, Origin, Role, Route, RunSnapshot};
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
    // Bound as its first stored local turn would bind it, to the snapshot's server.
    store
        .conn_for_tests()
        .execute(
            "UPDATE threads SET local_tag = x'0000000000000007' WHERE id = 2 AND connection = 'local_chat'",
            [],
        )
        .expect("bound");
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
        arrived.set_local(Some(crate::coordinator::LocalArrival {
            tag: 7,
            endpoint: crate::connections::local::endpoint::LoopbackEndpoint::for_tests(
                "127.0.0.1:1",
            ),
            model: kumochi_protocol::message::LocalModelId::new("local-model").expect("id"),
            screen: false,
            served: Some(crate::coordinator::Served::plain("local-model")),
        }));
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

/// A task saved on a cloud model gets no title or summary from it while one of its turns may have
/// been a local model's: one stored for a local server, one of unknown origin, or a message with no
/// run. A notice with no run is no turn.
#[test]
fn no_cloud_job_reads_a_task_that_holds_a_local_turn() {
    for (change, titled) in [
        (
            "UPDATE runs SET cloud = 1, local_tag = NULL WHERE id = 1",
            true,
        ),
        (
            "UPDATE runs SET cloud = 0, local_tag = x'0000000000000007' WHERE id = 1",
            false,
        ),
        (
            "UPDATE runs SET cloud = 0, local_tag = NULL WHERE id = 1",
            false,
        ),
        (
            "INSERT INTO events (thread, kind, text, created_ms) VALUES (2, 'user', 'x', 0)",
            false,
        ),
        (
            "INSERT INTO events (thread, kind, text, created_ms) VALUES (2, 'assistant_text', 'x', 0)",
            false,
        ),
        (
            "INSERT INTO events (thread, kind, text, created_ms) VALUES (2, 'model_changed', 'x', 0)",
            true,
        ),
    ] {
        for kind in [JobKind::Title, JobKind::Compact] {
            let scratch = Scratch::new("page-local-turn-jobs");
            let store = task_on(&scratch, ConnectionKind::AnthropicKey);
            let marked = store.conn_for_tests().execute(change, []).expect("marked");
            assert_eq!(marked, 1);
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
                compact_at: 0,
            };
            let job = super::context::read_job(Some(&side), read, ContextTuning::default(), || ());
            let found = job.result.expect("read").is_some();
            assert!(titled || !found, "{change} {kind:?}");
            if kind == JobKind::Title {
                assert_eq!(found, titled, "{change}");
            }
        }
    }
}

/// An inline rewrite reads nothing of a task stored as local, even for a run pinned to a cloud
/// choice.
#[test]
fn a_local_task_is_never_compacted_under_a_cloud_snapshot() {
    let scratch = Scratch::new("page-local-cloud-compact");
    let store = task_on(&scratch, ConnectionKind::LocalChat);
    let side = store.side();
    let compact = CompactContext {
        control: control(),
        key: build(control(), ConnectionKind::AnthropicKey).key,
        thread: TASK,
        snapshot: Some(RunSnapshot {
            choice: Some(on(ConnectionKind::AnthropicKey)),
            ..snapshot()
        }),
        room: 1000,
    };
    let compact = super::context::read_compact(Some(&side), compact, || ());
    assert!(
        compact
            .result
            .is_err_and(|failed| failed == Unbuilt::Failed)
    );
}

/// A later round whose snapshot still says cloud builds nothing of a task stored as local, while
/// the same round builds for a task stored on that cloud route.
#[test]
fn a_local_task_is_never_built_under_a_stale_cloud_snapshot() {
    for (stored, builds) in [
        (ConnectionKind::AnthropicKey, true),
        (ConnectionKind::LocalChat, false),
    ] {
        let scratch = Scratch::new("page-local-stale-cloud");
        let store = task_on(&scratch, stored);
        let side = store.side();
        let later = BuildContext {
            first: false,
            snapshot: Some(RunSnapshot {
                choice: Some(on(ConnectionKind::AnthropicKey)),
                ..snapshot()
            }),
            ..build(control(), ConnectionKind::AnthropicKey)
        };
        let built = super::context::read(Some(&side), later, ContextTuning::default(), || ());
        assert_eq!(
            built.result.is_ok(),
            builds,
            "{stored:?}: {:?}",
            built.result.err()
        );
        if !builds {
            assert!(matches!(built.result, Err(Unbuilt::Failed)));
        }
    }
}
