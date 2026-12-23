//! A message whose cloud model provably has no answer to give goes to the model on this computer.

use kumochi_protocol::message::{
    AssistantName, ConnectionKind, DataToShell, DeliveryProof, Effort, ErrorKey, EventId,
    FallbackReason, LocalModelId, ModelChoice, ModelInfo, ModelName, ModelSlug, Phase, RunId,
    ThreadId, UserError,
};

use super::super::fallback::{Proof, why};
use super::{Coordinator, Effect, Input, R, SendKey, StoreOp, engine_key};
use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
use crate::connections::local::{Failure as Local, endpoint::LoopbackEndpoint, named};
use crate::connections::model::error::RejectionOrigin;
use crate::context::window::Window;
use crate::context::{Built, ConnectionTag, ModelRequest, Origin, RunSnapshot};
use crate::coordinator::{
    Availability, CompactBuilt, ContextBuilt, JobAsk, LocalArrival, Ready, Unbuilt,
    model_unavailable,
};
use crate::engines::{EngineFailure, Finish, TurnEvent};
use crate::store::{Failure, FellBack, Generation, Interruption, RunEnd};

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
        (ErrorKey::TrustStoreUnavailable, Unreachable),
        (ErrorKey::ClaudeCodeCleanupPending, NotWorking),
        (ErrorKey::ClaudeCodeNotFound, NotWorking),
        (ErrorKey::ClaudeCodeUnsupported, NotWorking),
        (ErrorKey::ClaudeCodeFailed, NotWorking),
        (ErrorKey::ClaudeCodeUnavailable, NotWorking),
    ];
    let by_proof = [
        (Proof::Unsent, Unavailable),
        (Proof::Unreachable, Unreachable),
        (Proof::Refused, Outage),
    ];
    let by_the_proof = [
        ErrorKey::AccountOffline,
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

fn stop_serving(core: &mut Coordinator) {
    core.set_local_arrival(None);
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

/// The current build's result, on the key's model for a run's first.
fn build(core: &Coordinator, result: Result<(), Unbuilt>) -> Input {
    Input::ContextBuilt(ContextBuilt {
        key: engine_key(core, R),
        snapshot: Some(RunSnapshot {
            origin: Origin::Kumo,
            assistant: AssistantName::new("Kumo").expect("name"),
            user: None,
            choice: Some(choice(KEY, "sonnet")),
            connection: ConnectionTag(5),
            help_instructions: None,
        }),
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
    use zeroize::Zeroizing;

    let body = kumochi_protocol::Secret::new(Zeroizing::new(Vec::new()));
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

/// What a move to model `m` for `why` does: it closes the cloud attempt, writes the move and tells
/// the shell nothing.
fn moves(why: FallbackReason) -> Vec<Effect> {
    vec![
        Effect::CancelEngine { run: R },
        Effect::Store(StoreOp::FallBack {
            thread: MAIN,
            run: R,
            local: arrival("m"),
            moved: FellBack {
                why,
                from: KEY,
                model: ModelName::new("Qwen").expect("name"),
            },
        }),
    ]
}

fn stored(core: &mut Coordinator) -> Vec<Effect> {
    core.handle(Input::FellBack {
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
    use FallbackReason::{KeyRefused, OutOfCredit, Outage, Unreachable};

    let refused = |status| refusal(status, RejectionOrigin::Whole);
    for (failure, why) in [
        (refused(401), KeyRefused),
        (refused(402), OutOfCredit),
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
        assert!(matches!(effects[1], Effect::ArmDeadlineAt { run: R, .. }));
        let [Effect::Store(StoreOp::BuildContext(build_on))] = &effects[2..] else {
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
        ("a task", None, nothing, overloaded()),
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
        Some(ErrorKey::AnthropicUnreachable)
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
    let mut late = alone();
    sending(&mut late, Some(MAIN));
    serve(&mut late, "m");
    assert_eq!(
        finish(&mut late, overloaded()),
        today,
        "a server that came after the message"
    );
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
    let key = engine_key(&core, R);
    let built = build(&core, Err(Unbuilt::Unsized));
    let asked = core.handle(built).expect("current");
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

/// A message with a picture never moves, whether or not a cloud model may have read it, and nor does
/// a held one yet. Mutations: drop either check.
#[test]
fn a_held_or_pictured_message_stays_with_the_model_it_was_sent_for() {
    for held in [false, true] {
        let mut core = core();
        sending(&mut core, Some(MAIN));
        let hold = super::hold::prepared(&core, Some(MAIN));
        let run = core.current.live_mut().expect("live");
        if held {
            run.hold = Some(hold);
        } else {
            run.sent_screen("sonnet", crate::context::Screen::Withdrawn);
        }
        let effects = finish(&mut core, unreachable());
        assert!(end_of(&effects).is_some(), "held {held}: {effects:?}");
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
    for (failure, key) in [
        (
            EngineFailure::Local(Local::Unreachable),
            ErrorKey::LocalNotAnswering,
        ),
        (unreachable(), ErrorKey::AnthropicUnreachable),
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
        assert_eq!(end_of(&effects), Some(RunEnd::Failed(Failure::Engine)));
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
    for (failure, why) in [
        (unreachable(), FallbackReason::Unreachable),
        (
            EngineFailure::Anthropic(Anthropic::Transport),
            FallbackReason::Unavailable,
        ),
    ] {
        let mut core = core();
        typed(&mut core, Some(MAIN));
        let built = build(&core, Err(Unbuilt::TooLarge { room: Some(500) }));
        core.handle(built).expect("current");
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
        assert_eq!(finish(&mut core, failure), moves(why));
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
