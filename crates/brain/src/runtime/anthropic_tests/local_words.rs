//! What was said to a model on this computer, in the requests a cloud model is really sent.

use kumochi_protocol::message::{
    ChoiceRead, ConnectionKind, DeliveryProof, Effort, EventId, HistoryFailure,
    HistoryFailureCause, LocalModelId, ModelChoice, ModelSlug, RepeatHow, ScreenRecipient,
};

use super::*;
use crate::connections::anthropic::tls;
use crate::context::{ConnectionTag, Route};
use crate::coordinator::StoreOp;
use crate::dispatch::ToolOutput;
use crate::engines::{CallId, Opaque};
use crate::store::{Claim, EventKind, LocalBind, LocalClaim, NewEvent, RunEnd};

/// In every word a local model was told or said, and in every word of unknown origin.
const KEPT: &str = "zqxkept";
const TAG: ConnectionTag = ConnectionTag(7);
const MAIN: ThreadId = ThreadId(1);
const LOCAL_TASK: ThreadId = ThreadId(2);
const CLOUD_TASK: ThreadId = ThreadId(3);
const UNKNOWN_TASK: ThreadId = ThreadId(4);

fn answered(text: &str) -> [NewEvent<'_>; 1] {
    [NewEvent {
        kind: EventKind::AssistantText,
        text: Some(text),
        body: None,
    }]
}

/// Stores a turn in `thread` for the local server whose tag is [`TAG`].
fn local_turn(store: &mut Store, thread: ThreadId, title: Option<&str>, run: RunId) {
    let model = LocalModelId::new("m").expect("id");
    let slug = ModelSlug::new("local-m").expect("slug");
    let default = ModelChoice {
        model: slug.clone(),
        effort: Effort::Low,
        connection: ConnectionKind::LocalChat,
    };
    let claim = LocalClaim {
        tag: TAG,
        endpoint: "127.0.0.1:1",
        model: &model,
        slug: &slug,
        default: Some(&default),
    };
    let ask = format!("{KEPT} ask shared");
    assert_eq!(
        store
            .begin_routed_turn((thread, title), run, &ask, None, None, Claim::Local(claim))
            .expect("stored"),
        LocalBind::Bound
    );
}

/// Stores one ended local run in `thread`, with a drawing round, a drawing on screen, a working
/// note and an answer.
fn local_run(store: &mut Store, thread: ThreadId, title: Option<&str>, run: RunId) {
    local_turn(store, thread, title, run);
    let call = json!({"id":"call_0","type":"function",
        "function":{"name":"draw","arguments":format!("{{\"{KEPT}\":1}}")}});
    store
        .append_round(
            (thread, run),
            Route::local(TAG),
            Some(&format!("{KEPT} round")),
            &[Opaque::new(call.to_string().into_bytes()).expect("small")],
            &[(
                CallId::new("call_0").expect("call"),
                ToolOutput::Text(format!("{KEPT} result")),
            )],
        )
        .expect("a round");
    let header = serde_json::from_value(json!({
        "begin":{"v":1,"scene":format!("{KEPT}-scene-{}", run.0),"surface":"overlay","alt":KEPT},
        "layout_version":2
    }))
    .expect("header");
    let Ok(kumochi_scene::Record::Step(step)) = kumochi_scene::parse_record(
        br#"{"step":{"id":"first","put":[{"text":{"id":"zqxkept-text","at":[0,0],"text":"zqxkept"}}]}}"#,
    ) else {
        panic!("a step")
    };
    store
        .drawing_write(&crate::drawing::Write::Step {
            thread,
            run,
            target: crate::drawing::Target::New(header),
            clear: Vec::new(),
            revision: 1,
            layout_version: 2,
            step: Arc::new(step),
            protected: true,
        })
        .expect("a drawing");
    let (note, said) = (format!("{KEPT} note"), format!("{KEPT} answer shared"));
    let [answer] = answered(&said);
    let note = NewEvent {
        kind: EventKind::Note,
        text: Some(&note),
        body: None,
    };
    store
        .end_run(thread, run, &[note, answer], RunEnd::Done)
        .expect("ended");
}

fn cloud_run(store: &mut Store, thread: ThreadId, title: Option<&str>, run: RunId, words: &str) {
    store
        .begin_turn(thread, title, run, &format!("{words} ask"))
        .expect("turn");
    let said = format!("{words} answer");
    store
        .end_run(thread, run, &answered(&said), RunEnd::Done)
        .expect("ended");
}

/// Forgets who `run` was for, as a build that never said would store it.
fn unmark(store: &Store, run: RunId) {
    store
        .conn_for_tests()
        .execute(
            "UPDATE runs SET cloud = 0, local_tag = NULL WHERE id = ?1",
            [run.0.cast_signed()],
        )
        .expect("unmarked");
}

/// Kumo's chat holding cloud, local and unknown turns, then a local task, a cloud one and one of
/// unknown origin that all match the word "shared"; the runs stored.
fn seeded_history(scratch: &Scratch) -> u64 {
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("recover");
    assert_eq!(store.main_thread().expect("main"), MAIN);
    cloud_run(&mut store, MAIN, None, RunId(1), "cloudbefore");
    local_run(&mut store, MAIN, None, RunId(2));
    cloud_run(&mut store, MAIN, None, RunId(3), &format!("{KEPT} unknown"));
    unmark(&store, RunId(3));
    let title = format!("{KEPT} title");
    local_run(&mut store, LOCAL_TASK, Some(&title), RunId(4));
    cloud_run(
        &mut store,
        CLOUD_TASK,
        Some("cloud title"),
        RunId(5),
        "shared cloud",
    );
    cloud_run(
        &mut store,
        UNKNOWN_TASK,
        Some(&title),
        RunId(6),
        &format!("shared {KEPT}"),
    );
    unmark(&store, RunId(6));
    6
}

fn keeps_quiet(sent: &[String]) {
    for (at, body) in sent.iter().enumerate() {
        assert!(!body.contains(KEPT), "request {at}: {body}");
        assert!(!body.contains("local-m"), "request {at}: {body}");
    }
}

/// Kumo's chat moves from a local model to a cloud one, which then searches, reads and lists
/// everything it can: no request carries a word, title, result or drawing of a local turn, or of
/// one the store can't place.
#[tokio::test]
async fn a_cloud_model_is_never_sent_what_a_local_one_was_told_or_said() {
    let scratch = Scratch::new("local-words-tools");
    let last = seeded_history(&scratch);
    let store = seed_key(&scratch);
    let read = |task: ThreadId| {
        tool_call(
            SIG_1,
            "read_history",
            &json!({"task":task.0,"from":1,"to":9999}),
        )
    };
    let sent = Box::pin(play(
        &scratch,
        store,
        &[(1, last + 1, "now"), (2, last + 2, "again")],
        vec![
            calls(SIG_1, "shared"),
            calls(SIG_1, KEPT),
            read(LOCAL_TASK),
            read(UNKNOWN_TASK),
            read(CLOUD_TASK),
            tool_call(SIG_1, "list_tasks", &json!({})),
            answers("Done."),
            answers("Again."),
        ],
    ))
    .await;
    assert_eq!(sent.len(), 8);
    // The model's own search for the word is its to repeat; nothing else may hold it.
    let sent: Vec<String> = sent
        .into_iter()
        .map(|body| body.replace(&format!("\"query\":\"{KEPT}\""), ""))
        .collect();
    keeps_quiet(&sent);
    assert!(sent[0].contains("cloudbefore ask") && sent[0].contains("cloudbefore answer"));
    assert!(
        sent[1].contains("shared cloud"),
        "the search answers: {}",
        sent[1]
    );
    assert!(sent[5].contains("shared cloud answer"), "the read answers");
    assert!(sent[6].contains("cloud title"), "the list answers");
    assert!(sent[7].contains("Done.") && sent[7].contains("cloudbefore ask"));
}

/// A profile written before turns recorded who they were for held only cloud ones, whichever cloud
/// model a chat or task was saved on: all of its history still goes to a cloud model, in Kumo's
/// chat and to the tools that read tasks, and nothing is said to be left out.
#[tokio::test]
async fn an_older_profiles_whole_history_still_goes_to_a_cloud_model() {
    let scratch = Scratch::new("local-words-older");
    let older = crate::store::tests::store_at(scratch.dir(), 20);
    rusqlite::Connection::open(&older)
        .expect("raw open")
        .execute_batch(
            "INSERT INTO threads (id, title, created_ms, updated_ms, kind)
             VALUES (1, 'Kumo', 1, 1, 'main');
             INSERT INTO threads (id, title, created_ms, updated_ms, model, effort, connection)
             VALUES (3, 'chosen task', 1, 1, 'claude-sonnet-5-5', 'medium', 'anthropic_key'),
                    (4, 'default task', 1, 1, NULL, NULL, NULL);
             INSERT INTO runs (id, thread, state, started_ms)
             VALUES (1, 1, 'active', 1), (2, 1, 'active', 1), (3, 3, 'active', 1),
                    (4, 4, 'active', 1);
             INSERT INTO events (thread, run, kind, text, created_ms)
             VALUES (1, 1, 'user', 'first ask', 1), (1, 1, 'assistant_text', 'first answer', 1),
                    (1, 2, 'user', 'second ask', 1), (1, 2, 'assistant_text', 'second answer', 1),
                    (3, 3, 'user', 'chosen ask', 1), (3, 3, 'assistant_text', 'chosen answer', 1),
                    (4, 4, 'user', 'default ask', 1),
                    (4, 4, 'assistant_text', 'default answer', 1);
             UPDATE runs SET state = 'done', ended_ms = 1;",
        )
        .expect("an older profile");
    std::fs::rename(&older, scratch.db()).expect("in place");
    let store = seed_key(&scratch);
    let read = |task: u64| {
        let input = json!({"task":task,"from":1,"to":9999});
        tool_call(SIG_1, "read_history", &input)
    };
    let sent = Box::pin(play(
        &scratch,
        store,
        &[(1, 5, "now"), (2, 6, "again")],
        vec![
            read(3),
            read(4),
            tool_call(SIG_1, "list_tasks", &json!({})),
            answers("Done."),
            answers("Again."),
        ],
    ))
    .await;
    for (request, words) in [
        (
            0,
            &["first ask", "first answer", "second ask", "second answer"][..],
        ),
        (1, &["chosen ask", "chosen answer"]),
        (2, &["default ask", "default answer"]),
        (3, &["chosen task", "default task"]),
    ] {
        for word in words {
            assert!(sent[request].contains(word), "{word}: {}", sent[request]);
        }
    }
    let lines: i64 = rusqlite::Connection::open(scratch.db())
        .expect("raw open")
        .query_row(
            "SELECT count(*) FROM events WHERE kind = 'turns_left_out'",
            [],
            |row| row.get(0),
        )
        .expect("counted");
    assert_eq!(lines, 0);
}

/// Compacting Kumo's chat asks a cloud model to summarize the cloud's turns alone, and the next
/// turn carries that summary and still nothing local.
#[tokio::test]
async fn a_summary_is_never_asked_for_with_local_words_in_it() {
    let scratch = Scratch::new("local-words-summary");
    let last = seeded_history(&scratch);
    let first = last + 25;
    {
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recover");
        for run in last + 1..first {
            if run % 2 == 0 {
                local_run(&mut store, MAIN, None, RunId(run));
            } else {
                cloud_run(&mut store, MAIN, None, RunId(run), "cloudlater");
            }
        }
    }
    let store = seed_key(&scratch);
    let catalog = json!({"data":[{"type":"model","id":MODEL,"display_name":"Synthetic model"}],"has_more":false});
    let peer = Scripted(Arc::new(Mutex::new(Script {
        responses: [
            http("application/json", &catalog.to_string()),
            answers("Done."),
            answers("Synthetic summary."),
            answers("Again."),
        ]
        .into(),
        ..Script::default()
    })));
    let mut brain = replay_brain(&scratch, store, peer.clone(), 3);
    brain.compact_at = 1;
    let mut seen = brain.observe();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        loop {
            if matches!(shell.next_control().await.expect("control"),
                Some(ControlToShell::Connections(view)) if view.anthropic == KeyView::Ready)
            {
                break;
            }
        }
        while !matches!(shell.data().await, DataToShell::Models { .. }) {}
        for (turn, run) in [(1, RunId(first)), (2, RunId(first + 1))] {
            answered_turn(&mut shell, turn, run, "now").await;
            if turn == 2 {
                break;
            }
            timeout(PATIENCE, async {
                while !matches!(
                    seen.recv().await.expect("the brain reports"),
                    crate::runtime::Seen::StoreOpQueued(
                        crate::coordinator::StoreOp::StoreSummary { .. }
                    )
                ) {}
            })
            .await
            .expect("the chat is summarized");
        }
        drop(shell);
    };
    let (ended, ()) = timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    })
    .await
    .expect("routed runtime finishes");
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    let sent = posted(&peer);
    keeps_quiet(&sent);
    assert_eq!(sent.len(), 3, "the turn, the summary and the next turn");
    assert!(sent[1].contains("cloudlater ask"), "{}", sent[1]);
    assert!(sent[2].contains("Synthetic summary."), "{}", sent[2]);
}

/// A failed local turn that Kumo's chat offers to send again sends a cloud model nothing. A task that
/// was a local model's, or that holds words the store can't place, goes on with a cloud one, which is
/// sent the new turn and nothing from before it, title and drawings included. The title it then asks
/// for, and Kumo's own next turn, carry none of it either.
#[tokio::test]
async fn a_repeat_or_a_task_moved_to_a_cloud_model_sends_it_nothing_local() {
    let scratch = Scratch::new("local-words-repeat");
    let last = seeded_history(&scratch);
    let event = {
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recover");
        let moved = store.set_model(LOCAL_TASK, None).expect("set");
        assert!(matches!(moved, ChoiceRead::Found { .. }), "{moved:?}");
        local_turn(&mut store, MAIN, None, RunId(last + 1));
        let failed = RunEnd::Failed(crate::store::Failure::Connection(HistoryFailure {
            cause: HistoryFailureCause::LocalNotAnswering,
            delivery: DeliveryProof::NotSent,
        }));
        store
            .end_run(MAIN, RunId(last + 1), &[], failed)
            .expect("ended");
        store
            .conn_for_tests()
            .query_row(
                "SELECT max(id) FROM events WHERE kind = 'user'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .expect("the turn")
    };
    let store = seed_key(&scratch);
    let catalog = json!({"data":[{"type":"model","id":MODEL,"display_name":"Synthetic model"}],"has_more":false});
    let peer = Scripted(Arc::new(Mutex::new(Script {
        responses: [
            http("application/json", &catalog.to_string()),
            answers("Done."),
            answers("Synthetic title"),
            answers("Done."),
            answers("Synthetic title"),
            answers("Done."),
        ]
        .into(),
        ..Script::default()
    })));
    let mut brain = replay_brain(&scratch, store, peer.clone(), 5);
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let typed = |turn, thread| DataToBrain::TextSubmit {
        turn,
        screen: ScreenChoice::None,
        thread: Some(thread),
        text: "now".into(),
    };
    let repeat = DataToBrain::Repeat {
        turn: 1,
        thread: MAIN,
        event: EventId(event.cast_unsigned()),
        how: RepeatHow::TryAgain,
        working: None,
    };
    let client = async {
        while !matches!(shell.next_control().await.expect("control"),
            Some(ControlToShell::Connections(view)) if view.anthropic == KeyView::Ready)
        {}
        while !matches!(shell.data().await, DataToShell::Models { .. }) {}
        for (message, ends, titled) in [
            (repeat, Phase::Failed, false),
            (typed(2, UNKNOWN_TASK), Phase::Done, true),
            (typed(3, LOCAL_TASK), Phase::Done, true),
            (typed(4, MAIN), Phase::Done, false),
        ] {
            let frame = frame::encode(&message, Pipe::Data).expect("encodes");
            shell.data_out.write_all(&frame).await.expect("submitted");
            let mut phase = shell.state().await.1;
            while matches!(phase, Phase::Thinking | Phase::Answering) {
                phase = shell.state().await.1;
            }
            assert_eq!(phase, ends, "{message:?}");
            while titled && shell.control().await != Some(ControlToShell::ThreadsChanged) {}
        }
        assert_eq!(
            shell.kept,
            [
                (RunId(last + 2), false),
                (RunId(last + 3), true),
                (RunId(last + 4), true),
                (RunId(last + 5), true)
            ],
            "every turn's word, once"
        );
        drop(shell);
    };
    let (ended, ()) = Box::pin(timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    }))
    .await
    .expect("routed runtime finishes");
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    let sent = posted(&peer);
    keeps_quiet(&sent);
    assert_eq!(sent.len(), 5, "the typed turns, and a title for each task");
    assert!(sent[4].contains("cloudbefore ask"), "{}", sent[4]);
}

fn posted(peer: &tls::Scripted) -> Vec<String> {
    let script = peer.0.lock().expect("peer");
    script.requests[1..]
        .iter()
        .map(|request| String::from_utf8_lossy(request).into_owned())
        .collect()
}

/// What the person changes once a turn is sent and before it's stored.
#[derive(Clone, Copy, Debug)]
enum Switch {
    Nothing,
    /// The task's own model.
    Task,
    /// The default it follows.
    Default,
}

/// A turn sent to the model on this computer, in `thread` or a new one.
struct Waiting {
    name: &'static str,
    thread: Option<ThreadId>,
    /// The task names the local model itself; otherwise it follows a local default.
    own: bool,
    switch: Switch,
}

/// A turn sent to the model on this computer waits to be stored behind the outcome of the run it
/// follows, and the chat's own model or the default moves to a cloud one meanwhile. It's still
/// answered here, and no cloud request ever holds its words or the title made from them. Only the
/// person's change to the task's own model outlives it. Mutation: write that change before the
/// turn's first build has read its model.
#[tokio::test]
async fn a_switch_never_overtakes_a_turn_already_sent_to_a_local_model() {
    use Switch::{Default, Nothing, Task};
    for (name, thread, own, switch) in [
        ("own", Some(CLOUD_TASK), true, Nothing),
        ("own-switched", Some(CLOUD_TASK), true, Task),
        ("default", Some(CLOUD_TASK), false, Nothing),
        ("default-switched", Some(CLOUD_TASK), false, Default),
        ("new-switched", None, false, Default),
        ("kumo-switched", Some(MAIN), false, Default),
    ] {
        Box::pin(switched_while_waiting(Waiting {
            name,
            thread,
            own,
            switch,
        }))
        .await;
    }
}

#[expect(clippy::too_many_lines, reason = "one scenario, read top to bottom")]
async fn switched_while_waiting(turn: Waiting) {
    use crate::connections::local::endpoint::LoopbackEndpoint;
    use crate::connections::local::named;
    use crate::connections::local::tests::read_request;
    use crate::coordinator::StoreOp;
    use crate::runtime::Seen;
    use kumochi_protocol::message::{SettingsOp, ThreadOp, WorkingTask};
    const ANSWER: &[u8] =
        include_bytes!("../../../fixtures/local/llama-server-b12774-tool-result-answer.sse");

    let Waiting {
        name,
        thread,
        own,
        switch,
    } = turn;
    // The turn before it, in another chat, which goes to a cloud model.
    let first = if thread == Some(MAIN) {
        CLOUD_TASK
    } else {
        MAIN
    };
    let scratch = Scratch::new(&format!("local-words-{name}"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let id = LocalModelId::new("m").expect("id");
    let slug = named(server, &id).slug;
    let cloud = ModelChoice {
        model: ModelSlug::new(MODEL).expect("slug"),
        effort: Effort::Medium,
        connection: ConnectionKind::AnthropicKey,
    };
    {
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recover");
        assert_eq!(store.main_thread().expect("main"), MAIN);
        let conn = store.conn_for_tests();
        conn.execute(
            "INSERT INTO threads (id, title, created_ms, updated_ms, model, effort, connection)
             VALUES (3, 'task', 1, 1, ?1, ?2, ?3)",
            rusqlite::params![
                own.then_some(slug.as_str()),
                own.then_some("low"),
                own.then_some("local_chat"),
            ],
        )
        .expect("an unused task");
        conn.execute(
            "UPDATE threads SET model = ?1, effort = 'medium', connection = 'anthropic_key'
             WHERE id = ?2",
            (MODEL, first.0.cast_signed()),
        )
        .expect("a cloud model of its own");
    }
    let vault = seed_key(&scratch);
    if !own {
        std::fs::write(
            scratch
                .db()
                .with_file_name(kumochi_protocol::constants::CONFIG_FILE),
            format!(
                "[default_model]\nconnection = \"LocalChat\"\nmodel = \"{}\"\neffort = \"Low\"\n",
                slug.as_str()
            ),
        )
        .expect("a local default");
    }
    let catalog = json!({"data":[{"type":"model","id":MODEL,"display_name":"Synthetic model"}],"has_more":false});
    let peer = Scripted(Arc::new(Mutex::new(Script {
        responses: [
            http("application/json", &catalog.to_string()),
            tool_call(SIG_1, "list_tasks", &json!({})),
        ]
        .into(),
        ..Script::default()
    })));
    let mut brain = replay_brain(&scratch, vault, peer.clone(), 1);
    brain.set_local_server(Some((server, id))).expect("serving");
    let round = brain.hold_store(|op| matches!(op, StoreOp::RoundItems(_)));
    let mut seen = brain.observe();
    let answering = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let request = read_request(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .expect("head");
        stream.write_all(ANSWER).await.expect("body");
        String::from_utf8(request).expect("text")
    });
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        while !matches!(shell.next_control().await.expect("control"),
            Some(ControlToShell::Connections(view)) if view.anthropic == KeyView::Ready)
        {}
        while !matches!(shell.data().await, DataToShell::Models { connection, .. }
            if connection == ConnectionKind::AnthropicKey)
        {}
        for (turn, thread, text) in [(1, Some(first), "now"), (2, thread, KEPT)] {
            let working = (first == CLOUD_TASK).then_some(WorkingTask {
                thread: first,
                run: RunId(1),
            });
            let typed = if turn == 2 {
                DataToBrain::LocalText {
                    turn,
                    thread,
                    working,
                    sent_on: None,
                    text: text.into(),
                }
            } else {
                DataToBrain::TextSubmit {
                    turn,
                    screen: ScreenChoice::None,
                    thread,
                    text: text.into(),
                }
            };
            let frame = frame::encode(&typed, Pipe::Data).expect("encodes");
            shell.data_out.write_all(&frame).await.expect("submitted");
            if turn == 1 {
                while !matches!(
                    seen.recv().await.expect("the brain reports"),
                    Seen::StoreOpStarted(StoreOp::RoundItems(_))
                ) {}
            }
        }
        while !matches!(
            shell.next_control().await.expect("control"),
            Some(ControlToShell::RunState {
                run: RunId(2),
                phase: Phase::Thinking,
                ..
            })
        ) {}
        // The settings change after it is saved only once the first was taken.
        let change = match switch {
            Switch::Default => SettingsOp::SetDefaultModel(cloud.clone()),
            Switch::Nothing | Switch::Task => SettingsOp::SetTaskbar(false),
        };
        if let (Switch::Task, Some(thread)) = (switch, thread) {
            let set = ThreadOp::SetModel {
                request: 1,
                thread,
                choice: Some(cloud.clone()),
            };
            shell.send(&ControlToBrain::ThreadOp(set)).await;
        }
        shell.send(&ControlToBrain::Settings(change)).await;
        loop {
            match seen.recv().await.expect("the brain reports") {
                Seen::SettingsCommitted => break,
                Seen::StoreOpQueued(StoreOp::BeginTurn { run: RunId(2), .. }) => {
                    panic!("{name}: stored before the switch")
                }
                _ => {}
            }
        }
        round.send(()).expect("the store waits");
        while !matches!(
            shell.next_control().await.expect("control"),
            Some(ControlToShell::RunState {
                run: RunId(2),
                phase: Phase::Done,
                ..
            })
        ) {}
        drop(shell);
    };
    let (ended, ()) = timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    })
    .await
    .unwrap_or_else(|_| panic!("{name}: the turn is answered"));
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    let request = timeout(PATIENCE, answering)
        .await
        .expect("served")
        .expect("server");
    assert!(request.contains(KEPT), "{name}: the server here has it");
    let sent = posted(&peer);
    keeps_quiet(&sent);
    assert_eq!(sent.len(), 1, "{name}: only the first turn went to a cloud");
    let store = Store::open(&scratch.db()).expect("reopen");
    let kept: (bool, bool, Option<String>) = store
        .conn_for_tests()
        .query_row(
            "SELECT r.cloud, r.local_tag IS NOT NULL, t.connection
             FROM runs r JOIN threads t ON t.id = r.thread WHERE r.id = 2",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("the turn");
    let saved = match (thread, switch) {
        (Some(MAIN), _) => None,
        (_, Switch::Task) => Some("anthropic_key".to_owned()),
        _ => Some("local_chat".to_owned()),
    };
    assert_eq!(kept, (false, true, saved), "{name}");
}

/// The brain takes a switch to a cloud model before words the shell had already sent to the model
/// on this computer, since settings come on the other pipe. The words come back to the shell: they
/// aren't stored, their thread isn't made, and no request holds them. The same goes for words the
/// person sent on to one cloud model when another answers by then; the one they named gets them.
/// Mutations: take them as a turn for whichever model answers now; or for any once sent on.
#[tokio::test]
async fn a_switch_the_brain_takes_first_leaves_words_for_a_local_model_unsent() {
    for (name, thread, own, replaces) in [
        ("kumo", Some(MAIN), false, false),
        ("task", Some(CLOUD_TASK), false, false),
        ("own", Some(CLOUD_TASK), true, false),
        ("new", None, false, false),
        ("replacing", Some(MAIN), false, true),
    ] {
        for sent_on in [None, Some("claude-other"), Some(MODEL)] {
            Box::pin(overtaken((name, thread, own, replaces), sent_on)).await;
        }
    }
}

#[expect(clippy::too_many_lines, reason = "one scenario, read top to bottom")]
async fn overtaken(
    (name, thread, own, replaces): (&str, Option<ThreadId>, bool, bool),
    sent_on: Option<&str>,
) {
    use crate::connections::local::{self, endpoint::LoopbackEndpoint};
    use crate::coordinator::StoreOp;
    use crate::runtime::Seen;
    use kumochi_protocol::message::{ErrorKey, ScreenRecipient, SettingsOp, ThreadOp, WorkingTask};

    let named = sent_on == Some(MODEL);
    let name = format!("{name}-{}", sent_on.unwrap_or("local"));
    let scratch = Scratch::new(&format!("local-overtaken-{name}"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let id = LocalModelId::new("m").expect("id");
    let slug = local::named(server, &id).slug;
    let cloud = ModelChoice {
        model: ModelSlug::new(MODEL).expect("slug"),
        effort: Effort::Medium,
        connection: ConnectionKind::AnthropicKey,
    };
    {
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recover");
        assert_eq!(store.main_thread().expect("main"), MAIN);
        let conn = store.conn_for_tests();
        conn.execute(
            "INSERT INTO threads (id, title, created_ms, updated_ms, model, effort, connection)
             VALUES (3, 'task', 1, 1, ?1, ?2, ?3)",
            rusqlite::params![
                own.then_some(slug.as_str()),
                own.then_some("low"),
                own.then_some("local_chat"),
            ],
        )
        .expect("an unused task");
        if replaces {
            conn.execute(
                "UPDATE threads SET model = ?1, effort = 'medium', connection = 'anthropic_key'
                 WHERE id = 3",
                [MODEL],
            )
            .expect("a cloud model of its own");
        }
    }
    let vault = seed_key(&scratch);
    std::fs::write(
        scratch
            .db()
            .with_file_name(kumochi_protocol::constants::CONFIG_FILE),
        format!(
            "[default_model]\nconnection = \"LocalChat\"\nmodel = \"{}\"\neffort = \"Low\"\n",
            slug.as_str()
        ),
    )
    .expect("a local default");
    let catalog = json!({"data":[{"type":"model","id":MODEL,"display_name":"Synthetic model"}],"has_more":false});
    let mut responses = vec![http("application/json", &catalog.to_string())];
    if replaces {
        responses.push(tool_call(SIG_1, "list_tasks", &json!({})));
    }
    if named {
        responses.push(answers("understood"));
    }
    let peer = Scripted(Arc::new(Mutex::new(Script {
        responses: responses.into(),
        ..Script::default()
    })));
    let budget = 1 + u32::from(replaces);
    let mut brain = replay_brain(&scratch, vault, peer.clone(), budget);
    brain.set_local_server(Some((server, id))).expect("serving");
    let round = replaces.then(|| brain.hold_store(|op| matches!(op, StoreOp::RoundItems(_))));
    let mut seen = brain.observe();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        while !matches!(shell.next_control().await.expect("control"),
            Some(ControlToShell::Connections(view)) if view.anthropic == KeyView::Ready)
        {}
        while !matches!(shell.data().await, DataToShell::Models { connection, .. }
            if connection == ConnectionKind::AnthropicKey)
        {}
        let mut turn = 1;
        if replaces {
            let typed = DataToBrain::TextSubmit {
                turn,
                screen: ScreenChoice::None,
                thread: Some(CLOUD_TASK),
                text: "now".into(),
            };
            let frame = frame::encode(&typed, Pipe::Data).expect("encodes");
            shell.data_out.write_all(&frame).await.expect("submitted");
            while !matches!(
                seen.recv().await.expect("the brain reports"),
                Seen::StoreOpStarted(StoreOp::RoundItems(_))
            ) {}
            turn = 2;
        }
        if own {
            let set = ThreadOp::SetModel {
                request: 1,
                thread: CLOUD_TASK,
                choice: Some(cloud.clone()),
            };
            shell.send(&ControlToBrain::ThreadOp(set)).await;
            while !matches!(
                shell.next_control().await.expect("control"),
                Some(ControlToShell::ThreadModelSet { .. })
            ) {}
        } else {
            let set = SettingsOp::SetDefaultModel(cloud.clone());
            shell.send(&ControlToBrain::Settings(set)).await;
            while !matches!(
                seen.recv().await.expect("the brain reports"),
                Seen::SettingsCommitted
            ) {}
        }
        let typed = DataToBrain::LocalText {
            turn,
            thread,
            working: replaces.then_some(WorkingTask {
                thread: CLOUD_TASK,
                run: RunId(1),
            }),
            sent_on: sent_on.map(|slug| ScreenRecipient {
                connection: ConnectionKind::AnthropicKey,
                slug: ModelSlug::new(slug).expect("slug"),
            }),
            text: KEPT.into(),
        };
        let frame = frame::encode(&typed, Pipe::Data).expect("encodes");
        shell.data_out.write_all(&frame).await.expect("submitted");
        if let Some(round) = round {
            while !matches!(
                shell.next_control().await.expect("control"),
                Some(ControlToShell::RunState {
                    run: RunId(2),
                    phase: Phase::Thinking,
                    ..
                })
            ) {}
            round.send(()).expect("the store waits");
        }
        let error = loop {
            if let Some(ControlToShell::RunState {
                run,
                phase: Phase::Failed | Phase::Done,
                error,
                ..
            }) = shell.next_control().await.expect("control")
                && run == RunId(turn.into())
            {
                break error;
            }
        };
        let refused = (!named).then(|| ErrorKey::LocalUnsent.into());
        assert_eq!(error, refused, "{name}");
        drop(shell);
    };
    let (ended, ()) = timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    })
    .await
    .unwrap_or_else(|_| panic!("{name}: the turn is refused"));
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    let sent = posted(&peer);
    if named {
        let request = sent.get(usize::from(replaces)).expect("its request");
        assert!(request.contains(KEPT), "{name}: the model it named has it");
        return;
    }
    keeps_quiet(&sent);
    assert_eq!(sent.len(), usize::from(replaces), "{name}");
    let store = Store::open(&scratch.db()).expect("reopen");
    assert_eq!(
        store.pages().search_ids(KEPT).expect("search"),
        Vec::<ThreadId>::new(),
        "{name}"
    );
    let count = |table: &str| {
        store
            .conn_for_tests()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("count")
    };
    assert_eq!(
        (count("runs"), count("threads")),
        (i64::from(replaces), 2),
        "{name}: nothing of it is stored"
    );
}

/// The cloud model the person sent local words on to, before another one answers.
const NAMED: &str = "claude-opus-5-5";
/// The run of those words, after the two of [`before_sending_on`], and what [`now`] types next.
const SENT: RunId = RunId(3);
const NEXT: RunId = RunId(4);
/// The task a turn with no thread makes.
const NEW_TASK: ThreadId = ThreadId(4);

/// How a turn sent on to [`NAMED`] ends before any request of it is granted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    /// Its model can't answer: its connection isn't ready.
    Refused,
    /// Its model stops taking images, so its attached one can't go.
    Blind,
    Stopped,
    Replaced,
    /// The shell went away, and the brain started again.
    ShellLost,
    /// The brain died with the turn stored, and started again.
    Crashed,
}

/// Kumo's chat and a task, each with an answered cloud turn.
fn before_sending_on(scratch: &Scratch) -> Store {
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("recover");
    assert_eq!(store.main_thread().expect("main"), MAIN);
    cloud_run(&mut store, MAIN, None, RunId(1), "cloudbefore");
    let title = Some("cloud title");
    cloud_run(&mut store, CLOUD_TASK, title, RunId(2), "cloudbefore");
    store
}

fn model(connection: ConnectionKind, slug: &str) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(slug).expect("slug"),
        effort: Effort::Medium,
        connection,
    }
}

fn follow(scratch: &Scratch, choice: &ModelChoice) {
    std::fs::write(
        scratch
            .db()
            .with_file_name(kumochi_protocol::constants::CONFIG_FILE),
        format!(
            "[default_model]\nconnection = \"{:?}\"\nmodel = \"{}\"\neffort = \"Medium\"\n",
            choice.connection,
            choice.model.as_str()
        ),
    )
    .expect("a default");
}

fn recipient(choice: &ModelChoice) -> ScreenRecipient {
    ScreenRecipient {
        connection: choice.connection,
        slug: choice.model.clone(),
    }
}

/// A peer whose key lists both models and that answers every request.
fn answering_peer() -> Scripted {
    checked_peer(&[true])
}

/// [`answering_peer`] on a key checked once for each of `images`: whether its models take them.
fn checked_peer(images: &[bool]) -> Scripted {
    let catalog = |images: &bool| {
        let mut catalog = listing(&[MODEL, NAMED]);
        for entry in catalog["data"].as_array_mut().expect("models") {
            entry["capabilities"] = json!({ "image_input": { "supported": images } });
        }
        http("application/json", &catalog.to_string())
    };
    Scripted(Arc::new(Mutex::new(Script {
        responses: (images.iter().map(catalog))
            .chain((0..12).map(|_| answers("understood")))
            .collect(),
        ..Script::default()
    })))
}

async fn connected(shell: &mut Shell<tokio::io::DuplexStream>) {
    while !matches!(shell.next_control().await.expect("control"),
        Some(ControlToShell::Connections(view)) if view.anthropic == KeyView::Ready)
    {}
    while !matches!(shell.data().await, DataToShell::Models { connection, .. }
        if connection == ConnectionKind::AnthropicKey)
    {}
}

/// `turn`'s attached image, then its words, sent on to `to`.
async fn submit_image(
    shell: &mut Shell<tokio::io::DuplexStream>,
    (turn, thread): (u32, Option<ThreadId>),
    to: ScreenRecipient,
) {
    let jpeg = crate::test_support::sealed_jpeg(8, 8);
    let len = u32::try_from(jpeg.len()).expect("small");
    let bytes = kumochi_protocol::message::ImageBytes(zeroize::Zeroizing::new(jpeg));
    submit(
        shell,
        DataToBrain::ImageBegin {
            turn,
            lens: vec![len],
        },
    )
    .await;
    submit(shell, DataToBrain::ImageChunk { turn, bytes }).await;
    let words = DataToBrain::TextSubmit {
        turn,
        screen: ScreenChoice::AttachedSentOn(to),
        thread,
        text: KEPT.into(),
    };
    submit(shell, words).await;
}

pub(in crate::runtime) async fn submit(
    shell: &mut Shell<tokio::io::DuplexStream>,
    message: DataToBrain,
) {
    let frame = frame::encode(&message, Pipe::Data).expect("encodes");
    shell.data_out.write_all(&frame).await.expect("submitted");
}

/// Reads up to `run`'s `phase`, and its error.
pub(in crate::runtime) async fn reached(
    shell: &mut Shell<tokio::io::DuplexStream>,
    of: RunId,
    until: Phase,
) -> Option<kumochi_protocol::message::UserError> {
    loop {
        if let Some(ControlToShell::RunState {
            run, phase, error, ..
        }) = shell.next_control().await.expect("control")
            && run == of
        {
            if phase == until {
                return error;
            }
            assert!(
                matches!(phase, Phase::Thinking | Phase::Answering),
                "{run:?} ends as {phase:?}: {error:?}"
            );
        }
    }
}

pub(in crate::runtime) fn now(turn: u32, thread: ThreadId) -> DataToBrain {
    DataToBrain::TextSubmit {
        turn,
        screen: ScreenChoice::None,
        thread: Some(thread),
        text: "now".into(),
    }
}

async fn default_to(
    shell: &mut Shell<tokio::io::DuplexStream>,
    seen: &mut tokio::sync::mpsc::UnboundedReceiver<crate::runtime::Seen>,
    choice: &ModelChoice,
) {
    let set = kumochi_protocol::message::SettingsOp::SetDefaultModel(choice.clone());
    shell.send(&ControlToBrain::Settings(set)).await;
    while !matches!(
        seen.recv().await.expect("the brain reports"),
        crate::runtime::Seen::SettingsCommitted
    ) {}
}

fn stored_for(scratch: &Scratch, run: RunId) -> (bool, Option<String>, String) {
    rusqlite::Connection::open(scratch.db())
        .expect("raw open")
        .query_row(
            "SELECT r.cloud, r.sent_on, e.text FROM runs r
             JOIN events e ON e.run = r.id AND e.kind = 'user' WHERE r.id = ?1",
            [run.0.cast_signed()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("the turn")
}

/// Words sent on are stored as the cloud's as soon as their request goes out, while its reply is still
/// to come. Mutation: mark them when the reply starts.
#[tokio::test]
async fn words_sent_on_are_the_clouds_as_they_go_out() {
    let scratch = Scratch::new("local-sent-on-going-out");
    let named = model(ConnectionKind::AnthropicKey, NAMED);
    let vault = seed_key(&scratch);
    drop(before_sending_on(&scratch));
    follow(&scratch, &named);
    let peer = answering_peer();
    let mut brain = replay_brain(&scratch, vault, peer.clone(), 1);
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        connected(&mut shell).await;
        let (reader, silent) = tokio::io::duplex(64);
        peer.0.lock().expect("peer").reader = Some(Box::new(reader));
        let words = DataToBrain::LocalText {
            turn: 1,
            thread: Some(MAIN),
            working: None,
            sent_on: Some(recipient(&named)),
            text: KEPT.into(),
        };
        submit(&mut shell, words).await;
        let uploaded = || {
            let script = peer.0.lock().expect("peer");
            let request = script.requests.get(1);
            request.is_some_and(|request| request.ends_with(b"}"))
        };
        while !uploaded() || !stored_for(&scratch, SENT).0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        drop((silent, shell));
    };
    let (ended, ()) = timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    })
    .await
    .expect("marked with no reply");
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

/// Words sent on to one cloud model stay the local model's until its first request goes out.
/// However the run ends before that, in Kumo's chat, a task or a new one, the next model's
/// request, and any job's, leaves them out, while they stay in the chat. Once it has, they are
/// history like any other. Mutations: store the turn as the cloud's; let any cloud model read a
/// turn sent on; mark it when its engine starts.
#[tokio::test]
async fn words_sent_on_reach_another_cloud_model_only_after_the_one_they_named() {
    use Cut::{Crashed, Refused, Replaced, ShellLost, Stopped};

    for cut in [
        None,
        Some(Refused),
        Some(Stopped),
        Some(Replaced),
        Some(ShellLost),
        Some(Crashed),
    ] {
        for thread in [Some(MAIN), Some(CLOUD_TASK), None] {
            Box::pin(sent_on_then(cut, thread, false)).await;
        }
    }
}

/// The same words with an attached image keep the same rule, its model losing images included.
/// Mutation: store words sent on with a picture as the cloud's.
#[tokio::test]
async fn words_sent_on_with_an_image_reach_another_cloud_model_only_after_the_one_they_named() {
    use Cut::{Blind, Replaced, ShellLost, Stopped};

    for cut in [
        None,
        Some(Blind),
        Some(Stopped),
        Some(Replaced),
        Some(ShellLost),
    ] {
        for thread in [Some(MAIN), Some(CLOUD_TASK), None] {
            Box::pin(sent_on_then(cut, thread, true)).await;
        }
    }
}

#[expect(clippy::too_many_lines, reason = "one scenario, read top to bottom")]
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether the words go with an attached image"
)]
async fn sent_on_then(cut: Option<Cut>, thread: Option<ThreadId>, image: bool) {
    let cut_name = cut.map_or_else(|| "Granted".to_owned(), |cut| format!("{cut:?}"));
    let name = format!("{cut_name}-{}-{image}", thread.map_or(0, |thread| thread.0));
    let scratch = Scratch::new(&format!("local-sent-on-{name}"));
    let named = if cut == Some(Cut::Refused) {
        model(ConnectionKind::ClaudeCode, "opus")
    } else {
        model(ConnectionKind::AnthropicKey, NAMED)
    };
    let next = model(ConnectionKind::AnthropicKey, MODEL);
    let vault = seed_key(&scratch);
    let home = thread.unwrap_or(NEW_TASK);
    let mut store = before_sending_on(&scratch);
    if cut == Some(Cut::Crashed) {
        let title = thread.is_none().then_some(KEPT);
        let claim = Claim::SentOn(&recipient(&named));
        store
            .begin_routed_turn((home, title), SENT, KEPT, None, None, claim)
            .expect("stored");
    } else {
        follow(&scratch, &named);
    }
    drop(store);
    let peer = if cut == Some(Cut::Blind) {
        checked_peer(&[true, false])
    } else {
        answering_peer()
    };
    let say = async |shell: &mut Shell<tokio::io::DuplexStream>| {
        if image {
            return submit_image(shell, (1, thread), recipient(&named)).await;
        }
        let words = DataToBrain::LocalText {
            turn: 1,
            thread,
            working: None,
            sent_on: Some(recipient(&named)),
            text: KEPT.into(),
        };
        submit(shell, words).await;
    };
    if cut == Some(Cut::ShellLost) {
        let mut brain = replay_brain(&scratch, vault.clone(), answering_peer(), 0);
        brain.holds.attach_images();
        let begin = brain.hold_store(|op| matches!(op, StoreOp::BeginTurn { .. }));
        let ((control, data), mut shell) = duplex();
        let mut tap = Tap::from_env();
        let client = async {
            connected(&mut shell).await;
            say(&mut shell).await;
            reached(&mut shell, SENT, Phase::Thinking).await;
            drop(shell);
            begin.send(()).expect("the store waits");
        };
        let (ended, ()) = timeout(PATIENCE, async {
            tokio::join!(brain.serve(control, data, &mut tap), client)
        })
        .await
        .unwrap_or_else(|_| panic!("{name}: the shell goes"));
        assert_eq!(ended, Ended::Lost);
        brain.close().await;
        follow(&scratch, &next);
    }
    let mut brain = checking_brain(&scratch, vault, peer.clone(), (2, 4));
    brain.holds.attach_images();
    let mut begin = matches!(cut, Some(Cut::Blind | Cut::Stopped | Cut::Replaced))
        .then(|| brain.hold_store(|op| matches!(op, StoreOp::BeginTurn { .. })));
    let mut seen = brain.observe();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        connected(&mut shell).await;
        let mut turn = 1;
        if !matches!(cut, Some(Cut::ShellLost | Cut::Crashed)) {
            say(&mut shell).await;
            reached(&mut shell, SENT, Phase::Thinking).await;
            match cut {
                None => drop(reached(&mut shell, SENT, Phase::Done).await),
                Some(Cut::Refused) => drop(reached(&mut shell, SENT, Phase::Failed).await),
                Some(Cut::Blind) => {
                    use kumochi_protocol::message::{ConnectionOp, ErrorKey};
                    let check = ControlToBrain::Connection(ConnectionOp::CheckAnthropicKey);
                    shell.send(&check).await;
                    connected(&mut shell).await;
                    let begin = begin.take().expect("held");
                    begin.send(()).expect("the store waits");
                    let why = reached(&mut shell, SENT, Phase::Failed).await;
                    assert_eq!(why, Some(ErrorKey::ImageUnavailable.into()), "{name}");
                }
                Some(Cut::Stopped) => {
                    let stop = ControlToBrain::Stop {
                        run: SENT,
                        revealed: Vec::new(),
                    };
                    shell.send(&stop).await;
                    reached(&mut shell, SENT, Phase::Interrupted).await;
                }
                _ => {}
            }
            default_to(&mut shell, &mut seen, &next).await;
            turn = 2;
        }
        submit(&mut shell, now(turn, home)).await;
        reached(&mut shell, NEXT, Phase::Thinking).await;
        if let Some(begin) = begin {
            begin.send(()).expect("the store waits");
        }
        reached(&mut shell, NEXT, Phase::Done).await;
        drop(shell);
    };
    let (ended, ()) = timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    })
    .await
    .unwrap_or_else(|_| panic!("{name}: the next turn is answered"));
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    let sent = posted(&peer);
    let turns = |model: &str| -> Vec<&String> {
        let model = format!("\"model\":\"{model}\"");
        sent.iter().filter(|body| body.contains(&model)).collect()
    };
    let (cloud, still, words) = stored_for(&scratch, SENT);
    assert_eq!(words, KEPT, "{name}: the chat keeps it");
    let answer = turns(MODEL)
        .into_iter()
        .find(|body| body.contains("now"))
        .unwrap_or_else(|| panic!("{name}: the next model is asked"));
    if thread.is_some() {
        assert!(answer.contains("cloudbefore ask"), "{name}: {answer}");
    }
    if cut.is_none() {
        assert!(turns(NAMED)[0].contains(KEPT), "{name}: it has its words");
        assert!(answer.contains(KEPT), "{name}: {answer}");
        assert_eq!((cloud, still), (true, None), "{name}");
        return;
    }
    keeps_quiet(&sent);
    assert_eq!(turns(NAMED), Vec::<&String>::new(), "{name}");
    let kind = if cut == Some(Cut::Refused) {
        "claude_code/opus".to_owned()
    } else {
        format!("anthropic_key/{NAMED}")
    };
    assert_eq!((cloud, still), (false, Some(kind)), "{name}");
}

/// Try again and Ask again on words that never reached the cloud model they were sent on to are
/// that same question again: the brain sends them to no cloud model but the one a new yes names.
/// Once that one's request is granted, they are history. Mutations: repeat such words with no yes;
/// check only that there was one, not whom it named.
#[tokio::test]
async fn words_that_never_left_are_sent_again_only_to_the_model_a_new_yes_names() {
    for how in [RepeatHow::TryAgain, RepeatHow::AskAgain] {
        for thread in [MAIN, CLOUD_TASK] {
            Box::pin(sent_again(how, thread)).await;
        }
    }
}

/// Try again follows a refusal, and Ask again a brain that died with the turn stored.
async fn sent_again(how: RepeatHow, thread: ThreadId) {
    let name = format!("{how:?}-{}", thread.0);
    let scratch = Scratch::new(&format!("local-again-{name}"));
    let vault = seed_key(&scratch);
    let named = recipient(&model(ConnectionKind::AnthropicKey, NAMED));
    let event = {
        let mut store = before_sending_on(&scratch);
        store
            .begin_routed_turn(
                (thread, None),
                SENT,
                KEPT,
                None,
                None,
                Claim::SentOn(&named),
            )
            .expect("stored");
        if how == RepeatHow::TryAgain {
            let refused = RunEnd::Failed(crate::store::Failure::Connection(HistoryFailure {
                cause: HistoryFailureCause::Refused,
                delivery: DeliveryProof::NotSent,
            }));
            store.end_run(thread, SENT, &[], refused).expect("ended");
        }
        let newest = "SELECT max(id) FROM events WHERE kind = 'user'";
        let event = store
            .conn_for_tests()
            .query_row(newest, [], |row| row.get::<_, i64>(0));
        EventId(event.expect("the turn").cast_unsigned())
    };
    let again = |turn, sent_on: Option<ScreenRecipient>| match sent_on {
        None => DataToBrain::Repeat {
            turn,
            thread,
            event,
            how,
            working: None,
        },
        Some(sent_on) => DataToBrain::RepeatSentOn {
            turn,
            thread,
            event,
            how,
            working: None,
            sent_on,
        },
    };
    let peer = answering_peer();
    let mut brain = replay_brain(&scratch, vault, peer.clone(), 4);
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let runs = || -> i64 {
        rusqlite::Connection::open(scratch.db())
            .expect("raw open")
            .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
            .expect("count")
    };
    let client = async {
        connected(&mut shell).await;
        for (turn, sent_on) in [(1, None), (2, Some(named.clone()))] {
            submit(&mut shell, again(turn, sent_on)).await;
            let run = RunId(SENT.0 + u64::from(turn));
            assert_eq!(
                reached(&mut shell, run, Phase::Failed).await,
                Some(kumochi_protocol::message::ErrorKey::LocalUnsent.into()),
                "{name}: {turn}"
            );
            assert_eq!(runs(), 3, "{name}: {turn}: nothing is stored");
        }
        assert_eq!(posted(&peer), Vec::<String>::new(), "{name}");
        let next = recipient(&model(ConnectionKind::AnthropicKey, MODEL));
        submit(&mut shell, again(3, Some(next))).await;
        reached(&mut shell, RunId(6), Phase::Done).await;
        submit(&mut shell, now(4, thread)).await;
        reached(&mut shell, RunId(7), Phase::Done).await;
        drop(shell);
    };
    let (ended, ()) = timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    })
    .await
    .unwrap_or_else(|_| panic!("{name}: the repeat is answered"));
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    let sent = posted(&peer);
    assert!(sent[0].contains(KEPT), "{name}: the model it named");
    let after = sent.iter().find(|body| body.contains("now"));
    let after = after.expect("the next turn");
    assert_eq!(after.matches(KEPT).count(), 1, "{name}: once, as history");
    let named = Some(format!("anthropic_key/{NAMED}"));
    assert_eq!(stored_for(&scratch, SENT), (false, named, KEPT.to_owned()));
    assert_eq!(
        stored_for(&scratch, RunId(6)),
        (true, None, KEPT.to_owned())
    );
}

/// Starts a server for `brain` on this computer that answers `count` requests, and hands them back.
pub(in crate::runtime) async fn serving_here(
    brain: &mut Brain,
    count: usize,
    context: u32,
) -> tokio::task::JoinHandle<Vec<String>> {
    use crate::connections::local::endpoint::LoopbackEndpoint;
    use tokio::io::AsyncWriteExt as _;

    const ANSWER: &[u8] = include_bytes!("../../../fixtures/local/synthetic-llama-server-text.sse");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let model = LocalModelId::new("gemma4:12b").expect("id");
    brain
        .set_sized_local_server(Some((server, model)), context)
        .expect("serving");
    tokio::spawn(async move {
        let mut requests = Vec::new();
        for _ in 0..count {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let request = crate::connections::local::tests::read_request(&mut stream).await;
            requests.push(String::from_utf8(request).expect("text"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
                .await
                .expect("head");
            stream.write_all(ANSWER).await.expect("body");
        }
        requests
    })
}

/// The kinds in `run`'s conversation from it on, each `fell_back` with its reason.
pub(in crate::runtime) fn said_from(scratch: &Scratch, run: RunId) -> Vec<String> {
    let conn = rusqlite::Connection::open(scratch.db()).expect("raw open");
    let mut rows = conn
        .prepare(
            "SELECT kind || ifnull(' ' || json_extract(body, '$.why'), '') FROM events
             WHERE thread = (SELECT thread FROM runs WHERE id = ?1)
             AND id >= (SELECT min(id) FROM events WHERE run = ?1) ORDER BY id",
        )
        .expect("prepared");
    rows.query_map([run.0.cast_signed()], |row| row.get(0))
        .expect("read")
        .collect::<Result<_, _>>()
        .expect("rows")
}

/// What the cloud does with the message in [`a_message_the_cloud_never_took_is_answered_here`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Out {
    /// It answers this status once it has the whole message.
    Refused(u16),
    /// No connection opens.
    Unreachable,
}

/// A message its cloud model refused, or that never left, is answered here. The cloud is sent it
/// at most once and the local server exactly once, and what the cloud is sent once it's back holds
/// neither the message nor its answer, in Kumo's chat or a task. A key found refused has no model to
/// be back, so the next message comes here too, with no post. Mutations: leave the run as the
/// cloud's; build it again on its cloud route.
#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one session per way out")]
async fn a_message_the_cloud_never_took_is_answered_here() {
    const HERE: &str = "from loopback.";
    for (thread, out, posts, here, context, chat) in [
        (
            MAIN,
            Out::Refused(529),
            2,
            1,
            4_096,
            &[
                "user",
                "fell_back Outage",
                "assistant_text",
                "turns_left_out",
                "user",
                "assistant_text",
            ][..],
        ),
        (
            CLOUD_TASK,
            Out::Refused(529),
            2,
            1,
            4_096,
            &[
                "user",
                "fell_back Outage",
                "assistant_text",
                "turns_left_out",
                "user",
                "assistant_text",
            ],
        ),
        (
            MAIN,
            Out::Unreachable,
            1,
            1,
            32_768,
            &[
                "user",
                "fell_back Unreachable",
                "assistant_text",
                "turns_left_out",
                "user",
                "assistant_text",
            ],
        ),
        (
            MAIN,
            Out::Refused(401),
            1,
            2,
            4_096,
            &[
                "user",
                "fell_back KeyRefused",
                "assistant_text",
                "user",
                "fell_back KeyRefused",
                "assistant_text",
            ],
        ),
    ] {
        let name = chat[1].replace(' ', "-");
        let scratch = Scratch::new(&format!("local-words-{name}-{}", thread.0));
        drop(before_sending_on(&scratch));
        let store = seed_key(&scratch);
        let peer = Scripted(Arc::new(Mutex::new(Script {
            responses: [http("application/json", &listing(&[MODEL]).to_string())].into(),
            ..Script::default()
        })));
        let mut brain = replay_brain(&scratch, store, peer.clone(), 3);
        let serving = serving_here(&mut brain, here, context).await;
        let ((control, data), mut shell) = duplex();
        let mut tap = Tap::from_env();
        let client = async {
            connected(&mut shell).await;
            let writer = matches!(out, Out::Refused(_)).then(|| {
                let (reader, writer) = tokio::io::duplex(4096);
                peer.0.lock().expect("peer").reader = Some(Box::new(reader));
                writer
            });
            let message = DataToBrain::TextSubmit {
                turn: 1,
                screen: ScreenChoice::None,
                thread: Some(thread),
                text: KEPT.into(),
            };
            submit(&mut shell, message).await;
            if let (Out::Refused(status), Some(mut writer)) = (out, writer) {
                let uploaded = || {
                    let script = peer.0.lock().expect("peer");
                    let request = script.requests.get(1);
                    request.is_some_and(|request| request.ends_with(b"}"))
                };
                while !uploaded() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                let kind = if status == 401 {
                    "authentication_error"
                } else {
                    "overloaded_error"
                };
                let body = json!({"type":"error","error":{"type":kind,"message":"synthetic"}});
                let body = body.to_string();
                let refusal = format!(
                    "HTTP/1.1 {status} Refused\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                writer.write_all(refusal.as_bytes()).await.expect("refused");
            }
            assert_eq!(reached(&mut shell, RunId(3), Phase::Done).await, None);
            let answer = answers("Again.");
            peer.0.lock().expect("peer").responses.push_back(answer);
            submit(&mut shell, now(2, thread)).await;
            assert_eq!(reached(&mut shell, RunId(4), Phase::Done).await, None);
            drop(shell);
        };
        let (ended, ()) = timeout(PATIENCE, async {
            tokio::join!(brain.serve(control, data, &mut tap), client)
        })
        .await
        .unwrap_or_else(|_| panic!("{out:?}: answered"));
        assert_eq!(ended, Ended::Lost);
        brain.close().await;

        let sent = posted(&peer);
        assert_eq!(sent.len(), posts, "{out:?}");
        for (at, body) in sent.iter().enumerate() {
            let first = at == 0 && out != Out::Unreachable;
            assert_eq!(body.contains(KEPT), first, "{out:?} {at}: {body}");
            assert!(!body.contains(HERE), "{out:?} {at}: {body}");
            assert!(body.contains("cloudbefore answer"), "{out:?} {at}: {body}");
        }
        let read = timeout(PATIENCE, serving)
            .await
            .expect("served")
            .expect("server");
        assert_eq!(read.len(), here, "{out:?}");
        assert_eq!(read[0].matches(KEPT).count(), 1, "{out:?}: {}", read[0]);
        assert!(read[0].contains("cloudbefore answer"), "{out:?}");
        let (_, body) = read[0].split_once("\r\n\r\n").expect("HTTP body");
        let request: serde_json::Value = serde_json::from_str(body).expect("local request");
        let [tool] = request["tools"].as_array().expect("local tools").as_slice() else {
            panic!("only the draw tool is offered on fallback");
        };
        assert_eq!(tool["function"]["name"], "draw");
        let properties = tool["function"]["parameters"]["properties"]
            .as_object()
            .expect("draw properties");
        assert_eq!(
            properties.keys().map(String::as_str).collect::<Vec<_>>(),
            ["alt", "links", "shapes"],
            "{out:?} with {context} tokens"
        );
        assert_eq!(
            stored_for(&scratch, RunId(3)),
            (false, None, KEPT.to_owned())
        );
        assert_eq!(said_from(&scratch, RunId(3)), chat, "{out:?}");
    }
}

/// A new task whose first message fell back is titled at its first cloud turn, from that turn alone.
/// Mutation: ask for a title only at a task's first turn; or make it from the turn that moved.
#[tokio::test]
async fn a_task_whose_first_message_fell_back_is_titled_at_its_first_cloud_turn() {
    const NEW: ThreadId = ThreadId(4);
    let scratch = Scratch::new("local-words-late-title");
    let mut store = before_sending_on(&scratch);
    let first = RunId(3);
    store
        .begin_turn(NEW, Some(KEPT), first, KEPT)
        .expect("turn");
    let moved = crate::store::FellBack {
        why: kumochi_protocol::message::FallbackReason::Outage,
        from: ConnectionKind::AnthropicKey,
        model: kumochi_protocol::message::ModelName::new("Local model").expect("name"),
        without_screen: false,
    };
    let model = LocalModelId::new("m").expect("id");
    let server = (TAG, "127.0.0.1:1", &model);
    assert!(store.fall_back(NEW, first, server, &moved).expect("moved"));
    store
        .end_run(NEW, first, &answered(KEPT), RunEnd::Done)
        .expect("ended");
    drop(store);
    let peer = Scripted(Arc::new(Mutex::new(Script {
        responses: [
            http("application/json", &listing(&[MODEL]).to_string()),
            answers("Again."),
            answers("Synthetic title"),
        ]
        .into(),
        ..Script::default()
    })));
    let mut brain = replay_brain(&scratch, seed_key(&scratch), peer.clone(), 3);
    let mut seen = brain.observe();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        connected(&mut shell).await;
        submit(&mut shell, now(1, NEW)).await;
        assert_eq!(reached(&mut shell, RunId(4), Phase::Done).await, None);
        while !matches!(
            seen.recv().await.expect("the brain reports"),
            crate::runtime::Seen::StoreOpQueued(StoreOp::SetTitle { .. })
        ) {}
        drop(shell);
    };
    let (ended, ()) = timeout(PATIENCE, async {
        tokio::join!(brain.serve(control, data, &mut tap), client)
    })
    .await
    .expect("a title is stored");
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    let sent = posted(&peer);
    assert_eq!(sent.len(), 2, "the turn and its title");
    assert!(sent.iter().all(|body| !body.contains(KEPT)), "{sent:?}");
    let title: (String, String) = rusqlite::Connection::open(scratch.db())
        .expect("raw open")
        .query_row(
            "SELECT title, title_source FROM threads WHERE id = ?1",
            [NEW.0.cast_signed()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the task");
    assert_eq!(title, ("Synthetic title".to_owned(), "model".to_owned()));
}

/// A key whose models were never listed when Kumochi started posts nothing, and the message is
/// answered here. The line names a reason only when it's known: a reply nobody could use isn't
/// Anthropic being unreachable, a list held back for a rate limit isn't a message refused, and a key this computer can't read or use wasn't turned down.
/// Mutations: never say why a list wasn't read; call an unusable reply unreachable; call every
/// rejected key refused; say nothing of an unreadable one.
#[tokio::test]
async fn a_message_with_no_models_listed_since_the_start_is_answered_here() {
    let reply = |status: &str, body: &str| {
        let head = "Content-Type: application/json\r\nContent-Length:";
        format!("HTTP/1.1 {status}\r\n{head} {}\r\n\r\n{body}", body.len()).into_bytes()
    };
    let workspace = r#"{"type":"error","error":{"type":"invalid_request_error","message":"send anthropic-workspace-id"}}"#;
    let cut_list = r#"{"data":[],"has_more":true}"#;
    for (name, listing, why) in [
        ("offline", None, "fell_back Unavailable"),
        (
            "refused",
            Some(reply("401 Refused", "{}")),
            "fell_back KeyRefused",
        ),
        (
            "limited",
            Some(reply("429 Too Many Requests", "{}")),
            "fell_back Unavailable",
        ),
        (
            "cut-list",
            Some(reply("200 OK", cut_list)),
            "fell_back Unavailable",
        ),
        (
            "workspace",
            Some(reply("400 Bad Request", workspace)),
            "fell_back SignedOut",
        ),
        ("unreadable", None, "fell_back Unavailable"),
        ("missing", None, "fell_back SignedOut"),
    ] {
        let scratch = Scratch::new(&format!("local-words-unlisted-{name}"));
        drop(before_sending_on(&scratch));
        let missing = name == "missing";
        let store = if missing {
            follow(&scratch, &model(ConnectionKind::AnthropicKey, MODEL));
            FakeStore::default()
        } else {
            seed_key(&scratch)
        };
        let unreadable = name == "unreadable";
        if unreadable {
            let mut names = store.names().into_iter();
            let key = names.find(|name| name.contains("/gen/anthropic/"));
            store.0.lock().expect("fake").denied_read = Some(key.expect("the saved key"));
        }
        let peer = Scripted(Arc::new(Mutex::new(Script {
            responses: listing.into_iter().collect(),
            ..Script::default()
        })));
        let mut brain = replay_brain(&scratch, store, peer.clone(), 3);
        let serving = serving_here(&mut brain, 1, 32_768).await;
        let ((control, data), mut shell) = duplex();
        let mut tap = Tap::from_env();
        let client = async {
            let settled = |view| match view {
                KeyView::Missing => missing,
                KeyView::Unconfirmed | KeyView::Rejected(_) => !missing,
                _ => false,
            };
            while !matches!(shell.next_control().await.expect("control"),
                Some(ControlToShell::Connections(view)) if settled(view.anthropic))
            {}
            submit(&mut shell, now(1, MAIN)).await;
            assert_eq!(reached(&mut shell, RunId(3), Phase::Done).await, None);
            drop(shell);
        };
        let (ended, ()) = timeout(PATIENCE, async {
            tokio::join!(brain.serve(control, data, &mut tap), client)
        })
        .await
        .unwrap_or_else(|_| panic!("{name}: answered"));
        assert_eq!(ended, Ended::Lost);
        brain.close().await;
        let read = timeout(PATIENCE, serving).await.expect("served");
        assert_eq!(read.expect("server").len(), 1, "{name}");
        assert_eq!(
            peer.0.lock().expect("peer").starts,
            usize::from(!unreadable && !missing),
            "{name}: the list only"
        );
        let chat = ["user", why, "assistant_text"];
        assert_eq!(said_from(&scratch, RunId(3)), chat, "{name}");
    }
}
