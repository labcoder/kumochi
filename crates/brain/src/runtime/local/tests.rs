//! The local server's check, driven through the brain against real sockets on 127.0.0.1:0.

use std::time::Duration;

use kumochi_protocol::message::{
    ConnectionKind, ErrorKey, HoldStatus, LocalModelId, ModelInfo, ModelName, ModelSlug,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

use super::{Brain, SavedServer};
use crate::connections::local::catalog::Listed;
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::{Failure, Named, named};
use crate::context::ConnectionTag;
use crate::coordinator::{Availability, Input, Ready};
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

fn saved(endpoint: LoopbackEndpoint, model: &str) -> SavedServer {
    SavedServer {
        endpoint,
        model: id(model),
        pictures: false,
    }
}

fn now(brain: &Brain) -> Availability {
    brain
        .coordinator
        .availability_of(ConnectionKind::LocalChat)
        .clone()
}

/// `local-model` served at `endpoint`.
fn ready(endpoint: LoopbackEndpoint) -> Availability {
    let Named { slug, tag } = named(endpoint, &id("local-model"));
    Availability::Ready(Ready {
        connection: tag,
        models: vec![ModelInfo {
            slug,
            display_name: ModelName::new("local-model").expect("name"),
            supported_efforts: None,
        }],
        images: Some(Vec::new()),
        trusted_draw: false,
    })
}

fn unlisted() -> Availability {
    Availability::Unavailable(ErrorKey::LocalModelGone.into())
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
        .account_input(
            Event::LocalChecked {
                generation,
                result: result.map(|listed| (listed, None)),
            },
            None,
        )
        .expect("handled");
}

fn fence(brain: &Brain) -> crate::connections::model::fence::Fence {
    brain.local.server.as_ref().expect("a server").fence.clone()
}

/// A check finds the route until its answer: a listed model is Ready, an
/// unlisted one or an unreachable server is unavailable, with no server kept.
#[tokio::test]
async fn a_check_makes_the_saved_server_ready_only_when_it_lists_the_model() {
    let scratch = Scratch::new("local-check-ready");
    let mut brain = test_support::brain(&scratch, "");
    let (listener, endpoint) = bound().await;
    serve(listener, 2);
    brain
        .check_local_server(Some(saved(endpoint, "local-model")), None)
        .expect("checking");
    assert_eq!(now(&brain), Availability::Finding);
    settle(&mut brain).await;
    assert_eq!(now(&brain), ready(endpoint));
    assert!(fence(&brain).open());
    brain
        .check_local_server(Some(saved(endpoint, "other-model")), None)
        .expect("checking");
    settle(&mut brain).await;
    assert_eq!(now(&brain), unlisted());
    assert!(brain.local.server.is_none());
    brain
        .check_local_server(Some(saved(refusing().await, "local-model")), None)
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
        .check_local_server(Some(saved(endpoint, "local-model")), None)
        .expect("checking");
    settle(&mut brain).await;
    assert_eq!(
        now(&brain),
        Availability::Unavailable(ErrorKey::LocalNotAnswering.into())
    );
    brain.close().await;
}

/// `local-model` at `endpoint`, listed as taking pictures.
fn seeing(endpoint: LoopbackEndpoint) -> Availability {
    let Availability::Ready(ready) = ready(endpoint) else {
        unreachable!("ready")
    };
    Availability::Ready(Ready {
        images: Some(vec![named(endpoint, &id("local-model")).slug]),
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
        ..saved(endpoint, "local-model")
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
        (Availability::Finding, seeing(endpoint))
    );
    let serving = fence(&brain);
    assert_eq!(
        check(&mut brain, false, Some(Listed::Yes)),
        (ready(endpoint), ready(endpoint)),
        "turned off, before the answer"
    );
    assert_eq!(
        check(&mut brain, true, Some(Listed::Yes)),
        (ready(endpoint), seeing(endpoint)),
        "turned on, only once listed"
    );
    assert_eq!(
        check(&mut brain, true, Some(Listed::TextOnly)),
        (seeing(endpoint), ready(endpoint))
    );
    assert!(serving.open());

    let (listener, endpoint) = bound().await;
    serve(listener, 1);
    brain
        .check_local_server(
            Some(SavedServer {
                pictures: true,
                ..saved(endpoint, "local-model")
            }),
            None,
        )
        .expect("checking");
    // Answers the earlier checks' probes sent before they ended change nothing.
    while now(&brain) == Availability::Finding {
        settle(&mut brain).await;
    }
    assert_eq!(now(&brain), ready(endpoint));
    brain.close().await;
}

/// The local model's image answer comes from the rule every connection uses: unknown until its
/// first check answers and once it can't, and an answer, yes or no, only in between. Mutation:
/// answer "none" for a server that hasn't been checked.
#[tokio::test]
async fn a_local_models_image_answer_is_unknown_until_its_check_answers() {
    let scratch = Scratch::new("local-check-image-answer");
    let mut brain = test_support::brain(&scratch, "");
    let endpoint = refusing().await;
    let Availability::Ready(Ready { models, .. }) = ready(endpoint) else {
        unreachable!("ready")
    };
    let answered = |brain: &mut Brain, pictures, result| {
        let saved = SavedServer {
            pictures,
            ..saved(endpoint, "local-model")
        };
        brain
            .check_local_server(Some(saved), None)
            .expect("checking");
        let before = brain
            .coordinator
            .image_models(ConnectionKind::LocalChat, &models);
        answer(brain, brain.local.generation, result);
        let after = brain
            .coordinator
            .image_models(ConnectionKind::LocalChat, &models);
        (before, after)
    };
    let takes = Some(vec![models[0].slug.clone()]);
    assert_eq!(
        answered(&mut brain, true, Ok(Listed::Yes)),
        (None, takes.clone())
    );
    assert_eq!(
        answered(&mut brain, true, Ok(Listed::TextOnly)),
        (takes, Some(Vec::new()))
    );
    assert_eq!(
        answered(&mut brain, true, Ok(Listed::No)),
        (Some(Vec::new()), None),
        "a server that can't answer has no image answer"
    );
    brain.close().await;
}

/// A brain whose settings name `endpoint` as the saved server, taking pictures.
fn with_saved(scratch: &Scratch, endpoint: LoopbackEndpoint) -> Brain {
    std::fs::create_dir_all(scratch.dir()).expect("folder");
    std::fs::write(
        scratch.dir().join(kumochi_protocol::constants::CONFIG_FILE),
        format!(
            "[local_server]\nendpoint = \"{endpoint}\"\nmodel = \"local-model\"\n\
             pictures = {{ endpoint = \"{endpoint}\", model = \"local-model\" }}\n"
        ),
    )
    .expect("written");
    test_support::brain(scratch, "")
}

/// Makes `brain` stand as it would have started in a build whose switch is off.
fn switch_off(brain: &mut Brain) {
    brain.local.cancel_check();
    brain.local.endpoint = LoopbackEndpoint::switched_off;
    brain.check_saved_server(None).expect("told");
}

/// While the switch is off, a brain that starts with a saved server never contacts it.
#[tokio::test]
async fn a_saved_server_is_never_contacted_while_switched_off() {
    let scratch = Scratch::new("local-saved-off");
    let (listener, endpoint) = bound().await;
    let mut brain = with_saved(&scratch, endpoint);
    switch_off(&mut brain);
    assert_eq!(
        now(&brain),
        Availability::Unavailable(ErrorKey::LocalOff.into())
    );
    assert!(brain.local.check.is_none());
    assert!(timeout(QUIET, listener.accept()).await.is_err());
    brain.close().await;
}

/// The saved address is asked for the saved model, which then serves with the
/// saved yes to pictures.
#[tokio::test]
async fn a_saved_server_is_checked_as_it_was_saved() {
    use kumochi_protocol::message::{NoticeRevision, ScreenHolds, ScreenOff};

    let scratch = Scratch::new("local-saved-check");
    let (listener, endpoint) = bound().await;
    serve_list(listener, LLAMA_VISION, 1);
    let mut brain = with_saved(&scratch, endpoint);
    let slug = named(endpoint, &id("local-model")).slug;
    let offer = |brain: &Brain| {
        super::super::screen_gate::picture_gate(
            &brain.coordinator,
            Some((ConnectionKind::LocalChat, &slug)),
            true,
            super::super::screen_gate::Consent::Standing,
        )
    };
    assert_eq!(now(&brain), Availability::Finding);
    assert_eq!(offer(&brain), ScreenHolds::Off(ScreenOff::NotReady));
    settle(&mut brain).await;
    assert_eq!(now(&brain), seeing(endpoint));
    assert_eq!(
        offer(&brain),
        ScreenHolds::On {
            model: kumochi_protocol::message::ModelName::new("local-model").unwrap(),
            connection: ConnectionKind::LocalChat,
            slug,
            revision: NoticeRevision::FIRST,
        }
    );
    brain.close().await;
}

#[tokio::test]
async fn settings_can_offer_screenshots_before_consent_without_authorizing_a_send() {
    use kumochi_protocol::message::LocalServerState;

    let scratch = Scratch::new("local-can-see");
    let (listener, endpoint) = bound().await;
    serve_list(listener, LLAMA_VISION, 1);
    std::fs::create_dir_all(scratch.dir()).expect("folder");
    std::fs::write(
        scratch.dir().join(kumochi_protocol::constants::CONFIG_FILE),
        format!("[local_server]\nendpoint = \"{endpoint}\"\nmodel = \"local-model\"\n"),
    )
    .expect("settings");
    let mut brain = test_support::brain(&scratch, "");
    settle(&mut brain).await;
    let view = brain.local_view().expect("saved");
    assert_eq!(view.state, LocalServerState::Ready { pictures: true });
    assert!(!view.server.pictures);
    assert_eq!(now(&brain), ready(endpoint));
    brain.close().await;
}

#[tokio::test]
async fn queuing_a_local_change_withdraws_the_picture_offer_even_if_a_check_finishes_first() {
    use kumochi_protocol::constants::CONFIG_FILE;
    use kumochi_protocol::message::{
        ControlToShell, LocalServerState, LocalServerView, SettingsOp,
    };
    use tokio::sync::{Notify, mpsc};

    use crate::runtime::data::DataQueue;
    use crate::runtime::{Link, settings};

    for action in ["off", "remove", "replace"] {
        let scratch = Scratch::new("local-change");
        let (listener, endpoint) = bound().await;
        serve_list(listener, LLAMA_VISION, 3);
        let mut brain = with_saved(&scratch, endpoint);
        settle(&mut brain).await;
        assert_eq!(now(&brain), seeing(endpoint));
        brain.check_saved_server(None).expect("recheck");
        let generation = brain.local.generation;
        let saved = brain.config.local_server().expect("saved");
        let mut change = saved.clone();
        if action == "replace" {
            change.model = id("different");
        }
        change.pictures = false;
        let op = SettingsOp::SetLocalServer((action != "remove").then_some(change));
        brain.queue_settings(op, None).expect("queued");
        assert_eq!(now(&brain), ready(endpoint), "{action}");
        answer(&mut brain, generation, Ok(Listed::Yes));
        assert_eq!(now(&brain), ready(endpoint), "{action}: stale check");

        let blocker = scratch.dir().join(format!("{CONFIG_FILE}.tmp"));
        std::fs::create_dir(blocker).expect("block the write");
        brain.pump_settings(None).expect("started");
        let done = timeout(BOUND, settings::written(&mut brain.config_write))
            .await
            .expect("write ended");
        let (out, mut frames) = mpsc::channel(32);
        let queue = std::cell::RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready = Notify::new();
        let mut tap = crate::tap::Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready, &mut tap);
        brain.settings_done(done, Some(&mut link)).expect("settled");
        let standing = |state| {
            ControlToShell::LocalServer(Some(LocalServerView {
                server: saved.clone(),
                state,
            }))
        };
        assert_eq!(
            told(&mut frames),
            [
                ControlToShell::Error(ErrorKey::SettingsRefused.into()),
                standing(LocalServerState::Checking),
            ],
            "{action}"
        );
        checked(&mut brain, &mut link).await;
        assert_eq!(
            told(&mut frames),
            [standing(LocalServerState::Ready { pictures: true })]
        );
        assert_eq!(now(&brain), seeing(endpoint), "{action}: failed save");
        brain.close().await;
    }
}

/// The size a server's list gives is kept from the moment the server is Ready, and a later check of
/// the same server replaces it, whether or not anything else about it changed.
#[tokio::test]
async fn a_listed_size_arrives_with_readiness_and_follows_each_check() {
    let scratch = Scratch::new("local-size");
    let (listener, endpoint) = bound().await;
    serve_list(listener, LLAMA_VISION, 1);
    let mut brain = with_saved(&scratch, endpoint);
    settle(&mut brain).await;
    let size = |brain: &Brain| brain.local.server.as_ref().expect("a server").context;
    assert_eq!(
        (now(&brain), size(&brain)),
        (seeing(endpoint), Some(16_384))
    );
    for (listed, context) in [
        (Listed::Yes, Some(8_192)),
        (Listed::TextOnly, Some(4_096)),
        (Listed::TextOnly, None),
    ] {
        brain.check_saved_server(None).expect("checking");
        let checked = Event::LocalChecked {
            generation: brain.local.generation,
            result: Ok((listed, context)),
        };
        brain.account_input(checked, None).expect("handled");
        assert_eq!(size(&brain), context);
    }
    brain.close().await;
}

/// Holds to talk to task 2, whose read the store answers: what the shell hears of the hold.
async fn hold(
    brain: &mut Brain,
    gesture: u32,
    link: &mut crate::runtime::Link<'_, '_>,
    frames: &mut tokio::sync::mpsc::Receiver<Vec<u8>>,
) -> Vec<HoldStatus> {
    use kumochi_protocol::message::{ControlToBrain, ControlToShell, GestureId, ThreadId};

    told(frames);
    let recognized = ControlToBrain::VoiceHoldRecognized {
        gesture: GestureId(gesture),
        thread: Some(ThreadId(2)),
        selection: 1,
    };
    brain.hold_control(&recognized, link).expect("recognized");
    let (key, result) = timeout(BOUND, async {
        loop {
            if let Some(Input::HoldPrepared { key, result }) = brain.inputs.recv().await {
                return (key, result);
            }
        }
    })
    .await
    .expect("the hold is read");
    brain.hold_prepared(key, result, link).expect("prepared");
    let heard = told(frames).into_iter().filter_map(|frame| match frame {
        ControlToShell::VoiceHoldStatus { status, .. } => Some(status),
        _ => None,
    });
    heard.collect()
}

/// A hold for the model on this computer is refused at once while its server is down, and looks for
/// the server unless a check is still out, so the next hold after the server starts goes on. One for a
/// cloud model, or for a local one that isn't the saved server's, asks this server nothing. Each refusal
/// says which it was. Mutations: look for no server; look for it for any hold, or any local one; look
/// again while a check is out; call it a missing account or a changed choice; say the server isn't
/// answering when it doesn't list the model, or for another server's model.
#[tokio::test]
async fn a_hold_refused_for_a_server_that_is_down_looks_for_it() {
    use crate::runtime::tests::holds;
    use kumochi_protocol::message::HoldFailure::{
        LocalNotAnswering, LocalUnavailable, NoConnection,
    };

    let local = ConnectionKind::LocalChat;
    for (name, kind, model, others, failure) in [
        ("alone", local, "local-model", false, LocalNotAnswering),
        (
            "beside-cloud",
            local,
            "local-model",
            true,
            LocalNotAnswering,
        ),
        ("replaced", local, "older-model", false, LocalUnavailable),
        ("removed", local, "local-model", false, LocalUnavailable),
        (
            "cloud",
            ConnectionKind::ChatGpt,
            "cloud",
            false,
            NoConnection,
        ),
    ] {
        let saved = matches!(name, "alone" | "beside-cloud");
        let scratch = Scratch::new(&format!("local-hold-{name}"));
        let (held, endpoint) = crate::connections::local::tests::unheard();
        with_saved(&scratch, endpoint).close().await;
        let (model, saved_as) = if kind == local {
            (named(endpoint, &id(model)).slug, "local_chat")
        } else {
            (ModelSlug::new(model).expect("slug"), "chatgpt")
        };
        let store = crate::store::Store::open(&scratch.db()).expect("store");
        store
            .conn_for_tests()
            .execute(
                "INSERT INTO threads (id, title, created_ms, updated_ms, model, effort, connection)
                 VALUES (2, 'held', 1, 1, ?1, 'low', ?2)",
                [model.as_str(), saved_as],
            )
            .expect("a task on that model");
        drop(store);
        let (mut brain, _release, _decoded, _fetch) =
            holds::input(&scratch, Vec::new(), "words").await;
        settle(&mut brain).await;
        if name == "removed" {
            brain.check_local_server(None, None).expect("removed");
        }
        if !others {
            brain.offline(Input::Engines(
                ConnectionKind::ChatGpt,
                Availability::Unavailable(ErrorKey::SignInNeeded.into()),
            ));
        }
        let (out, mut frames) = tokio::sync::mpsc::channel(64);
        let queue = std::cell::RefCell::new(crate::runtime::data::DataQueue::new(0));
        let ready = tokio::sync::Notify::new();
        let mut tap = crate::tap::Tap::from_env();
        let mut link = crate::runtime::Link::new(&out, &queue, &ready, &mut tap);
        link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
        let refused = [HoldStatus::Failed(failure)];
        let checks = brain.local.checks();
        let looked = checks + u64::from(saved);

        let listener = held.listen(16).expect("started");
        for gesture in [1, 2] {
            let heard = hold(&mut brain, gesture, &mut link, &mut frames).await;
            assert_eq!(heard, refused, "{name}");
            assert_eq!(brain.local.checks(), looked, "{name}");
        }
        if saved {
            brain.offline(Input::Engines(local, unlisted()));
            let heard = hold(&mut brain, 3, &mut link, &mut frames).await;
            assert_eq!(heard, [HoldStatus::Failed(LocalUnavailable)], "{name}");
            serve(listener, 1);
            checked(&mut brain, &mut link).await;
            let heard = hold(&mut brain, 4, &mut link, &mut frames).await;
            assert_eq!(heard, [HoldStatus::Admitted], "{name}");
            assert_eq!(brain.local.checks(), looked, "{name}");
        }
        brain.close().await;
    }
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
        .check_local_server(Some(saved(refusing().await, "local-model")), None)
        .expect("checking");
    let first = brain.local.generation;
    brain
        .check_local_server(Some(saved(endpoint, "local-model")), None)
        .expect("checking");
    answer(&mut brain, first, Ok(Listed::Yes));
    assert_eq!(now(&brain), Availability::Finding);
    assert!(brain.local.server.is_none());
    settle(&mut brain).await;
    assert_eq!(now(&brain), ready(endpoint));
    let serving = fence(&brain);
    let second = brain.local.generation;
    answer(&mut brain, first, Err(Failure::Transport));
    answer(&mut brain, second, Err(Failure::Transport));
    answer(&mut brain, second, Ok(Listed::Yes));
    assert_eq!(now(&brain), ready(endpoint));
    assert!(serving.open());
    brain
        .check_local_server(Some(saved(refusing().await, "local-model")), None)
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
/// fails; another endpoint or model retires it at once.
#[tokio::test]
async fn only_an_unchanged_server_keeps_serving_while_it_is_checked() {
    let scratch = Scratch::new("local-check-same");
    let mut brain = test_support::brain(&scratch, "");
    let (listener, endpoint) = bound().await;
    serve(listener, 2);
    brain
        .check_local_server(Some(saved(endpoint, "local-model")), None)
        .expect("checking");
    settle(&mut brain).await;
    let serving = fence(&brain);
    brain
        .check_local_server(Some(saved(endpoint, "local-model")), None)
        .expect("checking");
    assert_eq!(now(&brain), ready(endpoint));
    assert!(serving.open());
    settle(&mut brain).await;
    assert_eq!(now(&brain), ready(endpoint));
    assert!(
        serving.open(),
        "an unchanged server that's listed keeps its fence"
    );
    brain
        .check_local_server(Some(saved(endpoint, "local-model")), None)
        .expect("checking");
    assert!(serving.open());
    settle(&mut brain).await;
    assert!(!serving.open(), "a failed check retires it");
    assert_eq!(now(&brain), unfinished());

    let (listener, endpoint) = bound().await;
    serve(listener, 1);
    brain
        .check_local_server(Some(saved(endpoint, "local-model")), None)
        .expect("checking");
    settle(&mut brain).await;
    let serving = fence(&brain);
    brain
        .check_local_server(Some(saved(refusing().await, "local-model")), None)
        .expect("checking");
    assert!(
        !serving.open(),
        "another server retires it before its answer"
    );
    assert_eq!(now(&brain), Availability::Finding);
    brain.close().await;
}

/// Another endpoint or another model alone is another server, so it retires the one serving and is
/// checked itself.
#[tokio::test]
async fn another_endpoint_or_model_retires_the_server_and_is_checked() {
    let scratch = Scratch::new("local-check-other");
    let mut brain = test_support::brain(&scratch, "");
    let endpoint = refusing().await;
    let (other, other_endpoint) = bound().await;
    for saved in [
        saved(endpoint, "other-model"),
        saved(other_endpoint, "local-model"),
    ] {
        brain
            .set_local_server(Some((endpoint, id("local-model"))))
            .expect("serving");
        let serving = fence(&brain);
        brain
            .check_local_server(Some(saved), None)
            .expect("checking");
        assert!(!serving.open(), "retired before the newcomer's answer");
        assert_eq!(
            now(&brain),
            Availability::Finding,
            "the newcomer is checked"
        );
        assert!(brain.local.check.is_some(), "a probe runs");
    }
    timeout(BOUND, other.accept())
        .await
        .expect("the newcomer's probe connects")
        .expect("accept");
    brain.close().await;
}

/// A server's name comes from its exact address and model id alone: the same two have the same one
/// after any restart, either one changed has another, two models sharing a file name included, and
/// the id itself is nowhere in it.
#[test]
fn a_servers_name_is_its_address_and_model_id_alone() {
    let at = LoopbackEndpoint::for_tests;
    let first = named(at("127.0.0.1:8080"), &id("/models/one/m.gguf"));
    assert_eq!(
        first.slug.as_str(),
        "local-da83050f1a646194ce4abf7b5b147a71e940e95cf9b226eb"
    );
    assert_eq!(first.tag, ConnectionTag(0xda83_050f_1a64_6194));
    for (endpoint, model) in [
        ("127.0.0.1:8080", "/models/two/m.gguf"),
        ("127.0.0.1:8081", "/models/one/m.gguf"),
        ("[::1]:8080", "/models/one/m.gguf"),
    ] {
        let other = named(at(endpoint), &id(model));
        assert_ne!(other.slug, first.slug, "{endpoint} {model}");
        assert_ne!(other.tag, first.tag, "{endpoint} {model}");
    }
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
            .check_local_server(Some(saved(endpoint, "local-model")), None)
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
    server: LoopbackEndpoint,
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
        model: named(server, &id("local-model")).slug,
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

/// The arrival a run under the server at `endpoint` serving `model` carries.
fn arrival(
    endpoint: crate::connections::local::endpoint::LoopbackEndpoint,
    model: &LocalModelId,
) -> crate::coordinator::LocalArrival {
    crate::coordinator::LocalArrival {
        tag: named(endpoint, model).tag.0,
        endpoint,
        model: model.clone(),
        screen: false,
        served: Some(crate::coordinator::Served::plain(model.as_str())),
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
        .set_local_server(Some((server, model.clone())))
        .expect("set");
    brain.set_local_server(None).expect("removed");
    let picture = crate::context::Jpeg::sealed(
        zeroize::Zeroizing::new(vec![0xFF, 0xD8, 0xFF, 0xD9]),
        [8, 8],
        None,
    );
    for (tag, reason) in [
        (Some(arrival(server, &model)), ErrorKey::LocalMoved.into()),
        (None, crate::coordinator::model_unavailable()),
    ] {
        let events = pictured_round(
            &*brain.local_engine_on(tag.as_ref()),
            server,
            picture.clone(),
        )
        .await;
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
        .set_local_server(Some((old, model.clone())))
        .expect("set");
    let built_before = brain.local_engine_on(Some(&arrival(old, &model)));
    brain
        .set_local_server(Some((new, model.clone())))
        .expect("replaced");
    let bytes = [&[0xFF, 0xD8][..], b"zqxplantedpicture", &[0xFF, 0xD9]].concat();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let picture = crate::context::Jpeg::sealed(zeroize::Zeroizing::new(bytes), [8, 8], None);
    for (stale, engine) in [
        ("built before", built_before),
        (
            "its tag",
            brain.local_engine_on(Some(&arrival(old, &model))),
        ),
    ] {
        let played = tokio::spawn(pictured_round(&*engine, old, picture.clone()));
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
    let engine = brain.local_engine_on(Some(&arrival(new, &model)));
    let events = pictured_round(&*engine, new, picture).await;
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
        .set_local_server(Some((a, model.clone())))
        .expect("set");
    for (endpoint, served) in [(b, model.clone()), (a, other.clone())] {
        brain
            .set_local_server(Some((endpoint, served.clone())))
            .expect("replaced");
        let arrived = crate::coordinator::LocalArrival {
            tag: named(endpoint, &served).tag.0,
            ..arrival(a, &model)
        };
        let picture = crate::context::Jpeg::sealed(
            zeroize::Zeroizing::new(vec![0xFF, 0xD8, 0xFF, 0xD9]),
            [8, 8],
            None,
        );
        let events = pictured_round(&*brain.local_engine_on(Some(&arrived)), a, picture).await;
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

/// Every local model list sent so far, with its image answer.
fn lists(
    queue: &std::cell::RefCell<crate::runtime::data::DataQueue>,
) -> Vec<(Vec<ModelInfo>, Option<Vec<ModelSlug>>)> {
    use kumochi_protocol::frame;
    use kumochi_protocol::message::DataToShell;

    let mut queue = queue.borrow_mut();
    queue.grant(u32::MAX);
    std::iter::from_fn(|| queue.pop(std::time::Instant::now()))
        .map(|bytes| frame::decode::<DataToShell>(&bytes[frame::HEADER_LEN..]).expect("decodes"))
        .filter_map(|message| match message {
            DataToShell::Models {
                connection: ConnectionKind::LocalChat,
                models,
                images,
            } => Some((models, images)),
            _ => None,
        })
        .collect()
}

/// Changes one setting and settles its write.
async fn change(
    brain: &mut Brain,
    link: &mut crate::runtime::Link<'_, '_>,
    op: kumochi_protocol::message::SettingsOp,
) {
    assert!(brain.queue_settings(op, Some(link)).is_ok());
    brain.pump_settings(Some(link)).expect("pumped");
    while brain.config_write.is_some() {
        let done = crate::runtime::settings::written(&mut brain.config_write).await;
        brain.settings_done(done, Some(link)).expect("settled");
    }
}

/// Settles the check that is out.
async fn checked(brain: &mut Brain, link: &mut crate::runtime::Link<'_, '_>) {
    timeout(BOUND, async {
        while brain.local.check.is_some() {
            let event = brain.account.next().await;
            brain.account_input(event, Some(link)).expect("handled");
        }
    })
    .await
    .expect("the check answered");
}

/// What follows the settings that show the saved server's model standing in as the default.
fn stands_in(
    frames: &[kumochi_protocol::message::ControlToShell],
) -> &[kumochi_protocol::message::ControlToShell] {
    let [
        kumochi_protocol::message::ControlToShell::Settings {
            view,
            answer: false,
        },
        rest @ ..,
    ] = frames
    else {
        panic!("the settings first: {frames:?}");
    };
    let default = view.default_model.as_ref().map(|choice| choice.connection);
    assert_eq!(default, Some(ConnectionKind::LocalChat));
    rest
}

/// The shell is sent the saved server's model by name as it's saved, whether it takes pictures once
/// a check answers, the list again only when either changes or a shell connects, and an empty one
/// once it's removed. While the switch is off it's sent none.
#[tokio::test]
async fn the_shell_is_sent_the_saved_servers_model_and_whether_it_takes_pictures() {
    use std::cell::RefCell;

    use kumochi_protocol::message::{LocalServer, LoopbackAddress, SettingsOp};
    use tokio::sync::{Notify, mpsc};

    use crate::runtime::Link;
    use crate::runtime::data::DataQueue;

    for switch in [false, true] {
        let scratch = Scratch::new("local-list");
        let (listener, endpoint) = bound().await;
        let mut brain = with_saved(&scratch, endpoint);
        switch_off(&mut brain);
        if !switch {
            brain
                .coordinator
                .set_pictures(crate::coordinator::PictureRoutes::new(true, true));
        }
        let (out, _frames) = mpsc::channel(64);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready = Notify::new();
        let mut tap = crate::tap::Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready, &mut tap);
        brain.open(&mut link).expect("a shell connected");
        assert_eq!(lists(&queue), [], "local chat is off");

        brain.local.endpoint = LoopbackEndpoint::configured;
        serve_list(listener, LLAMA_VISION, 2);
        let row = |model: &str, name: &str| ModelInfo {
            slug: named(endpoint, &id(model)).slug,
            display_name: ModelName::new(name).expect("a name"),
            supported_efforts: None,
        };
        let local = row("local-model", "local-model");
        change(&mut brain, &mut link, SettingsOp::CheckLocalServer).await;
        assert_eq!(lists(&queue), [(vec![local.clone()], None)]);
        checked(&mut brain, &mut link).await;
        let takes = Some(switch.then(|| local.slug.clone()).into_iter().collect());
        let known = [(vec![local], takes)];
        assert_eq!(lists(&queue), known);
        change(&mut brain, &mut link, SettingsOp::CheckLocalServer).await;
        checked(&mut brain, &mut link).await;
        assert_eq!(lists(&queue), [], "nothing changed");
        let mut again = Link::new(&out, &queue, &ready, &mut tap);
        brain.open(&mut again).expect("another shell connected");
        assert_eq!(lists(&queue), known);

        let path = "C:\\Users\\Ana\\models\\tiny.gguf";
        let server = LocalServer {
            address: LoopbackAddress::new(&endpoint.to_string()).expect("an address"),
            model: id(path),
            pictures: true,
        };
        change(
            &mut brain,
            &mut again,
            SettingsOp::SetLocalServer(Some(server)),
        )
        .await;
        let file = (vec![row(path, "tiny.gguf")], None);
        assert_eq!(lists(&queue).last(), Some(&file), "without its folders");
        change(&mut brain, &mut again, SettingsOp::SetLocalServer(None)).await;
        assert_eq!(lists(&queue).last(), Some(&(Vec::new(), None)));
        brain.close().await;
    }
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
    brain.local.endpoint = LoopbackEndpoint::switched_off;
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

    let save = SettingsOp::SetLocalServer(Some(server.clone()));
    change(&mut brain, &mut link, save.clone()).await;
    assert_eq!(
        told(&mut frames),
        [ControlToShell::Error(ErrorKey::LocalOff.into())]
    );
    assert!(brain.config.local_server().is_none());
    assert!(timeout(QUIET, listener.accept()).await.is_err());

    brain.local.endpoint = LoopbackEndpoint::configured;
    serve_list(listener, LLAMA_VISION, 3);
    change(&mut brain, &mut link, save.clone()).await;
    let first = told(&mut frames);
    assert_eq!(stands_in(&first), [standing(LocalServerState::Checking)]);
    checked(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [standing(LocalServerState::Ready { pictures: true })]
    );
    let serving = fence(&brain);
    for again in [SettingsOp::CheckLocalServer, save] {
        change(&mut brain, &mut link, again).await;
        checked(&mut brain, &mut link).await;
        assert_eq!(
            told(&mut frames),
            [
                standing(LocalServerState::Checking),
                standing(LocalServerState::Ready { pictures: true })
            ]
        );
        assert!(serving.open(), "an unchanged server keeps serving");
    }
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
    assert_eq!(brain.config.local_server(), Some(without.clone()));
    told(&mut frames);
    brain.open(&mut link).expect("a shell connected");
    let opened = told(&mut frames);
    let mut first = (opened.iter()).take_while(|f| !matches!(f, ControlToShell::Connections(_)));
    let saved = ControlToShell::LocalServer(Some(LocalServerView {
        server: without,
        state: LocalServerState::Checking,
    }));
    assert!(
        first.any(|frame| *frame == saved),
        "a new shell hears of the saved server before the accounts that may all be empty"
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

/// A model is a suggested one by its whole name, not by as much of it as is shown.
#[test]
fn a_longer_name_that_shows_as_a_suggested_model_is_not_one() {
    use super::{LocalTier, suggested};

    let file = "LFM3-VL-2B-Q4_K_M.gguf";
    let padded = format!("/models/{file}{}-other-Q8.gguf", " ".repeat(400));
    assert_eq!(id(&padded).shown().as_str(), file);
    assert_eq!(suggested(&id(&padded)), None);
    let exact = format!("/models/{file}");
    assert_eq!(suggested(&id(&exact)), Some(LocalTier::Light));
    assert_eq!(suggested(&id("gemma4:12b")), Some(LocalTier::Balanced));
}

fn row(model: &str) -> kumochi_protocol::message::LocalModelRow {
    kumochi_protocol::message::LocalModelRow {
        model: id(model),
        name: id(model).shown(),
        text_only: false,
        remote: false,
        tier: super::suggested(&id(model)),
    }
}

/// Handles events until no list is being read.
async fn read_out(brain: &mut Brain, link: &mut crate::runtime::Link<'_, '_>) {
    timeout(BOUND, async {
        while brain.local.list.is_some() {
            let event = brain.account.next().await;
            brain.account_input(event, Some(link)).expect("handled");
        }
    })
    .await
    .expect("the list was read");
}

#[tokio::test]
async fn only_the_matching_ollama_cancel_or_connection_loss_stops_a_stalled_job() {
    use std::cell::{Cell, RefCell};

    use kumochi_protocol::message::{
        ControlToShell, LoopbackAddress, OllamaModel, OllamaReply, OllamaRequest, PullState,
    };
    use tokio::sync::{Notify, mpsc};

    use crate::runtime::Link;
    use crate::runtime::data::DataQueue;

    thread_local! {
        static PEER: Cell<Option<LoopbackEndpoint>> = const { Cell::new(None) };
    }
    let (listener, endpoint) = bound().await;
    PEER.set(Some(endpoint));
    let scratch = Scratch::new("local-pull");
    let mut brain = test_support::brain(&scratch, "");
    brain.local.endpoint = |address| {
        assert_eq!(address, LoopbackAddress::OLLAMA);
        Ok(PEER.get().unwrap())
    };
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let pull = |id| OllamaRequest::Pull(id, OllamaModel::Light);
    for job in [1, 3] {
        brain.ollama(pull(job), &mut link).unwrap();
        let (mut socket, _) = timeout(BOUND, listener.accept()).await.unwrap().unwrap();
        crate::connections::local::tests::read_request(&mut socket).await;
        brain.ollama(pull(2), &mut link).unwrap();
        brain.ollama(OllamaRequest::Cancel(2), &mut link).unwrap();
        assert_eq!(
            told(&mut frames),
            [ControlToShell::Ollama(OllamaReply::Progress(
                2,
                PullState::Failed
            ))]
        );
        assert!(timeout(QUIET, socket.read(&mut [0])).await.is_err());
        if job == 1 {
            brain.ollama(OllamaRequest::Cancel(job), &mut link).unwrap();
            assert_eq!(
                told(&mut frames),
                [ControlToShell::Ollama(OllamaReply::Progress(
                    job,
                    PullState::Cancelled
                ))]
            );
        } else {
            brain.local.stop_pull();
        }
        assert_eq!(
            timeout(BOUND, socket.read(&mut [0]))
                .await
                .unwrap()
                .unwrap_or(0),
            0
        );
    }
}

/// Settings reads a server's models without saving anything. A newer request closes the one before
/// it, and only the last is answered, to the connection that made it. While the switch is off nothing is contacted.
#[tokio::test]
async fn settings_lists_a_servers_models_and_saves_nothing() {
    use std::cell::RefCell;

    use kumochi_protocol::message::{ControlToShell, LocalModelList, LoopbackAddress, SettingsOp};
    use tokio::sync::{Notify, mpsc};

    use crate::runtime::Link;
    use crate::runtime::data::DataQueue;

    let scratch = Scratch::new("local-list");
    let mut brain = test_support::brain(&scratch, "");
    brain.local.endpoint = LoopbackEndpoint::switched_off;
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let address = |endpoint: LoopbackEndpoint| {
        LoopbackAddress::new(&endpoint.to_string()).expect("an address")
    };
    let list = |endpoint| SettingsOp::ListLocalModels(address(endpoint));
    let (listener, endpoint) = bound().await;

    change(&mut brain, &mut link, list(endpoint)).await;
    assert_eq!(
        told(&mut frames),
        [ControlToShell::Error(ErrorKey::LocalOff.into())]
    );
    assert!(brain.local.list.is_none());
    assert!(timeout(QUIET, listener.accept()).await.is_err());

    brain.local.endpoint = LoopbackEndpoint::configured;
    // The recorded list, then a refusal: `llama-server` knows no `/api/tags`.
    tokio::spawn(async move {
        for answer in [LLAMA, b"HTTP/1.1 404 X\r\nContent-Length: 0\r\n\r\n"] {
            let (mut stream, _) = listener.accept().await.expect("accept");
            crate::connections::local::tests::read_request(&mut stream).await;
            stream.write_all(answer).await.expect("write");
        }
    });
    let (silent, replaced) = bound().await;
    change(&mut brain, &mut link, list(replaced)).await;
    let (mut asking, _) = timeout(BOUND, silent.accept())
        .await
        .expect("asked")
        .expect("accept");
    crate::connections::local::tests::read_request(&mut asking).await;
    change(&mut brain, &mut link, list(endpoint)).await;
    // Sooner than its own deadline would end it.
    let closed = timeout(Duration::from_secs(2), asking.read(&mut [0; 8])).await;
    assert_eq!(closed.expect("closed").unwrap_or(0), 0, "the replaced one");
    read_out(&mut brain, &mut link).await;
    let only = kumochi_protocol::message::LocalModelRow {
        text_only: true,
        ..row("local-model")
    };
    assert_eq!(
        told(&mut frames),
        [ControlToShell::LocalModels {
            address: address(endpoint),
            result: Ok(LocalModelList {
                rows: vec![only],
                more: false,
                memory: crate::platform::installed_memory(),
            }),
        }]
    );
    assert!(brain.config.local_server().is_none());
    assert_eq!(
        now(&brain),
        Availability::Unavailable(ErrorKey::LocalOff.into())
    );

    let (_held, off) = crate::connections::local::tests::unheard();
    change(&mut brain, &mut link, list(off)).await;
    read_out(&mut brain, &mut link).await;
    let unheard = ControlToShell::LocalModels {
        address: address(off),
        result: Err(ErrorKey::LocalNotAnswering.into()),
    };
    assert_eq!(told(&mut frames), [unheard]);

    change(&mut brain, &mut link, list(off)).await;
    let replaced = Event::LocalListed {
        generation: brain.local.generation - 1,
        result: Err(ErrorKey::LocalOff.into()),
    };
    brain
        .account_input(replaced, Some(&mut link))
        .expect("handled");
    assert!(brain.local.list.is_some(), "the newer one is still out");
    assert_eq!(told(&mut frames), []);

    brain.epoch += 1;
    read_out(&mut brain, &mut link).await;
    assert_eq!(told(&mut frames), [], "another connection asked");
    brain.close().await;
}

/// A long list is cut to what Settings is sent, keeping the saved and suggested models, and one of
/// long ids to what one frame holds, so an answer always arrives.
#[test]
fn a_long_model_list_keeps_the_saved_and_suggested_models() {
    use kumochi_protocol::frame::{self, Pipe};
    use kumochi_protocol::message::{ControlToShell, LocalModelList, LoopbackAddress};

    let address = LoopbackAddress::new("127.0.0.1:9").expect("an address");
    let cut = |models: &[String], saved: Option<&str>| {
        let list = LocalModelList {
            rows: models.iter().map(|model| row(model)).collect(),
            more: false,
            memory: super::Memory::Unknown,
        };
        let message = super::cut(address, list, saved.map(id).as_ref());
        frame::encode(&message, Pipe::Control).expect("one frame holds it");
        let ControlToShell::LocalModels {
            result: Ok(list), ..
        } = message
        else {
            panic!("a list");
        };
        let rows = list.rows.iter().map(|row| row.model.as_str().to_owned());
        (rows.collect::<Vec<_>>(), list.more)
    };
    let mut models: Vec<String> = (0..64).map(|n| format!("m{n}")).collect();
    assert_eq!(cut(&models, Some("m63")), (models.clone(), false));
    models.push("gemma4:12b".to_owned());
    let mut kept = vec!["m63".to_owned(), "gemma4:12b".to_owned()];
    kept.extend_from_slice(&models[..62]);
    assert_eq!(cut(&models, Some("m63")), (kept, true));

    // Copies of a light one push out neither the saved model nor a stronger one.
    let path = |n: usize, file: &str| {
        let folder = format!("/{n:04}");
        let rest = "f".repeat(1_024 - folder.len() - file.len() - 1);
        format!("{folder}{rest}/{file}")
    };
    let mut models: Vec<String> = (0..62).map(|n| path(n, "LFM3-VL-2B-Q4_K_M.gguf")).collect();
    models.push(path(62, "Inkling-2-Mini-UD-Q2_K_XL.gguf"));
    models.push(path(63, "mine.gguf"));
    let (rows, more) = cut(&models, Some(&models[63]));
    assert!(more);
    assert_eq!(rows[..2], [models[63].clone(), models[62].clone()]);
    assert_eq!(rows[2..], models[..rows.len() - 2]);

    let long = |n: usize| format!("{n:04}{}", "l".repeat(1_020));
    let models: Vec<String> = (0..64).map(long).collect();
    let (rows, more) = cut(&models, Some(&models[63]));
    assert!(more);
    assert_eq!(rows[0], models[63]);
    assert!(rows.len() > 50, "{}", rows.len());
    assert_eq!(rows[1..], models[..rows.len() - 1]);
}
