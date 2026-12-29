//! The local catalog check against real sockets on 127.0.0.1:0, the only address a test may use.

use std::time::Duration;

use kumochi_protocol::constants::OLDEST_OLLAMA;
use kumochi_protocol::message::{LocalModelId, MAX_LOCAL_MODEL_BYTES};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};

use super::{
    CATALOG_DEADLINE, Entry, Listed, MAX_CATALOG_BYTES, MAX_LISTED, Offered, Thinking, listed,
    lists, offers, sized,
};
use crate::connections::local::Failure;
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::tests::read_request;
use crate::connections::model::budget::Budget;
use crate::connections::model::fence::Fence;

const LLAMA: &[u8] = include_bytes!("../../../../fixtures/local/llama-server-b12774-models.http");
const OLLAMA: &[u8] = include_bytes!("../../../../fixtures/local/ollama-0.40.19-models.http");
const LLAMA_VISION: &[u8] =
    include_bytes!("../../../../fixtures/local/llama-server-b12774-vision-models.http");
const OLLAMA_VISION: &[u8] =
    include_bytes!("../../../../fixtures/local/ollama-0.40.19-vision-models.http");
/// How long a test waits to be sure something didn't happen.
const QUIET: Duration = Duration::from_millis(200);
/// The most a test waits, so a regression fails rather than hangs.
const BOUND: Duration = Duration::from_secs(10);

async fn listener() -> (TcpListener, LoopbackEndpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    (
        listener,
        LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}")),
    )
}

/// One connection: reads the request, writes `response`, closes. Returns the request.
fn serve(listener: TcpListener, response: Vec<u8>) -> JoinHandle<Vec<u8>> {
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let request = read_request(&mut stream).await;
        stream.write_all(&response).await.expect("write");
        request
    })
}

async fn check(response: Vec<u8>) -> Result<Vec<String>, Failure> {
    listing(response)
        .await
        .map(|entries| entries.into_iter().map(|entry| entry.id).collect())
}

async fn listing(response: Vec<u8>) -> Result<Vec<Entry>, Failure> {
    let (listener, endpoint) = listener().await;
    let server = serve(listener, response);
    let ids = listed(
        endpoint,
        &Fence::default(),
        &Budget::default(),
        Instant::now() + CATALOG_DEADLINE,
    )
    .await;
    timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    ids
}

/// A 200 whose body is `json`, framed by its length.
fn ok(json: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
        json.len()
    )
    .into_bytes()
}

fn entries(ids: impl IntoIterator<Item = String>) -> String {
    let data: Vec<String> = ids
        .into_iter()
        .map(|id| format!("{{\"id\":\"{id}\",\"object\":\"model\"}}"))
        .collect();
    format!("{{\"object\":\"list\",\"data\":[{}]}}", data.join(","))
}

#[tokio::test]
async fn each_recorded_server_lists_its_exact_ids_from_the_exact_request() {
    let (listener, endpoint) = listener().await;
    let port = listener.local_addr().expect("address").port();
    let server = serve(listener, LLAMA.to_vec());
    let ids = listed(
        endpoint,
        &Fence::default(),
        &Budget::default(),
        Instant::now() + CATALOG_DEADLINE,
    )
    .await;
    assert_eq!(
        ids,
        Ok(vec![Entry {
            id: "local-model".to_owned(),
            vision: Listed::TextOnly,
            context: Some(256),
        }])
    );
    let request = timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    assert_eq!(
        String::from_utf8(request).expect("ascii"),
        format!(
            "GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\n\
             Accept-Encoding: identity\r\nConnection: close\r\n\r\n"
        )
    );
    assert_eq!(
        check(OLLAMA.to_vec()).await,
        Ok(vec![
            "local-model:latest".to_owned(),
            "openbmb/minicpm5-2b:q4_K_M".to_owned()
        ])
    );
}

fn not_text_only(id: &str, context: Option<u32>) -> Entry {
    Entry {
        id: id.to_owned(),
        vision: Listed::Unknown,
        context,
    }
}

/// The lists from each server with a vision model and its projector loaded. llama-server names
/// `["text","image","video"]`; Ollama names no modalities, so even its projector-less
/// `local-text` isn't declared text-only.
#[tokio::test]
async fn each_recorded_vision_server_lists_its_vision_model_as_not_text_only() {
    assert_eq!(
        listing(LLAMA_VISION.to_vec()).await,
        Ok(vec![Entry {
            vision: Listed::Yes,
            ..not_text_only("local-model", Some(16_384))
        }])
    );
    assert_eq!(
        listing(OLLAMA_VISION.to_vec()).await,
        Ok(vec![
            not_text_only("local-text:latest", None),
            not_text_only("local-model:latest", None)
        ])
    );
    assert_eq!(
        listed_as(LLAMA_VISION.to_vec(), "local-model").await,
        Ok(Listed::Yes)
    );
    assert_eq!(
        listed_as(OLLAMA_VISION.to_vec(), "local-model:latest").await,
        Ok(Listed::Unknown)
    );
}

#[tokio::test]
async fn missing_modalities_are_not_proof_of_screenshot_support() {
    for data in [
        r#"{"id":"m"}"#,
        r#"{"id":"m","architecture":{"input_modalities":null}}"#,
        r#"{"id":"m"},{"id":"other","architecture":{"input_modalities":["image"]}}"#,
        r#"{"id":"m","architecture":{"input_modalities":["image"]}},{"id":"m","architecture":{"input_modalities":["text"]}}"#,
    ] {
        let answer = ok(&format!(r#"{{"data":[{data}]}}"#));
        assert_ne!(listed_as(answer, "m").await.unwrap(), Listed::Yes, "{data}");
    }
}

/// Only the exact id counts: Ollama's `:latest` spelling isn't the bare name.
#[tokio::test]
async fn a_model_is_listed_only_by_its_exact_id() {
    for (model, expected) in [
        ("local-model:latest", Listed::Unknown),
        ("local-model", Listed::No),
        ("openbmb/minicpm5-2b", Listed::No),
    ] {
        let (listener, endpoint) = listener().await;
        let server = serve(listener, OLLAMA.to_vec());
        let by = Instant::now() + CATALOG_DEADLINE;
        let found = lists(
            endpoint,
            &Fence::default(),
            &Budget::default(),
            by,
            &id(model),
        )
        .await;
        assert_eq!(found, Ok((expected, None)), "{model}");
        timeout(BOUND, server)
            .await
            .expect("served")
            .expect("server");
    }
}

#[tokio::test]
async fn a_refusal_maps_by_status_and_an_unframed_one_is_unreadable() {
    for (status, failure) in [
        (401, Failure::AuthRequired),
        (403, Failure::AuthRequired),
        (404, Failure::Refused { status: 404 }),
        (500, Failure::Refused { status: 500 }),
        (302, Failure::Protocol),
        (201, Failure::Protocol),
    ] {
        // A listing that would be read under a 200, so only the status can refuse it.
        let listing = entries(["a".to_owned()]);
        let response = format!(
            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{listing}",
            listing.len()
        );
        assert_eq!(check(response.into_bytes()).await, Err(failure), "{status}");
    }
    assert_eq!(
        check(b"HTTP/1.1 401 Unauthorized\r\n\r\n".to_vec()).await,
        Err(Failure::Protocol)
    );
}

#[tokio::test]
async fn the_body_may_reach_its_cap_and_not_one_byte_past_it() {
    let padded = |total: usize| {
        let open = "{\"data\":[{\"id\":\"a\"}],\"pad\":\"";
        let close = "\"}";
        format!(
            "{open}{}{close}",
            "x".repeat(total - open.len() - close.len())
        )
    };
    assert_eq!(
        check(ok(&padded(MAX_CATALOG_BYTES))).await,
        Ok(vec!["a".to_owned()])
    );
    assert_eq!(
        check(ok(&padded(MAX_CATALOG_BYTES + 1))).await,
        Err(Failure::Protocol)
    );
    // Valid JSON one byte over, in chunks with no length, so only the cap can refuse it.
    let over = padded(MAX_CATALOG_BYTES + 1);
    let mut chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for chunk in over.as_bytes().chunks(64 * 1024) {
        chunked.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        chunked.extend_from_slice(chunk);
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    assert_eq!(check(chunked).await, Err(Failure::Protocol));
}

fn id(model: &str) -> LocalModelId {
    LocalModelId::new(model).expect("id")
}

async fn listed_as(response: Vec<u8>, model: &str) -> Result<Listed, Failure> {
    sized_as(response, model).await.map(|(listed, _)| listed)
}

async fn sized_as(response: Vec<u8>, model: &str) -> Result<(Listed, Option<u32>), Failure> {
    let (listener, endpoint) = listener().await;
    let server = serve(listener, response);
    let by = Instant::now() + CATALOG_DEADLINE;
    let found = lists(
        endpoint,
        &Fence::default(),
        &Budget::default(),
        by,
        &id(model),
    )
    .await;
    timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    found
}

/// A model's context is the size llama-server's `meta` gives its own entry, the smallest when it's
/// listed twice; one in any other shape gives none and refuses nothing.
#[tokio::test]
async fn a_model_is_sized_by_its_own_meta() {
    for (data, expected) in [
        (
            r#"{"id":"m","meta":{"n_ctx":8192,"n_ctx_train":131072}}"#,
            Some(8_192),
        ),
        (r#"{"meta":{"n_ctx":8192},"id":"m"}"#, Some(8_192)),
        (
            r#"{"id":"m","meta":{"n_ctx":8192}},{"id":"m","meta":{"n_ctx":4096}}"#,
            Some(4_096),
        ),
        (
            r#"{"id":"m","meta":{"n_ctx":4096}},{"id":"m"}"#,
            Some(4_096),
        ),
        (
            r#"{"id":"m","meta":{"n_ctx":9},"meta":{"n_ctx":7}}"#,
            Some(7),
        ),
        (r#"{"id":"x","meta":{"n_ctx":8192}},{"id":"m"}"#, None),
        (r#"{"id":"m"}"#, None),
        (r#"{"id":"m","meta":null}"#, None),
        (r#"{"id":"m","meta":{}}"#, None),
        (r#"{"id":"m","meta":{"n_ctx":null}}"#, None),
        (r#"{"id":"m","meta":{"n_ctx":-1}}"#, None),
        (r#"{"id":"m","meta":{"n_ctx":0}}"#, None),
        (r#"{"id":"m","meta":{"n_ctx":2048,"n_ctx":32768}}"#, None),
        (
            r#"{"id":"m","meta":{"n_ctx":0}},{"id":"m","meta":{"n_ctx":2048}}"#,
            Some(2_048),
        ),
        (r#"{"id":"m","meta":{"n_ctx":1.5}}"#, None),
        (r#"{"id":"m","meta":{"n_ctx":4294967296}}"#, None),
        (r#"{"id":"m","meta":{"n_ctx":"8192"}}"#, None),
        (r#"{"id":"m","meta":[8192]}"#, None),
    ] {
        let found = sized_as(ok(&format!(r#"{{"data":[{data}]}}"#)), "m").await;
        assert_eq!(found, Ok((Listed::Unknown, expected)), "{data}");
    }
}

/// A server that answers each of `answers` in turn, then checks that nothing more is asked; and the
/// requests it got.
async fn answering(answers: Vec<Vec<u8>>) -> (LoopbackEndpoint, JoinHandle<Vec<String>>) {
    answering_with(answers, None).await
}

/// As [`answering`], but it may then be asked to show a model, once, and gives `shown`.
async fn answering_with(
    answers: Vec<Vec<u8>>,
    shown: Option<Vec<u8>>,
) -> (LoopbackEndpoint, JoinHandle<Vec<String>>) {
    let (listener, endpoint) = listener().await;
    let server = tokio::spawn(async move {
        let mut asked = Vec::new();
        for answer in answers {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let request = read_request(&mut stream).await;
            stream.write_all(&answer).await.expect("write");
            asked.push(String::from_utf8(request).expect("utf-8"));
        }
        let mut more = timeout(QUIET, listener.accept()).await;
        if let (Some(shown), Ok(accepted)) = (shown, &mut more) {
            let (stream, _) = accepted.as_mut().expect("accept");
            let request = String::from_utf8(read_request(stream).await).expect("utf-8");
            assert!(request.starts_with("POST /api/show "), "{request}");
            stream.write_all(&shown).await.expect("write");
            asked.push(request);
            more = timeout(QUIET, listener.accept()).await;
        }
        assert!(more.is_err(), "nothing more is asked");
        asked
    });
    (endpoint, server)
}

/// Asks a server that answers each of `answers` in turn how large the context of `model` is, its list
/// having said `listed`; and the requests it got, without the question on thinking that ends each
/// check an Ollama passes.
async fn asked_for(
    model: &str,
    listed: Option<u32>,
    answers: Vec<Vec<u8>>,
) -> (Result<Option<u32>, Failure>, Vec<String>) {
    let (found, mut asked) = named_for(model, listed, answers, status(404)).await;
    if found.as_ref().is_ok_and(|(name, ..)| name != model) {
        let last = asked.pop().expect("a question");
        assert!(last.starts_with("POST /api/show "), "{last}");
    }
    (found.map(|(_, size, _)| size), asked)
}

/// As [`asked_for`], with the name the server is to be asked for the model by and what it's told of
/// thinking, once it has given `shown` for the model. Every request is kept.
async fn named_for(
    model: &str,
    listed: Option<u32>,
    answers: Vec<Vec<u8>>,
    shown: Vec<u8>,
) -> (
    Result<(String, Option<u32>, Thinking), Failure>,
    Vec<String>,
) {
    let (endpoint, server) = answering_with(answers, Some(shown)).await;
    let (fence, budget) = (Fence::default(), Budget::default());
    let found = sized(endpoint, &fence, &budget, &id(model), listed, false).await;
    let asked = timeout(BOUND, server).await.expect("served");
    let found = found.map(|(name, size, thinking, _)| (name.as_str().to_owned(), size, thinking));
    (found, asked.expect("server"))
}

fn status(status: u16) -> Vec<u8> {
    format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n").into_bytes()
}

/// `/api/tags` listing `model`, with `more` in its entry.
fn tags(model: &str, more: &str) -> Vec<u8> {
    ok(&format!(
        r#"{{"models":[{{"name":"{model}","model":"{model}","size":1{more}}}]}}"#
    ))
}

fn starts(asked: &[String]) -> Vec<&str> {
    let starts = asked.iter().filter_map(|asked| asked.split(" HTTP").next());
    starts.collect()
}

fn empty_ollama(version: &str) -> Vec<Vec<u8>> {
    vec![
        ok(r#"{"data":[]}"#),
        ok(r#"{"models":[]}"#),
        ok("Ollama is running"),
        ok(&format!(r#"{{"version":"{version}"}}"#)),
    ]
}

#[tokio::test]
async fn an_empty_ollama_04013_lists_null_data_but_an_empty_array_of_tags() {
    use kumochi_protocol::message::{OllamaCatalog, OllamaFile};

    let mut answers = empty_ollama("0.40.13");
    answers[0] = ok(r#"{"object":"list","data":null}"#);
    let (endpoint, server) = answering(answers).await;
    let (rows, catalog) = super::pull::discover(endpoint, &Fence::default())
        .await
        .unwrap();
    assert_eq!(rows, []);
    assert_eq!(
        catalog,
        Some(OllamaCatalog::Ready([OllamaFile::Missing; 2]))
    );
    timeout(BOUND, server).await.unwrap().unwrap();
}

#[tokio::test]
async fn ollama_progress_can_outlast_the_chat_wire_limit() {
    use kumochi_protocol::message::{OllamaModel, PullState};

    let (listener, endpoint) = listener().await;
    let peer = tokio::spawn(async move {
        let mut socket = pull_socket(listener).await;
        let line = include_str!("../../../../fixtures/local/synthetic-ollama-pull.ndjson")
            .lines()
            .nth(1)
            .unwrap();
        let block = format!("{line}\n").repeat(256);
        for _ in 0..=17 * 1024 * 1024 / block.len() {
            if socket.write_all(block.as_bytes()).await.is_err() {
                return;
            }
        }
        socket
            .write_all(b"{\"status\":\"success\"}\n")
            .await
            .unwrap();
    });
    let state = super::pull::download(
        endpoint,
        &Fence::default(),
        OllamaModel::Balanced,
        super::ModelTuning::default(),
        |_| {},
    )
    .await;
    assert_eq!(state, PullState::Finished);
    timeout(BOUND, peer).await.unwrap().unwrap();
}

async fn pull_socket(listener: TcpListener) -> tokio::net::TcpStream {
    for answer in empty_ollama("0.40.13") {
        let (mut socket, _) = listener.accept().await.unwrap();
        read_request(&mut socket).await;
        socket.write_all(&answer).await.unwrap();
    }
    let (mut socket, _) = listener.accept().await.unwrap();
    read_request(&mut socket).await;
    socket
        .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    socket
}

#[tokio::test]
async fn ollama_verification_may_be_silent_longer_than_the_idle_limit() {
    use kumochi_protocol::message::{OllamaModel, PullState};

    let (listener, endpoint) = listener().await;
    let peer = tokio::spawn(async move {
        let mut socket = pull_socket(listener).await;
        socket
            .write_all(b"{\"status\":\"verifying sha256 digest\"}\n")
            .await
            .unwrap();
        tokio::time::sleep(QUIET * 2).await;
        socket
            .write_all(b"{\"status\":\"success\"}\n")
            .await
            .unwrap();
    });
    let tuning = super::ModelTuning {
        idle: QUIET,
        ..super::ModelTuning::default()
    };
    let state = super::pull::download(
        endpoint,
        &Fence::default(),
        OllamaModel::Light,
        tuning,
        |_| {},
    )
    .await;
    assert_eq!(state, PullState::Finished);
    timeout(BOUND, peer).await.unwrap().unwrap();
}

#[tokio::test]
async fn ollama_stalling_after_progress_drops_the_socket_at_the_idle_deadline() {
    let (listener, endpoint) = listener().await;
    let peer = tokio::spawn(async move {
        let mut socket = pull_socket(listener).await;
        socket
            .write_all(b"{\"status\":\"pulling manifest\"}\n")
            .await
            .unwrap();
        socket.read(&mut [0]).await.unwrap_or(0)
    });
    let tuning = super::ModelTuning {
        idle: QUIET,
        ..super::ModelTuning::default()
    };
    let state = super::pull::download(
        endpoint,
        &Fence::default(),
        kumochi_protocol::message::OllamaModel::Light,
        tuning,
        |_| {},
    )
    .await;
    assert_eq!(state, kumochi_protocol::message::PullState::Interrupted);
    assert_eq!(timeout(BOUND, peer).await.unwrap().unwrap(), 0);
}

#[tokio::test]
async fn only_a_confirmed_current_ollama_is_asked_to_pull_an_absent_file() {
    use kumochi_protocol::message::{OllamaModel, PullState};

    let model = OllamaModel::Light;
    let mut wrong = empty_ollama("0.40.13");
    wrong.pop();
    wrong[2] = ok("different server");
    let mut malformed = empty_ollama("0.40.13");
    malformed.truncate(2);
    malformed[1] = ok(r#"{"models":null}"#);
    let mut positional = empty_ollama("0.40.13");
    positional[3] = ok(r#"["0.40.13"]"#);
    let mut present = empty_ollama("0.40.13");
    present[1] = tags(model.tag(), r#","remote_host":"somewhere""#);
    let mut fresh = empty_ollama("0.40.13");
    fresh.push(ok(include_str!(
        "../../../../fixtures/local/synthetic-ollama-pull.ndjson"
    )));
    for (answers, expected) in [
        (wrong, PullState::Failed),
        (malformed, PullState::Failed),
        (positional, PullState::Failed),
        (empty_ollama("unknown"), PullState::Failed),
        (empty_ollama("0.40.12"), PullState::Update),
        (present, PullState::Finished),
        (fresh, PullState::Finished),
    ] {
        let pulling = answers.len() == 5;
        let (endpoint, server) = answering(answers).await;
        let updates = std::cell::RefCell::new(Vec::new());
        let state = super::pull::download(
            endpoint,
            &Fence::default(),
            model,
            super::ModelTuning::default(),
            |state| updates.borrow_mut().push(state),
        )
        .await;
        assert_eq!(state, expected);
        let requests = timeout(BOUND, server).await.unwrap().unwrap();
        if pulling {
            assert_eq!(
                starts(&requests),
                [
                    "GET /v1/models",
                    "GET /api/tags",
                    "GET /",
                    "GET /api/version",
                    "POST /api/pull"
                ]
            );
            let (head, body) = requests[4].split_once("\r\n\r\n").unwrap();
            assert!(head.contains("Accept: application/x-ndjson"));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(body).unwrap(),
                serde_json::json!({"model":"lfm3-vl:2b-q4_K_M","stream":true})
            );
            let updates = updates.into_inner();
            assert!(updates.contains(&PullState::Downloading(1_478_623_840)));
            assert_eq!(updates.last(), Some(&PullState::Checking));
        } else {
            assert!(requests.iter().all(|r| r.starts_with("GET ")));
        }
    }
}

#[tokio::test]
async fn a_changed_digest_is_untried_but_only_a_remote_model_is_blocked() {
    use kumochi_protocol::message::{OllamaCatalog, OllamaFile, OllamaModel};

    let name = OllamaModel::Balanced.tag();
    for (extra, file, remote) in [
        (
            r#","digest":"6114515d63c17436a7c0417d82820ac65ad643e2806c5a3c89cb62846436ed0b""#,
            OllamaFile::Known,
            false,
        ),
        (r#","digest":"changed""#, OllamaFile::Untried, false),
        (r#","remote_model":"remote""#, OllamaFile::Untried, true),
    ] {
        let mut answers = empty_ollama("0.40.25");
        answers[0] = ok(&entries([name.to_owned()]));
        answers[1] = tags(name, extra);
        let (endpoint, server) = answering(answers).await;
        let (rows, files) = super::pull::discover(endpoint, &Fence::default())
            .await
            .unwrap();
        assert_eq!(
            files,
            Some(OllamaCatalog::Ready([OllamaFile::Missing, file]))
        );
        assert_eq!(rows[0].remote, remote);
        timeout(BOUND, server).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn a_server_without_ollama_must_still_confirm_the_exact_model_before_a_picture() {
    for (answer, vision) in [
        (LLAMA_VISION.to_vec(), true),
        (LLAMA.to_vec(), false),
        (ok(r#"{"data":[{"id":"local-model"}]}"#), false),
        (
            ok(r#"{"data":[{"id":"other","architecture":{"input_modalities":["image"]}}]}"#),
            false,
        ),
        (status(503), false),
    ] {
        let (endpoint, server) = answering(vec![status(404), status(404), answer]).await;
        let model = id("local-model");
        let found = sized(
            endpoint,
            &Fence::default(),
            &Budget::default(),
            &model,
            Some(8192),
            true,
        )
        .await;
        assert_eq!(found, Ok((model, Some(8192), Thinking::Unsaid, vision)));
        let asked = timeout(BOUND, server)
            .await
            .expect("served")
            .expect("server");
        assert_eq!(
            starts(&asked),
            ["GET /api/tags", "GET /api/ps", "GET /v1/models"]
        );
    }
}

#[tokio::test]
async fn a_vision_probe_can_expire_or_end_early_but_never_outlive_its_server() {
    for end in ["deadline", "closed", "removed"] {
        let (listener, endpoint) = listener().await;
        let fence = Fence::default();
        let stop = fence.clone();
        let server = tokio::spawn(async move {
            for answer in [tags("m", ""), ok(r#"{"models":[]}"#)] {
                let (mut stream, _) = listener.accept().await.unwrap();
                read_request(&mut stream).await;
                stream.write_all(&answer).await.unwrap();
            }
            let (mut stream, _) = listener.accept().await.unwrap();
            assert!(
                read_request(&mut stream)
                    .await
                    .starts_with(b"POST /api/show ")
            );
            match end {
                "deadline" => {
                    tokio::time::pause();
                    tokio::time::advance(CATALOG_DEADLINE).await;
                    tokio::time::resume();
                }
                "removed" => stop.revoke(),
                _ => return,
            }
            assert!(matches!(stream.read(&mut [0; 1]).await, Ok(0) | Err(_)));
        });
        let (budget, model) = (Budget::default(), id("m"));
        let checking = sized(endpoint, &fence, &budget, &model, Some(8192), true);
        let result = timeout(BOUND, checking)
            .await
            .expect("not the model load deadline");
        if end == "removed" {
            assert_eq!(result, Err(Failure::Retired));
        } else {
            assert_eq!(
                result,
                Ok((id("m:local"), Some(8192), Thinking::Unsaid, false)),
                "{end}"
            );
        }
        timeout(BOUND, server)
            .await
            .expect("connection closed")
            .expect("server");
    }
}

/// Ollama's `/api/ps` in its documented shape: the loaded model's own size, with nothing to load. A
/// loaded model with no size, or a server that isn't Ollama, gives what its list gave, if anything; a
/// server that fails or doesn't finish its answer is a failure.
#[tokio::test]
async fn ollama_says_what_a_loaded_models_context_is() {
    let documented = r#"{"models":[{"name":"m:latest","model":"m:latest","size":6591830464,"digest":"a2af6cc3eb7f","details":{"parent_model":"","format":"gguf","family":"gemma3","families":["gemma3"],"parameter_size":"4.3B","quantization_level":"Q4_K_M"},"expires_at":"2025-10-17T16:47:07.93355-07:00","size_vram":5333539264,"context_length":32768}]}"#;
    let twice = r#"{"models":[{"model":"m:latest","context_length":0},{"model":"m:latest","context_length":7}]}"#;
    for (answer, listed, expected) in [
        (ok(documented), None, Ok(Some(32_768))),
        (ok(documented), Some(9), Ok(Some(9))),
        (ok(r#"{"models":[{"model":"m:latest"}]}"#), None, Ok(None)),
        (ok(twice), None, Ok(Some(7))),
        (ok(r#"{"models":{}}"#), None, Ok(None)),
        (ok(r#"{"data":[]}"#), Some(9), Ok(Some(9))),
        (ok(""), None, Ok(None)),
        (status(404), None, Ok(None)),
        (status(404), Some(9), Ok(Some(9))),
        (status(500), None, Err(Failure::Refused { status: 500 })),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{".to_vec(),
            None,
            Err(Failure::Truncated),
        ),
    ] {
        let case = String::from_utf8_lossy(&answer).into_owned();
        let (found, asked) =
            asked_for("m:latest", listed, vec![tags("m:latest", ""), answer]).await;
        assert_eq!(found, expected, "{case}");
        assert_eq!(starts(&asked), ["GET /api/tags", "GET /api/ps"]);
        assert!(asked[1].contains("\r\nHost: 127.0.0.1:"));
    }
}

/// A model that runs on Ollama's servers is refused with nothing posted, loaded here or not and
/// whatever its list gave: one `/api/tags` says so of, under any name, and one Ollama passes on by its
/// name. A name like that means nothing on a server that isn't Ollama.
#[tokio::test]
async fn a_model_on_ollamas_servers_is_refused_with_nothing_posted() {
    const PS: &str = r#"{"models":[]}"#;
    let host = r#","remote_host":"https://ollama.com:443""#;
    let upstream = r#","remote_model":"big:120b""#;
    for (model, more, listed) in [
        ("m", host, None),
        ("m", upstream, None),
        ("m", host, Some(32_768)),
    ] {
        let (found, asked) = asked_for(model, listed, vec![tags(model, more)]).await;
        assert_eq!(found, Err(Failure::Remote), "{more}");
        assert_eq!(starts(&asked), ["GET /api/tags"]);
    }
    let both = format!(r#"{{"models":[{{"model":"m"{host}}},{{"model":"m"}}]}}"#);
    let (found, _) = asked_for("m", None, vec![ok(&both)]).await;
    assert_eq!(found, Err(Failure::Remote));
    for model in ["big:cloud", "big:120b-cloud", "big:120b-CLOUD"] {
        let (found, asked) = asked_for(model, None, vec![tags(model, ""), ok(PS)]).await;
        assert_eq!(found, Err(Failure::Remote), "{model}");
        assert_eq!(starts(&asked), ["GET /api/tags", "GET /api/ps"]);
        let (found, _) = asked_for(model, Some(9), vec![status(404), status(404)]).await;
        assert_eq!(found, Ok(Some(9)), "{model}");
    }
}

/// A server that answers either of Ollama's paths is asked for the model by a name Ollama runs only on
/// this computer, sized or not, and told not to think; any other is asked by the model's own id and
/// told nothing. One that lists its models but doesn't answer `/api/ps` is still Ollama: what it
/// doesn't list, or passes on by name, is refused.
#[tokio::test]
async fn ollama_is_asked_for_a_model_as_a_local_one() {
    use Thinking::{Off, Unsaid};

    let ps = || ok(r#"{"models":[{"model":"m:8b","context_length":7}]}"#);
    let unread = || ok("{}");
    for (model, listed, answers, expected) in [
        (
            "m:8b",
            None,
            [tags("m:8b", ""), ps()],
            Ok(("m:8b:local", Some(7), Off)),
        ),
        (
            "m:8b",
            Some(9),
            [tags("m:8b", ""), ps()],
            Ok(("m:8b:local", Some(9), Off)),
        ),
        (
            "m:8b",
            None,
            [tags("m:8b", ""), unread()],
            Ok(("m:8b:local", None, Off)),
        ),
        (
            "m:8b",
            Some(9),
            [tags("m:8b", ""), status(404)],
            Ok(("m:8b:local", Some(9), Off)),
        ),
        (
            "m:8b",
            Some(9),
            [status(404), status(404)],
            Ok(("m:8b", Some(9), Unsaid)),
        ),
        (
            "m:8b",
            None,
            [unread(), unread()],
            Ok(("m:8b", None, Unsaid)),
        ),
        (
            "m:8b",
            Some(9),
            [tags("x:8b", ""), status(404)],
            Err(Failure::Unlisted),
        ),
        (
            "m:cloud",
            Some(9),
            [tags("m:cloud", ""), unread()],
            Err(Failure::Remote),
        ),
    ] {
        let (found, _) = named_for(model, listed, answers.to_vec(), can([false, true])).await;
        let expected =
            expected.map(|(name, size, thinking): (&str, _, _)| (name.to_owned(), size, thinking));
        assert_eq!(found, expected, "{model} {listed:?}");
    }
    let long = "m".repeat(MAX_LOCAL_MODEL_BYTES);
    let answers = vec![tags(&long, ""), unread()];
    let (found, _) = named_for(&long, Some(9), answers, status(404)).await;
    assert_eq!(found, Err(Failure::Request));
}

/// `/api/show` for a model that can answer with its thinking at any of `values`.
fn can(values: impl serde::Serialize) -> Vec<u8> {
    let thinking = serde_json::json!({ "values": values, "default": true });
    ok(&serde_json::json!({ "capabilities": ["thinking"], "thinking": thinking }).to_string())
}

/// Ollama is told that a model isn't to think only when it says that the model can answer without. One
/// that can't may put its thoughts in the answer when told, and an older Ollama says nothing of either,
/// so both are told nothing. No answer to that question fails the run, except none at all.
#[tokio::test]
async fn only_a_model_that_can_answer_without_thinking_is_told_not_to() {
    use Thinking::{Off, Unsaid};

    let levels = serde_json::json!([false, "low", "high"]);
    for (shown, expected) in [
        (can([false, true]), Ok(Off)),
        (can([false]), Ok(Off)),
        (can(levels), Ok(Off)),
        (can([true]), Ok(Unsaid)),
        (can(["low", "high"]), Ok(Unsaid)),
        (can(["false"]), Ok(Unsaid)),
        (can([(); 0]), Ok(Unsaid)),
        (can(false), Ok(Unsaid)),
        (ok(r#"{"capabilities":["thinking"]}"#), Ok(Unsaid)),
        (ok(r#"{"thinking":null}"#), Ok(Unsaid)),
        (ok("{"), Ok(Unsaid)),
        (status(401), Ok(Unsaid)),
        (status(403), Ok(Unsaid)),
        (status(404), Ok(Unsaid)),
        (status(500), Ok(Unsaid)),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{".to_vec(),
            Err(Failure::Truncated),
        ),
    ] {
        let case = String::from_utf8_lossy(&shown).into_owned();
        let answers = vec![tags("m:8b", ""), ok(r#"{"models":[]}"#)];
        let (found, asked) = named_for("m:8b", Some(9), answers, shown).await;
        let expected = expected.map(|thinking| ("m:8b:local".to_owned(), Some(9), thinking));
        assert_eq!(found, expected, "{case}");
        let (_, body) = asked[2].split_once("\r\n\r\n").expect("a body");
        assert_eq!(body, r#"{"model":"m:8b:local"}"#);
    }
}

/// On a server that answers `/api/ps`, a model is loaded or used only once `/api/tags` has listed it.
/// Empty remote fields say it runs here, and so does a name with `cloud` anywhere but in its tag.
#[tokio::test]
async fn ollama_has_to_list_a_model_as_its_own() {
    let running = |model| {
        ok(&format!(
            r#"{{"models":[{{"model":"{model}","context_length":7}}]}}"#
        ))
    };
    for (listing, expected) in [
        (status(404), Err(Failure::Protocol)),
        (ok("{}"), Err(Failure::Protocol)),
        (tags("m:latest", ""), Err(Failure::Unlisted)),
        (ok(r#"{"models":[]}"#), Err(Failure::Unlisted)),
        (
            tags("m", r#","remote_host":"","remote_model":null"#),
            Ok(Some(7)),
        ),
    ] {
        let case = String::from_utf8_lossy(&listing).into_owned();
        let (found, asked) = asked_for("m", None, vec![listing, running("m")]).await;
        assert_eq!(found, expected, "{case}");
        assert_eq!(starts(&asked), ["GET /api/tags", "GET /api/ps"]);
    }
    let (found, _) = asked_for("m", None, vec![status(500)]).await;
    assert_eq!(found, Err(Failure::Refused { status: 500 }));
    for model in ["my-cloud", "cloud:7b", "host:1/x-cloud"] {
        let (found, _) = asked_for(model, None, vec![tags(model, ""), running(model)]).await;
        assert_eq!(found, Ok(Some(7)), "{model}");
    }
}

/// A model Ollama hasn't loaded is loaded by an empty chat, which holds nothing but its id, and then
/// asked about again. One the server won't load is a failure; an answer to the load that can't be
/// read, or a size still missing after it, isn't.
#[tokio::test]
async fn a_model_that_isnt_loaded_is_loaded_and_then_sized() {
    const LOADED: &str = r#"{"model":"m","message":{"role":"assistant","content":""},"done_reason":"load","done":true}"#;
    const OTHER: &str = r#"{"models":[{"model":"m:latest","context_length":7}]}"#;
    const SIZED: &str = r#"{"models":[{"model":"m","context_length":32768}]}"#;
    let whole = [
        "GET /api/tags",
        "GET /api/ps",
        "POST /api/chat",
        "GET /api/ps",
    ];
    for (load, after, expected) in [
        (ok(LOADED), Some(SIZED), Ok(Some(32_768))),
        (ok(LOADED), Some(OTHER), Ok(None)),
        (ok("{}\n{}"), Some(SIZED), Ok(Some(32_768))),
        (status(500), None, Err(Failure::Refused { status: 500 })),
    ] {
        let answers = [
            Some(tags("m", "")),
            Some(ok(OTHER)),
            Some(load),
            after.map(ok),
        ];
        let (found, asked) = asked_for("m", None, answers.into_iter().flatten().collect()).await;
        assert_eq!(found, expected);
        assert_eq!(starts(&asked), whole[..3 + usize::from(after.is_some())]);
        let (_, body) = asked[2].split_once("\r\n\r\n").expect("a body");
        let body: serde_json::Value = serde_json::from_str(body).expect("json");
        assert_eq!(
            body,
            serde_json::json!({ "model": "m:local", "messages": [] })
        );
    }
}

/// Only the saved model's own modalities, when given and naming no `image` exactly, list it as
/// text alone; none or null say nothing, and any of its entries that does lists it so, in either
/// order. `llama-server`'s
/// recording lists its model as text alone.
#[tokio::test]
async fn modalities_without_image_list_a_model_as_text_only() {
    assert_eq!(
        listed_as(LLAMA.to_vec(), "local-model").await,
        Ok(Listed::TextOnly)
    );
    let text = r#""architecture":{"input_modalities":["text"]}"#;
    for (data, expected) in [
        (r#"{"id":"m"}"#.to_owned(), Listed::Unknown),
        (
            r#"{"id":"m","architecture":null}"#.to_owned(),
            Listed::Unknown,
        ),
        (
            r#"{"id":"m","architecture":{}}"#.to_owned(),
            Listed::Unknown,
        ),
        (
            r#"{"id":"m","architecture":{"input_modalities":null}}"#.to_owned(),
            Listed::Unknown,
        ),
        (
            r#"{"architecture":{"input_modalities":["text","image"]},"id":"m"}"#.to_owned(),
            Listed::Yes,
        ),
        (
            format!(r#"{{"id":"x",{text}}},{{"id":"m"}}"#),
            Listed::Unknown,
        ),
        (format!(r#"{{"id":"m",{text}}}"#), Listed::TextOnly),
        (
            format!(r#"{{"id":"m",{text}}},{{"id":"m"}}"#),
            Listed::TextOnly,
        ),
        (
            format!(r#"{{"id":"m"}},{{"id":"m",{text}}}"#),
            Listed::TextOnly,
        ),
        (
            r#"{"id":"m","architecture":{"input_modalities":[]}}"#.to_owned(),
            Listed::TextOnly,
        ),
        (
            r#"{"id":"m","architecture":{"input_modalities":["IMAGE","images"]}}"#.to_owned(),
            Listed::TextOnly,
        ),
        (format!(r#"{{"id":"x",{text}}}"#), Listed::No),
    ] {
        let found = listed_as(ok(&format!(r#"{{"data":[{data}]}}"#)), "m").await;
        assert_eq!(found, Ok(expected), "{data}");
    }
}

/// An `architecture` in any shape but the documented one can only narrow: on the saved model's
/// own entry, whichever order its members come in and beside another entry for it, the model reads
/// text alone; on another model's entry, before or after the saved one, it changes nothing.
#[tokio::test]
async fn modalities_that_break_their_shape_narrow_only_their_own_model() {
    for architecture in [
        r#""architecture":{"input_modalities":["image"],"input_modalities":["image"]}"#,
        r#""architecture":{"input_modalities":["image"]},"architecture":{"input_modalities":["image"]}"#,
        r#""architecture":["image"]"#,
        r#""architecture":"image""#,
        r#""architecture":7"#,
        r#""architecture":true"#,
        r#""architecture":{"input_modalities":"image"}"#,
        r#""architecture":{"input_modalities":7}"#,
        r#""architecture":{"input_modalities":{}}"#,
        r#""architecture":{"input_modalities":{"image":true}}"#,
        r#""architecture":{"input_modalities":[7]}"#,
        r#""architecture":{"input_modalities":["text",null]}"#,
        r#""architecture":{"input_modalities":["image",null]}"#,
        r#""architecture":{"input_modalities":[["image"]]}"#,
        r#""architecture":{"input_modalities":[""]}"#,
    ] {
        for (data, expected) in [
            (format!(r#"{{"id":"m",{architecture}}}"#), Listed::TextOnly),
            (format!(r#"{{{architecture},"id":"m"}}"#), Listed::TextOnly),
            (
                format!(r#"{{"id":"x",{architecture}}},{{"id":"m"}}"#),
                Listed::Unknown,
            ),
            (
                format!(r#"{{"id":"m"}},{{"id":"x",{architecture}}}"#),
                Listed::Unknown,
            ),
            (
                format!(r#"{{"id":"m",{architecture}}},{{"id":"m"}}"#),
                Listed::TextOnly,
            ),
            (
                format!(r#"{{"id":"m"}},{{"id":"m",{architecture}}}"#),
                Listed::TextOnly,
            ),
        ] {
            let found = listed_as(ok(&format!(r#"{{"data":[{data}]}}"#)), "m").await;
            assert_eq!(found, Ok(expected), "{data}");
        }
    }
}

#[tokio::test]
async fn the_list_may_hold_its_cap_of_entries_counted_before_any_is_skipped() {
    let ids = |count: usize| (0..count).map(|n| format!("m{n}"));
    assert_eq!(
        check(ok(&entries(ids(MAX_LISTED)))).await,
        Ok(ids(MAX_LISTED).collect())
    );
    assert_eq!(
        check(ok(&entries(ids(MAX_LISTED + 1)))).await,
        Err(Failure::Protocol)
    );
    let skipped = std::iter::repeat_n(String::new(), MAX_LISTED + 1);
    assert_eq!(check(ok(&entries(skipped))).await, Err(Failure::Protocol));
    let repeated = std::iter::repeat_n("same".to_owned(), MAX_LISTED + 1);
    assert_eq!(check(ok(&entries(repeated))).await, Err(Failure::Protocol));
}

/// An Ollama too old to answer is never taken as one that can. A version that can't be compared, or a
/// server that gives none, is no reason to refuse it. Nor is an old one from a server that only
/// imitates Ollama, however closely, unless it fails on the name a run would use. One whose list
/// gives a size isn't asked.
#[tokio::test]
async fn an_ollama_too_old_to_answer_is_refused() {
    let about = |version: &str| ok(&format!(r#"{{"version":"{version}"}}"#));
    let entry = |id: &str| ok(&format!(r#"{{"data":[{{"id":"{id}"}}]}}"#));
    let yes = Ok((Listed::Unknown, None));
    for old in ["0.17.7", "0.9.99", "0.17.8-rc1"] {
        for greeting in [ok("<html>Another server</html>"), status(404)] {
            let (found, asked) = listed_by(vec![entry("m"), about(old), greeting]).await;
            assert_eq!(found, yes, "{old}");
            assert_eq!(
                starts(&asked),
                ["GET /v1/models", "GET /api/version", "GET /"]
            );
        }
        for (shown, expected) in [
            (status(500), Err(Failure::OldOllama)),
            (status(404), yes),
            (status(405), yes),
            (status(429), yes),
            (status(503), yes),
            (ok(r#"{"details":{}}"#), yes),
            (ok("shown"), yes),
        ] {
            let said = String::from_utf8_lossy(&shown).into_owned();
            let greeting = ok("Ollama is running");
            let answers = vec![entry("m"), about(old), greeting, shown];
            let (found, asked) = listed_by(answers).await;
            assert_eq!(found, expected, "{old}, {said}");
            assert_eq!(
                starts(&asked),
                [
                    "GET /v1/models",
                    "GET /api/version",
                    "GET /",
                    "POST /api/show"
                ]
            );
            assert!(asked[3].ends_with(r#"{"model":"m:local"}"#), "{}", asked[3]);
        }
    }
    let compared = [OLDEST_OLLAMA, "0.18.0-rc0", "0.40.19", "1.0.0"].map(about);
    let unknown = ["0.0.0", "0.17", "0.1.2.3", "dev", ""].map(about);
    let unread = [
        ok(r#"{"version":17}"#),
        ok("{}"),
        status(404),
        status(500),
        b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"ver".to_vec(),
    ];
    for answer in compared.into_iter().chain(unknown).chain(unread) {
        let said = String::from_utf8_lossy(&answer).into_owned();
        let (found, asked) = listed_by(vec![entry("m"), answer]).await;
        assert_eq!(found, yes, "{said}");
        assert_eq!(starts(&asked), ["GET /v1/models", "GET /api/version"]);
    }
    let sized = ok(r#"{"data":[{"id":"m","meta":{"n_ctx":8192}}]}"#);
    let (found, asked) = listed_by(vec![sized]).await;
    assert_eq!(found, Ok((Listed::Unknown, Some(8_192))));
    assert_eq!(starts(&asked), ["GET /v1/models"]);
    let (found, asked) = listed_by(vec![entry("other")]).await;
    assert_eq!(found, Ok((Listed::No, None)));
    assert_eq!(starts(&asked), ["GET /v1/models"]);
}

/// A server removed while its version is asked ends the check, rather than passing as new enough.
#[tokio::test]
async fn a_server_removed_while_its_version_is_asked_is_retired() {
    let (listener, endpoint) = listener().await;
    let (fence, budget) = (Fence::default(), Budget::default());
    let removing = async {
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        let list = ok(r#"{"data":[{"id":"m"}]}"#);
        stream.write_all(&list).await.expect("write");
        let (mut stream, _) = listener.accept().await.expect("accept");
        let asked = read_request(&mut stream).await;
        assert!(asked.starts_with(b"GET /api/version "));
        fence.revoke();
    };
    let model = id("m");
    let by = Instant::now() + CATALOG_DEADLINE;
    let (found, ()) = tokio::join!(lists(endpoint, &fence, &budget, by, &model), removing);
    assert_eq!(found, Err(Failure::Retired));
}

/// What a server that answers each of `answers` in turn lists for `m`, and the requests it got.
async fn listed_by(answers: Vec<Vec<u8>>) -> (Result<(Listed, Option<u32>), Failure>, Vec<String>) {
    let (endpoint, server) = answering(answers).await;
    let (fence, budget) = (Fence::default(), Budget::default());
    let by = Instant::now() + CATALOG_DEADLINE;
    let found = lists(endpoint, &fence, &budget, by, &id("m")).await;
    let asked = timeout(BOUND, server).await.expect("served");
    (found, asked.expect("server"))
}

/// What a server that answers each of `answers` in turn offers, and the requests it got.
async fn offered_by(answers: Vec<Vec<u8>>) -> (Result<Vec<Offered>, Failure>, Vec<String>) {
    let (endpoint, server) = answering(answers).await;
    let (fence, budget) = (Fence::default(), Budget::default());
    let offered = offers(endpoint, &fence, &budget, CATALOG_DEADLINE).await;
    let asked = timeout(BOUND, server).await.expect("served");
    (offered, asked.expect("server"))
}

#[derive(Clone, Copy)]
enum Runs {
    Here,
    HereTextOnly,
    Away,
}

fn offer(model: &str, runs: Runs) -> Offered {
    Offered {
        model: id(model),
        text_only: matches!(runs, Runs::HereTextOnly),
        remote: matches!(runs, Runs::Away),
    }
}

/// Ollama's own list says which models it passes on, by any entry of an exact name. A name alone says
/// so only there: `llama-server`, which doesn't know that list, can call a model anything.
#[tokio::test]
async fn a_server_offers_its_models_and_says_which_run_elsewhere() {
    let listing = ok(
        r#"{"data":[{"id":"qwen3:8b"},{"id":"kimi-k3:cloud"},{"id":"mine"},{"id":"a\u0007b"},
        {"id":"qwen3:8b-x"},{"id":"t","architecture":{"input_modalities":["text"]}}]}"#,
    );
    let tags = ok(
        r#"{"models":[{"model":"qwen3:8b","remote_host":""},{"model":"mine"},
        {"model":"mine","remote_host":"https://ollama.com"},{"model":"qwen3:8b-x","remote_model":"y"}]}"#,
    );
    let (found, asked) = offered_by(vec![listing.clone(), tags]).await;
    assert_eq!(
        found,
        Ok(vec![
            offer("qwen3:8b", Runs::Here),
            offer("kimi-k3:cloud", Runs::Away),
            offer("mine", Runs::Away),
            offer("qwen3:8b-x", Runs::Away),
            offer("t", Runs::HereTextOnly),
        ])
    );
    assert_eq!(starts(&asked), ["GET /v1/models", "GET /api/tags"]);
    let (found, _) = offered_by(vec![listing, status(404)]).await;
    assert_eq!(
        found,
        Ok(vec![
            offer("qwen3:8b", Runs::Here),
            offer("kimi-k3:cloud", Runs::Here),
            offer("mine", Runs::Here),
            offer("qwen3:8b-x", Runs::Here),
            offer("t", Runs::HereTextOnly),
        ])
    );
}

/// A list that can't be told local from remote isn't offered, and one that wasn't read asks no more.
#[tokio::test]
async fn nothing_is_offered_from_a_server_that_fails() {
    let listing = ok(r#"{"data":[{"id":"m"}]}"#);
    let (found, _) = offered_by(vec![listing, status(500)]).await;
    assert_eq!(found, Err(Failure::Refused { status: 500 }));
    let (found, asked) = offered_by(vec![status(404)]).await;
    assert_eq!(found, Err(Failure::Refused { status: 404 }));
    assert_eq!(starts(&asked), ["GET /v1/models"]);
}

/// Both lists share one deadline, so a slow first one leaves the second less.
#[tokio::test]
async fn a_server_silent_about_its_tags_ends_the_offer_at_the_deadline() {
    let (listener, endpoint) = listener().await;
    let deadline = Duration::from_millis(800);
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        tokio::time::sleep(deadline / 2).await;
        let listing = ok(r#"{"data":[{"id":"m"}]}"#);
        stream.write_all(&listing).await.expect("write");
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        stream.read(&mut [0; 8]).await.unwrap_or(0)
    });
    let started = tokio::time::Instant::now();
    let (fence, budget) = (Fence::default(), Budget::default());
    let found = offers(endpoint, &fence, &budget, deadline).await;
    assert_eq!(found, Err(Failure::Deadline));
    assert!(started.elapsed() < deadline + QUIET, "one deadline");
    let left = timeout(BOUND, server).await.expect("closed");
    assert_eq!(left.expect("server"), 0);
}

#[tokio::test]
async fn ids_are_kept_once_and_an_empty_or_oversized_one_is_skipped() {
    let longest = "l".repeat(MAX_LOCAL_MODEL_BYTES);
    let over = "o".repeat(MAX_LOCAL_MODEL_BYTES + 1);
    let listing = entries(["b", "", "a", "b", over.as_str(), longest.as_str()].map(str::to_owned));
    assert_eq!(
        check(ok(&listing)).await,
        Ok(vec!["b".to_owned(), "a".to_owned(), longest])
    );
    assert_eq!(check(ok("{\"data\":[]}")).await, Ok(Vec::new()));
}

#[tokio::test]
async fn a_list_that_is_not_one_is_unreadable() {
    for json in [
        "{\"object\":\"list\"}",
        "{\"data\":[{\"id\":7}]}",
        "{\"data\":[{\"object\":\"model\"}]}",
        "{\"data\":{\"id\":\"a\"}}",
        "{\"data\":[[\"local-model\"]]}",
        "[[{\"id\":\"local-model\"}]]",
        "{\"data\":[{\"id\":\"a\",\"id\":\"b\"}]}",
        "{\"data\":[],\"data\":[{\"id\":\"a\"}]}",
        "[]",
        "",
    ] {
        assert_eq!(check(ok(json)).await, Err(Failure::Protocol), "{json}");
    }
    let closed = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"data\":[{\"id\":\"a\"".to_vec();
    assert_eq!(check(closed).await, Err(Failure::Protocol));
    let short = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"data\":[]}".to_vec();
    assert_eq!(check(short).await, Err(Failure::Truncated));
}

/// A server that takes the request and never answers ends the check at its deadline.
#[tokio::test]
async fn a_silent_server_ends_the_check_at_its_deadline() {
    let (listener, endpoint) = listener().await;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        let mut rest = [0; 8];
        stream.read(&mut rest).await.unwrap_or(0)
    });
    let deadline = Duration::from_millis(300);
    let started = Instant::now();
    let ids = listed(
        endpoint,
        &Fence::default(),
        &Budget::default(),
        started + deadline,
    )
    .await;
    assert_eq!(ids, Err(Failure::Deadline));
    assert!(
        started.elapsed() < deadline + QUIET,
        "ended at the deadline"
    );
    assert_eq!(
        timeout(BOUND, server)
            .await
            .expect("closed")
            .expect("server"),
        0
    );
}

#[tokio::test]
async fn a_spent_budget_or_a_retired_server_checks_nothing() {
    for (fence, budget, failure) in [
        (Fence::default(), Budget::limited(Some(0)), Failure::Spent),
        (
            {
                let fence = Fence::default();
                fence.revoke();
                fence
            },
            Budget::default(),
            Failure::Retired,
        ),
    ] {
        let (listener, endpoint) = listener().await;
        assert_eq!(
            listed(endpoint, &fence, &budget, Instant::now() + CATALOG_DEADLINE).await,
            Err(failure)
        );
        assert!(
            timeout(QUIET, listener.accept()).await.is_err(),
            "{failure:?}: no connection"
        );
    }
}

/// A server replaced while its list arrives is closed and heard no more.
#[tokio::test]
async fn a_server_retired_mid_list_is_closed() {
    let (listener, endpoint) = listener().await;
    let (wrote_tx, wrote) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n{\"data\":[")
            .await
            .expect("write");
        wrote_tx.send(()).ok();
        let mut rest = [0; 8];
        stream.read(&mut rest).await.unwrap_or(0)
    });
    let fence = Fence::default();
    let check = tokio::spawn({
        let fence = fence.clone();
        async move {
            listed(
                endpoint,
                &fence,
                &Budget::default(),
                Instant::now() + CATALOG_DEADLINE,
            )
            .await
        }
    });
    timeout(BOUND, wrote).await.expect("wrote").expect("server");
    fence.revoke();
    assert_eq!(
        timeout(BOUND, check).await.expect("ended").expect("check"),
        Err(Failure::Retired)
    );
    assert_eq!(
        timeout(BOUND, server)
            .await
            .expect("closed")
            .expect("server"),
        0
    );
}

/// A listed id can be a path, so an entry prints only its length.
#[test]
fn a_listed_model_prints_no_id() {
    let entry = not_text_only("/home/Zebra-7731/m.gguf", None);
    assert_eq!(
        format!("{entry:?}"),
        "Entry { id: 23, vision: Unknown, context: None }"
    );
}
