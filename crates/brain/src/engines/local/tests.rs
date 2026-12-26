//! The local engine against real sockets on 127.0.0.1:0, the only address a test may use.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::message::{
    ConnectionKind, Effort, ErrorKey, LocalModelId, ModelChoice, ModelSlug, RunId, ThreadId,
    UserError,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::{LocalEngine, deliver};
use crate::connections::chat::reader::Piece;
use crate::connections::chat::request::Thinking;
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::{Failure, Sink};
use crate::connections::model::budget::Budget;
use crate::connections::model::fence::Fence;
use crate::context::{InputItem, Role, ToolSchema};
use crate::coordinator::{Input, LeaseId};
use crate::engines::chat::Mapper;
use crate::engines::{
    Answer, Asks, CallId, Engine, EngineFailure, Finish, Opaque, RunRequest, SendGate, SendLease,
    ToolName, TurnEvent,
};

const TEXT: &[u8] = include_bytes!("../../../fixtures/local/synthetic-llama-server-text.sse");
const CALL: &[u8] = include_bytes!("../../../fixtures/local/synthetic-documented-tool-call.sse");
const LLAMA_SERVER_CALL: &[u8] =
    include_bytes!("../../../fixtures/local/llama-server-b12774-tool-call.sse");
const OLLAMA_CALL: &[u8] = include_bytes!("../../../fixtures/local/ollama-0.40.19-tool-call.sse");
const LLAMA_SERVER_ANSWER: &[u8] =
    include_bytes!("../../../fixtures/local/llama-server-b12774-tool-result-answer.sse");
const OLLAMA_ANSWER: &[u8] =
    include_bytes!("../../../fixtures/local/ollama-0.40.19-tool-result-answer.sse");
const LLAMA_SERVER_PICTURE: &[u8] =
    include_bytes!("../../../fixtures/local/llama-server-b12774-picture.sse");
const OLLAMA_PICTURE: &[u8] = include_bytes!("../../../fixtures/local/ollama-0.40.19-picture.sse");
const EVENTS: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
/// How long a test waits to be sure something didn't happen.
const QUIET: Duration = Duration::from_millis(200);
/// The most a test waits, so a regression fails rather than hangs.
const BOUND: Duration = Duration::from_secs(10);
/// What the server lists its model as.
const MODEL: &str = "local-model";
/// What a run's choice names it by.
const SLUG: &str = "local-0000000000000005";

fn on(connection: ConnectionKind, model: &str) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(model).expect("slug"),
        effort: Effort::Low,
        connection,
    }
}

fn message(role: Role, text: &str) -> InputItem {
    InputItem::Message {
        role,
        text: text.to_owned(),
    }
}

fn request(input: Vec<InputItem>) -> RunRequest {
    let mut request = RunRequest::for_tests(RunId(7), ThreadId(2), "Be brief.");
    request.request.choice = Some(on(ConnectionKind::LocalChat, SLUG));
    request.request.input = input;
    request
}

async fn listener() -> (TcpListener, LoopbackEndpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    (
        listener,
        LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}")),
    )
}

/// The request's head and its Content-Length bytes of body.
async fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .and_then(|value| value.parse().ok())
                .expect("a content length");
            if bytes.len() >= end + 4 + length {
                return bytes;
            }
        }
        let read = stream.read(&mut chunk).await.expect("read");
        assert_ne!(read, 0, "the request ended early");
        bytes.extend_from_slice(&chunk[..read]);
    }
}

/// One connection: reads the request, writes `stream` after the event-stream head, closes.
fn serve(listener: TcpListener, stream: &'static [u8]) -> JoinHandle<Vec<u8>> {
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let request = read_request(&mut socket).await;
        socket
            .write_all(&[EVENTS.as_bytes(), stream].concat())
            .await
            .expect("write");
        request
    })
}

/// A gate the coordinator grants every ask of.
fn granting(request: &RunRequest) -> SendGate {
    granting_with(request, None)
}

/// A gate the coordinator grants every ask of, with `picture` as each lease's picture grant.
fn granting_with(
    request: &RunRequest,
    picture: Option<crate::coordinator::PictureGrant>,
) -> SendGate {
    let key = request.key;
    let asks = Asks::default();
    let (inputs_tx, mut inputs) = mpsc::unbounded_channel();
    let gate = SendGate::new(key, Arc::clone(&asks), inputs_tx.clone());
    tokio::spawn(async move {
        while let Some(input) = inputs.recv().await {
            if matches!(input, Input::SendReady { .. }) {
                let (_, answer) = asks.lock().expect("asks").pop().expect("an ask");
                let lease = SendLease::new(LeaseId { key, send: 1 }, inputs_tx.clone())
                    .with_picture(picture.clone());
                answer.send(Answer::Grant(lease)).ok();
            }
        }
    });
    gate
}

fn engine(endpoint: LoopbackEndpoint) -> LocalEngine {
    LocalEngine::new(
        endpoint,
        ModelSlug::new(SLUG).expect("slug"),
        LocalModelId::new(MODEL).expect("id"),
        4_096,
        Thinking::Unsaid,
        Budget::default(),
        Fence::default(),
    )
}

/// Every event of a round, after waiting `late` before taking the first.
async fn played(
    engine: &LocalEngine,
    request: RunRequest,
    gate: SendGate,
    late: Duration,
) -> Vec<TurnEvent> {
    let (events_tx, mut events) = mpsc::channel(1);
    let round = tokio::spawn(engine.start(request, events_tx, gate));
    tokio::time::sleep(late).await;
    let mut seen = Vec::new();
    while let Some(event) = timeout(BOUND, events.recv()).await.expect("an event") {
        seen.push(event);
    }
    timeout(BOUND, round).await.expect("ended").expect("round");
    seen
}

fn text(events: &[TurnEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::TextDelta(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// A round's mapper still holding `text`, as a read leaves it.
fn holding(text: &str) -> Mapper {
    let mut mapper = Mapper::new(&request(Vec::new()).request);
    assert_eq!(mapper.piece(Piece::Text(text)), ControlFlow::Continue(()));
    mapper
}

fn failed(failure: Failure) -> TurnEvent {
    TurnEvent::Finished(Finish::Failed(EngineFailure::Local(failure)))
}

/// A picture planted in a local request reaches the engine's server once, as its data URL beside
/// its user message and screen line, and only under the coordinator's picture grant: without one
/// nothing connects. No log line and no `Debug` of the request, the engine or the round's events
/// carries its bytes. Which server an engine is built for is the brain's, tested with it. Mutation:
/// drop the transport's pictured-lease check.
#[tokio::test]
async fn a_planted_picture_goes_once_under_its_grant_and_never_to_the_log() {
    use base64::Engine as _;

    const PLANTED: &str = "zqxplantedpicture";
    let captured = crate::test_support::Captured::default();
    let _capturing = captured.install();
    let bytes = [&[0xFF, 0xD8][..], PLANTED.as_bytes(), &[0xFF, 0xD9]].concat();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let picture = crate::context::Jpeg::sealed(zeroize::Zeroizing::new(bytes), [8, 8], None);
    let pictured = || {
        request(vec![
            message(Role::User, "Look"),
            InputItem::Image(picture.clone()),
            message(Role::Developer, "A picture."),
        ])
    };
    let (listener, endpoint) = listener().await;
    let unpictured = pictured();
    let gate = granting(&unpictured);
    let events = played(&engine(endpoint), unpictured, gate, Duration::ZERO).await;
    assert_eq!(events, vec![failed(Failure::Request)]);
    assert!(
        timeout(QUIET, listener.accept()).await.is_err(),
        "connected"
    );

    let server = serve(listener, TEXT);
    let sent = pictured();
    let gate = granting_with(
        &sent,
        Some(crate::coordinator::PictureGrant::open_for_tests()),
    );
    let events = played(&engine(endpoint), sent, gate, Duration::ZERO).await;
    assert_eq!(text(&events), "Hello from loopback.");
    let body = timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    let body = String::from_utf8(body).expect("text");
    let user = format!(
        r#"{{"role":"user","content":[{{"type":"text","text":"Look\n\nKumochi note:\nA picture."}},{{"type":"image_url","image_url":{{"url":"data:image/jpeg;base64,{encoded}"}}}}]}}"#
    );
    assert!(body.contains(&user), "the picture beside its turn");
    assert_eq!(body.matches(&encoded).count(), 1);
    for shown in [
        captured.text(),
        format!("{:?}", pictured()),
        format!("{:?}", engine(endpoint)),
        format!("{events:?}"),
    ] {
        crate::test_support::assert_no_preview(&shown, PLANTED);
        assert!(!shown.contains(&encoded));
    }
}

#[tokio::test]
async fn a_local_task_sends_exactly_its_text_and_streams_the_answer() {
    let (listener, endpoint) = listener().await;
    let server = serve(listener, TEXT);
    let request = request(vec![
        message(Role::User, "Hi"),
        message(Role::Assistant, "Hello"),
        message(Role::User, "Again"),
    ]);
    let gate = granting(&request);
    let events = played(&engine(endpoint), request, gate, Duration::ZERO).await;
    assert_eq!(text(&events), "Hello from loopback.");
    assert_eq!(events.last(), Some(&TurnEvent::Finished(Finish::Completed)));
    let sent = timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    let (_, json) = std::str::from_utf8(&sent)
        .expect("text")
        .split_once("\r\n\r\n")
        .expect("a head");
    assert_eq!(
        json,
        r#"{"model":"local-model","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Hi"},{"role":"assistant","content":"Hello"},{"role":"user","content":"Again"}],"max_tokens":4096,"stream":true}"#
    );
}

/// What a Chat Completions body can't carry is refused before any connection: a developer line
/// a history call, a result whose call isn't in the request, and a native item that isn't a
/// stored chat call.
#[tokio::test]
async fn what_a_chat_body_cannot_carry_is_refused_before_any_connection() {
    let call = crate::engines::CallId::new("call_1").expect("call");
    let foreign = br#"{"type":"function_call","call_id":"call_1","name":"draw","arguments":"{}"}"#;
    let rows: Vec<(&str, RunRequest)> = vec![
        (
            "developer",
            request(vec![
                message(Role::Developer, "Summary"),
                message(Role::User, "Hi"),
            ]),
        ),
        (
            "history call",
            request(vec![
                message(Role::User, "Hi"),
                InputItem::FunctionCall {
                    call: call.clone(),
                    name: "draw".to_owned(),
                    arguments: "{}".to_owned(),
                },
            ]),
        ),
        (
            "result alone",
            request(vec![
                message(Role::User, "Hi"),
                InputItem::FunctionOutput {
                    call,
                    output: "{}".to_owned(),
                },
            ]),
        ),
        (
            "foreign item",
            request(vec![
                message(Role::User, "Hi"),
                InputItem::Native(Opaque::new(foreign.to_vec()).expect("item")),
            ]),
        ),
    ];
    for (row, request) in rows {
        let (listener, endpoint) = listener().await;
        let gate = granting(&request);
        let events = played(&engine(endpoint), request, gate, Duration::ZERO).await;
        assert_eq!(events, vec![failed(Failure::Request)], "{row}");
        assert!(
            timeout(QUIET, listener.accept()).await.is_err(),
            "{row} connected"
        );
    }
}

/// The server's own id reaches it exactly as it listed it, a Windows path included; nothing the
/// engine prints holds it.
#[tokio::test]
async fn a_full_path_id_is_the_requests_model_exactly() {
    let (listener, endpoint) = listener().await;
    let server = serve(listener, TEXT);
    let engine = LocalEngine::new(
        endpoint,
        ModelSlug::new(SLUG).expect("slug"),
        LocalModelId::new(r"C:\Users\Zoë Q\models\m 1.gguf").expect("id"),
        4_096,
        Thinking::Unsaid,
        Budget::default(),
        Fence::default(),
    );
    assert!(!format!("{engine:?}").contains("Zo"), "{engine:?}");
    let request = request(vec![message(Role::User, "Hi")]);
    let gate = granting(&request);
    played(&engine, request, gate, Duration::ZERO).await;
    let sent = timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    let sent = String::from_utf8(sent).expect("text");
    let (_, json) = sent.split_once("\r\n\r\n").expect("a head");
    assert_eq!(
        json,
        r#"{"model":"C:\\Users\\Zoë Q\\models\\m 1.gguf","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Hi"}],"max_tokens":4096,"stream":true}"#
    );
}

/// A task's stored round and the draw offer go out as the wire's documented shape, and a call
/// streamed in pieces comes back started, in pieces, then ready with its stored item.
#[tokio::test]
async fn a_stored_round_goes_out_and_a_streamed_call_comes_back_ready() {
    let (listener, endpoint) = listener().await;
    let server = serve(listener, CALL);
    let stored =
        br#"{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{}"}}"#;
    let mut request = request(vec![
        message(Role::User, "Draw"),
        InputItem::Native(Opaque::new(stored.to_vec()).expect("item")),
        InputItem::FunctionOutput {
            call: CallId::new("call_0").expect("call"),
            output: "done".to_owned(),
        },
        message(Role::User, "Again"),
    ]);
    request.request.tools = vec![ToolSchema {
        name: "draw",
        description: "Draws.",
        parameters: serde_json::json!({"type": "object"}),
    }];
    let gate = granting(&request);
    let events = played(&engine(endpoint), request, gate, Duration::ZERO).await;
    let call = CallId::new("call_synthetic_0").expect("call");
    let item = br#"{"id":"call_synthetic_0","type":"function","function":{"name":"draw","arguments":"{\"shapes\":[]}"}}"#;
    assert_eq!(
        events,
        vec![
            TurnEvent::Began,
            TurnEvent::ToolCallStarted {
                call: call.clone(),
                name: ToolName::Draw,
            },
            TurnEvent::ToolArgsDelta {
                call: call.clone(),
                delta: r#"{"shapes""#.to_owned(),
            },
            TurnEvent::ToolArgsDelta {
                call: call.clone(),
                delta: ":[]}".to_owned(),
            },
            TurnEvent::ToolCallReady {
                call,
                args: r#"{"shapes":[]}"#.to_owned(),
            },
            TurnEvent::OutputItem {
                index: 0,
                item: Opaque::new(item.to_vec()).expect("item"),
            },
            TurnEvent::Finished(Finish::Completed),
        ]
    );
    let sent = timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    let (_, json) = std::str::from_utf8(&sent)
        .expect("text")
        .split_once("\r\n\r\n")
        .expect("a head");
    assert_eq!(
        json,
        concat!(
            r#"{"model":"local-model","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Draw"},"#,
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"call_0","type":"function","function":{"name":"draw","arguments":"{}"}}]},"#,
            r#"{"role":"tool","tool_call_id":"call_0","content":"done"},{"role":"user","content":"Again"}],"#,
            r#""tools":[{"type":"function","function":{"name":"draw","description":"Draws.","parameters":{"type":"object"}}}],"max_tokens":4096,"stream":true}"#,
        )
    );
}

/// Each server's recorded call comes back through the engine as one `draw`, ready with every
/// argument byte its pieces carried and stored as its own item, after reasoning that shows
/// nothing.
#[tokio::test]
async fn each_recorded_call_comes_back_ready_as_one_draw() {
    for (recorded, id, args) in [
        (
            LLAMA_SERVER_CALL,
            "zTRP3o3FWgFLK1H6Omk6a67X5bJj14JX",
            r#"{"shapes":[{"kind": "circle", "x": 100, "y": 200, "color": "red"}]}"#,
        ),
        (
            OLLAMA_CALL,
            "l1Z9tktqRHKDagAN9cmdDPBUuBrcNpL2",
            r#"{"shapes":[{"color":"red","kind":"circle","x":100,"y":200}]}"#,
        ),
    ] {
        let (listener, endpoint) = listener().await;
        let server = serve(listener, recorded);
        let mut request = request(vec![message(Role::User, "Draw a red circle")]);
        request.request.tools = vec![ToolSchema {
            name: "draw",
            description: "Draws.",
            parameters: serde_json::json!({"type": "object"}),
        }];
        let gate = granting(&request);
        let events = played(&engine(endpoint), request, gate, Duration::ZERO).await;
        timeout(BOUND, server)
            .await
            .expect("served")
            .expect("server");
        let call = CallId::new(id).expect("call");
        let pieces: String = events
            .iter()
            .filter_map(|event| match event {
                TurnEvent::ToolArgsDelta { call: of, delta } if *of == call => Some(delta.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(pieces, args, "{id}");
        let rest: Vec<&TurnEvent> = events
            .iter()
            .filter(|event| !matches!(event, TurnEvent::ToolArgsDelta { .. }))
            .collect();
        let [
            TurnEvent::Began,
            TurnEvent::ToolCallStarted {
                call: started,
                name: ToolName::Draw,
            },
            TurnEvent::ToolCallReady {
                call: ready,
                args: whole,
            },
            TurnEvent::OutputItem { index: 0, item },
            TurnEvent::Finished(Finish::Completed),
        ] = rest[..]
        else {
            panic!("{id}: {rest:?}")
        };
        assert_eq!(
            (started, ready, whole.as_str()),
            (&call, &call, args),
            "{id}"
        );
        let stored: serde_json::Value = serde_json::from_slice(item.bytes()).expect("json");
        assert_eq!(
            stored,
            serde_json::json!({
                "id": id,
                "type": "function",
                "function": {"name": "draw", "arguments": args},
            }),
            "{id}"
        );
    }
}

/// Each server's recorded answer after a call's result, and after a picture, streams only its
/// text through the engine and completes; the reasoning before it shows nothing.
#[tokio::test]
async fn each_recorded_answer_streams_only_its_text() {
    for (recorded, answer) in [
        (
            LLAMA_SERVER_ANSWER,
            "I have drawn a red circle at x 100, y 200 on your screen.",
        ),
        (
            OLLAMA_ANSWER,
            "I've drawn a red circle at x 100, y 200 on your screen.",
        ),
        (LLAMA_SERVER_PICTURE, "It is a red circle."),
        (OLLAMA_PICTURE, "It is a red circle."),
    ] {
        let (listener, endpoint) = listener().await;
        let server = serve(listener, recorded);
        let request = request(vec![message(Role::User, "What is it?")]);
        let gate = granting(&request);
        let events = played(&engine(endpoint), request, gate, Duration::ZERO).await;
        timeout(BOUND, server)
            .await
            .expect("served")
            .expect("server");
        assert_eq!(text(&events), answer);
        assert_eq!(
            events.last(),
            Some(&TurnEvent::Finished(Finish::Completed)),
            "{answer}"
        );
        assert_eq!(events.first(), Some(&TurnEvent::Began), "{answer}");
        assert!(
            events[1..events.len() - 1]
                .iter()
                .all(|event| matches!(event, TurnEvent::TextDelta(_))),
            "{answer}: {events:?}"
        );
    }
}

/// A gate that asked would answer Rebuild, so `Request` shows the refusal came first.
#[tokio::test]
async fn a_request_off_the_engines_model_is_refused_before_it_asks() {
    for choice in [
        None,
        Some(on(ConnectionKind::ChatGpt, SLUG)),
        Some(on(ConnectionKind::LocalChat, MODEL)),
        Some(on(ConnectionKind::LocalChat, "other-model")),
    ] {
        let (listener, endpoint) = listener().await;
        let mut request = request(vec![message(Role::User, "Hi")]);
        request.request.choice = choice.clone();
        let gate = SendGate::closed(request.key);
        let events = played(&engine(endpoint), request, gate, Duration::ZERO).await;
        assert_eq!(events, vec![failed(Failure::Request)], "{choice:?}");
        assert!(timeout(QUIET, listener.accept()).await.is_err());
    }
}

/// One event both hands out text and stops at the length limit; a consumer that takes nothing
/// for a while still gets the text before the failure.
#[tokio::test]
async fn text_beside_a_failure_arrives_before_it() {
    const LENGTH: &[u8] = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"length\"}]}\n\n";
    let (listener, endpoint) = listener().await;
    let server = serve(listener, LENGTH);
    let request = request(vec![message(Role::User, "Hi")]);
    let gate = granting(&request);
    let events = played(&engine(endpoint), request, gate, QUIET).await;
    assert_eq!(
        events,
        vec![
            TurnEvent::TextDelta("Hi".to_owned()),
            failed(Failure::Incomplete)
        ]
    );
    timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
}

/// A round that fails after a call started readies no call: its text and the call's pieces
/// arrive, then the failure, whether the length limit or a server error ends it.
#[tokio::test]
async fn a_round_failing_after_a_call_started_readies_no_call() {
    const HI: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n";
    const ENTRY: &str = "{\"index\":0,\"id\":\"a\",\"type\":\"function\",\"function\":{\"name\":\"draw\",\"arguments\":\"{}\"}}";
    let started = format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"tool_calls\":[{ENTRY}]}},\"finish_reason\":null}}]}}\n\n"
    );
    let rows = [
        (
            "the length limit",
            [
                HI,
                &started,
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}]}\n\n",
            ]
            .concat(),
            Failure::Incomplete,
        ),
        (
            "a server error",
            [HI, &started, "data: {\"error\":{\"message\":\"x\"}}\n\n"].concat(),
            Failure::Provider,
        ),
    ];
    let call = CallId::new("a").expect("call");
    for (row, stream, failure) in rows {
        let (listener, endpoint) = listener().await;
        let server = serve(listener, stream.into_bytes().leak());
        let request = request(vec![message(Role::User, "Hi")]);
        let gate = granting(&request);
        let events = played(&engine(endpoint), request, gate, Duration::ZERO).await;
        assert_eq!(
            events,
            vec![
                TurnEvent::TextDelta("Hi".to_owned()),
                TurnEvent::ToolCallStarted {
                    call: call.clone(),
                    name: ToolName::Draw,
                },
                TurnEvent::ToolArgsDelta {
                    call: call.clone(),
                    delta: "{}".to_owned(),
                },
                failed(failure),
            ],
            "{row}"
        );
        timeout(BOUND, server)
            .await
            .expect("served")
            .expect("server");
    }
}

#[tokio::test]
async fn a_consumer_that_never_takes_gets_nothing_late() {
    let (events_tx, mut events) = mpsc::channel(1);
    events_tx
        .send(TurnEvent::TextDelta("earlier".to_owned()))
        .await
        .expect("queued");
    timeout(
        BOUND,
        deliver(
            &events_tx,
            &mut holding("pending"),
            Finish::Completed,
            QUIET,
        ),
    )
    .await
    .expect("delivery gave up in time");
    drop(events_tx);
    assert_eq!(
        events.recv().await,
        Some(TurnEvent::TextDelta("earlier".to_owned()))
    );
    assert_eq!(events.recv().await, None);
}

/// A read whose wait for room was cut, by its own cutoff, the round's deadline or its server's
/// retirement, already had its wait: only the failure follows.
#[tokio::test]
async fn text_cut_by_its_own_wait_is_never_offered_again() {
    for failure in [Failure::Backpressure, Failure::Deadline, Failure::Retired] {
        let (events_tx, mut events) = mpsc::channel(2);
        let cut = Finish::Failed(EngineFailure::Local(failure));
        timeout(BOUND, deliver(&events_tx, &mut holding("cut"), cut, QUIET))
            .await
            .expect("delivered");
        drop(events_tx);
        assert_eq!(events.recv().await, Some(failed(failure)), "{failure:?}");
        assert_eq!(events.recv().await, None, "{failure:?}");
    }
}

/// A read's text whose room opens on the same poll as the earlier of its own cutoff and the
/// round's deadline stays unsent, and the round ends for the one that passed.
#[tokio::test(start_paused = true)]
async fn room_that_opens_as_a_reads_wait_ends_takes_nothing() {
    for (wait, deadline, failure) in [
        (QUIET, BOUND, Failure::Backpressure),
        (BOUND, QUIET, Failure::Deadline),
    ] {
        let (events_tx, mut events) = mpsc::channel(1);
        events_tx
            .send(TurnEvent::TextDelta("earlier".to_owned()))
            .await
            .expect("queued");
        let sender = events_tx.clone();
        let by = tokio::time::Instant::now() + deadline;
        let read = tokio::spawn(async move {
            let mut mapper = holding("late");
            let mut out = super::Pending {
                mapper: &mut mapper,
                events: &sender,
            };
            let taken = crate::connections::local::taken_within(&mut out, wait, by).await;
            (taken, mapper.pop())
        });
        tokio::task::yield_now().await;
        assert_eq!(
            events.try_recv(),
            Ok(TurnEvent::TextDelta("earlier".to_owned()))
        );
        tokio::time::advance(QUIET).await;
        let (taken, left) = read.await.expect("read");
        assert_eq!(
            (taken, left),
            (Err(failure), Some(TurnEvent::TextDelta("late".to_owned()))),
            "{failure:?}"
        );
        drop(events_tx);
        assert_eq!(events.recv().await, None, "{failure:?}");
    }
}

/// Room that opens on the same poll as the cutoff carries nothing.
#[tokio::test(start_paused = true)]
async fn room_that_opens_as_the_wait_ends_carries_nothing() {
    let (events_tx, mut events) = mpsc::channel(1);
    events_tx
        .send(TurnEvent::TextDelta("earlier".to_owned()))
        .await
        .expect("queued");
    let sender = events_tx.clone();
    let delivery = tokio::spawn(async move {
        deliver(&sender, &mut holding("pending"), Finish::Completed, QUIET).await;
    });
    tokio::task::yield_now().await;
    assert_eq!(
        events.try_recv(),
        Ok(TurnEvent::TextDelta("earlier".to_owned()))
    );
    tokio::time::advance(QUIET).await;
    delivery.await.expect("delivery");
    drop(events_tx);
    assert_eq!(events.recv().await, None);
}

/// Esc drops the round, which closes its connection mid-answer.
#[tokio::test]
async fn dropping_the_round_closes_its_connection() {
    let (listener, endpoint) = listener().await;
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        read_request(&mut socket).await;
        let first = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n";
        socket
            .write_all(&[EVENTS.as_bytes(), first].concat())
            .await
            .expect("write");
        let mut rest = [0; 64];
        socket.read(&mut rest).await.expect("read")
    });
    let request = request(vec![message(Role::User, "Hi")]);
    let gate = granting(&request);
    let (events_tx, mut events) = mpsc::channel(1);
    let round = tokio::spawn(engine(endpoint).start(request, events_tx, gate));
    for expected in [TurnEvent::Began, TurnEvent::TextDelta("Hi".to_owned())] {
        assert_eq!(
            timeout(BOUND, events.recv()).await.expect("an event"),
            Some(expected)
        );
    }
    round.abort();
    assert_eq!(
        timeout(BOUND, server)
            .await
            .expect("closed")
            .expect("server"),
        0
    );
}

#[test]
fn no_local_failure_offers_an_action() {
    for (failure, key) in [
        (Failure::Dormant, ErrorKey::LocalOff),
        (Failure::Request, ErrorKey::RequestRefused),
        (Failure::Rebuild, ErrorKey::LocalUnfinished),
        (Failure::Spent, ErrorKey::LiveBudgetSpent),
        (Failure::Unreachable, ErrorKey::LocalNotAnswering),
        (Failure::Transport, ErrorKey::LocalUnfinished),
        (Failure::Withheld, ErrorKey::LocalUnfinished),
        (Failure::AuthRequired, ErrorKey::LocalRefused),
        (Failure::Refused { status: 500 }, ErrorKey::LocalRefused),
        (Failure::Provider, ErrorKey::LocalRefused),
        (Failure::Protocol, ErrorKey::LocalUnreadable),
        (Failure::Truncated, ErrorKey::LocalUnfinished),
        (Failure::Incomplete, ErrorKey::LocalIncomplete),
        (Failure::Backpressure, ErrorKey::LocalUnfinished),
        (Failure::Deadline, ErrorKey::LocalUnfinished),
        (Failure::Retired, ErrorKey::LocalMoved),
    ] {
        assert_eq!(
            failure.user_error(),
            UserError::new(key, Vec::new(), Vec::new()).expect("valid"),
            "{failure:?}"
        );
    }
}

/// A gate that revokes `fence` as the coordinator would on a replacement, then grants the ask
/// anyway, as a grant already on its way would arrive.
fn retiring(request: &RunRequest, fence: Fence) -> SendGate {
    let key = request.key;
    let asks = Asks::default();
    let (inputs_tx, mut inputs) = mpsc::unbounded_channel();
    let gate = SendGate::new(key, Arc::clone(&asks), inputs_tx.clone());
    tokio::spawn(async move {
        while let Some(input) = inputs.recv().await {
            if matches!(input, Input::SendReady { .. }) {
                fence.revoke();
                let (_, answer) = asks.lock().expect("asks").pop().expect("an ask");
                let lease = SendLease::new(LeaseId { key, send: 1 }, inputs_tx.clone());
                answer.send(Answer::Grant(lease)).ok();
            }
        }
    });
    gate
}

fn fenced(endpoint: LoopbackEndpoint, fence: &Fence) -> LocalEngine {
    LocalEngine::new(
        endpoint,
        ModelSlug::new(SLUG).expect("slug"),
        LocalModelId::new(MODEL).expect("id"),
        4_096,
        Thinking::Unsaid,
        Budget::default(),
        fence.clone(),
    )
}

/// A server replaced before its engine's round starts gets no connection, and the round ends
/// retired.
#[tokio::test]
async fn a_retired_server_is_never_connected_to() {
    let (listener, endpoint) = listener().await;
    let fence = Fence::default();
    fence.revoke();
    let request = request(vec![message(Role::User, "Hi")]);
    let gate = granting(&request);
    let events = played(&fenced(endpoint, &fence), request, gate, Duration::ZERO).await;
    assert_eq!(events, [failed(Failure::Retired)]);
    assert!(
        timeout(QUIET, listener.accept()).await.is_err(),
        "no connection"
    );
}

/// A grant that arrives after its server was replaced never connects. The narrower race, a
/// revocation between the connect and the write, rests on the shared fence's own tests.
#[tokio::test]
async fn a_grant_arriving_after_retirement_never_connects() {
    let (listener, endpoint) = listener().await;
    let fence = Fence::default();
    let request = request(vec![message(Role::User, "Hi")]);
    let gate = retiring(&request, fence.clone());
    let events = played(&fenced(endpoint, &fence), request, gate, Duration::ZERO).await;
    assert_eq!(events, [failed(Failure::Retired)]);
    assert!(
        timeout(QUIET, listener.accept()).await.is_err(),
        "no connection"
    );
}

/// A server replaced mid-stream has its connection closed, nothing more is read or delivered,
/// and nothing is sent anywhere again.
#[tokio::test]
async fn a_server_retired_mid_stream_is_closed_and_heard_no_more() {
    let (listener, endpoint) = listener().await;
    let (accepted_tx, accepted) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        read_request(&mut socket).await;
        let first = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n";
        socket
            .write_all(&[EVENTS.as_bytes(), first].concat())
            .await
            .expect("write");
        let mut rest = [0; 64];
        let closed = socket.read(&mut rest).await.unwrap_or(0);
        accepted_tx.send(listener).ok();
        closed
    });
    let fence = Fence::default();
    let request = request(vec![message(Role::User, "Hi")]);
    let gate = granting(&request);
    let (events_tx, mut events) = mpsc::channel(1);
    let round = tokio::spawn(fenced(endpoint, &fence).start(request, events_tx, gate));
    for expected in [TurnEvent::Began, TurnEvent::TextDelta("Hi".to_owned())] {
        assert_eq!(
            timeout(BOUND, events.recv()).await.expect("an event"),
            Some(expected)
        );
    }
    fence.revoke();
    let mut rest = Vec::new();
    while let Some(event) = timeout(BOUND, events.recv()).await.expect("an event") {
        rest.push(event);
    }
    assert_eq!(rest, [failed(Failure::Retired)]);
    timeout(BOUND, round).await.expect("ended").expect("round");
    assert_eq!(
        timeout(BOUND, server)
            .await
            .expect("closed")
            .expect("server"),
        0
    );
    let listener = accepted.await.expect("the listener");
    assert!(
        timeout(QUIET, listener.accept()).await.is_err(),
        "no new request"
    );
}

/// How long a round's sink and delivery take over each recording, read whole or one SSE event
/// per read, from the reader's pieces to a pump draining the round's channel, as the transport
/// drives them: the before-and-after workload for a change to them. Sockets and the model are
/// left out.
#[tokio::test(flavor = "current_thread")]
#[ignore = "a timing run for the reference machine, not a check: CARGO_PROFILE_DEV_OPT_LEVEL=3 \
            cargo test -p kumochi-brain --lib --locked -- --ignored --exact --nocapture \
            engines::local::tests::delivering_the_recorded_streams"]
async fn delivering_the_recorded_streams() {
    const ROUNDS: u32 = 2_000;
    const LLAMA_SERVER: &[u8] =
        include_bytes!("../../../fixtures/local/llama-server-b12774-text.sse");
    const OLLAMA: &[u8] =
        include_bytes!("../../../fixtures/local/ollama-0.40.19-thinking-text.sse");
    let rounds = usize::try_from(ROUNDS).expect("small");
    for (name, recorded) in [("llama-server", LLAMA_SERVER), ("ollama", OLLAMA)] {
        let mut events = Vec::new();
        let mut rest = recorded;
        while let Some(at) = rest.windows(2).position(|pair| pair == b"\n\n") {
            let (event, tail) = rest.split_at(at + 2);
            events.push(event);
            rest = tail;
        }
        events.extend((!rest.is_empty()).then_some(rest));
        for (split, reads) in [("whole", vec![recorded]), ("by event", events)] {
            let (mut bytes, mut sent) = (0, 0);
            let began = std::time::Instant::now();
            for _ in 0..ROUNDS {
                let (events_tx, mut events_rx) = mpsc::channel(16);
                let pump = tokio::spawn(async move {
                    let (mut bytes, mut sent) = (0, 0);
                    while let Some(event) = events_rx.recv().await {
                        if let TurnEvent::TextDelta(text) = &event {
                            bytes += text.len();
                        }
                        sent += 1;
                    }
                    (bytes, sent)
                });
                let deadline = tokio::time::Instant::now() + BOUND;
                let mut mapper = Mapper::new(&request(Vec::new()).request);
                let mut reader = crate::connections::chat::reader::Reader::default();
                for read in &reads {
                    let mut out = super::Pending {
                        mapper: &mut mapper,
                        events: &events_tx,
                    };
                    let mut emitted = false;
                    reader
                        .feed(read, &mut |piece| {
                            emitted = true;
                            out.piece(piece)
                        })
                        .expect("a recording reads");
                    if emitted {
                        crate::connections::local::taken_within(&mut out, BOUND, deadline)
                            .await
                            .expect("taken");
                    }
                }
                let end = reader.finish().expect("a recording ends");
                mapper.end(end).expect("an answer");
                deliver(&events_tx, &mut mapper, Finish::Completed, BOUND).await;
                drop(events_tx);
                let (round_bytes, round_sent) = pump.await.expect("pump");
                (bytes, sent) = (bytes + round_bytes, sent + round_sent);
            }
            let each = began.elapsed() / ROUNDS;
            println!(
                "{name}, {split}: {} ns per stream, {} reads, {} events, {} text bytes",
                each.as_nanos(),
                reads.len(),
                sent / rounds,
                bytes / rounds
            );
        }
    }
}
