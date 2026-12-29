//! Turns typed to a model on this computer that can't answer them, as the shell hears it.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use kumochi_protocol::constants::CONFIG_FILE;
use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    ConnectionKind, ControlToShell, DataToBrain, ErrorKey, LocalModelId, Phase, RepeatHow, RunId,
    ScreenChoice, ThreadId,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::{PATIENCE, duplex};
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::named;
use crate::connections::local::tests::read_request;
use crate::coordinator::{Availability, EraseKey, Input};
use crate::drawing::{Target, Write};
use crate::runtime::account::Event;
use crate::runtime::local::SavedServer;
use crate::runtime::{Brain, Ended};
use crate::store::{Failure, RunEnd, Store};
use crate::tap::Tap;
use crate::test_support::{self, Scratch};

/// How long a test waits to be sure something didn't happen.
const QUIET: std::time::Duration = std::time::Duration::from_millis(200);
const TASK: ThreadId = ThreadId(2);
/// The model that may draw. Every other name here may not.
const GEMMA: &str = "gemma4:12b";
/// A round that ends in a call to draw.
const CALL: &str = include_str!("../../fixtures/local/synthetic-whole-tool-call.sse");

fn id(model: &str) -> LocalModelId {
    LocalModelId::new(model).expect("id")
}

/// A brain started on settings that name `server` serving `model`, with `rest` after them, and on
/// a store whose one task has an unused choice of `chosen` there.
fn started(
    scratch: &Scratch,
    server: LoopbackEndpoint,
    [model, chosen]: [&str; 2],
    rest: &str,
) -> Brain {
    std::fs::create_dir_all(scratch.dir()).expect("folder");
    let settings = format!("[local_server]\nendpoint = \"{server}\"\nmodel = \"{model}\"\n{rest}");
    std::fs::write(scratch.dir().join(CONFIG_FILE), settings).expect("written");
    let store = Store::open(&scratch.db()).expect("store");
    store
        .conn_for_tests()
        .execute(
            "INSERT INTO threads (id, title, created_ms, updated_ms, model, effort, connection)
             VALUES (2, 'local', 1, 1, ?1, 'low', 'local_chat')",
            [named(server, &id(chosen)).slug.as_str()],
        )
        .expect("a task with an unused choice");
    drop(store);
    test_support::brain(scratch, "")
}

/// Types one turn to `thread` that fails, then closes: why it failed, and whether the shell was told
/// before that that it was never kept.
async fn refused(brain: Brain, thread: Option<ThreadId>) -> (Option<ErrorKey>, bool) {
    Box::pin(refused_text(brain, thread, "words")).await
}

async fn refused_text(
    brain: Brain,
    thread: Option<ThreadId>,
    text: &str,
) -> (Option<ErrorKey>, bool) {
    let (phase, told, unkept) = Box::pin(ended(brain, thread, text)).await;
    assert_eq!(phase, Phase::Failed);
    (told, unkept)
}

/// How the shell hears one turn typed to `thread` end, and whether it was told before that that the
/// turn was never kept.
async fn ended(
    brain: Brain,
    thread: Option<ThreadId>,
    text: &str,
) -> (Phase, Option<ErrorKey>, bool) {
    Box::pin(ended_as(brain, thread, text, RunId(1))).await
}

/// [`ended`] when the turn is `run`.
async fn ended_as(
    mut brain: Brain,
    thread: Option<ThreadId>,
    text: &str,
    turn_run: RunId,
) -> (Phase, Option<ErrorKey>, bool) {
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        let first = shell.control().await.expect("the scenes come first");
        assert!(matches!(
            first,
            ControlToShell::Scenes { .. } | ControlToShell::ScenesV1 { .. }
        ));
        let turn = DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread,
            text: text.into(),
        };
        let turn = frame::encode(&turn, Pipe::Data).expect("encodes");
        shell.data_out.write_all(&turn).await.expect("sent");
        assert_eq!(shell.notice().await, (turn_run, Phase::Thinking, None));
        let (run, phase, error) = loop {
            let told = shell.notice().await;
            if told.1 != Phase::Answering {
                break told;
            }
        };
        assert_eq!(run, turn_run);
        let unkept = shell.kept == [(turn_run, false)];
        drop(shell);
        (phase, error.map(|error| error.key()), unkept)
    };
    let (ended, told) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    told
}

/// A server that takes the whole turn and then answers with something other than a stream had it, so
/// the shell hears a failure that doesn't say otherwise.
#[tokio::test]
async fn a_server_that_read_the_turn_and_answered_no_stream_is_not_said_to_be_unreached() {
    let scratch = Scratch::new("local-turn-unreadable");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let mut brain = started(&scratch, server, ["m", "m"], "");
    brain
        .set_local_server(Some((server, id("m"))))
        .expect("serving");
    let reading = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let request = read_request(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
            )
            .await
            .expect("write");
        request
    });
    assert_eq!(
        Box::pin(refused(brain, Some(TASK))).await,
        (Some(ErrorKey::LocalUnreadable), false)
    );
    let request = timeout(PATIENCE, reading)
        .await
        .expect("served")
        .expect("server");
    assert!(
        String::from_utf8_lossy(&request).contains("words"),
        "the server read the whole turn"
    );
}

/// Delete everything waits for a running answer, a local model still loading its own included.
/// Stopping it closes its connection and lets the erase go ahead, however long the load had left.
#[tokio::test]
async fn stopping_a_model_that_is_still_loading_lets_an_erase_go_ahead() {
    const ERASE: EraseKey = EraseKey {
        epoch: 1,
        request: 1,
        models: crate::erase::Models::Keep,
    };
    let scratch = Scratch::new("local-turn-erase");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let mut brain = started(&scratch, server, ["m", "m"], "");
    brain
        .set_local_server(Some((server, id("m"))))
        .expect("serving");
    brain.offline(Input::Turn {
        turn: 1,
        thread: Some(TASK),
        text: "words".into(),
    });
    let reading = async {
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        stream
    };
    let mut stream = timeout(PATIENCE, async {
        tokio::select! {
            () = brain.idle() => panic!("idle never ends"),
            stream = reading => stream,
        }
    })
    .await
    .expect("the server has the turn");
    assert!(!brain.coordinator.fence_erase(ERASE), "an answer is owed");
    brain.offline(Input::Stop {
        run: RunId(1),
        revealed: Vec::new(),
    });
    timeout(PATIENCE, async {
        while !brain.coordinator.fence_erase(ERASE) {
            let settling = timeout(std::time::Duration::from_millis(5), brain.idle());
            settling.await.expect_err("idle never ends");
        }
    })
    .await
    .expect("the erase goes ahead");
    // A close with the request's answer still owed may arrive as a reset.
    let closed = timeout(PATIENCE, stream.read(&mut [0; 1])).await;
    assert!(matches!(closed.expect("closed"), Ok(0) | Err(_)));
    brain.close().await;
}

/// A server like Ollama. Each request it gets is kept, in order.
struct Ollama {
    /// What `/v1/models` and `/api/tags` say of its one model.
    entries: [Mutex<String>; 2],
    shown: Mutex<String>,
    refuse: Mutex<bool>,
    /// The next turn's answer, and what `/api/tags` says from then on.
    calls: Mutex<Option<[String; 2]>>,
    /// Every turn that offers the drawing tool is answered with a call that draws nothing.
    insists: Mutex<bool>,
    /// The size `/api/ps` gives the model once it's loaded.
    loaded: Mutex<u32>,
    /// Takes the next load's connection, which then goes unanswered.
    loading: Mutex<Option<oneshot::Sender<TcpStream>>>,
    asked: Mutex<Vec<String>>,
    /// Ends the server, whose port then refuses connections.
    serving: std::sync::OnceLock<tokio::task::JoinHandle<()>>,
}

/// What an [`Ollama`] that serves `model` says of it.
fn entries(model: &str) -> [String; 2] {
    [
        format!(r#"{{"id":"{model}"}}"#),
        format!(r#"{{"model":"{model}"}}"#),
    ]
}

/// The id in a `/v1/models` entry.
fn listed_id(entry: &str) -> String {
    let entry: serde_json::Value = serde_json::from_str(entry).expect("an entry");
    entry["id"].as_str().expect("an id").to_owned()
}

/// Runs an [`Ollama`] whose one model is `entries`. It says in `/api/ps` that the model is loaded with
/// `loaded` tokens once an empty chat has loaded it, and answers every turn with the same text. As
/// Ollama does, it answers 404 to the model's `:local` name once it's a remote one, but still answers
/// its own.
fn ollama(listener: TcpListener, loaded: u32, entries: [&str; 2]) -> Arc<Ollama> {
    const TEXT: &str = include_str!("../../fixtures/local/synthetic-llama-server-text.sse");
    let model = listed_id(entries[0]);
    let server = Arc::new(Ollama {
        entries: entries.map(|entry| Mutex::new(entry.to_owned())),
        shown: Mutex::new(r#"{"thinking":{"values":[false,true],"default":true}}"#.into()),
        refuse: Mutex::default(),
        calls: Mutex::default(),
        insists: Mutex::default(),
        loaded: Mutex::new(loaded),
        loading: Mutex::default(),
        asked: Mutex::default(),
        serving: std::sync::OnceLock::new(),
    });
    let kept = Arc::clone(&server);
    let serving = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let request = read_request(&mut stream).await;
            let request = String::from_utf8(request).expect("utf-8");
            let mut before = kept.asked.lock().expect("kept").clone().into_iter();
            let ready = before.any(|request| request.starts_with("POST /api/chat "));
            let [listed, tagged] = kept
                .entries
                .each_ref()
                .map(|entry| entry.lock().expect("kept").clone());
            let here = format!(r#""model":"{model}:local""#);
            let gone = request.contains(&here) && tagged.contains("remote_");
            let refused = request.starts_with("POST /v1/") && *kept.refuse.lock().expect("kept");
            let status = if gone || refused {
                "404 Not Found"
            } else {
                "200 OK"
            };
            let (kind, body) = if request.starts_with("GET /v1/models ") {
                ("application/json", format!(r#"{{"data":[{listed}]}}"#))
            } else if request.starts_with("GET /api/tags ") {
                ("application/json", format!(r#"{{"models":[{tagged}]}}"#))
            } else if request.starts_with("GET /api/ps ") {
                let loaded = *kept.loaded.lock().expect("kept");
                let model = format!(r#"{{"model":"{model}","context_length":{loaded}}}"#);
                let models = if ready { &model } else { "" };
                ("application/json", format!(r#"{{"models":[{models}]}}"#))
            } else if request.starts_with("GET /api/version ") {
                ("application/json", r#"{"version":"0.40.19"}"#.to_owned())
            } else if request.starts_with("POST /api/show ") {
                ("application/json", kept.shown.lock().expect("kept").clone())
            } else if request.starts_with("POST /api/chat ") {
                if let Some(loading) = kept.loading.lock().expect("kept").take() {
                    kept.asked.lock().expect("kept").push(request);
                    loading.send(stream).expect("held");
                    continue;
                }
                ("application/json", r#"{"done":true}"#.to_owned())
            } else if let Some([answer, after]) = kept.calls.lock().expect("kept").take() {
                *kept.entries[1].lock().expect("kept") = after;
                ("text/event-stream", answer)
            } else if *kept.insists.lock().expect("kept") && request.contains(r#""tools":"#) {
                let id = format!("call_{}", kept.asked.lock().expect("kept").len());
                ("text/event-stream", CALL.replace("call_synthetic_0", &id))
            } else {
                ("text/event-stream", TEXT.to_owned())
            };
            kept.asked.lock().expect("kept").push(request);
            let head =
                format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nConnection: close\r\n\r\n");
            stream
                .write_all(&[head, body].concat().into_bytes())
                .await
                .expect("write");
        }
    });
    server.serving.set(serving).expect("one server");
    server
}

/// The turns among what `server` was asked.
fn turns(server: &Ollama) -> Vec<String> {
    let asked = server.asked.lock().expect("kept");
    let turns = asked
        .iter()
        .filter(|request| request.starts_with("POST /v1/"));
    turns.cloned().collect()
}

const SCREEN: &[u8] = b"\xff\xd8\xfflocal-hold-picture-93\xff\xd9";
const VISION: &str = r#"{"capabilities":["completion","vision"]}"#;

async fn screen_turn(brain: &mut Brain) -> bool {
    use crate::context::{Origin, Screen, ScreenClass};
    use crate::coordinator::{Effect, HoldKey};
    use crate::runtime::screen_gate::{Consent, picture_gate};
    use kumochi_protocol::message::{GestureId, ScreenHolds, ScreenOff};

    let key = HoldKey {
        epoch: 0,
        gesture: GestureId(1),
    };
    let read = brain
        .coordinator
        .prepare_hold(
            key,
            Some(TASK),
            1,
            brain.snapshot(Origin::Kumo),
            Arc::default(),
        )
        .expect("admit");
    brain.apply(vec![Effect::Store(read)], None).expect("read");
    let Some(Input::HoldPrepared {
        result: Ok(hold), ..
    }) = timeout(PATIENCE, brain.inputs.recv())
        .await
        .expect("snapshot")
    else {
        panic!("held turn not prepared");
    };
    let choice = hold.defaults.choice.as_ref().expect("pinned");
    let offer = picture_gate(
        &brain.coordinator,
        Some((choice.connection, &choice.model)),
        true,
        Consent::Standing,
    );
    let screen = match offer {
        ScreenHolds::On { .. } => {
            let image = crate::screen::ScreenContext::fixture(SCREEN);
            let geometry = image.geometry();
            Screen::Picture(image.into_jpeg(), None, geometry)
        }
        ScreenHolds::Off(ScreenOff::ModelCantSee) => {
            Screen::PictureNotIncluded(ScreenClass::ModelCantSee)
        }
        other => panic!("unexpected offer: {other:?}"),
    };
    let offered = screen.is_picture();
    let effects = brain
        .coordinator
        .submit_hold(hold, "read this".into(), Some(screen))
        .expect("submit");
    brain.apply(effects, None).expect("start");
    offered
}

async fn ask_again_without_the_screen(
    brain: &mut Brain,
    scratch: &Scratch,
    server: &Ollama,
    case: &str,
) {
    use kumochi_protocol::message::{HeldScreen, PageEventKind};

    let (rows, _) = Store::open(&scratch.db())
        .unwrap()
        .pages()
        .events_page(TASK, None, 9)
        .unwrap();
    let first = rows.iter().find(|row| row.text == "read this").unwrap();
    assert_eq!(
        first.kind,
        PageEventKind::FailedHeldTurn {
            screen: HeldScreen::Screen
        }
    );
    assert_eq!(
        rows.iter()
            .any(|row| row.kind == PageEventKind::AssistantText && row.text == "half"),
        case == "cut"
    );
    let again = Input::Repeat {
        turn: 2,
        thread: TASK,
        event: first.id,
        how: RepeatHow::AskAgain,
        working: None,
        sent_on: None,
    };
    *server.refuse.lock().unwrap() = false;
    taken(brain, scratch, again).await;
    let asked = turns(server);
    assert_eq!(asked.len(), 2);
    assert!(asked[1].contains("read this") && !asked[1].contains("image_url"));
}

async fn screenshot_server(
    scratch: &Scratch,
    case: &str,
    shown: &str,
) -> (Brain, Arc<Ollama>, LoopbackEndpoint, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let other = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("old listener");
    let address = listener.local_addr().expect("address");
    let endpoint = LoopbackEndpoint::for_tests(&address.to_string());
    let yes = if case == "other-port" {
        other.local_addr().expect("old")
    } else {
        address
    };
    let model = if case == "other-model" {
        "previous"
    } else {
        "m"
    };
    let grant = format!(r#"pictures = {{ endpoint = "{yes}", model = "{model}" }}"#);
    let [listed, tagged] = &entries("m");
    let server = ollama(listener, 32_768, [listed, tagged]);
    *server.shown.lock().unwrap() = shown.into();
    let mut brain = started(
        scratch,
        endpoint,
        ["m", "m"],
        if case == "no" { "" } else { &grant },
    );
    checked(&mut brain).await;
    (brain, server, endpoint, other)
}

#[tokio::test]
async fn a_local_model_that_turns_remote_after_consent_gets_neither_words_nor_screenshot() {
    let scratch = Scratch::new("local-screen-remote");
    let (mut brain, server, _, _) = screenshot_server(&scratch, "allowed", VISION).await;
    *server.entries[1].lock().unwrap() = r#"{"model":"m","remote_model":"remote"}"#.into();
    assert!(screen_turn(&mut brain).await);
    ends(&mut brain, &scratch, "failed", 1).await;
    assert_eq!(turns(&server), Vec::<String>::new());
    assert_eq!(
        count(
            &scratch,
            "SELECT count(*) FROM runs WHERE screen = 'unsent'"
        ),
        1
    );
    let asked = server.asked.lock().unwrap().clone();
    assert!(asked.last().unwrap().starts_with("GET /api/tags "));
    assert!(!asked.iter().any(|request| request.contains("read this")
        || test_support::has_picture_marker(request.as_bytes(), SCREEN)));
    brain.close().await;
}

#[tokio::test]
async fn a_local_screenshot_requires_a_matching_yes_and_two_positive_vision_checks() {
    for (case, shown, recheck, offered, sent) in [
        ("allowed", VISION, VISION, true, true),
        ("no", VISION, VISION, false, false),
        ("other-model", VISION, VISION, false, false),
        ("other-port", VISION, VISION, false, false),
        ("silent", "{}", VISION, false, false),
        ("malformed", r#"[null,["vision"]]"#, VISION, false, false),
        (
            "duplicate",
            r#"{"capabilities":["vision"],"capabilities":[]}"#,
            VISION,
            false,
            false,
        ),
        (
            "text",
            r#"{"capabilities":["completion"]}"#,
            VISION,
            false,
            false,
        ),
        ("lost", VISION, "{}", true, false),
        ("unreadable", VISION, "{", true, false),
        ("refused", VISION, VISION, true, true),
        ("cut", VISION, VISION, true, true),
    ] {
        let scratch = Scratch::new(&format!("local-screen-{case}"));
        let (mut brain, server, endpoint, other) = screenshot_server(&scratch, case, shown).await;
        *server.shown.lock().unwrap() = recheck.into();
        *server.refuse.lock().unwrap() = case == "refused";
        if case == "cut" {
            let partial =
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"half\"}}]}\n\n";
            *server.calls.lock().unwrap() = Some([partial.into(), entries("m")[1].clone()]);
        }
        assert_eq!(screen_turn(&mut brain).await, offered, "{case}");
        let failure = matches!(case, "refused" | "cut");
        ends(
            &mut brain,
            &scratch,
            if failure { "failed" } else { "done" },
            1,
        )
        .await;
        let asked = turns(&server);
        assert_eq!(asked.len(), 1, "{case}");
        assert_eq!(
            asked[0].matches("data:image/jpeg;base64,").count(),
            usize::from(sent),
            "{case}"
        );
        assert!(asked[0].contains(r#""model":"m:local""#) && asked[0].contains("read this"));
        assert_eq!(
            test_support::has_picture_marker(asked[0].as_bytes(), SCREEN),
            sent,
            "{case}"
        );
        assert_eq!(
            asked[0].contains("The screen was not included"),
            !sent,
            "{case}"
        );
        let kept = if sent { "screen" } else { "model_cant_see" };
        assert_eq!(
            count(
                &scratch,
                &format!("SELECT count(*) FROM runs WHERE screen = '{kept}'")
            ),
            1,
            "{case}"
        );
        if case == "other-port" {
            assert!(timeout(QUIET, other.accept()).await.is_err());
        }
        if failure {
            ask_again_without_the_screen(&mut brain, &scratch, &server, case).await;
        }
        if offered && !sent {
            let model = named(endpoint, &id("m")).slug;
            assert!(
                !brain
                    .coordinator
                    .takes_pictures(ConnectionKind::LocalChat, &model)
            );
        }
        brain.close().await;
        assert!(!test_support::fixture_has_picture_marker(
            scratch.dir(),
            SCREEN
        ));
    }
}

/// A brain whose task's server, [`ollama`], has been checked.
async fn on_ollama(scratch: &Scratch, loaded: u32) -> (Brain, Arc<Ollama>) {
    on_ollama_with(scratch, loaded, [r#"{"id":"m"}"#, r#"{"model":"m"}"#]).await
}

/// [`on_ollama`] with the model that may draw.
async fn on_gemma(scratch: &Scratch, loaded: u32) -> (Brain, Arc<Ollama>) {
    let [listed, tagged] = &entries(GEMMA);
    on_ollama_with(scratch, loaded, [listed, tagged]).await
}

async fn on_ollama_with(
    scratch: &Scratch,
    loaded: u32,
    entries: [&str; 2],
) -> (Brain, Arc<Ollama>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let model = listed_id(entries[0]);
    let asked = ollama(listener, loaded, entries);
    let mut brain = started(scratch, server, [&model, &model], "");
    checked(&mut brain).await;
    (brain, asked)
}

/// Runs `brain` until its server's check has answered.
async fn checked(brain: &mut Brain) {
    timeout(PATIENCE, async {
        loop {
            tokio::select! {
                event = brain.account.next() => {
                    let checked = matches!(event, Event::LocalChecked { .. });
                    brain.account_input(event, None).expect("handled");
                    if checked {
                        return;
                    }
                }
            }
        }
    })
    .await
    .expect("checked");
}

/// Sends `text` as turn `turn` of the task and runs `brain` until its answer is stored.
async fn answered(brain: &mut Brain, scratch: &Scratch, turn: u32, text: &str) {
    let turn = Input::Turn {
        turn,
        thread: Some(TASK),
        text: text.into(),
    };
    taken(brain, scratch, turn).await;
}

/// Runs `brain` until the turn `input` sends has its answer stored.
async fn taken(brain: &mut Brain, scratch: &Scratch, input: Input) {
    brain.offline(input);
    let done = count(scratch, "SELECT count(*) FROM runs WHERE state = 'done'");
    timeout(PATIENCE, async {
        while count(scratch, "SELECT count(*) FROM runs WHERE state = 'done'") == done {
            let settling = timeout(std::time::Duration::from_millis(5), brain.idle());
            settling.await.expect_err("idle never ends");
        }
    })
    .await
    .expect("the turn is answered");
}

fn count(scratch: &Scratch, sql: &str) -> i64 {
    let store = rusqlite::Connection::open(scratch.db()).expect("reader");
    store.query_row(sql, [], |row| row.get(0)).expect("counted")
}

/// The fields of the compact drawing tool, the only one a local model is offered.
const COMPACT: [&str; 3] = ["alt", "links", "shapes"];
/// What every turn says to an Ollama whose model can answer without thinking first.
const UNTHINKING: &str = r#""reasoning_effort":"none""#;

fn names(fields: &[&str]) -> BTreeSet<String> {
    fields.iter().map(|&field| field.to_owned()).collect()
}

/// What `turn` says of its answer's length and of drawing, the only tool a local request offers: the
/// tool's fields, and whether the model is told it can't draw.
fn drawing(turn: &str) -> (Option<u64>, BTreeSet<String>, bool) {
    let (_, body) = turn.split_once("\r\n\r\n").expect("a body");
    let body: serde_json::Value = serde_json::from_str(body).expect("json");
    let told = body["messages"][0]["content"].as_str().expect("text");
    let [tool] = body["tools"].as_array().expect("tools").as_slice() else {
        panic!("the local request offers only draw");
    };
    assert_eq!(tool["function"]["name"], "draw");
    let fields = tool["function"]["parameters"]["properties"]
        .as_object()
        .expect("draw properties");
    (
        body["max_tokens"].as_u64(),
        fields.keys().cloned().collect(),
        told.contains("You can't draw for the user in this conversation"),
    )
}

/// A model that isn't loaded is loaded before the first turn, by a request that holds nothing of it,
/// so even that turn's request and answer fit its real context: a large one takes a long first message.
/// Either is offered compact drawing. Once it's loaded nothing loads it again.
#[tokio::test]
async fn the_first_turn_already_fits_the_context_the_model_is_loaded_with() {
    for (loaded, length, answer) in [(32_768, 30_000, 4_096), (4_096, 1_000, 1_024)] {
        let scratch = Scratch::new(&format!("local-turn-sized-{loaded}"));
        let (mut brain, asked) = on_gemma(&scratch, loaded).await;
        answered(&mut brain, &scratch, 1, &"x".repeat(length)).await;
        answered(&mut brain, &scratch, 2, "second").await;
        let order = asked.asked.lock().expect("kept").clone();
        let load = order
            .iter()
            .find(|asked| asked.starts_with("POST /api/chat "));
        let (_, load) = load
            .expect("a load")
            .split_once("\r\n\r\n")
            .expect("a body");
        let load: serde_json::Value = serde_json::from_str(load).expect("json");
        assert_eq!(
            load,
            serde_json::json!({ "model": "gemma4:12b:local", "messages": [] })
        );
        let order = order.iter().map(|request| request.lines().next());
        assert_eq!(
            order.collect::<Option<Vec<_>>>().expect("requests"),
            [
                "GET /v1/models HTTP/1.1",
                "GET /api/version HTTP/1.1",
                "GET /api/tags HTTP/1.1",
                "POST /api/show HTTP/1.1",
                "GET /api/tags HTTP/1.1",
                "GET /api/ps HTTP/1.1",
                "POST /api/chat HTTP/1.1",
                "GET /api/ps HTTP/1.1",
                "POST /api/show HTTP/1.1",
                "POST /v1/chat/completions HTTP/1.1",
                "GET /api/tags HTTP/1.1",
                "GET /api/ps HTTP/1.1",
                "POST /api/show HTTP/1.1",
                "POST /v1/chat/completions HTTP/1.1",
            ]
        );
        for turn in turns(&asked) {
            assert!(turn.contains(r#""model":"gemma4:12b:local""#), "{turn}");
            assert!(turn.contains(UNTHINKING), "{turn}");
            assert_eq!(drawing(&turn), (Some(answer), names(&COMPACT), false));
        }
        brain.close().await;
    }
}

/// A turn whose model is still loading ten seconds on is said to be slow.
#[tokio::test]
async fn a_turn_whose_model_is_still_loading_is_said_to_be_slow() {
    let scratch = Scratch::new("local-turn-slow-load");
    let (mut brain, server) = on_ollama(&scratch, 32_768).await;
    let (hold, loading) = oneshot::channel();
    *server.loading.lock().expect("kept") = Some(hold);
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        shell.scenes().await;
        let turn = DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(TASK),
            text: "words".into(),
        };
        let turn = frame::encode(&turn, Pipe::Data).expect("encodes");
        shell.data_out.write_all(&turn).await.expect("sent");
        assert_eq!(shell.notice().await, (RunId(1), Phase::Thinking, None));
        let load = timeout(PATIENCE, loading).await;
        let load = load.expect("in time").expect("the server is loading");
        tokio::time::pause();
        let from = tokio::time::Instant::now();
        let slow = ControlToShell::LocalSlow { run: RunId(1) };
        while shell.control().await.expect("open") != slow {}
        let waited = from.elapsed().as_secs();
        assert!((9..=10).contains(&waited), "{waited}");
        tokio::time::resume();
        drop((load, shell));
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

/// Stop while the server is still loading the model closes the load's connection, and the stopped
/// turn asks for no answer. Its message stays in the chat, so the next turn there carries it as
/// history, before its own.
#[tokio::test]
async fn a_stop_during_the_load_closes_it_and_asks_for_no_answer() {
    let scratch = Scratch::new("local-turn-stop-load");
    let (mut brain, server) = on_ollama(&scratch, 32_768).await;
    let (hold, loading) = oneshot::channel();
    *server.loading.lock().expect("kept") = Some(hold);
    brain.offline(Input::Turn {
        turn: 1,
        thread: Some(TASK),
        text: "stopped words".into(),
    });
    let mut stream = timeout(PATIENCE, async {
        tokio::select! {
            () = brain.idle() => panic!("idle never ends"),
            stream = loading => stream.expect("held"),
        }
    })
    .await
    .expect("the server is loading");
    brain.offline(Input::Stop {
        run: RunId(1),
        revealed: Vec::new(),
    });
    let closed = timeout(PATIENCE, async {
        tokio::select! {
            () = brain.idle() => panic!("idle never ends"),
            closed = async { stream.read(&mut [0; 1]).await } => closed,
        }
    });
    assert!(matches!(closed.await.expect("closed"), Ok(0) | Err(_)));
    timeout(PATIENCE, async {
        while count(
            &scratch,
            "SELECT count(*) FROM runs WHERE state = 'interrupted'",
        ) == 0
        {
            let settling = timeout(std::time::Duration::from_millis(5), brain.idle());
            settling.await.expect_err("idle never ends");
        }
    })
    .await
    .expect("the turn ends as stopped");
    assert!(turns(&server).is_empty(), "it asked for no answer");
    answered(&mut brain, &scratch, 2, "again").await;
    let [sent] = &turns(&server)[..] else {
        panic!("only the next turn asks");
    };
    let (_, body) = sent.split_once("\r\n\r\n").expect("a body");
    let body: serde_json::Value = serde_json::from_str(body).expect("JSON");
    let messages = body["messages"].as_array().expect("messages");
    let user = messages.iter().filter(|message| message["role"] == "user");
    let user: Vec<_> = user.map(|message| message["content"].to_string()).collect();
    let [stopped, again] = &user[..] else {
        panic!("the stopped message, then the new one: {user:?}");
    };
    assert!(stopped.contains("stopped words") && again.contains("again"));
    brain.close().await;
}

/// A size the server's list gave is the one a turn is fitted to, and nothing is loaded to learn it.
#[tokio::test]
async fn a_listed_size_is_the_one_a_turn_is_fitted_to() {
    let scratch = Scratch::new("local-turn-listed");
    let entries = [r#"{"id":"m","meta":{"n_ctx":8192}}"#, r#"{"model":"m"}"#];
    let (mut brain, server) = on_ollama_with(&scratch, 32_768, entries).await;
    answered(&mut brain, &scratch, 1, "words").await;
    let asked = server.asked.lock().expect("kept").clone();
    let posts = asked.iter().filter(|request| request.starts_with("POST "));
    assert_eq!(
        posts.count(),
        3,
        "the capability check, the question on thinking and the turn"
    );
    let turn = turns(&server).pop().expect("a turn");
    assert!(turn.contains(r#""max_tokens":2048"#), "{turn}");
    brain.close().await;
}

/// A server that reports no context size, even with the model loaded, is offered compact drawing. Each
/// turn asks first, so once it reports a larger context, the next turn's answer may be longer. Drawing
/// stays compact.
#[tokio::test]
async fn a_server_that_reports_its_size_once_loaded_may_answer_at_length_from_then_on() {
    let scratch = Scratch::new("local-turn-sized");
    let (mut brain, asked) = on_gemma(&scratch, 0).await;
    answered(&mut brain, &scratch, 1, "first").await;
    *asked.loaded.lock().expect("kept") = 32_768;
    answered(&mut brain, &scratch, 2, "second").await;
    let order = asked.asked.lock().expect("kept").clone();
    let order = order.iter().map(|request| request.lines().next());
    assert_eq!(
        order.collect::<Option<Vec<_>>>().expect("requests"),
        [
            "GET /v1/models HTTP/1.1",
            "GET /api/version HTTP/1.1",
            "GET /api/tags HTTP/1.1",
            "POST /api/show HTTP/1.1",
            "GET /api/tags HTTP/1.1",
            "GET /api/ps HTTP/1.1",
            "POST /api/chat HTTP/1.1",
            "GET /api/ps HTTP/1.1",
            "POST /api/show HTTP/1.1",
            "POST /v1/chat/completions HTTP/1.1",
            "GET /api/tags HTTP/1.1",
            "GET /api/ps HTTP/1.1",
            "POST /api/show HTTP/1.1",
            "POST /v1/chat/completions HTTP/1.1",
        ]
    );
    let sent = turns(&asked);
    assert_eq!(
        sent.iter().map(|turn| drawing(turn)).collect::<Vec<_>>(),
        [
            (Some(1_024), names(&COMPACT), false),
            (Some(4_096), names(&COMPACT), false)
        ]
    );
    brain.close().await;
}

/// Older turns that no longer fit are left out from the oldest on, and the chat says so once.
#[tokio::test]
async fn older_turns_that_no_longer_fit_are_left_out_and_said_once() {
    let scratch = Scratch::new("local-turn-older");
    let (mut brain, asked) = on_gemma(&scratch, 4_096).await;
    let noted = || {
        count(
            &scratch,
            "SELECT count(*) FROM events WHERE kind = 'older_left_out'",
        )
    };
    for (turn, name, kept, lines) in [
        (1, "one", &["one"][..], 0),
        (2, "two", &["one", "two"], 0),
        (3, "three", &["two", "three"], 1),
        (4, "four", &["three", "four"], 1),
    ] {
        let text = format!("{name}: {}", "x".repeat(2_400));
        answered(&mut brain, &scratch, turn, &text).await;
        let sent = turns(&asked).pop().expect("a turn");
        let found = ["one", "two", "three", "four"].map(|name| (name, format!("{name}: xxx")));
        let found = found.iter().filter(|(_, start)| sent.contains(start));
        assert_eq!(found.map(|(name, _)| *name).collect::<Vec<_>>(), kept);
        assert_eq!(noted(), lines, "{name}");
    }
    brain.close().await;
}

/// What the store kept of why its only run ended.
fn saved_reason(scratch: &Scratch) -> String {
    let store = Store::open(&scratch.db()).expect("reopen");
    let reason = store
        .conn_for_tests()
        .query_row("SELECT reason FROM runs", [], |row| row.get(0));
    reason.expect("one run")
}

/// A message to a server that has stopped since it was checked is kept, and saved as never sent for
/// that reason, so the chat can say to start the server. Mutation: save it as any other failure.
#[tokio::test]
async fn a_message_to_a_server_that_has_stopped_keeps_why() {
    let scratch = Scratch::new("local-turn-stopped");
    let (brain, server) = on_ollama(&scratch, 4_096).await;
    let serving = server.serving.get().expect("serving");
    serving.abort();
    while !serving.is_finished() {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        Box::pin(refused(brain, Some(TASK))).await,
        (Some(ErrorKey::LocalNotAnswering), false)
    );
    assert_eq!(
        saved_reason(&scratch),
        "connection/local_not_answering/not_sent"
    );
}

/// A message too long for the model's context on its own is refused as that, and never sent.
#[tokio::test]
async fn a_message_longer_than_the_context_is_refused_unsent() {
    let scratch = Scratch::new("local-turn-long");
    let (brain, asked) = on_ollama(&scratch, 4_096).await;
    assert_eq!(
        Box::pin(refused_text(brain, Some(TASK), &"x".repeat(9_216))).await,
        (Some(ErrorKey::LocalTooLong), false)
    );
    assert_eq!(saved_reason(&scratch), "connection/local_too_long/not_sent");
    assert_eq!(turns(&asked), Vec::<String>::new());
}

/// A model that Ollama runs on its own servers gets nothing, not even the request that loads one,
/// whether or not its list gave a size to go by.
#[tokio::test]
async fn a_model_on_ollamas_servers_is_refused_with_nothing_sent() {
    const REMOTE: &str = r#"{"model":"m","remote_host":"https://ollama.com:443"}"#;
    for (at, listed) in [r#"{"id":"m"}"#, r#"{"id":"m","meta":{"n_ctx":32768}}"#]
        .into_iter()
        .enumerate()
    {
        let scratch = Scratch::new(&format!("local-turn-remote-{at}"));
        let (brain, server) = on_ollama_with(&scratch, 32_768, [listed, REMOTE]).await;
        assert_eq!(
            Box::pin(refused(brain, Some(TASK))).await,
            (Some(ErrorKey::LocalRemote), false)
        );
        let asked = server.asked.lock().expect("kept").clone();
        assert!(!asked.iter().any(|request| request.starts_with("POST ")));
    }
}

/// A name that comes to stand for a model on Ollama's servers between two turns is refused at the
/// second, though the model it named before is still loaded.
#[tokio::test]
async fn a_model_that_turns_remote_is_refused_at_the_next_turn() {
    let scratch = Scratch::new("local-turn-turned-remote");
    let (mut brain, server) = on_ollama(&scratch, 32_768).await;
    answered(&mut brain, &scratch, 1, "first").await;
    let posts = || {
        let asked = server.asked.lock().expect("kept");
        asked
            .iter()
            .filter(|request| request.starts_with("POST "))
            .count()
    };
    assert_eq!(
        posts(),
        4,
        "the capability check, load, question on thinking and turn"
    );
    *server.entries[1].lock().expect("kept") = r#"{"model":"m","remote_model":"big"}"#.to_owned();
    brain.offline(Input::Turn {
        turn: 2,
        thread: Some(TASK),
        text: "second".into(),
    });
    timeout(PATIENCE, async {
        while count(&scratch, "SELECT count(*) FROM runs WHERE state = 'failed'") == 0 {
            let settling = timeout(std::time::Duration::from_millis(5), brain.idle());
            settling.await.expect_err("idle never ends");
        }
    })
    .await
    .expect("the second turn fails");
    assert_eq!(posts(), 4, "nothing of the second is sent");
    brain.close().await;
}

/// A name that comes to stand for a model on Ollama's servers between two rounds of a turn: the second
/// round asks for the model by the name Ollama refuses then, the turn fails, and nothing is asked for by
/// the name Ollama would pass on. A model that stays local gets its second round and answers.
#[tokio::test]
async fn a_model_that_turns_remote_between_two_rounds_is_never_passed_on() {
    const REMOTE: &str = r#"{"model":"gemma4:12b","remote_host":"https://ollama.com:443"}"#;
    for (name, after, expected) in [
        ("local", r#"{"model":"gemma4:12b"}"#, (Phase::Done, None)),
        (
            "remote",
            REMOTE,
            (Phase::Failed, Some(ErrorKey::LocalRefused)),
        ),
    ] {
        let scratch = Scratch::new(&format!("local-turn-rounds-{name}"));
        let (mut brain, server) = on_gemma(&scratch, 32_768).await;
        // The test brain's own stand-in would draw the call without an answer to follow up on.
        brain.fixture = None;
        *server.calls.lock().expect("kept") = Some([CALL, after].map(str::to_owned));
        let (phase, told, _) = Box::pin(ended(brain, Some(TASK), "draw")).await;
        assert_eq!((phase, told), expected, "{name}");
        let asked = server.asked.lock().expect("kept").clone();
        let posts = asked.iter().filter(|request| request.starts_with("POST "));
        let posts: Vec<_> = posts.collect();
        assert_eq!(
            posts.len(),
            5,
            "the capability check, load, question on thinking and two rounds"
        );
        for post in posts {
            assert!(post.contains(r#""model":"gemma4:12b:local""#), "{post}");
        }
    }
}

/// Only a model that passed the drawing test, by its exact name, is offered the tool. Any other is told
/// it can't draw, and a call it makes up draws nothing. A drawing the chat already had stays either way.
/// Mutations: offer it to every model; match the suggested names.
#[tokio::test]
async fn only_a_model_that_passed_may_draw_and_an_earlier_drawing_stays() {
    const DRAWN: &str = r#"{\"alt\":\"Map\",\"links\":[{\"from\":\"Park\",\"to\":\"Zoo\"}]}"#;
    for (at, (model, draws)) in [
        (GEMMA, true),
        ("ministral-3:3b", false),
        ("gemma4:12b-it-q4_K_M", true),
        ("gemma4:12b-it-q4_k_m", false),
    ]
    .into_iter()
    .enumerate()
    {
        let scratch = Scratch::new(&format!("local-turn-may-draw-{at}"));
        std::fs::create_dir_all(scratch.dir()).expect("folder");
        let (main, earlier) = {
            let mut store = Store::open(&scratch.db()).expect("store");
            store.recover().expect("recover");
            let main = store.main_thread().expect("main");
            store
                .begin_turn(main, None, RunId(1), "a cloud turn")
                .expect("turn");
            let header = serde_json::json!({
                "begin": {"v": 1, "scene": "earlier", "surface": "overlay", "alt": "Box"},
                "layout_version": 2,
            });
            let drawn = store.drawing_write(&Write::Step {
                thread: main,
                run: RunId(1),
                clear: Vec::new(),
                target: Target::New(serde_json::from_value(header).expect("header")),
                revision: 1,
                layout_version: 2,
                step: super::drawings::stored_step("a", "a"),
                protected: false,
            });
            drawn.expect("a drawing");
            let end = store.end_run(main, RunId(1), &[], RunEnd::Done);
            end.expect("ended");
            (main, store.drawing_scenes().expect("recovers").scenes)
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
        let [listed, tagged] = &entries(model);
        let asked = ollama(listener, 32_768, [listed, tagged]);
        let call = CALL.replace(r#"{\"shapes\":[]}"#, DRAWN);
        assert_ne!(call, CALL);
        *asked.calls.lock().expect("kept") = Some([call, tagged.clone()]);
        let default = format!(
            "[default_model]\nconnection = \"LocalChat\"\nmodel = \"{}\"\neffort = \"Low\"\n",
            named(server, &id(model)).slug.as_str()
        );
        let mut brain = started(&scratch, server, [model, model], &default);
        checked(&mut brain).await;
        brain.fixture = None;
        let told = Box::pin(ended_as(brain, Some(main), "draw a map", RunId(2))).await;
        assert_eq!(told, (Phase::Done, None, false), "{model}");
        for turn in turns(&asked) {
            let told = turn.contains("You can't draw for the user in this conversation");
            let offered = turn.contains(r#""tools":"#);
            assert_eq!((offered, told), (draws, !draws), "{model}");
        }
        let mut store = Store::open(&scratch.db()).expect("reopen");
        store.recover().expect("recover");
        let mut kept = store.drawing_scenes().expect("recovers").scenes;
        kept.retain(|kept| kept.scene == earlier[0].scene);
        assert_eq!(kept, earlier, "{model}");
        let begun = "SELECT count(*) FROM events WHERE kind = 'scene_begin'";
        assert_eq!(count(&scratch, begun), 1 + i64::from(draws), "{model}");
    }
}

/// A model that only sends drawings that are refused gets three retries, then no tool, so it answers
/// in words. Its next answer may draw again. None of its rounds may think, whatever came before.
#[tokio::test]
async fn a_model_whose_drawings_are_refused_answers_in_words_after_three_retries() {
    let scratch = Scratch::new("local-turn-refused-draws");
    let (mut brain, server) = on_gemma(&scratch, 32_768).await;
    brain.fixture = None;
    *server.insists.lock().expect("kept") = true;
    for (turn, sent) in [(1, 5), (2, 10)] {
        answered(&mut brain, &scratch, turn, "draw").await;
        let turns = turns(&server);
        let offers: Vec<_> = turns
            .iter()
            .map(|turn| {
                (
                    turn.contains(r#""tools":"#),
                    turn.contains("You can't draw any more in this answer"),
                )
            })
            .collect();
        assert_eq!(offers.len(), sent);
        assert!(turns.iter().all(|turn| turn.contains(UNTHINKING)));
        let [tries @ .., last] = &offers[sent - 5..] else {
            unreachable!()
        };
        assert_eq!(tries, [(true, false); 4]);
        assert_eq!(*last, (false, true));
    }
    brain.close().await;
}

/// A turn waiting to hear its server's context size has one question out, which ends with the turn or
/// with the server: its connection closes, nothing of the turn is sent, and a removed server's turn
/// fails as moved.
#[tokio::test]
async fn a_question_about_the_context_size_ends_with_its_turn_and_its_server() {
    for (name, ended) in [
        ("stopped", "interrupted"),
        ("removed", "failed"),
        ("away", "failed"),
    ] {
        let scratch = Scratch::new(&format!("local-turn-size-{name}"));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
        let mut brain = started(&scratch, server, ["m", "m"], "");
        let listing = async {
            let (mut stream, _) = listener.accept().await.expect("accept");
            read_request(&mut stream).await;
            let list = b"HTTP/1.1 200 OK\r\nContent-Length: 21\r\n\r\n{\"data\":[{\"id\":\"m\"}]}";
            stream.write_all(list).await.expect("write");
            let (mut stream, _) = listener.accept().await.expect("accept");
            assert!(
                read_request(&mut stream)
                    .await
                    .starts_with(b"GET /api/version ")
            );
            let unknown = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
            stream.write_all(unknown).await.expect("write");
            let (mut stream, _) = listener.accept().await.expect("accept");
            assert!(
                read_request(&mut stream)
                    .await
                    .starts_with(b"GET /api/tags ")
            );
            stream.write_all(unknown).await.expect("write");
        };
        tokio::join!(listing, checked(&mut brain));
        brain.offline(Input::Turn {
            turn: 1,
            thread: Some(TASK),
            text: "words".into(),
        });
        let asking = async {
            let (mut stream, _) = listener.accept().await.expect("accept");
            assert!(
                read_request(&mut stream)
                    .await
                    .starts_with(b"GET /api/tags ")
            );
            stream
        };
        let mut stream = timeout(PATIENCE, async {
            tokio::select! {
                () = brain.idle() => panic!("idle never ends"),
                stream = asking => stream,
            }
        })
        .await
        .expect("the server is asked");
        match name {
            "stopped" => brain.offline(Input::Stop {
                run: RunId(1),
                revealed: Vec::new(),
            }),
            "removed" => brain.set_local_server(None).expect("removed"),
            _ => stream.shutdown().await.expect("closed"),
        }
        let done = format!("SELECT count(*) FROM runs WHERE state = '{ended}'");
        timeout(PATIENCE, async {
            while count(&scratch, &done) == 0 {
                let settling = timeout(std::time::Duration::from_millis(5), brain.idle());
                settling.await.expect_err("idle never ends");
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{name}: the turn ends"));
        let closed = timeout(PATIENCE, stream.read(&mut [0; 1])).await;
        assert!(
            matches!(closed.expect("closed"), Ok(0) | Err(_)),
            "{name}: the question's connection closes"
        );
        let more = timeout(QUIET, listener.accept()).await;
        assert!(more.is_err(), "{name}: nothing of the turn is sent");
        brain.close().await;
    }
}

/// A round's answer can leave its follow-up too long for the context: the run ends as incomplete,
/// with nothing more sent, and the text it already showed stays in the chat.
#[tokio::test]
async fn a_second_round_that_no_longer_fits_ends_the_turn_and_keeps_its_text() {
    let scratch = Scratch::new("local-turn-second-round");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let mut brain = started(&scratch, server, [GEMMA, GEMMA], "");
    brain
        .set_local_server(Some((server, id(GEMMA))))
        .expect("serving");
    // The test brain's own stand-in would draw the call without an answer to follow up on.
    brain.fixture = None;
    brain.offline(Input::Engines(
        ConnectionKind::ChatGpt,
        Availability::Unavailable(ErrorKey::SignInNeeded.into()),
    ));
    let said = "x".repeat(30_000);
    let chunk = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{said}\"}},\"finish_reason\":null,\"index\":0}}],\"object\":\"chat.completion.chunk\"}}\n\n"
    );
    let serving = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        let head =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let answer = [head, &chunk, &chunk, &chunk, CALL].concat();
        stream.write_all(answer.as_bytes()).await.expect("write");
        drop(stream);
        listener
    });
    let told = Box::pin(refused(brain, Some(TASK))).await;
    assert_eq!(told, (Some(ErrorKey::LocalIncomplete), false));
    let listener = timeout(PATIENCE, serving)
        .await
        .expect("served")
        .expect("server");
    let more = timeout(QUIET, listener.accept()).await;
    assert!(more.is_err(), "no second request is sent");
    let kept = "SELECT coalesce(sum(length(text)), 0) FROM events WHERE kind = 'assistant_text'";
    assert_eq!(count(&scratch, kept), 90_000);
}

/// Nothing of a refused turn is stored, and the task is bound to no server.
fn kept_nothing(scratch: &Scratch) {
    let store = Store::open(&scratch.db()).expect("reopen");
    let rows: (i64, i64, i64) = store
        .conn_for_tests()
        .query_row(
            "SELECT (SELECT count(*) FROM runs), (SELECT count(*) FROM local_tags),
             (SELECT count(*) FROM threads WHERE local_tag IS NOT NULL)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("counted");
    assert_eq!(rows, (0, 0, 0));
}

/// A saved server that isn't running as the brain starts is told as one to start, not as a build that
/// can't answer, and the message is kept with that reason, as for a server that stops later.
#[tokio::test]
async fn a_turn_to_a_server_that_was_down_at_startup_says_it_is_not_answering() {
    let scratch = Scratch::new("local-turn-down");
    let (_held, server) = crate::connections::local::tests::unheard();
    let mut brain = started(&scratch, server, ["m", "m"], "");
    checked(&mut brain).await;
    assert_eq!(
        Box::pin(refused(brain, Some(TASK))).await,
        (Some(ErrorKey::LocalNotAnswering), false)
    );
    assert_eq!(
        saved_reason(&scratch),
        "connection/local_not_answering/not_sent"
    );
}

/// Runs `brain` until `count` runs have ended as `state`.
async fn ends(brain: &mut Brain, scratch: &Scratch, state: &str, runs: i64) {
    let ended = format!("SELECT count(*) FROM runs WHERE state = '{state}'");
    timeout(PATIENCE, async {
        while count(scratch, &ended) < runs {
            let settling = timeout(std::time::Duration::from_millis(5), brain.idle());
            settling.await.expect_err("idle never ends");
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{runs} {state}"));
}

/// Runs `brain` until its turn asks its server.
async fn waits(brain: &mut Brain) {
    timeout(PATIENCE, async {
        while brain.round.is_none() {
            let settling = timeout(std::time::Duration::from_millis(5), brain.idle());
            settling.await.expect_err("idle never ends");
        }
    })
    .await
    .expect("the turn waits");
}

/// A server started after the brain found it down answers the next message, and the one it never got
/// once that is tried again. A message that comes while the first check is still out waits for it.
/// Mutations: refuse a turn whose server isn't ready; ask it without checking it; check it twice.
#[tokio::test]
async fn a_server_started_after_the_brain_answers_the_next_message() {
    for (name, down, tried, checks) in [
        ("tried-again", true, true, 3),
        ("next", true, false, 2),
        ("checking", false, false, 1),
    ] {
        let scratch = Scratch::new(&format!("local-turn-later-{name}"));
        let (held, server) = crate::connections::local::tests::unheard();
        let mut brain = started(&scratch, server, ["m", "m"], "");
        let turn = || Input::Turn {
            turn: 1,
            thread: Some(TASK),
            text: "are you there".into(),
        };
        if down {
            checked(&mut brain).await;
        }
        if tried {
            brain.offline(turn());
            ends(&mut brain, &scratch, "failed", 1).await;
        }
        let listener = held.listen(16).expect("started");
        let input = if tried {
            let store = Store::open(&scratch.db()).expect("reopen");
            let (rows, _) = store.pages().events_page(TASK, None, 9).expect("page");
            let user = rows.iter().find(|row| row.run == Some(RunId(1)));
            Input::Repeat {
                turn: 2,
                thread: TASK,
                event: user.expect("the message is kept").id,
                how: RepeatHow::TryAgain,
                working: None,
                sent_on: None,
            }
        } else {
            turn()
        };
        brain.offline(input);
        if !down {
            waits(&mut brain).await;
        }
        let asked = ollama(listener, 4_096, [r#"{"id":"m"}"#, r#"{"model":"m"}"#]);
        ends(&mut brain, &scratch, "done", 1).await;
        let sent = turns(&asked);
        assert_eq!(sent.len(), 1, "{name}");
        assert!(sent[0].contains("are you there"), "{name}");
        assert_eq!(brain.local.checks(), checks, "{name}");
        brain.close().await;
    }
}

/// A turn that waits for its server's check ends as moved once that server is removed or replaced, and
/// never waits for the other one's answer. Mutations: leave it waiting; drop it only on a removal.
#[tokio::test]
async fn a_turn_waiting_for_a_check_ends_with_its_server() {
    for replaced in [false, true] {
        let scratch = Scratch::new(&format!("local-turn-check-ended-{replaced}"));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
        let mut brain = started(&scratch, server, ["m", "m"], "");
        brain.offline(Input::Turn {
            turn: 1,
            thread: Some(TASK),
            text: "words".into(),
        });
        waits(&mut brain).await;
        let other = replaced.then(|| SavedServer {
            endpoint: server,
            model: id("other"),
            pictures: false,
        });
        brain.check_local_server(other, None).expect("changed");
        ends(&mut brain, &scratch, "failed", 1).await;
        assert_eq!(saved_reason(&scratch), "connection/local_moved/not_sent");
        let now = brain.coordinator.availability_of(ConnectionKind::LocalChat);
        assert_eq!(*now == Availability::Finding, replaced, "{now:?}");
        brain.close().await;
    }
}

/// A message to a cloud model neither waits for a server that is down nor asks it anything.
/// Mutation: check the saved server for any turn.
#[tokio::test]
async fn a_cloud_turn_asks_nothing_of_a_server_that_is_down() {
    let scratch = Scratch::new("local-turn-cloud");
    let (_held, server) = crate::connections::local::tests::unheard();
    let cloud = "[default_model]\nconnection = \"ChatGpt\"\nmodel = \"cloud\"\neffort = \"Low\"\n";
    let mut brain = started(&scratch, server, ["m", "m"], cloud);
    checked(&mut brain).await;
    let checks = brain.local.checks();
    let turn = Input::Turn {
        turn: 1,
        thread: None,
        text: "words".into(),
    };
    taken(&mut brain, &scratch, turn).await;
    assert_eq!(brain.local.checks(), checks);
    brain.close().await;
}

/// A task set to one model and never used, then a restart with another behind the same address,
/// even one whose file has the same name: the first turn is refused, reaches neither that model
/// nor a cloud one, and leaves the task's choice as it was.
#[tokio::test]
async fn an_unused_choice_never_reaches_the_model_that_replaced_it() {
    const ONE: &str = "/models/one/m.gguf";
    const TWO: &str = "/models/two/m.gguf";
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
    let default = format!(
        "[default_model]\nconnection = \"LocalChat\"\nmodel = \"{}\"\neffort = \"Low\"\n",
        named(server, &id(ONE)).slug.as_str()
    );
    for (name, rest, thread, told) in [
        ("task", "", Some(TASK), ErrorKey::LocalModelGone),
        ("default", default.as_str(), None, ErrorKey::LocalModelGone),
    ] {
        let scratch = Scratch::new(&format!("local-turn-replaced-{name}"));
        let mut brain = started(&scratch, server, [TWO, ONE], rest);
        brain
            .set_local_server(Some((server, id(TWO))))
            .expect("serving");
        assert!(matches!(
            brain.coordinator.availability_of(ConnectionKind::LocalChat),
            Availability::Ready(_)
        ));
        assert_eq!(
            Box::pin(refused(brain, thread)).await,
            (Some(told), true),
            "{name}"
        );
        kept_nothing(&scratch);
        assert!(
            timeout(QUIET, listener.accept()).await.is_err(),
            "{name}: the model that replaced it was asked"
        );
    }
}

/// With no default saved, the server set up here is it while no `ChatGPT` account is there to
/// choose one; with an account, the default is left for that account to choose.
#[tokio::test]
async fn the_saved_server_is_the_default_only_with_no_account() {
    use crate::connections::vault::fake::FakeStore;
    use crate::store::choice::StoredChoice;
    use kumochi_protocol::message::{AccountView, Effort};
    use std::sync::Arc;

    let server = LoopbackEndpoint::for_tests("127.0.0.1:9");
    let local = StoredChoice::Valid {
        connection: ConnectionKind::LocalChat,
        model: named(server, &id("m")).slug,
        effort: Some(Effort::Low),
    };
    for (signed_in, expected) in [(false, local), (true, StoredChoice::Absent)] {
        let scratch = Scratch::new(&format!("local-turn-implied-{signed_in}"));
        let accounts = if signed_in {
            let offline: crate::runtime::account::HttpFactory =
                Arc::new(|| Err(crate::connections::http_client::HttpError::Configuration));
            super::accounts::seeded_on(&scratch, &FakeStore::default(), offline, 4_000_000_000)
        } else {
            test_support::accounts(&scratch)
        };
        let mut brain = test_support::brain_with(&scratch, "", accounts);
        brain
            .set_local_server(Some((server, id("m"))))
            .expect("serving");
        assert_eq!(
            matches!(brain.account.view(), AccountView::SignedIn { .. }),
            signed_in
        );
        assert_eq!(brain.default_choice(), expected, "{signed_in}");
        brain.close().await;
    }
}

/// A message a cloud model may have read, such as one that ended in a gateway's page, never moves by
/// itself. With the model on this computer as the default, asking again sends it there.
#[tokio::test]
async fn a_message_that_never_moved_is_asked_again_on_this_computer_by_the_person() {
    let scratch = Scratch::new("local-turn-again");
    std::fs::create_dir_all(scratch.dir()).expect("folder");
    let (main, event) = {
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recover");
        let main = store.main_thread().expect("main");
        store
            .begin_turn(main, None, RunId(1), "what the gateway got")
            .expect("turn");
        let end = RunEnd::Failed(Failure::Engine);
        store.end_run(main, RunId(1), &[], end).expect("ended");
        let (rows, _) = store.pages().events_page(main, None, 1).expect("page");
        (main, rows[0].id)
    };
    let (mut brain, asked) = on_ollama(&scratch, 4_096).await;
    let again = Input::Repeat {
        turn: 1,
        thread: main,
        event,
        how: RepeatHow::AskAgain,
        working: None,
        sent_on: None,
    };
    taken(&mut brain, &scratch, again).await;
    let sent = turns(&asked);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("what the gateway got"));
    let local = "SELECT count(*) FROM runs WHERE id = 2 AND repeats IS NOT NULL
        AND local_tag IS NOT NULL AND cloud = 0";
    assert_eq!(count(&scratch, local), 1);
    brain.close().await;
}

/// Kumo's chat and a new task, neither with a choice of its own, are answered by the local model
/// that is the default, and what each request carries is that server's to read.
#[tokio::test]
async fn kumos_chat_and_a_new_task_follow_a_local_default() {
    const ANSWER: &[u8] =
        include_bytes!("../../fixtures/local/llama-server-b12774-tool-result-answer.sse");
    for (name, chat) in [("chat", true), ("task", false)] {
        let scratch = Scratch::new(&format!("local-turn-default-{name}"));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let server = LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}"));
        let default = format!(
            "[default_model]\nconnection = \"LocalChat\"\nmodel = \"{}\"\neffort = \"Low\"\n",
            named(server, &id("m")).slug.as_str()
        );
        std::fs::create_dir_all(scratch.dir()).expect("folder");
        let main = {
            let mut store = Store::open(&scratch.db()).expect("store");
            store.recover().expect("recover");
            store.main_thread().expect("main")
        };
        let thread = chat.then_some(main);
        let mut brain = started(&scratch, server, ["m", "m"], &default);
        brain
            .set_local_server(Some((server, id("m"))))
            .expect("serving");
        let answering = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let request = read_request(&mut stream).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
                .await
                .expect("head");
            stream.write_all(ANSWER).await.expect("body");
            String::from_utf8(request).expect("text")
        });
        let ((control, data), mut shell) = duplex();
        let mut tap = Tap::from_env();
        let client = async {
            shell.scenes().await;
            let turn = DataToBrain::TextSubmit {
                turn: 1,
                screen: ScreenChoice::None,
                thread,
                text: "words".into(),
            };
            let turn = frame::encode(&turn, Pipe::Data).expect("encodes");
            shell.data_out.write_all(&turn).await.expect("sent");
            loop {
                match shell.notice().await {
                    (_, Phase::Done, _) => break,
                    (_, Phase::Thinking | Phase::Answering, None) => {}
                    other => panic!("{name}: {other:?}"),
                }
            }
            drop(shell);
        };
        let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
        assert_eq!(ended, Ended::Lost);
        brain.close().await;
        let request = timeout(PATIENCE, answering)
            .await
            .expect("served")
            .expect("server");
        assert!(request.contains("words"), "{name}");
        // Kumo's chat isn't told of task tools it doesn't have here.
        assert_eq!(
            request.contains("You can't start, list, search or read the user's tasks."),
            chat,
            "{name}"
        );
        let store = Store::open(&scratch.db()).expect("reopen");
        let (cloud, tagged, saved): (bool, bool, Option<String>) = store
            .conn_for_tests()
            .query_row(
                "SELECT r.cloud, r.local_tag IS NOT NULL, t.connection
                 FROM runs r JOIN threads t ON t.id = r.thread",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("one run");
        let kept = (!chat).then(|| "local_chat".to_owned());
        assert_eq!((cloud, tagged, saved), (false, true, kept), "{name}");
    }
}
