//! The local server's check, driven through the brain against real sockets on 127.0.0.1:0.

use std::time::Duration;

use kumochi_protocol::message::{
    Action, ConnectionKind, ErrorKey, LocalModelId, ModelInfo, ModelName, ModelSlug, UserError,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

use super::{Brain, SavedServer};
use crate::connections::local::Failure;
use crate::connections::local::catalog::Listed;
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::context::ConnectionTag;
use crate::coordinator::{Availability, Ready};
use crate::runtime::account::Event;
use crate::test_support::{self, Scratch};

const LLAMA: &[u8] = include_bytes!("../../../fixtures/local/llama-server-b12774-models.http");
const LLAMA_VISION: &[u8] =
    include_bytes!("../../../fixtures/local/llama-server-b12774-vision-models.http");
/// How long a test waits to be sure something didn't happen.
const QUIET: Duration = Duration::from_millis(200);
/// The most a test waits, so a regression fails rather than hangs.
const BOUND: Duration = Duration::from_secs(10);

async fn bound() -> (TcpListener, LoopbackEndpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    (
        listener,
        LoopbackEndpoint::for_tests(&format!("127.0.0.1:{port}")),
    )
}

/// A port of the test's own that accepts each connection and closes it unanswered.
async fn refusing() -> LoopbackEndpoint {
    let (listener, endpoint) = bound().await;
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    endpoint
}

/// Answers each of `times` connections with the recorded llama-server list, then closes every
/// later one unanswered.
fn serve(listener: TcpListener, times: usize) {
    serve_list(listener, LLAMA, times);
}

fn serve_list(listener: TcpListener, list: &'static [u8], times: usize) {
    tokio::spawn(async move {
        for _ in 0..times {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut request = Vec::new();
            let mut chunk = [0; 512];
            while !request.ends_with(b"\r\n\r\n") {
                let read = stream.read(&mut chunk).await.expect("read");
                assert_ne!(read, 0, "the request ended early");
                request.extend_from_slice(&chunk[..read]);
            }
            stream.write_all(list).await.expect("write");
        }
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
}

fn id(model: &str) -> LocalModelId {
    LocalModelId::new(model).expect("id")
}

/// What a choice names the server under `tag` by, for a one-digit tag.
fn slug(tag: u64) -> ModelSlug {
    ModelSlug::new(&format!("local-000000000000000{tag}")).expect("slug")
}

fn saved(endpoint: LoopbackEndpoint, model: &str, tag: u64) -> SavedServer {
    SavedServer {
        endpoint,
        model: id(model),
        tag: ConnectionTag(tag),
        pictures: false,
    }
}

fn now(brain: &Brain) -> Availability {
    brain
        .coordinator
        .availability_of(ConnectionKind::LocalChat)
        .clone()
}

fn ready(tag: u64) -> Availability {
    Availability::Ready(Ready {
        connection: ConnectionTag(tag),
        models: vec![ModelInfo {
            slug: slug(tag),
            display_name: ModelName::new("local-model").expect("name"),
            supported_efforts: None,
        }],
        images: Vec::new(),
        trusted_draw: false,
    })
}

fn unlisted() -> Availability {
    Availability::Unavailable(
        UserError::new(
            ErrorKey::ModelUnavailable,
            Vec::new(),
            vec![Action::OpenSettings],
        )
        .expect("one action"),
    )
}

fn unfinished() -> Availability {
    Availability::Unavailable(ErrorKey::LocalUnfinished.into())
}

/// Hands every account event to the brain until the local check's answer has been handled.
async fn settle(brain: &mut Brain) {
    timeout(BOUND, async {
        loop {
            let event = brain.account.next().await;
            let local = matches!(event, Event::LocalChecked { .. });
            brain.account_input(event, None).expect("handled");
            if local {
                return;
            }
        }
    })
    .await
    .expect("the check answered");
}

fn answer(brain: &mut Brain, generation: u64, result: Result<Listed, Failure>) {
    brain
        .account_input(Event::LocalChecked { generation, result }, None)
        .expect("handled");
}

fn fence(brain: &Brain) -> crate::connections::model::fence::Fence {
    brain.local.server.as_ref().expect("a server").fence.clone()
}

/// A check finds the route until its answer: a listed model is Ready under the saved tag, an
/// unlisted one or an unreachable server is unavailable, with no server kept.
#[tokio::test]
async fn a_check_makes_the_saved_server_ready_only_when_it_lists_the_model() {
    let scratch = Scratch::new("local-check-ready");
    let mut brain = test_support::brain(&scratch, "");
    let (listener, endpoint) = bound().await;
    serve(listener, 2);
    brain
        .check_local_server(Some(saved(endpoint, "local-model", 5)), None)
        .expect("checking");
    assert_eq!(now(&brain), Availability::Finding);
    settle(&mut brain).await;
    assert_eq!(now(&brain), ready(5));
    assert!(fence(&brain).open());
    brain
        .check_local_server(Some(saved(endpoint, "other-model", 6)), None)
        .expect("checking");
    settle(&mut brain).await;
    assert_eq!(now(&brain), unlisted());
    assert!(brain.local.server.is_none());
    brain
        .check_local_server(Some(saved(refusing().await, "local-model", 7)), None)
        .expect("checking");
    settle(&mut brain).await;
    assert_eq!(now(&brain), unfinished());
    assert!(brain.local.server.is_none());
    brain.close().await;
}

/// A server that isn't running is unavailable as one to start, not as a request that didn't finish.
#[tokio::test]
async fn a_server_that_is_not_running_is_unavailable_as_not_answering() {
    let scratch = Scratch::new("local-check-not-running");
    let mut brain = test_support::brain(&scratch, "");
    let (_held, endpoint) = crate::connections::local::tests::unheard();
    brain
        .check_local_server(Some(saved(endpoint, "local-model", 5)), None)
        .expect("checking");
    settle(&mut brain).await;
    assert_eq!(
        now(&brain),
        Availability::Unavailable(ErrorKey::LocalNotAnswering.into())
    );
    brain.close().await;
}

/// The picker shows a model's id, but only the file's name of one that is a full path.
#[test]
fn a_model_shows_as_its_id_or_its_files_name() {
    let long = "é".repeat(200);
    for (model, shown) in [
        ("local-model", "local-model"),
        ("openbmb/minicpm5-2b:q4_K_M", "openbmb/minicpm5-2b:q4_K_M"),
        (r"C:\Users\Zoë\models\Qwen3.5-4B.gguf", "Qwen3.5-4B.gguf"),
        ("D:/models/Qwen3.5-4B.gguf", "Qwen3.5-4B.gguf"),
        ("/home/zoe/models/a b.gguf", "a b.gguf"),
        ("~/models/a.gguf", "a.gguf"),
        ("/models/dir/", "dir"),
        ("///", "///"),
        (" spaced ", "spaced"),
        (&long, &long[..160]),
    ] {
        assert_eq!(super::shown(&id(model)).as_str(), shown, "{model:?}");
    }
}

/// Its model listed as taking pictures, under `tag`.
fn seeing(tag: u64) -> Availability {
    let Availability::Ready(ready) = ready(tag) else {
        unreachable!("ready")
    };
    Availability::Ready(Ready {
        images: vec![slug(tag)],
        ..ready
    })
}

/// A local model takes pictures only while its saver says so and its list doesn't say it reads
/// text alone: turned off, they stop before the check answers; turned on, they wait for it. The
/// server itself keeps serving throughout, and the recorded `llama-server` list narrows it.
#[tokio::test]
async fn a_local_model_takes_pictures_only_as_its_saver_and_its_list_allow() {
    let scratch = Scratch::new("local-check-pictures");
    let mut brain = test_support::brain(&scratch, "");
    let endpoint = refusing().await;
    let pictured = |pictures| SavedServer {
        pictures,
        ..saved(endpoint, "local-model", 5)
    };
    let check = |brain: &mut Brain, pictures, answered: Option<Listed>| {
        brain
            .check_local_server(Some(pictured(pictures)), None)
            .expect("checking");
        let before = now(brain);
        if let Some(listed) = answered {
            answer(brain, brain.local.generation, Ok(listed));
        }
        (before, now(brain))
    };
    assert_eq!(
        check(&mut brain, true, Some(Listed::Yes)),
        (Availability::Finding, seeing(5))
    );
    let serving = fence(&brain);
    assert_eq!(
        check(&mut brain, false, Some(Listed::Yes)),
        (ready(5), ready(5)),
        "turned off, before the answer"
    );
    assert_eq!(
        check(&mut brain, true, Some(Listed::Yes)),
        (ready(5), seeing(5)),
        "turned on, only once listed"
    );
    assert_eq!(
        check(&mut brain, true, Some(Listed::TextOnly)),
        (seeing(5), ready(5))
    );
    assert!(serving.open());

    let (listener, endpoint) = bound().await;
    serve(listener, 1);
    brain
        .check_local_server(
            Some(SavedServer {
                pictures: true,
                ..saved(endpoint, "local-model", 6)
            }),
            None,
        )
        .expect("checking");
    // Answers the earlier checks' probes sent before they ended change nothing.
    while now(&brain) == Availability::Finding {
        settle(&mut brain).await;
    }
    assert_eq!(now(&brain), ready(6));
    brain.close().await;
}

/// A brain whose settings name `endpoint` as the saved server, under tag 7, taking pictures.
fn with_saved(scratch: &Scratch, endpoint: LoopbackEndpoint) -> Brain {
    std::fs::create_dir_all(scratch.dir()).expect("folder");
    std::fs::write(
        scratch.dir().join(kumochi_protocol::constants::CONFIG_FILE),
        format!(
            "[local_server]\nendpoint = \"{endpoint}\"\nmodel = \"local-model\"\ntag = \"7\"\n\
             pictures = {{ endpoint = \"{endpoint}\", model = \"local-model\" }}\n"
        ),
    )
    .expect("written");
    test_support::brain(scratch, "")
}

/// While the switch is off, a brain that starts with a saved server never contacts it.
#[tokio::test]
async fn a_saved_server_is_never_contacted_while_switched_off() {
    let scratch = Scratch::new("local-saved-off");
    let (listener, endpoint) = bound().await;
    let brain = with_saved(&scratch, endpoint);
    assert_eq!(
        now(&brain),
        Availability::Unavailable(ErrorKey::LocalOff.into())
    );
    assert!(brain.local.check.is_none());
    assert!(timeout(QUIET, listener.accept()).await.is_err());
    brain.close().await;
}

/// The saved address is asked for the saved model, which then serves under the saved tag with the
/// saved yes to pictures.
#[tokio::test]
async fn a_saved_server_is_checked_as_it_was_saved() {
    let scratch = Scratch::new("local-saved-check");
    let (listener, endpoint) = bound().await;
    serve_list(listener, LLAMA_VISION, 1);
    let mut brain = with_saved(&scratch, endpoint);
    brain.local.endpoint = LoopbackEndpoint::switched_on;
    brain.check_saved_server(None).expect("checking");
    assert_eq!(now(&brain), Availability::Finding);
    settle(&mut brain).await;
    assert_eq!(now(&brain), seeing(7));
    brain.close().await;
}

/// An answer counts once, and only for the check still out: a stale or repeated one, success or
/// failure, changes nothing.
#[tokio::test]
async fn a_stale_or_repeated_answer_changes_nothing() {
    let scratch = Scratch::new("local-check-stale");
    let mut brain = test_support::brain(&scratch, "");
    let (listener, endpoint) = bound().await;
    serve(listener, 1);
    brain
        .check_local_server(Some(saved(refusing().await, "local-model", 4)), None)
        .expect("checking");
    let first = brain.local.generation;
    brain
        .check_local_server(Some(saved(endpoint, "local-model", 5)), None)
        .expect("checking");
    answer(&mut brain, first, Ok(Listed::Yes));
    assert_eq!(now(&brain), Availability::Finding);
    assert!(brain.local.server.is_none());
    settle(&mut brain).await;
    assert_eq!(now(&brain), ready(5));
    let serving = fence(&brain);
    let second = brain.local.generation;
    answer(&mut brain, first, Err(Failure::Transport));
    answer(&mut brain, second, Err(Failure::Transport));
    answer(&mut brain, second, Ok(Listed::Yes));
    assert_eq!(now(&brain), ready(5));
    assert!(serving.open());
    brain
        .check_local_server(Some(saved(refusing().await, "local-model", 6)), None)
        .expect("checking");
    settle(&mut brain).await;
    assert_eq!(now(&brain), unfinished());
    let settled = brain.local.generation;
    answer(&mut brain, settled, Ok(Listed::Yes));
    assert_eq!(now(&brain), unfinished());
    assert!(brain.local.server.is_none());
    brain.close().await;
}

/// An unchanged server keeps serving while it's checked again and stops only when the check
/// fails; another server, or its tag under another model or endpoint, retires it at once.
#[tokio::test]
async fn only_an_unchanged_server_keeps_serving_while_it_is_checked() {
    let scratch = Scratch::new("local-check-same");
    let mut brain = test_support::brain(&scratch, "");
    let (listener, endpoint) = bound().await;
    serve(listener, 2);
    brain
        .check_local_server(Some(saved(endpoint, "local-model", 5)), None)
        .expect("checking");
    settle(&mut brain).await;
    let serving = fence(&brain);
    brain
        .check_local_server(Some(saved(endpoint, "local-model", 5)), None)
        .expect("checking");
    assert_eq!(now(&brain), ready(5));
    assert!(serving.open());
    settle(&mut brain).await;
    assert_eq!(now(&brain), ready(5));
    assert!(
        serving.open(),
        "an unchanged server that's listed keeps its fence"
    );
    brain
        .check_local_server(Some(saved(endpoint, "local-model", 5)), None)
        .expect("checking");
    assert!(serving.open());
    settle(&mut brain).await;
    assert!(!serving.open(), "a failed check retires it");
    assert_eq!(now(&brain), unfinished());

    let (listener, endpoint) = bound().await;
    serve(listener, 1);
    brain
        .check_local_server(Some(saved(endpoint, "local-model", 8)), None)
        .expect("checking");
    settle(&mut brain).await;
    let serving = fence(&brain);
    brain
        .check_local_server(Some(saved(refusing().await, "local-model", 9)), None)
        .expect("checking");
    assert!(
        !serving.open(),
        "another server retires it before its answer"
    );
    assert_eq!(now(&brain), Availability::Finding);
    brain.close().await;
}

/// The zero tag is refused before any probe. A tag checked under another endpoint or model
/// retires the server that held it and checks the newcomer: the store's binding, not the check,
/// decides whether a task may still send under it.
#[tokio::test]
async fn a_zero_tag_is_refused_and_a_reused_one_retires_its_server() {
    let scratch = Scratch::new("local-check-reused");
    let mut brain = test_support::brain(&scratch, "");
    let endpoint = refusing().await;
    let (other, other_endpoint) = bound().await;
    let model = id("local-model");
    brain
        .set_local_server(Some((endpoint, model.clone(), ConnectionTag(5))))
        .expect("serving");
    let serving = fence(&brain);
    brain
        .check_local_server(Some(saved(other_endpoint, "local-model", 0)), None)
        .expect("refused");
    assert_eq!(now(&brain), unlisted());
    assert!(brain.local.check.is_none(), "no probe");
    assert!(!serving.open(), "the tag's server is retired");
    assert!(brain.local.server.is_none());
    for saved in [
        saved(endpoint, "other-model", 5),
        saved(other_endpoint, "local-model", 5),
    ] {
        brain
            .set_local_server(Some((endpoint, model.clone(), ConnectionTag(5))))
            .expect("serving");
        let serving = fence(&brain);
        brain
            .check_local_server(Some(saved), None)
            .expect("checking");
        assert!(
            !serving.open(),
            "the tag's server is retired before its answer"
        );
        assert_eq!(
            now(&brain),
            Availability::Finding,
            "the newcomer is checked"
        );
        assert!(brain.local.check.is_some(), "a probe runs");
    }
    timeout(BOUND, other.accept())
        .await
        .expect("the reused tag's probe connects")
        .expect("accept");
    brain.close().await;
}

/// Removing the server, or closing or quitting the brain, ends a check that hasn't answered: its
/// connection closes and its answer, if any, counts for nothing.
#[tokio::test]
async fn removal_and_shutdown_end_a_check_that_has_not_answered() {
    for (remove, quit) in [(true, false), (false, false), (false, true)] {
        let scratch = Scratch::new("local-check-removed");
        let mut brain = test_support::brain(&scratch, "");
        let (listener, endpoint) = bound().await;
        let (accepted_tx, accepted) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            accepted_tx.send(()).ok();
            let mut rest = [0; 512];
            loop {
                match stream.read(&mut rest).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
            }
        });
        brain
            .check_local_server(Some(saved(endpoint, "local-model", 5)), None)
            .expect("checking");
        let generation = brain.local.generation;
        timeout(BOUND, accepted)
            .await
            .expect("connected")
            .expect("server");
        if remove {
            brain.check_local_server(None, None).expect("removed");
            assert_eq!(
                now(&brain),
                Availability::Unavailable(ErrorKey::LocalOff.into())
            );
            answer(&mut brain, generation, Ok(Listed::Yes));
            assert_eq!(
                now(&brain),
                Availability::Unavailable(ErrorKey::LocalOff.into())
            );
            assert!(brain.local.server.is_none());
        }
        if quit {
            brain.quit(tokio::time::Instant::now() + BOUND).await;
        } else {
            brain.close().await;
        }
        // Well inside the probe's own 5 s deadline, so only an ended check closes it in time.
        timeout(Duration::from_secs(2), server)
            .await
            .expect("closed")
            .expect("server");
    }
}

/// Plays one round of `engine` asking `model` about `picture`, under a gate that grants every
/// ask with an open picture grant: every event of the round.
fn pictured_round(
    engine: &dyn crate::engines::Engine,
    tag: u64,
    picture: crate::context::Jpeg,
) -> impl Future<Output = Vec<crate::engines::TurnEvent>> + use<> {
    use std::sync::Arc;

    use kumochi_protocol::message::{Effort, ModelChoice, RunId, ThreadId};
    use tokio::sync::mpsc;

    use crate::context::{InputItem, Role};
    use crate::coordinator::{Input, LeaseId, PictureGrant};
    use crate::engines::{Answer, Asks, RunRequest, SendGate, SendLease};

    let mut request = RunRequest::for_tests(RunId(7), ThreadId(2), "Be brief.");
    request.request.choice = Some(ModelChoice {
        connection: ConnectionKind::LocalChat,
        model: slug(tag),
        effort: Effort::Low,
    });
    request.request.input = vec![
        InputItem::Message {
            role: Role::User,
            text: "Look".to_owned(),
        },
        InputItem::Image(picture),
    ];
    let key = request.key;
    let asks = Asks::default();
    let (inputs_tx, mut inputs) = mpsc::unbounded_channel();
    let gate = SendGate::new(key, Arc::clone(&asks), inputs_tx.clone());
    tokio::spawn(async move {
        while let Some(input) = inputs.recv().await {
            if matches!(input, Input::SendReady { .. }) {
                let (_, answer) = asks.lock().expect("asks").pop().expect("an ask");
                let lease = SendLease::new(LeaseId { key, send: 1 }, inputs_tx.clone())
                    .with_picture(Some(PictureGrant::open_for_tests()));
                answer.send(Answer::Grant(lease)).ok();
            }
        }
    });
    let (events_tx, mut events) = mpsc::channel(8);
    let round = tokio::spawn(engine.start(request, events_tx, gate));
    async move {
        let mut seen = Vec::new();
        while let Some(event) = timeout(BOUND, events.recv()).await.expect("an event") {
            seen.push(event);
        }
        timeout(BOUND, round).await.expect("ended").expect("round");
        seen
    }
}

/// One connection: reads the request whole, answers it with a streamed text reply, closes.
fn serve_text(listener: TcpListener) -> tokio::task::JoinHandle<Vec<u8>> {
    const TEXT: &[u8] = include_bytes!("../../../fixtures/local/synthetic-llama-server-text.sse");
    const HEAD: &str =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
    let whole = |request: &[u8]| {
        let text = String::from_utf8_lossy(request);
        let (head, body) = text.split_once("\r\n\r\n")?;
        let length: usize = head
            .to_ascii_lowercase()
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))?
            .parse()
            .ok()?;
        (body.len() >= length).then_some(())
    };
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request = Vec::new();
        let mut chunk = [0; 4096];
        while whole(&request).is_none() {
            let read = stream.read(&mut chunk).await.expect("read");
            assert_ne!(read, 0, "the request ended early");
            request.extend_from_slice(&chunk[..read]);
        }
        stream
            .write_all(&[HEAD.as_bytes(), TEXT].concat())
            .await
            .expect("write");
        request
    })
}

/// The arrival a run under `tag` carries for `endpoint` and `model`.
fn arrival(
    tag: ConnectionTag,
    endpoint: crate::connections::local::endpoint::LoopbackEndpoint,
    model: &LocalModelId,
) -> crate::coordinator::LocalArrival {
    crate::coordinator::LocalArrival {
        tag: tag.0,
        endpoint,
        model: model.clone(),
        screen: false,
    }
}

/// An engine for a tag whose server is gone refuses as moved, and one for no tag keeps the
/// dormant reason: neither reaches whatever server runs now.
#[tokio::test]
async fn an_engine_for_a_tag_with_no_server_is_moved_and_no_tag_stays_dormant() {
    use crate::engines::{EngineFailure, Finish, TurnEvent};

    let scratch = Scratch::new("local-engine-gone");
    let mut brain = test_support::brain(&scratch, "");
    let model = id("local-model");
    let (listener, server) = bound().await;
    brain
        .set_local_server(Some((server, model.clone(), ConnectionTag(5))))
        .expect("set");
    brain.set_local_server(None).expect("removed");
    let picture = crate::context::Jpeg::sealed(
        zeroize::Zeroizing::new(vec![0xFF, 0xD8, 0xFF, 0xD9]),
        [8, 8],
        None,
    );
    for (tag, reason) in [
        (
            Some(arrival(ConnectionTag(5), server, &model)),
            ErrorKey::LocalMoved.into(),
        ),
        (None, crate::coordinator::model_unavailable()),
    ] {
        let events =
            pictured_round(&*brain.local_engine_on(tag.as_ref()), 5, picture.clone()).await;
        assert_eq!(
            events.last(),
            Some(&TurnEvent::Finished(Finish::Failed(EngineFailure::Access(
                Some(reason)
            )))),
            "{tag:?}"
        );
    }
    assert!(
        timeout(QUIET, listener.accept()).await.is_err(),
        "the engine connected"
    );
    brain.close().await;
}

/// A planted picture reaches only the server its run was admitted under, while that server is
/// still the tag's, though the server it replaced still listens: an engine built for the replaced
/// server, or asked for under its tag, connects to neither, even under a picture grant, and the
/// current server gets the picture once. Mutations: keep a replaced server's fence open, or build
/// an engine whatever the run's tag.
#[tokio::test]
async fn a_planted_picture_reaches_only_the_server_its_run_was_admitted_under() {
    use base64::Engine as _;

    use crate::engines::{Finish, TurnEvent};

    let scratch = Scratch::new("local-picture-recipient");
    let mut brain = test_support::brain(&scratch, "");
    let model = id("local-model");
    let (old_listener, old) = bound().await;
    let (new_listener, new) = bound().await;
    brain
        .set_local_server(Some((old, model.clone(), ConnectionTag(5))))
        .expect("set");
    let built_before = brain.local_engine_on(Some(&arrival(ConnectionTag(5), old, &model)));
    brain
        .set_local_server(Some((new, model.clone(), ConnectionTag(9))))
        .expect("replaced");
    let bytes = [&[0xFF, 0xD8][..], b"zqxplantedpicture", &[0xFF, 0xD9]].concat();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let picture = crate::context::Jpeg::sealed(zeroize::Zeroizing::new(bytes), [8, 8], None);
    for (stale, engine) in [
        ("built before", built_before),
        (
            "its tag",
            brain.local_engine_on(Some(&arrival(ConnectionTag(5), old, &model))),
        ),
    ] {
        let played = tokio::spawn(pictured_round(&*engine, 5, picture.clone()));
        for listener in [&old_listener, &new_listener] {
            assert!(
                timeout(QUIET, listener.accept()).await.is_err(),
                "{stale}: connected"
            );
        }
        let events = played.await.expect("played");
        assert!(
            !events.contains(&TurnEvent::Finished(Finish::Completed)),
            "{stale}"
        );
    }
    let server = serve_text(new_listener);
    let engine = brain.local_engine_on(Some(&arrival(ConnectionTag(9), new, &model)));
    let events = pictured_round(&*engine, 9, picture).await;
    assert_eq!(events.last(), Some(&TurnEvent::Finished(Finish::Completed)));
    let sent = timeout(BOUND, server)
        .await
        .expect("served")
        .expect("server");
    assert_eq!(String::from_utf8_lossy(&sent).matches(&encoded).count(), 1);
    assert!(
        timeout(QUIET, old_listener.accept()).await.is_err(),
        "the replaced server"
    );
    brain.close().await;
}

/// A server that replaces another under the same tag, at another endpoint or with another
/// model, never gets a run admitted under the old identity: the round ends moved and neither
/// listener accepts a connection. Mutation: match the tag alone in `LocalServer::matches`.
#[tokio::test]
async fn a_replaced_server_under_the_same_tag_gets_no_request() {
    use crate::engines::{EngineFailure, Finish, TurnEvent};

    let scratch = Scratch::new("local-engine-same-tag");
    let mut brain = test_support::brain(&scratch, "");
    let model = id("local-model");
    let (a_listener, a) = bound().await;
    let (b_listener, b) = bound().await;
    let other = id("other-model");
    brain
        .set_local_server(Some((a, model.clone(), ConnectionTag(5))))
        .expect("set");
    let arrived = arrival(ConnectionTag(5), a, &model);
    for (endpoint, served) in [(b, model.clone()), (a, other.clone())] {
        brain
            .set_local_server(Some((endpoint, served.clone(), ConnectionTag(5))))
            .expect("replaced");
        let picture = crate::context::Jpeg::sealed(
            zeroize::Zeroizing::new(vec![0xFF, 0xD8, 0xFF, 0xD9]),
            [8, 8],
            None,
        );
        let events = pictured_round(&*brain.local_engine_on(Some(&arrived)), 5, picture).await;
        assert_eq!(
            events.last(),
            Some(&TurnEvent::Finished(Finish::Failed(EngineFailure::Access(
                Some(ErrorKey::LocalMoved.into())
            )))),
            "{endpoint:?} {served:?}"
        );
    }
    for listener in [a_listener, b_listener] {
        assert!(
            timeout(QUIET, listener.accept()).await.is_err(),
            "a request reached the replacement"
        );
    }
    brain.close().await;
}

/// Every control frame sent so far but the settings views, which only answer.
fn told(
    frames: &mut tokio::sync::mpsc::Receiver<Vec<u8>>,
) -> Vec<kumochi_protocol::message::ControlToShell> {
    use kumochi_protocol::frame;
    use kumochi_protocol::message::ControlToShell;

    std::iter::from_fn(|| frames.try_recv().ok())
        .map(|bytes| frame::decode::<ControlToShell>(&bytes[frame::HEADER_LEN..]).expect("decodes"))
        .filter(|frame| !matches!(frame, ControlToShell::Settings { answer: true, .. }))
        .collect()
}

/// Saving a server checks it and says where it stands; asking again checks it again; removing it
/// retires it. While the switch is off a save is refused and nothing is written or contacted.
#[tokio::test]
async fn a_server_is_saved_checked_again_and_removed_from_settings() {
    use std::cell::RefCell;

    use kumochi_protocol::message::{
        ControlToShell, LocalServer, LocalServerState, LocalServerView, LoopbackAddress, SettingsOp,
    };
    use tokio::sync::{Notify, mpsc};

    use crate::runtime::Link;
    use crate::runtime::data::DataQueue;

    let scratch = Scratch::new("local-settings");
    let mut brain = test_support::brain(&scratch, "");
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let (listener, endpoint) = bound().await;
    let server = LocalServer {
        address: LoopbackAddress::new(&endpoint.to_string()).expect("an address"),
        model: id("local-model"),
        pictures: true,
    };
    let standing = |state| {
        ControlToShell::LocalServer(Some(LocalServerView {
            server: server.clone(),
            state,
        }))
    };
    async fn change(brain: &mut Brain, link: &mut Link<'_, '_>, op: SettingsOp) {
        assert!(brain.queue_settings(op, Some(link)).is_ok());
        brain.pump_settings(Some(link)).expect("pumped");
        while brain.config_write.is_some() {
            let done = crate::runtime::settings::written(&mut brain.config_write).await;
            brain.settings_done(done, Some(link)).expect("settled");
        }
    }
    async fn checked(brain: &mut Brain, link: &mut Link<'_, '_>) {
        timeout(BOUND, async {
            while brain.local.check.is_some() {
                let event = brain.account.next().await;
                brain.account_input(event, Some(link)).expect("handled");
            }
        })
        .await
        .expect("the check answered");
    }

    let save = SettingsOp::SetLocalServer(Some(server.clone()));
    change(&mut brain, &mut link, save.clone()).await;
    assert_eq!(
        told(&mut frames),
        [ControlToShell::Error(ErrorKey::LocalOff.into())]
    );
    assert!(brain.config.local_server().is_none());
    assert!(timeout(QUIET, listener.accept()).await.is_err());

    brain.local.endpoint = LoopbackEndpoint::switched_on;
    serve_list(listener, LLAMA_VISION, 2);
    change(&mut brain, &mut link, save).await;
    assert_eq!(told(&mut frames), [standing(LocalServerState::Checking)]);
    checked(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [standing(LocalServerState::Ready { pictures: true })]
    );
    let serving = fence(&brain);
    change(&mut brain, &mut link, SettingsOp::CheckLocalServer).await;
    checked(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [
            standing(LocalServerState::Checking),
            standing(LocalServerState::Ready { pictures: true })
        ]
    );
    assert!(serving.open(), "an unchanged server keeps serving");
    change(&mut brain, &mut link, SettingsOp::CheckLocalServer).await;
    checked(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [
            standing(LocalServerState::Checking),
            standing(LocalServerState::Unavailable(
                ErrorKey::LocalUnfinished.into()
            ))
        ]
    );
    let without = LocalServer {
        pictures: false,
        ..server.clone()
    };
    change(
        &mut brain,
        &mut link,
        SettingsOp::SetLocalServer(Some(without.clone())),
    )
    .await;
    assert_eq!(
        brain.config.local_server().map(|saved| saved.server),
        Some(without.clone())
    );
    told(&mut frames);
    brain.open(&mut link).expect("a shell connected");
    assert!(
        told(&mut frames).contains(&ControlToShell::LocalServer(Some(LocalServerView {
            server: without,
            state: LocalServerState::Checking,
        }))),
        "a new shell hears of the saved server"
    );
    change(&mut brain, &mut link, SettingsOp::SetLocalServer(None)).await;
    assert_eq!(
        told(&mut frames).last(),
        Some(&ControlToShell::LocalServer(None))
    );
    assert!(brain.local.check.is_none());
    assert!(brain.config.local_server().is_none());
    brain.close().await;
}
