//! A message whose cloud model provably has no answer to give goes to the model on this computer.

use kumochi_protocol::message::{
    AssistantName, ConnectionKind, ControlToShell, DataToShell, DeliveryProof, Effort, ErrorKey,
    EventId, FallbackReason, GestureId, HistoryFailure, HistoryFailureCause, LocalModelId,
    ModelChoice, ModelInfo, ModelName, ModelSlug, Phase, RepeatHow, RunId, ThreadId, ThreadOp,
    UserError,
};

use super::super::fallback::{Proof, why};
use super::routes::jpeg;
use super::{Coordinator, Effect, Input, R, SendKey, StoreOp, engine_key};
use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
use crate::connections::local::{Failure as Local, endpoint::LoopbackEndpoint, named};
use crate::connections::model::error::RejectionOrigin;
use crate::context::window::Window;
use crate::context::{
    Built, ConnectionTag, InputItem, ModelRequest, Origin, Role, RunSnapshot, Screen,
};
use crate::coordinator::{
    Availability, CompactBuilt, ContextBuilt, HoldKey, HoldSnapshot, JobAsk, LeaseId, LocalArrival,
    PictureOrigin, Ready, TypedKey, Unbuilt, model_unavailable,
};
use crate::engines::{EngineFailure, Finish, TurnEvent};
use crate::store::{Failure, FellBack, Generation, Interruption, RunEnd, UnsentScreen};

const MAIN: ThreadId = ThreadId(1);
const KEY: ConnectionKind = ConnectionKind::AnthropicKey;
const LOCAL: ConnectionKind = ConnectionKind::LocalChat;
const SERVER: &str = "127.0.0.1:1";

/// Every reason that falls back, as sent nothing, as never connected and as refused; every other key
/// never does. Only a connection that couldn't be opened reads as unreachable, and only a message turned
/// away as an outage. Mutations: let
/// `ModelUnavailable` or `RequestRefused` through; take `Unproven` as refused; call every unsent turn
/// unreachable.
#[test]
fn only_a_known_outage_or_refusal_with_no_answer_falls_back() {
    use FallbackReason::{
        KeyRefused, NotWorking, OutOfCredit, Outage, PlanUnavailable, PlanUsedUp, SignedOut,
        Unavailable, Unreachable,
    };

    let falls_back = [
        (ErrorKey::SignInNeeded, SignedOut),
        (ErrorKey::ConnectionNeeded, SignedOut),
        (ErrorKey::SessionEnded, SignedOut),
        (ErrorKey::RenewalUnconfirmed, SignedOut),
        (ErrorKey::CredentialsUnavailable, SignedOut),
        (ErrorKey::AccountRefused, SignedOut),
        (ErrorKey::ClaudeCodeSignedOut, SignedOut),
        (ErrorKey::UsageLimit, PlanUsedUp),
        (ErrorKey::PlanNotEnabled, PlanUnavailable),
        (ErrorKey::PlanUnavailable, PlanUnavailable),
        (ErrorKey::AccountMisconfigured, PlanUnavailable),
        (ErrorKey::AnthropicKeyRejected, KeyRefused),
        (ErrorKey::AnthropicCredit, OutOfCredit),
        (ErrorKey::AnthropicBilling, FallbackReason::AnthropicBilling),
        (
            ErrorKey::AnthropicPermission,
            FallbackReason::AnthropicPermission,
        ),
        (ErrorKey::TrustStoreUnavailable, Unreachable),
        (ErrorKey::ClaudeCodeCleanupPending, NotWorking),
        (ErrorKey::ClaudeCodeNotFound, NotWorking),
        (ErrorKey::ClaudeCodeUnsupported, NotWorking),
        (ErrorKey::ClaudeCodeFailed, NotWorking),
        (ErrorKey::ClaudeCodeUnavailable, NotWorking),
        (ErrorKey::ClaudeCodeAuth, NotWorking),
        (ErrorKey::ClaudeCodeAccess, NotWorking),
        (ErrorKey::ClaudeCodeBilling, NotWorking),
        (ErrorKey::ClaudeCodeRateLimited, NotWorking),
        (ErrorKey::ClaudeCodeInvalid, NotWorking),
        (ErrorKey::ClaudeCodeOverloaded, NotWorking),
        (
            ErrorKey::AnthropicSpendLimit,
            FallbackReason::AnthropicSpendLimit,
        ),
    ];
    let by_proof = [
        (Proof::Unsent, Unavailable),
        (Proof::Unreachable, Unreachable),
        (Proof::Refused, Outage),
    ];
    let by_the_proof = [
        ErrorKey::AccountOffline,
        ErrorKey::ChatGptPlanOffline,
        ErrorKey::AnthropicBusy,
        ErrorKey::AnthropicUnreachable,
        ErrorKey::AnthropicRateLimited,
    ];
    for key in ErrorKey::ALL {
        let row = falls_back.iter().find(|(listed, _)| *listed == key);
        for (proof, offline) in by_proof {
            let expected = if by_the_proof.contains(&key) {
                Some(offline)
            } else {
                row.map(|(_, why)| *why)
            };
            assert_eq!(why(key, proof), expected, "{key:?} {proof:?}");
        }
    }
    for (delivery, failure, proof) in [
        (None, unreachable(), None),
        (Some(DeliveryProof::Unproven), overloaded(), None),
        (Some(DeliveryProof::PartialAnswer), overloaded(), None),
        (
            Some(DeliveryProof::NotAccepted),
            overloaded(),
            Some(Proof::Refused),
        ),
        (
            Some(DeliveryProof::NotSent),
            unreachable(),
            Some(Proof::Unreachable),
        ),
        (
            Some(DeliveryProof::NotSent),
            EngineFailure::Stream(crate::connections::model::error::Failure::Unreachable),
            Some(Proof::Unreachable),
        ),
        (
            Some(DeliveryProof::NotSent),
            EngineFailure::Access(None),
            Some(Proof::Unsent),
        ),
    ] {
        assert_eq!(Proof::of(delivery, &failure), proof, "{delivery:?}");
    }
}

fn info(slug: &str, name: &str) -> ModelInfo {
    ModelInfo {
        slug: ModelSlug::new(slug).expect("slug"),
        display_name: ModelName::new(name).expect("name"),
        supported_efforts: None,
    }
}

fn ready(kind: ConnectionKind, tag: u64, model: ModelInfo) -> Input {
    Input::Engines(
        kind,
        Availability::Ready(Ready {
            connection: ConnectionTag(tag),
            models: vec![model],
            trusted_draw: false,
            images: Some(Vec::new()),
        }),
    )
}

fn arrival(model: &str) -> LocalArrival {
    let endpoint = LoopbackEndpoint::for_tests(SERVER);
    let model = LocalModelId::new(model).expect("id");
    LocalArrival {
        tag: named(endpoint, &model).tag.0,
        endpoint,
        served: Some(crate::coordinator::Served::plain(model.as_str())),
        model,
        screen: false,
    }
}

/// The local server serves `model`, as the runtime reports it.
fn serve(core: &mut Coordinator, model: &str) {
    let local = arrival(model);
    let name = named(local.endpoint, &local.model);
    core.set_local_arrival(Some(local));
    core.handle(ready(LOCAL, name.tag.0, info(name.slug.as_str(), "Qwen")))
        .expect("never stale");
}

/// It stays the saved server, and a turn may arrive under it.
fn stop_serving(core: &mut Coordinator) {
    core.handle(Input::Engines(
        LOCAL,
        Availability::Unavailable(ErrorKey::LocalNotAnswering.into()),
    ))
    .expect("never stale");
}

/// The key's model listed, and no local server.
fn alone() -> Coordinator {
    let mut core = Coordinator::new(MAIN, ThreadId(3), RunId(9), Vec::new());
    core.handle(ready(KEY, 5, info("sonnet", "Sonnet")))
        .expect("never stale");
    core
}

/// The key's model listed, and the local server ready.
fn core() -> Coordinator {
    let mut core = alone();
    serve(&mut core, "m");
    core
}

/// Run 10 typed in `thread`, stored, with its first build out.
fn typed(core: &mut Coordinator, thread: Option<ThreadId>) {
    core.handle(Input::Turn {
        turn: 1,
        thread,
        text: "hi".into(),
    })
    .expect("a turn is never stale");
    core.handle(Input::TurnStored { run: R }).expect("current");
}

fn choice(connection: ConnectionKind, model: &str) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(model).expect("slug"),
        effort: Effort::Low,
        connection,
    }
}

fn request() -> ModelRequest {
    ModelRequest {
        choice: None,
        instructions: String::new(),
        input: Vec::new(),
        tools: Vec::new(),
    }
}

/// What a message in Kumo's chat reads: the key's model.
fn defaults() -> RunSnapshot {
    RunSnapshot {
        origin: Origin::Kumo,
        assistant: AssistantName::new("Kumo").expect("name"),
        user: None,
        choice: Some(choice(KEY, "sonnet")),
        connection: ConnectionTag(5),
        help_instructions: None,
    }
}

/// The current build's result, on the key's model for a run's first.
fn build(core: &Coordinator, result: Result<(), Unbuilt>) -> Input {
    Input::ContextBuilt(ContextBuilt {
        key: engine_key(core, R),
        snapshot: Some(defaults()),
        result: result.map(|()| Built {
            left_out: false,
            request: request(),
            sources: vec![MAIN],
        }),
    })
}

fn grant(core: &mut Coordinator) {
    let key = SendKey::Build(engine_key(core, R));
    let effects = core
        .handle(Input::SendReady { key, hold: None })
        .expect("current");
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Grant(_)))
    );
}

/// Run 10 in `thread` on the key's model, its first request granted.
fn sending(core: &mut Coordinator, thread: Option<ThreadId>) {
    typed(core, thread);
    let built = build(core, Ok(()));
    core.handle(built).expect("current");
    grant(core);
}

fn finish(core: &mut Coordinator, failure: EngineFailure) -> Vec<Effect> {
    let key = engine_key(core, R);
    core.handle(Input::Engine {
        key,
        event: TurnEvent::Finished(Finish::Failed(failure)),
    })
    .expect("current")
}

fn refusal(status: u16, origin: RejectionOrigin) -> EngineFailure {
    refusal_with_body(status, origin, &[])
}

fn refusal_with_body(status: u16, origin: RejectionOrigin, body: &[u8]) -> EngineFailure {
    let body = kumochi_protocol::Secret::new(zeroize::Zeroizing::new(body.to_vec()));
    let mut refusal = ProviderFailure::answered(status, body).expect("a refusal");
    refusal.origin = origin;
    EngineFailure::Anthropic(Anthropic::Provider(refusal))
}

fn unreachable() -> EngineFailure {
    EngineFailure::Anthropic(Anthropic::Unreachable)
}

fn overloaded() -> EngineFailure {
    refusal(529, RejectionOrigin::Whole)
}

/// What a move in Kumo's chat to model `m` for `why` does: it closes the cloud attempt, writes the
/// move and tells the shell nothing.
fn moves(why: FallbackReason) -> Vec<Effect> {
    moves_in(MAIN, why)
}

fn moves_in(thread: ThreadId, why: FallbackReason) -> Vec<Effect> {
    vec![
        Effect::CancelEngine { run: R },
        Effect::Store(StoreOp::FallBack {
            thread,
            run: R,
            local: arrival("m"),
            moved: FellBack {
                why,
                from: KEY,
                model: ModelName::new("Qwen").expect("name"),
                without_screen: false,
            },
        }),
    ]
}

fn stored(core: &mut Coordinator) -> Vec<Effect> {
    let thread = core.current.live().expect("live").thread;
    core.handle(Input::FellBack {
        thread,
        run: R,
        stored: true,
    })
    .expect("current")
}

fn error_of(effects: &[Effect]) -> Option<UserError> {
    effects.iter().find_map(|effect| match effect {
        Effect::Control(kumochi_protocol::message::ControlToShell::RunState {
            phase: Phase::Failed,
            error,
            ..
        }) => error.clone(),
        _ => None,
    })
}

fn end_of(effects: &[Effect]) -> Option<RunEnd> {
    effects.iter().find_map(|effect| match effect {
        Effect::Store(StoreOp::EndRun { end, .. }) => Some(*end),
        _ => None,
    })
}

/// A refusal after the whole upload and an unopened connection move the run, and once the move is
/// stored the same run builds on the local server alone, with a fresh deadline. Mutations: tell
/// the shell; build before the store answers; keep the cloud's route or choice.
#[test]
fn a_refused_or_unsent_message_goes_on_under_the_local_model() {
    use FallbackReason::{AnthropicBilling, AnthropicSpendLimit, KeyRefused, Outage, Unreachable};

    let refused = |status| refusal(status, RejectionOrigin::Whole);
    for (failure, why) in [
        (refused(401), KeyRefused),
        (refused(402), AnthropicBilling),
        (
            refusal_with_body(
                400,
                RejectionOrigin::Whole,
                br#"{"type":"error","error":{"type":"invalid_request_error","message":"You have reached your specified API usage limits."}}"#,
            ),
            AnthropicSpendLimit,
        ),
        (
            refusal_with_body(
                429,
                RejectionOrigin::Whole,
                include_bytes!("../../fixtures/anthropic/spend-limit.json"),
            ),
            AnthropicSpendLimit,
        ),
        (refused(429), Outage),
        (refused(500), Outage),
        (refused(503), Outage),
        (refused(529), Outage),
        (unreachable(), Unreachable),
    ] {
        let mut core = core();
        sending(&mut core, Some(MAIN));
        let late = engine_key(&core, R);
        assert_eq!(
            finish(&mut core, failure.clone()),
            moves(why),
            "{failure:?}"
        );
        assert!(core.current.live().expect("still going").build.is_none());

        let effects = stored(&mut core);
        assert_eq!(
            effects[0],
            Effect::Data(DataToShell::EventsChanged { thread: MAIN })
        );
        assert_eq!(
            effects[1],
            Effect::Control(ControlToShell::MovedToLocal {
                run: R,
                model: ModelName::new("Qwen").expect("name"),
            })
        );
        assert!(matches!(effects[2], Effect::ArmDeadlineAt { run: R, .. }));
        let [Effect::Store(StoreOp::BuildContext(build_on))] = &effects[3..] else {
            panic!("{failure:?}: {effects:?}");
        };
        let snapshot = build_on.snapshot.as_ref().expect("the run's own");
        let name = named(arrival("m").endpoint, &arrival("m").model);
        assert_eq!(snapshot.choice, Some(choice(LOCAL, name.slug.as_str())));
        assert_eq!(snapshot.connection, name.tag);
        assert!(!build_on.first, "its own choice is never read again");

        let built = build(&core, Ok(()));
        let effects = core.handle(built).expect("current");
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::StartEngine { .. })),
            "{failure:?}: {effects:?}"
        );
        assert_eq!(core.route_kind(R), Some(LOCAL));
        assert!(
            core.handle(Input::Engine {
                key: late,
                event: TurnEvent::TextDelta("late".into()),
            })
            .is_err(),
            "the cloud attempt is over"
        );
    }
}

/// Each condition that keeps a message off the local model, one at a time: the run then ends
/// exactly as it does with no local server at all. Mutation: drop any one of them.
#[test]
fn anything_short_of_the_whole_rule_ends_the_run_as_it_does_with_no_local_model() {
    type Change = fn(&mut Coordinator);
    type Case = (&'static str, Option<ThreadId>, Change, EngineFailure);
    fn nothing(_: &mut Coordinator) {}
    fn says(core: &mut Coordinator, event: TurnEvent) {
        let key = engine_key(core, R);
        core.handle(Input::Engine { key, event }).expect("current");
    }
    let cases: Vec<Case> = vec![
        (
            "refused before the upload ended",
            Some(MAIN),
            nothing,
            refusal(529, RejectionOrigin::Unproven),
        ),
        (
            "a cut or unreadable refusal",
            Some(MAIN),
            nothing,
            refusal(529, RejectionOrigin::AfterUpload),
        ),
        (
            "an error inside a stream",
            Some(MAIN),
            nothing,
            refusal(200, RejectionOrigin::Unproven),
        ),
        (
            "a connection lost after a write",
            Some(MAIN),
            nothing,
            EngineFailure::Anthropic(Anthropic::Transport),
        ),
        (
            "a wrong request",
            Some(MAIN),
            nothing,
            refusal(400, RejectionOrigin::Whole),
        ),
        (
            "a word of an answer",
            Some(MAIN),
            |core| says(core, TurnEvent::TextDelta("Hel".into())),
            overloaded(),
        ),
        (
            "a tool call",
            Some(MAIN),
            |core| {
                says(
                    core,
                    TurnEvent::ToolCallStarted {
                        call: crate::engines::CallId::new("call").expect("id"),
                        name: crate::engines::ToolName::SearchHistory,
                    },
                );
            },
            overloaded(),
        ),
    ];
    for (name, thread, before, failure) in cases {
        let ends = |start: fn() -> Coordinator| {
            let mut core = start();
            sending(&mut core, thread);
            before(&mut core);
            finish(&mut core, failure.clone())
        };
        let today = ends(alone);
        assert!(end_of(&today).is_some(), "{name}: {today:?}");
        assert_eq!(ends(core), today, "{name}");
    }

    let mut today = alone();
    sending(&mut today, Some(MAIN));
    let today = finish(&mut today, overloaded());
    assert_eq!(
        error_of(&today).map(|error| error.key()),
        Some(ErrorKey::AnthropicBusy)
    );
    let changes: [(&str, Change); 3] = [
        ("gone", stop_serving),
        ("another model", |core| serve(core, "other")),
        ("back again as another", |core| {
            stop_serving(core);
            serve(core, "other");
        }),
    ];
    for (name, change) in changes {
        let mut core = core();
        sending(&mut core, Some(MAIN));
        change(&mut core);
        assert_eq!(finish(&mut core, overloaded()), today, "{name}");
    }
}

/// A server that came up after the message changes nothing for it, whether or not it was saved before.
/// Mutation: count a saved server as one that was ready.
#[test]
fn a_message_never_moves_to_a_server_that_came_up_after_it() {
    let mut today = alone();
    sending(&mut today, Some(MAIN));
    let today = finish(&mut today, overloaded());
    for saved in [false, true] {
        let mut late = alone();
        if saved {
            serve(&mut late, "m");
            stop_serving(&mut late);
        }
        sending(&mut late, Some(MAIN));
        serve(&mut late, "m");
        assert_eq!(finish(&mut late, overloaded()), today, "saved: {saved}");
    }
}

/// A message repeated behind another task's answer moves only to a server that was ready as it was
/// repeated, not to one that was only saved then and came up before the task gave way. Mutation: take
/// the saved server for a ready one at promotion.
#[test]
fn a_repeat_behind_a_task_moves_only_to_a_server_that_was_ready_as_it_came() {
    let other = RunId(R.0 - 1);
    for was_ready in [true, false] {
        let mut core = Coordinator::new(MAIN, ThreadId(3), RunId(other.0 - 1), Vec::new());
        core.handle(ready(KEY, 5, info("sonnet", "Sonnet")))
            .expect("never stale");
        serve(&mut core, "m");
        core.handle(Input::Turn {
            turn: 1,
            thread: Some(ThreadId(2)),
            text: "hi".into(),
        })
        .expect("a turn is never stale");
        core.handle(Input::TurnStored { run: other })
            .expect("current");
        if !was_ready {
            stop_serving(&mut core);
        }
        let working = core.working_task();
        assert!(working.is_some());
        core.handle(Input::Repeat {
            turn: 2,
            thread: MAIN,
            event: EventId(5),
            how: RepeatHow::TryAgain,
            working,
            sent_on: None,
        })
        .expect("admitted");
        serve(&mut core, "m");
        core.handle(Input::TurnStored { run: R }).expect("promoted");
        let built = build(&core, Ok(()));
        core.handle(built).expect("current");
        grant(&mut core);
        let effects = finish(&mut core, overloaded());
        if was_ready {
            assert_eq!(effects, moves(FallbackReason::Outage));
        } else {
            assert!(end_of(&effects).is_some(), "{effects:?}");
        }
    }
}

/// A check that reads another context size, or none, while the message is out leaves the same server,
/// so the message still moves there. A server whose size isn't known is asked for it before anything
/// is built, and a message too long for it ends there. Mutation: compare the size too.
#[test]
fn a_message_moves_to_the_same_server_whatever_its_context_and_must_fit_it() {
    let sized = |size| crate::coordinator::Served {
        window: Window::of(Some(size)),
        ..crate::coordinator::Served::plain("m")
    };
    for served in [None, Some(sized(8_192))] {
        let mut core = core();
        sending(&mut core, Some(MAIN));
        core.set_local_arrival(Some(LocalArrival {
            served: served.clone(),
            ..arrival("m")
        }));
        let effects = finish(&mut core, unreachable());
        assert_eq!(effects, moves(FallbackReason::Unreachable), "{served:?}");
    }

    let mut core = core();
    let unsized_yet = LocalArrival {
        served: None,
        ..arrival("m")
    };
    core.set_local_arrival(Some(unsized_yet.clone()));
    sending(&mut core, Some(MAIN));
    finish(&mut core, unreachable());
    stored(&mut core);
    assert_eq!(core.local_slow_at(), None);
    let key = engine_key(&core, R);
    let built = build(&core, Err(Unbuilt::Unsized));
    let asked = core.handle(built).expect("current");
    assert!(core.local_slow_at().is_some(), "from the local model on");
    assert!(asked.contains(&Effect::SizeLocal {
        key,
        local: unsized_yet
    }));
    core.handle(Input::LocalSized {
        key,
        served: Ok(sized(4_096)),
    })
    .expect("current");
    let built = build(&core, Err(Unbuilt::TooLarge { room: None }));
    let effects = core.handle(built).expect("current");
    assert_eq!(
        error_of(&effects).map(|error| error.key()),
        Some(ErrorKey::LocalTooLong)
    );
    assert!(end_of(&effects).is_some());
}

/// A picture the person chose to send, or took back, keeps its message with the model it was for,
/// whether or not a cloud model may have read it. Mutation: let any picture's message move.
#[test]
fn a_message_sent_for_its_picture_stays_with_the_model_it_was_sent_for() {
    let key = TypedKey { epoch: 0, turn: 1 };
    for (origin, screen) in [
        (PictureOrigin::Typed(key), picture()),
        (PictureOrigin::Attached(key), Screen::Image(jpeg())),
        (PictureOrigin::Hold(HOLD), Screen::Withdrawn),
    ] {
        for told in [false, true] {
            let mut core = core();
            sending(&mut core, Some(MAIN));
            let run = core.current.live_mut().expect("live");
            run.sent_screen("sonnet", screen.clone());
            let kept = run.screen.as_mut().expect("just put");
            (kept.origin, kept.told) = (origin, told);
            let effects = finish(&mut core, unreachable());
            assert!(end_of(&effects).is_some(), "{origin:?} {told}: {effects:?}");
        }
    }
}

const HOLD: HoldKey = HoldKey {
    epoch: 7,
    gesture: GestureId(11),
};

fn picture() -> Screen {
    Screen::Picture(jpeg(), None, crate::context::Geometry::FIXTURE)
}

fn out(kind: ConnectionKind, reason: ErrorKey) -> Input {
    Input::Engines(kind, Availability::Unavailable(reason.into()))
}

/// A hold in `thread` on the key's model, its choice read.
fn hold(core: &Coordinator, thread: ThreadId) -> HoldSnapshot {
    let Ok(StoreOp::ReadHold(read)) = core.prepare_hold(
        HOLD,
        Some(thread),
        1,
        defaults(),
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    ) else {
        panic!("a hold is read")
    };
    let mut snapshot = read.snapshot;
    snapshot.generation = Some(Generation(0));
    snapshot
}

/// Run 10 spoken in Kumo's chat with `screen`, stored, its first build out.
fn spoken(core: &mut Coordinator, screen: Option<Screen>) {
    spoken_in(core, MAIN, screen);
}

fn spoken_in(core: &mut Coordinator, thread: ThreadId, screen: Option<Screen>) {
    let hold = hold(core, thread);
    core.submit_hold(hold, "hi".into(), screen)
        .expect("admitted");
    core.handle(Input::TurnStored { run: R }).expect("current");
}

/// The first build of a spoken run, whose turn is the request's one item.
fn spoken_build(core: &Coordinator) -> Input {
    let Input::ContextBuilt(mut done) = build(core, Ok(())) else {
        unreachable!("a build")
    };
    done.snapshot = None;
    let live = core.current.live().expect("live");
    let made = done.result.as_mut().expect("built");
    made.request.choice = live.snapshot.as_ref().and_then(|kept| kept.choice.clone());
    made.request.input = vec![said(Role::User, "hi")];
    Input::ContextBuilt(done)
}

fn said(role: Role, text: &str) -> InputItem {
    InputItem::Message {
        role,
        text: text.to_owned(),
    }
}

const CANT_SEE: &str = "The screen was not included: this model can't be sent images.";

/// The moved run's request to the local server, granted there. The shell hears nothing of a
/// screenshot by it.
fn local_request(core: &mut Coordinator) -> Vec<InputItem> {
    let effects = core.handle(spoken_build(core)).expect("current");
    let told =
        |effect: &Effect| matches!(effect, Effect::Control(ControlToShell::HoldScreen { .. }));
    assert!(!effects.iter().any(told), "{effects:?}");
    let input = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::StartEngine { request, .. } => Some(request.request.input.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no request: {effects:?}"));
    assert_eq!(core.route_kind(R), Some(LOCAL));
    grant(core);
    input
}

/// A spoken message moves as a typed one does and stays stoppable by its hold, whichever comes first,
/// its request's failure or its model going out. Mutation: keep the hold's old choice.
#[test]
fn a_spoken_message_goes_on_under_the_local_model() {
    let refused = refusal(429, RejectionOrigin::Whole);
    for (failure, why) in [
        (refused, FallbackReason::Outage),
        (unreachable(), FallbackReason::Unreachable),
    ] {
        let mut core = core();
        spoken(&mut core, None);
        core.handle(spoken_build(&core)).expect("current");
        grant(&mut core);
        assert_eq!(finish(&mut core, failure), moves(why));
        core.handle(out(KEY, ErrorKey::AnthropicUnreachable))
            .expect("never stale");
        let effects = stored(&mut core);
        let Some(Effect::Store(StoreOp::BuildContext(build_on))) = effects.last() else {
            panic!("{effects:?}");
        };
        assert_eq!(build_on.control.check(), Ok(()), "the read may run");
        assert_eq!(local_request(&mut core), [said(Role::User, "hi")]);
        let ended = core.cancel_hold(HOLD);
        assert_eq!(
            end_of(&ended),
            Some(RunEnd::Interrupted(Interruption::Stop))
        );
    }
}

/// The person ending a spoken message is final, just before its cloud model fails or while it moves:
/// Esc, Stop, a newer hold, or another model picked for the chat, which cancels the hold and leaves
/// its run to end. The local model is never asked. Mutation: let a cancelled hold's message move.
#[test]
fn a_spoken_message_the_person_ended_never_reaches_the_local_model() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Ends {
        Esc,
        Stop,
        Newer,
        Picked,
    }
    let asks_local = |effects: &[Effect]| {
        effects.iter().any(|effect| match effect {
            Effect::Store(StoreOp::FallBack { .. }) => true,
            Effect::Store(StoreOp::BuildContext(build)) => build.key.run == R,
            _ => false,
        })
    };
    for ends in [Ends::Esc, Ends::Stop, Ends::Newer, Ends::Picked] {
        for moving in [false, true] {
            let mut core = core();
            spoken(&mut core, None);
            core.handle(spoken_build(&core)).expect("current");
            grant(&mut core);
            let failed = Input::Engine {
                key: engine_key(&core, R),
                event: TurnEvent::Finished(Finish::Failed(unreachable())),
            };
            if moving {
                let effects = core.handle(failed.clone()).expect("current");
                assert_eq!(effects, moves(FallbackReason::Unreachable));
            }
            match ends {
                Ends::Esc => drop(core.cancel_hold(HOLD)),
                Ends::Stop => {
                    let revealed = Vec::new();
                    core.handle(Input::Stop { run: R, revealed })
                        .expect("current");
                }
                Ends::Newer => {
                    let mut newer = hold(&core, MAIN);
                    newer.key.gesture = GestureId(12);
                    core.submit_hold(newer, "never mind".into(), None)
                        .expect("admitted");
                }
                Ends::Picked => {
                    core.handle(Input::ThreadOp(ThreadOp::SetModel {
                        request: 1,
                        thread: MAIN,
                        choice: Some(choice(KEY, "opal")),
                    }))
                    .expect("never stale");
                }
            }
            let late = if moving {
                Input::FellBack {
                    thread: MAIN,
                    run: R,
                    stored: true,
                }
            } else {
                failed
            };
            let effects = core.handle(late).unwrap_or_default();
            if ends == Ends::Picked && moving {
                core.handle(spoken_build(&core)).expect("current");
                let key = SendKey::Build(engine_key(&core, R));
                let effects = core
                    .handle(Input::SendReady { key, hold: None })
                    .expect("current");
                assert!(end_of(&effects).is_some(), "{effects:?}");
            } else {
                assert!(!asks_local(&effects), "{ends:?} {moving}: {effects:?}");
                assert_ne!(core.current_run(), Some(R), "{ends:?} {moving}");
            }
        }
    }

    let mut core = core();
    let held = hold(&core, MAIN);
    core.handle(out(KEY, ErrorKey::AnthropicKeyRejected))
        .expect("never stale");
    assert!(core.admits_hold(&held));
    held.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(core.submit_hold(held, "hi".into(), None), Err(()), "Esc");
}

/// What became of a spoken message's screenshot when its cloud model failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picture {
    /// The key was refused before the screenshot was let go.
    Kept,
    /// It was let go, but no connection opened, and the send says it wrote nothing before the
    /// failure arrives.
    UnsentFirst,
    /// The same, with the failure first.
    FailedFirst,
    /// The provider read it, and refused the message.
    Refused,
}

/// Lets run 10's screenshot go with its first request.
fn let_go(core: &mut Coordinator) -> LeaseId {
    let key = SendKey::Build(engine_key(core, R));
    let asked = core
        .handle(Input::SendReady { key, hold: None })
        .expect("current");
    let [Effect::Store(StoreOp::GrantScreen { lease }), ..] = asked[..] else {
        panic!("the picture's own authorization: {asked:?}");
    };
    let result = Ok(());
    let granted = core
        .handle(Input::ScreenGrantStored { lease, result })
        .expect("current");
    granted
        .iter()
        .find_map(|effect| match effect {
            Effect::Grant(lease) => Some(*lease),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no grant: {granted:?}"))
}

/// A screenshot stays behind when its spoken message moves, and history says only what's known of
/// it: one never let go, or let go for a send that wrote nothing, is recorded as unsent once, in
/// whichever order that send and its failure arrive, and one a refused request carried is recorded
/// as sent. Nothing says the model can't take pictures except to the local model, which gets the
/// words alone. Mutations: keep the picture; record a sent one as unsent; tell the shell of it;
/// keep the cloud's recipient.
#[test]
fn a_spoken_message_leaves_its_screenshot_behind() {
    for sent in [
        Picture::Kept,
        Picture::UnsentFirst,
        Picture::FailedFirst,
        Picture::Refused,
    ] {
        let mut core = core();
        if sent == Picture::Refused {
            let Availability::Ready(mut local) = core.availability_of(LOCAL).clone() else {
                unreachable!()
            };
            let slug = local.models[0].slug.clone();
            local.images = Some(vec![slug.clone()]);
            core.handle(Input::Engines(LOCAL, Availability::Ready(local)))
                .unwrap();
            assert!(core.takes_pictures(LOCAL, &slug));
        }
        core.handle(Input::Engines(
            KEY,
            Availability::Ready(Ready {
                connection: ConnectionTag(5),
                models: vec![info("sonnet", "Sonnet")],
                trusted_draw: false,
                images: Some(vec![ModelSlug::new("sonnet").expect("slug")]),
            }),
        ))
        .expect("never stale");
        spoken(&mut core, Some(picture()));
        core.handle(spoken_build(&core)).expect("current");
        let mut effects = Vec::new();
        if sent == Picture::Kept {
            effects.extend(
                core.handle(out(KEY, ErrorKey::AnthropicKeyRejected))
                    .expect("never stale"),
            );
        } else {
            let lease = let_go(&mut core);
            assert!(core.current.live().expect("live").exposed());
            if sent == Picture::UnsentFirst {
                let unsent = Input::SendUnsent { lease };
                effects.extend(core.handle(unsent).expect("its lease is out"));
            }
            let failure = if sent == Picture::Refused {
                refusal(402, RejectionOrigin::Whole)
            } else {
                unreachable()
            };
            effects.extend(finish(&mut core, failure));
            assert!(!core.current.live().expect("live").exposed());
            let settled = match sent {
                Picture::FailedFirst => Some(Input::SendUnsent { lease }),
                Picture::Refused => Some(Input::SendSettled { lease }),
                Picture::Kept | Picture::UnsentFirst => None,
            };
            if let Some(settled) = settled {
                effects.extend(core.handle(settled).expect("its lease is out"));
            }
        }
        assert_eq!(end_of(&effects), None, "{sent:?}: {effects:?}");
        effects.extend(stored(&mut core));
        assert_eq!(
            local_request(&mut core),
            [said(Role::User, "hi"), said(Role::Developer, CANT_SEE)],
            "{sent:?}"
        );
        effects.extend(core.cancel_hold(HOLD));
        let count = |found: fn(&Effect) -> bool| effects.iter().filter(|e| found(e)).count();
        let unsent = count(|effect| {
            matches!(
                effect,
                Effect::Store(StoreOp::RepairScreen {
                    run: R,
                    correction: UnsentScreen::Unsent
                })
            )
        });
        assert_eq!(
            unsent,
            usize::from(sent != Picture::Refused),
            "{sent:?}: {effects:?}"
        );
        let went = count(|effect| matches!(effect, Effect::Store(StoreOp::SentScreen { run: R })));
        assert_eq!(
            went,
            usize::from(sent == Picture::Refused),
            "{sent:?}: {effects:?}"
        );
        let cant_see = count(|effect| {
            matches!(
                effect,
                Effect::Store(
                    StoreOp::CantSeeScreen { .. }
                        | StoreOp::EndRun {
                            screen: Some(_),
                            ..
                        }
                ) | Effect::Control(ControlToShell::HoldScreen { .. })
            )
        });
        assert_eq!(cant_see, 0, "{sent:?}: {effects:?}");
    }
}

/// The peek names the model a message moved to, even when the local server went out or serves
/// another one before the store answers. Its ten seconds without a word start with the local model,
/// not with the cloud one. Mutations: name what's ready then;
/// let the cloud model's failure end that wait before it starts.
#[test]
fn the_shell_hears_the_model_a_message_moved_to_whatever_is_ready_by_then() {
    for replaced in [false, true] {
        let mut core = core();
        sending(&mut core, Some(MAIN));
        assert_eq!(core.local_slow_at(), None);
        finish(&mut core, unreachable());
        core.handle(Input::Engines(LOCAL, Availability::Finding))
            .expect("never stale");
        if replaced {
            let other = arrival("other");
            let name = named(other.endpoint, &other.model);
            core.set_local_arrival(Some(other));
            core.handle(ready(LOCAL, name.tag.0, info(name.slug.as_str(), "Gemma")))
                .expect("never stale");
        }
        let effects = stored(&mut core);
        assert!(
            effects.contains(&Effect::Control(ControlToShell::MovedToLocal {
                run: R,
                model: ModelName::new("Qwen").expect("name"),
            })),
            "{replaced}: {effects:?}"
        );
    }
}

/// A hold in Kumo's chat starts while its cloud model is known to be out, or goes out under it, and
/// its message moves before anything is sent. Mutations: admit only a model that answers; let the
/// change cancel the hold; leave the screenshot out of what the line is told.
#[test]
fn a_hold_whose_model_is_out_is_answered_by_the_local_one() {
    let reason = ErrorKey::AnthropicKeyRejected;
    for before in [false, true] {
        for screen in [None, Some(picture())] {
            let mut core = core();
            if before {
                core.handle(out(KEY, reason)).expect("never stale");
            }
            let held = hold(&core, MAIN);
            if !before {
                let now = Availability::Unavailable(reason.into());
                assert!(!core.hold_availability_changes(KEY, &now, Some(&held)));
                core.handle(out(KEY, reason)).expect("never stale");
            }
            assert!(core.admits_hold(&held), "before: {before}");
            let pictured = screen.is_some();
            core.submit_hold(held, "hi".into(), screen)
                .expect("admitted");
            core.handle(Input::TurnStored { run: R }).expect("current");
            let effects = core.handle(spoken_build(&core)).expect("current");
            let mut moved = moves(FallbackReason::KeyRefused);
            let Effect::Store(StoreOp::FallBack { moved: line, .. }) = &mut moved[1] else {
                unreachable!("a move is stored")
            };
            line.without_screen = pictured;
            assert!(
                effects.ends_with(&moved[1..]),
                "{before} {pictured}: {effects:?}"
            );
            stored(&mut core);
            let mut asked = vec![said(Role::User, "hi")];
            asked.extend(pictured.then(|| said(Role::Developer, CANT_SEE)));
            assert_eq!(local_request(&mut core), asked, "{before} {pictured}");
        }
    }
}

/// A hold whose turn already says why its screen isn't there moves with a line that doesn't say so
/// again. Mutation: tell the line of any screen the hold had.
#[test]
fn a_moved_hold_says_once_that_its_screen_was_left_out() {
    use kumochi_protocol::message::ScreenClass;

    for class in [ScreenClass::ModelCantSee, ScreenClass::NotReady] {
        let mut core = core();
        let reason = ErrorKey::AnthropicKeyRejected;
        core.handle(out(KEY, reason)).expect("never stale");
        spoken(&mut core, Some(Screen::PictureNotIncluded(class)));
        let effects = core.handle(spoken_build(&core)).expect("current");
        let moved = moves(FallbackReason::KeyRefused);
        assert!(effects.ends_with(&moved[1..]), "{class:?}: {effects:?}");
    }
}

/// A task's message moves as one in Kumo's chat does, typed or spoken, in a new task or one there
/// already, and what changed is told of that task, even once its run has ended. A hold in a task starts
/// with its model out too. Mutations: keep any of the three to Kumo's chat; tell of Kumo's chat.
#[test]
fn a_tasks_message_goes_on_under_the_local_model() {
    const TASK: ThreadId = ThreadId(3);
    const NEW: ThreadId = ThreadId(4);
    type Send = fn(&mut Coordinator);
    let ways: [(&str, ThreadId, Send); 3] = [
        ("a new task", NEW, |core| typed(core, None)),
        ("a task", TASK, |core| typed(core, Some(TASK))),
        ("spoken", TASK, |core| spoken_in(core, TASK, None)),
    ];
    for (name, thread, send) in ways {
        for stopped in [false, true] {
            let mut core = core();
            send(&mut core);
            core.handle(build(&core, Ok(()))).expect("current");
            grant(&mut core);
            let effects = finish(&mut core, overloaded());
            assert_eq!(effects, moves_in(thread, FallbackReason::Outage), "{name}");
            if stopped {
                core.handle(Input::Stop {
                    run: R,
                    revealed: Vec::new(),
                })
                .expect("current");
            }
            let effects = core
                .handle(Input::FellBack {
                    thread,
                    run: R,
                    stored: true,
                })
                .expect("current");
            let changed = Effect::Data(DataToShell::EventsChanged { thread });
            assert_eq!(effects.first(), Some(&changed), "{name} {stopped}");
            let builds = effects.iter().find_map(|effect| match effect {
                Effect::Store(StoreOp::BuildContext(build)) => Some(build.thread),
                _ => None,
            });
            assert_eq!(builds, (!stopped).then_some(thread), "{name}");
        }
    }
    let mut core = core();
    let reason = ErrorKey::AnthropicKeyRejected;
    core.handle(out(KEY, reason)).expect("never stale");
    let held = hold(&core, TASK);
    assert!(core.admits_hold(&held));
    core.submit_hold(held, "hi".into(), None).expect("admitted");
    core.handle(Input::TurnStored { run: R }).expect("current");
    let effects = core.handle(spoken_build(&core)).expect("current");
    let moved = moves_in(TASK, FallbackReason::KeyRefused);
    assert!(effects.ends_with(&moved[1..]), "{effects:?}");
}

/// A model that goes out under a running spoken message, before its first build is bound, doesn't
/// cancel it. Mutation: cancel it as before.
#[test]
fn a_spoken_message_outlives_its_models_outage_before_it_is_built() {
    let mut core = core();
    spoken(&mut core, None);
    core.handle(out(KEY, ErrorKey::AnthropicKeyRejected))
        .expect("never stale");
    let run = core.current.live().expect("still going");
    assert_eq!(run.control.0.check(), Ok(()));
    let effects = core.handle(spoken_build(&core)).expect("current");
    assert_eq!(effects, moves(FallbackReason::KeyRefused));
}

/// Everything else refuses a hold as before: no local model, one that changed since, a
/// model that's gone, or a reason the person has to fix. A list that was never read isn't a model
/// that's gone. Mutation: drop any one of them.
#[test]
fn a_hold_whose_model_is_out_is_refused_without_the_whole_rule() {
    let rejected = ErrorKey::AnthropicKeyRejected;
    let refused = |core: &mut Coordinator, held: &HoldSnapshot, why: &str| {
        assert!(!core.admits_hold(held), "{why}");
        assert_eq!(core.submit_hold(held.clone(), "hi".into(), None), Err(()));
    };
    let mut none = alone();
    let held = hold(&none, MAIN);
    let now = Availability::Unavailable(rejected.into());
    assert!(none.hold_availability_changes(KEY, &now, Some(&held)));
    none.handle(out(KEY, rejected)).expect("never stale");
    refused(&mut none, &held, "no local model");

    let mut other = core();
    let held = hold(&other, MAIN);
    serve(&mut other, "another");
    other.handle(out(KEY, rejected)).expect("never stale");
    refused(&mut other, &held, "another local model");

    let mut fix = core();
    let held = hold(&fix, MAIN);
    fix.handle(out(KEY, ErrorKey::AnthropicRetention))
        .expect("never stale");
    refused(&mut fix, &held, "the person's to fix");

    for (unread, moves) in [(None, false), (Some(FallbackReason::Unreachable), true)] {
        let mut gone = core();
        gone.handle(ready(KEY, 5, info("opal", "Opal")))
            .expect("never stale");
        gone.set_unread(KEY, unread);
        let held = hold(&gone, MAIN);
        assert_eq!(gone.admits_hold(&held), moves, "{unread:?}");
    }
}

/// A move the store couldn't record sends the local server nothing: the run ends with the cloud's
/// own error, saved as it would have been. Mutation: build whatever the store answered.
#[test]
fn a_move_that_isnt_stored_ends_the_run_with_the_first_error() {
    for failure in [overloaded(), refusal(402, RejectionOrigin::Whole)] {
        let mut without = alone();
        sending(&mut without, Some(MAIN));
        let today = finish(&mut without, failure.clone());

        let mut core = core();
        sending(&mut core, Some(MAIN));
        finish(&mut core, failure);
        let effects = core
            .handle(Input::FellBack {
                thread: MAIN,
                run: R,
                stored: false,
            })
            .expect("current");
        assert_eq!(effects, today);
    }
}

/// Stop, a newer message or the run's deadline ends a run that is moving, and the store's late answer
/// builds nothing but still tells the open chat its lines changed. Before and after that answer, only
/// a message no cloud model was sent ends as unsent. Mutations: let the deadline wait for the store; keep the cloud's grant, or its failure as
/// an answer; forget them only once the store answers; say nothing of a move whose run has ended.
#[test]
fn a_run_stopped_or_replaced_during_its_move_never_reaches_the_local_model() {
    let stop = || Input::Stop {
        run: R,
        revealed: Vec::new(),
    };
    let newer = || Input::Turn {
        turn: 2,
        thread: Some(MAIN),
        text: "never mind".into(),
    };
    let deadline = || Input::Deadline { run: R };
    let interrupted = RunEnd::Interrupted;
    for (failure, input, end) in [
        (overloaded(), stop(), interrupted(Interruption::Stop)),
        (
            unreachable(),
            stop(),
            interrupted(Interruption::StoppedUnsent),
        ),
        (overloaded(), newer(), interrupted(Interruption::Replaced)),
        (
            unreachable(),
            newer(),
            interrupted(Interruption::ReplacedUnsent),
        ),
        (overloaded(), deadline(), RunEnd::Failed(Failure::Budget)),
        (unreachable(), deadline(), RunEnd::Failed(Failure::Budget)),
    ] {
        for answered in [false, true] {
            let mut core = core();
            sending(&mut core, Some(MAIN));
            finish(&mut core, failure.clone());
            if answered {
                stored(&mut core);
            }
            let effects = core.handle(input.clone()).expect("current");
            assert_eq!(end_of(&effects), Some(end), "{answered} {input:?}");
            let late = core.handle(Input::FellBack {
                thread: MAIN,
                run: R,
                stored: true,
            });
            let changed = DataToShell::EventsChanged { thread: MAIN };
            assert_eq!(late, Ok(vec![Effect::Data(changed)]), "{answered}");
        }
    }
}

/// The local model's own failure ends the run with its own error: a run moves once. Mutation:
/// forget that it moved.
#[test]
fn a_run_the_local_model_fails_too_ends_there() {
    // The second failure is one that moves a run which hasn't moved.
    for (failure, key, end) in [
        (
            EngineFailure::Local(Local::Unreachable),
            ErrorKey::LocalNotAnswering,
            Failure::Connection(HistoryFailure {
                cause: HistoryFailureCause::LocalNotAnswering,
                delivery: DeliveryProof::NotSent,
            }),
        ),
        (
            unreachable(),
            ErrorKey::AnthropicUnreachable,
            Failure::Connection(HistoryFailure {
                cause: HistoryFailureCause::AnthropicUnreachable,
                delivery: DeliveryProof::NotSent,
            }),
        ),
    ] {
        let mut core = core();
        sending(&mut core, Some(MAIN));
        finish(&mut core, unreachable());
        stored(&mut core);
        let built = build(&core, Ok(()));
        core.handle(built).expect("current");
        grant(&mut core);
        let effects = finish(&mut core, failure);
        assert_eq!(error_of(&effects).map(|error| error.key()), Some(key));
        assert_eq!(end_of(&effects), Some(RunEnd::Failed(end)));
    }

    let mut core = core();
    sending(&mut core, Some(MAIN));
    finish(&mut core, unreachable());
    stop_serving(&mut core);
    stored(&mut core);
    let built = build(&core, Ok(()));
    let effects = core.handle(built).expect("current");
    assert_eq!(
        error_of(&effects).map(|error| error.key()),
        Some(ErrorKey::LocalMoved)
    );
}

/// A chat too long for its cloud model is summarized there first. When that request fails, the
/// message itself was never sent, so it still moves.
#[test]
fn a_message_waiting_on_a_summary_the_cloud_cant_write_still_moves() {
    for (kind, failure, why) in [
        (KEY, unreachable(), FallbackReason::Unreachable),
        (
            KEY,
            EngineFailure::Anthropic(Anthropic::Transport),
            FallbackReason::Unavailable,
        ),
        (
            ConnectionKind::ClaudeCode,
            EngineFailure::ClaudeProvider(ErrorKey::ClaudeCodeRateLimited),
            FallbackReason::NotWorking,
        ),
        (
            ConnectionKind::ClaudeCode,
            EngineFailure::ClaudeProvider(ErrorKey::ClaudeCodeInvalid),
            FallbackReason::NotWorking,
        ),
    ] {
        let mut core = core();
        let mut model = info("sonnet", "Sonnet");
        if kind == ConnectionKind::ClaudeCode {
            model.supported_efforts = kumochi_protocol::message::EffortSet::new([Effort::Low]);
        }
        core.handle(ready(kind, 5, model)).unwrap();
        typed(&mut core, Some(MAIN));
        core.handle(Input::ContextBuilt(ContextBuilt {
            key: engine_key(&core, R),
            snapshot: Some(RunSnapshot {
                choice: Some(choice(kind, "sonnet")),
                ..defaults()
            }),
            result: Err(Unbuilt::TooLarge { room: Some(500) }),
        }))
        .expect("current");
        core.handle(Input::CompactBuilt(CompactBuilt {
            key: engine_key(&core, R),
            result: Ok(Some((
                JobAsk {
                    generation: Generation(5),
                    built: Built {
                        left_out: false,
                        request: request(),
                        sources: vec![MAIN],
                    },
                    covers: Some((EventId(20), EventId(31))),
                },
                500,
            ))),
        }))
        .expect("current");
        grant(&mut core);
        let mut expected = moves(why);
        let Effect::Store(StoreOp::FallBack { moved, .. }) = &mut expected[1] else {
            unreachable!()
        };
        moved.from = kind;
        assert_eq!(finish(&mut core, failure), expected);
    }
}

/// A connection known to be out before anything is sent moves the run at its first build. One
/// whose models were never listed does so for the reason they weren't, and only then: a model the
/// list doesn't hold is gone, and the person has to choose another. Mutation: let every
/// `ModelUnavailable` through.
#[test]
fn a_model_list_never_read_moves_the_message_and_a_model_thats_gone_doesnt() {
    let first_build = |unread, now| {
        let mut core = core();
        core.set_unread(KEY, unread);
        core.handle(Input::Engines(KEY, now)).expect("never stale");
        typed(&mut core, Some(MAIN));
        let built = build(&core, Ok(()));
        core.handle(built).expect("current")
    };
    let out = || Availability::Unavailable(model_unavailable());
    for why in [FallbackReason::Unavailable, FallbackReason::KeyRefused] {
        assert_eq!(first_build(Some(why), out()), moves(why));
    }
    let listed = Availability::Ready(Ready {
        connection: ConnectionTag(5),
        models: vec![info("opus", "Opus")],
        trusted_draw: false,
        images: Some(Vec::new()),
    });
    for now in [out(), listed] {
        let effects = first_build(None, now);
        assert_eq!(error_of(&effects), Some(model_unavailable()));
    }
}

/// A key found refused by its own post moves the run whichever the coordinator hears first, the
/// round's end or the key's, and one whose body was cut moves it in neither. Mutation: move on
/// what history saves of the key's refusal.
#[test]
fn a_refused_key_moves_its_run_in_either_order() {
    use crate::coordinator::RefusedKey;

    let mut core = core();
    sending(&mut core, Some(MAIN));
    let key = SendKey::Build(engine_key(&core, R));
    let refused = |origin| Input::KeyRefused(RefusedKey(ConnectionTag(5), Some((key, origin))));
    let whole = || refused(RejectionOrigin::Whole);
    let effects = core.handle(whole()).expect("current");
    assert_eq!(effects, moves(FallbackReason::KeyRefused));

    let mut core = self::core();
    sending(&mut core, Some(MAIN));
    finish(&mut core, refusal(401, RejectionOrigin::Whole));
    assert_eq!(core.handle(whole()), Ok(Vec::new()));
    let gone = Availability::Unavailable(model_unavailable());
    assert_eq!(core.handle(Input::Engines(KEY, gone)), Ok(Vec::new()));
    assert!(stored(&mut core).len() > 2, "it still builds");

    let cut = |start: fn() -> Coordinator, key_first| {
        let mut core = start();
        sending(&mut core, Some(MAIN));
        if key_first {
            core.handle(refused(RejectionOrigin::AfterUpload))
                .expect("current")
        } else {
            finish(&mut core, refusal(401, RejectionOrigin::AfterUpload))
        }
    };
    for key_first in [true, false] {
        let today = cut(alone, key_first);
        assert!(end_of(&today).is_some(), "{today:?}");
        assert_eq!(cut(self::core, key_first), today);
    }
}
