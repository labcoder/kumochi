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
        &[(1, 5, "now")],
        vec![
            read(3),
            read(4),
            tool_call(SIG_1, "list_tasks", &json!({})),
            answers("Done."),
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
