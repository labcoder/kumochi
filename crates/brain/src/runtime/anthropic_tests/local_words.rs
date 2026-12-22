//! What was said to a model on this computer, in the requests a cloud model is really sent.

use kumochi_protocol::message::{
    ConnectionKind, DeliveryProof, Effort, EventId, HistoryFailure, HistoryFailureCause,
    LocalModelId, ModelChoice, ModelSlug, RepeatHow,
};

use super::*;
use crate::connections::anthropic::tls;
use crate::context::{ConnectionTag, Route};
use crate::dispatch::ToolOutput;
use crate::engines::{CallId, Opaque};
use crate::store::{EventKind, LocalBind, LocalClaim, NewEvent, RunEnd};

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
            .begin_routed_turn((thread, title), run, &ask, None, None, Some(claim))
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

/// A failed local turn that Kumo's chat offers to send again, and a turn typed into a task of
/// unknown origin, send a cloud model nothing; the turn after them carries neither.
#[tokio::test]
async fn a_repeat_or_an_unknown_task_sends_a_cloud_model_nothing() {
    let scratch = Scratch::new("local-words-repeat");
    let last = seeded_history(&scratch);
    let event = {
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recover");
        local_turn(&mut store, MAIN, None, RunId(last + 1));
        let failed = RunEnd::Failed(crate::store::Failure::Connection(HistoryFailure {
            cause: HistoryFailureCause::AnthropicCredit,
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
        ]
        .into(),
        ..Script::default()
    })));
    let mut brain = replay_brain(&scratch, store, peer.clone(), 1);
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
        for (message, ends) in [
            (repeat, Phase::Failed),
            (typed(2, UNKNOWN_TASK), Phase::Failed),
            (typed(3, MAIN), Phase::Done),
        ] {
            let frame = frame::encode(&message, Pipe::Data).expect("encodes");
            shell.data_out.write_all(&frame).await.expect("submitted");
            loop {
                match shell.state().await.1 {
                    Phase::Thinking | Phase::Answering => {}
                    phase => {
                        assert_eq!(phase, ends, "{message:?}");
                        break;
                    }
                }
            }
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
    assert_eq!(sent.len(), 1, "only the typed turn is sent");
    assert!(sent[0].contains("cloudbefore ask"), "{}", sent[0]);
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
/// answered here, and no cloud request ever holds its words or the title made from them.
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
    let tied = (thread != Some(MAIN)).then(|| "local_chat".to_owned());
    assert_eq!(
        kept,
        (false, true, tied),
        "{name}: only a task is tied to it"
    );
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
