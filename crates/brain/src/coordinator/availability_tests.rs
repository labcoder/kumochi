//! Whether a run may be answered, and on which connection (D13-H1), its model check (S4), and
//! drawing only from an offered tool (D13-H2).

use kumochi_protocol::message::{
    Action, AssistantName, ConnectionKind, ControlToShell, DeliveryProof, Effort, ErrorKey,
    HistoryFailure, HistoryFailureCause, ModelChoice, ModelInfo, ModelName, ModelSlug, Phase,
    RunId, ThreadId, UserError,
};

use super::{
    BuildKey, ContextBuilt, Coordinator, Effect, Input, R, StoreOp, T, delta, draw_call, kept,
};
use crate::context::{Built, ConnectionTag, ModelRequest, Origin, Route, RunSnapshot, ToolSchema};
use crate::coordinator::availability::{connection_needed, local_moved, model_unavailable};
use crate::coordinator::{
    Availability, JobKey, Ready, RefusedKey, RoundItems, SendKey, WALL_CLOCK,
};
use crate::engines::{EngineFailure, Finish, TurnEvent};
use crate::store::{Failure, RunEnd};

fn info(slug: &str) -> ModelInfo {
    ModelInfo {
        slug: ModelSlug::new(slug).expect("valid"),
        display_name: ModelName::new("A model").expect("valid"),
        supported_efforts: kumochi_protocol::message::EffortSet::new([
            kumochi_protocol::message::Effort::Low,
        ]),
    }
}

fn ready(connection: u64, models: &[&str]) -> Input {
    Input::Engines(
        kumochi_protocol::message::ConnectionKind::ChatGpt,
        Availability::Ready(Ready {
            connection: ConnectionTag(connection),
            models: models.iter().map(|slug| info(slug)).collect(),
            trusted_draw: false,
            images: Some(Vec::new()),
        }),
    )
}

fn reason(key: ErrorKey, action: Action) -> UserError {
    UserError::new(key, Vec::new(), vec![action]).expect("one action")
}

/// A coordinator that heard `availability`, with run 10 typed in a new thread 4, and what the
/// turn did after it was written and announced as Thinking.
fn typed_with(availability: Option<Input>) -> (Coordinator, Vec<Effect>) {
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    if let Some(availability) = availability {
        assert_eq!(core.handle(availability), Ok(Vec::new()));
    }
    let mut effects = core
        .handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "hi".into(),
        })
        .expect("a turn is never stale");
    let after = effects.split_off(3);
    assert!(matches!(
        effects[0],
        Effect::Store(StoreOp::BeginTurn { run: R, .. })
    ));
    assert_eq!(
        effects[1..],
        [
            Effect::Control(ControlToShell::RunState {
                run: R,
                thread: T,
                phase: Phase::Thinking,
                error: None,
                origin: Some(kumochi_protocol::message::RunOrigin::Typed { turn: 1 }),
            }),
            Effect::ArmDeadline {
                run: R,
                after: crate::coordinator::WALL_CLOCK,
            },
        ]
    );
    (core, after)
}

fn typed(availability: Option<Input>) -> Coordinator {
    typed_with(availability).0
}

fn sign_in() -> UserError {
    reason(ErrorKey::SignInNeeded, Action::SignIn)
}

fn key(attempt: u64) -> BuildKey {
    BuildKey {
        run: R,
        round: 1,
        attempt,
    }
}

/// Attempt 1's result: a snapshot naming `choice`, and a request offering `tools`.
fn built(choice: Option<&str>, tools: Vec<ToolSchema>) -> Input {
    Input::ContextBuilt(ContextBuilt {
        key: key(1),
        snapshot: Some(RunSnapshot {
            origin: Origin::Task(T),
            assistant: AssistantName::new("Kumo").expect("name"),
            user: None,
            choice: choice.map(|slug| ModelChoice {
                model: ModelSlug::new(slug).expect("valid"),
                effort: Effort::Low,
                connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
            }),
            connection: ConnectionTag(7),
            help_instructions: None,
        }),
        result: Ok(Built {
            left_out: false,
            request: ModelRequest {
                choice: None,
                instructions: String::new(),
                input: Vec::new(),
                tools,
            },
            sources: vec![T],
        }),
    })
}

fn draw_tool() -> ToolSchema {
    ToolSchema {
        name: "draw",
        description: "",
        parameters: serde_json::json!({}),
    }
}

/// The shell hears run 10 failed, with `reason`.
fn told(reason: Option<UserError>) -> Vec<Effect> {
    vec![
        Effect::Control(ControlToShell::RunState {
            run: R,
            thread: T,
            phase: Phase::Failed,
            error: reason,
            origin: None,
        }),
        Effect::Data(kumochi_protocol::message::DataToShell::RunEnd { run: R }),
    ]
}

/// Run 10's end, refused before any grant could carry its turn.
fn not_sent(cause: HistoryFailureCause) -> RunEnd {
    RunEnd::Failed(Failure::Connection(HistoryFailure {
        cause,
        delivery: DeliveryProof::NotSent,
    }))
}

/// Run 10's failure is written as `end`.
fn written(end: RunEnd) -> Vec<Effect> {
    vec![Effect::Store(StoreOp::EndRun {
        screen: None,
        thread: T,
        run: R,
        text: None,
        revealed: None,
        clear: None,
        end,
    })]
}

/// Run 10 ended after its turn was stored, before it answered, and the shell hears `reason`;
/// it's saved as `end`.
fn failed_as(reason: Option<UserError>, end: RunEnd) -> Vec<Effect> {
    let mut effects = vec![Effect::CancelEngine { run: R }];
    effects.extend(told(reason));
    effects.extend(written(end));
    effects
}

/// Run 10 refused before any grant, telling the shell `reason`.
fn failed(reason: Option<UserError>) -> Vec<Effect> {
    failed_as(reason, not_sent(HistoryFailureCause::Refused))
}

fn started(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::StartEngine { .. }))
}

/// What the first build of a turn typed after `inputs`, on no saved choice, does with nothing
/// ready.
fn arrived_after(inputs: Vec<Input>) -> Vec<Effect> {
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    for input in inputs {
        assert_eq!(core.handle(input), Ok(Vec::new()));
    }
    let arrived = core
        .handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "hi".into(),
        })
        .expect("a turn is never stale")
        .split_off(3);
    assert_eq!(arrived, Vec::new(), "nothing fails at arrival");
    core.handle(Input::TurnStored { run: R }).expect("current");
    core.handle(built(None, Vec::new())).expect("current")
}

/// The owner's rule for a turn nothing can answer (OSC-742): `ConnectionNeeded`, with Open
/// Settings, only when `ChatGPT` needs a sign-in and Claude Code is installed but signed out.
/// Every other Claude Code state, the one before it reports included, keeps `ChatGPT`'s reason
/// and its action; any other `ChatGPT` reason is kept whatever Claude Code's is.
#[test]
fn connection_needed_goes_out_only_when_claude_code_is_installed_but_signed_out() {
    let open = |key| reason(key, Action::OpenSettings);
    let declined = reason(ErrorKey::PlanNotEnabled, Action::Enable);
    // Claude Code's state (None: not reported yet), and what a turn gets with ChatGPT signed out
    // and with ChatGPT's plan declined.
    let rows: Vec<(Option<UserError>, UserError, UserError)> = vec![
        (None, sign_in(), declined.clone()),
        (
            Some(open(ErrorKey::ClaudeCodeSignedOut)),
            connection_needed(),
            declined.clone(),
        ),
        (
            Some(open(ErrorKey::ClaudeCodeNotFound)),
            sign_in(),
            declined.clone(),
        ),
        (Some(model_unavailable()), sign_in(), declined.clone()),
        (
            Some(open(ErrorKey::ClaudeCodeUnsupported)),
            sign_in(),
            declined.clone(),
        ),
        (
            Some(open(ErrorKey::ClaudeCodeFailed)),
            sign_in(),
            declined.clone(),
        ),
        (
            Some(open(ErrorKey::ClaudeCodeCleanupPending)),
            sign_in(),
            declined.clone(),
        ),
    ];
    for (claude, when_signed_out, when_declined) in rows {
        for (chatgpt, expected) in [
            (sign_in(), when_signed_out),
            (declined.clone(), when_declined),
        ] {
            let mut inputs = vec![Input::Engines(
                kumochi_protocol::message::ConnectionKind::ChatGpt,
                Availability::Unavailable(chatgpt.clone()),
            )];
            inputs.extend(claude.clone().map(|why| {
                Input::Engines(
                    kumochi_protocol::message::ConnectionKind::ClaudeCode,
                    Availability::Unavailable(why),
                )
            }));
            assert_eq!(
                arrived_after(inputs),
                failed(Some(expected)),
                "{:?} with {:?}",
                chatgpt.key(),
                claude.as_ref().map(UserError::key)
            );
        }
    }
}

/// L1: the key goes out with Open Settings only, since a notice's Sign in would start
/// `ChatGPT`'s sign-in for it. Both Claude kinds start as `ModelUnavailable` until reported.
#[test]
fn connection_needed_offers_only_open_settings_and_the_claude_kinds_start_unavailable() {
    assert_eq!(connection_needed().key(), ErrorKey::ConnectionNeeded);
    assert_eq!(connection_needed().actions(), [Action::OpenSettings]);
    let core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    for kind in [
        kumochi_protocol::message::ConnectionKind::ClaudeCode,
        kumochi_protocol::message::ConnectionKind::AnthropicKey,
    ] {
        assert_eq!(
            core.availability_of(kind),
            &Availability::Unavailable(model_unavailable()),
            "{kind:?}"
        );
    }
}

#[test]
fn a_signed_out_turn_is_kept_and_fails_at_its_first_build() {
    let (mut core, effects) = typed_with(None);
    assert_eq!(effects, Vec::new());
    core.handle(Input::TurnStored { run: R }).expect("current");
    assert_eq!(
        core.handle(built(None, Vec::new())),
        Ok(failed(Some(sign_in())))
    );
}

#[test]
fn the_accounts_own_reason_reaches_the_shell() {
    let plan = UserError::from(ErrorKey::PlanUnavailable);
    let (mut core, effects) = typed_with(Some(Input::Engines(
        kumochi_protocol::message::ConnectionKind::ChatGpt,
        Availability::Unavailable(plan.clone()),
    )));
    assert_eq!(effects, Vec::new());
    core.handle(Input::TurnStored { run: R }).expect("current");
    assert_eq!(core.handle(built(None, Vec::new())), Ok(failed(Some(plan))));
}

/// M143-1: a sign-out accepted while the turn is still being written ends its run at once, and
/// the next account never answers it.
#[test]
fn a_sign_out_before_the_turn_is_stored_ends_the_run_and_a_new_account_never_answers_it() {
    let mut core = typed(Some(ready(7, &["m"])));
    assert_eq!(
        core.handle(Input::Engines(
            kumochi_protocol::message::ConnectionKind::ChatGpt,
            Availability::Unavailable(sign_in())
        )),
        Ok(told(Some(sign_in())))
    );
    assert_eq!(core.handle(ready(8, &["m"])), Ok(Vec::new()));
    let mut stored = vec![kept(R)];
    stored.extend(written(not_sent(HistoryFailureCause::Refused)));
    assert_eq!(core.handle(Input::TurnStored { run: R }), Ok(stored));
}

/// A run that failed while its turn was still being written fails again, for the same reason, once
/// the write fails too, so the shell hears a failure after it hears that the turn was never kept.
/// Mutation: tell a failure once.
#[test]
fn a_run_that_failed_before_its_turns_write_did_fails_again_after_the_word() {
    let mut core = typed(Some(ready(7, &["m"])));
    let signed_out = Input::Engines(
        kumochi_protocol::message::ConnectionKind::ChatGpt,
        Availability::Unavailable(sign_in()),
    );
    assert_eq!(core.handle(signed_out), Ok(told(Some(sign_in()))));
    let effects = core.handle(Input::StoreFailed { run: R }).expect("pending");
    let controls: Vec<_> = (effects.into_iter())
        .filter(|effect| matches!(effect, Effect::Control(_)))
        .collect();
    let unkept = Effect::Control(ControlToShell::TurnKept {
        run: R,
        kept: false,
    });
    assert_eq!(controls[0], unkept);
    assert_eq!(controls[1..], told(Some(sign_in()))[..1]);
}

/// M143-1: a turn sent while signed out stays refused when a sign-in lands before its write.
#[test]
fn a_turn_sent_signed_out_stays_refused_after_a_sign_in_beats_its_write() {
    let (mut core, effects) = typed_with(None);
    assert_eq!(effects, Vec::new());
    assert_eq!(core.handle(ready(7, &["m"])), Ok(Vec::new()));
    core.handle(Input::TurnStored { run: R }).expect("current");
    assert_eq!(
        core.handle(built(Some("m"), Vec::new())),
        Ok(failed(Some(sign_in())))
    );
}

#[test]
fn a_sign_out_during_the_first_build_ends_the_run_and_its_late_result_is_stale() {
    let mut core = typed(Some(ready(7, &["m"])));
    let stored = core.handle(Input::TurnStored { run: R }).expect("current");
    assert!(
        stored
            .iter()
            .any(|effect| matches!(effect, Effect::Store(StoreOp::BuildContext(_))))
    );
    assert_eq!(
        core.handle(Input::Engines(
            kumochi_protocol::message::ConnectionKind::ChatGpt,
            Availability::Unavailable(sign_in())
        )),
        Ok(failed(Some(sign_in())))
    );
    assert_eq!(core.handle(built(Some("m"), Vec::new())), Err(super::Stale));
    assert_eq!(
        core.handle(Input::SendReady {
            key: SendKey::Build(key(1)),
            hold: None,
        }),
        Ok(vec![Effect::Rebuild(SendKey::Build(key(1)))])
    );
}

/// The check before Grant on its own: the availability changes under an admitted run without
/// the eager cancellation an `Engines` input brings, so only `send_ready` can refuse it.
#[test]
fn the_grant_checks_the_runs_connection_itself() {
    let mut core = typed(Some(ready(7, &["m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    assert!(started(
        &core.handle(built(Some("m"), Vec::new())).expect("current")
    ));
    core.availability[ConnectionKind::ChatGpt] = Availability::Ready(Ready {
        connection: ConnectionTag(8),
        models: vec![info("m")],
        trusted_draw: false,
        images: Some(Vec::new()),
    });
    let mut refused = vec![Effect::Rebuild(SendKey::Build(key(1)))];
    refused.extend(failed(Some(sign_in())));
    assert_eq!(
        core.handle(Input::SendReady {
            key: SendKey::Build(key(1)),
            hold: None,
        }),
        Ok(refused)
    );
}

#[test]
fn a_catalog_change_keeps_the_run_and_another_connection_ends_it_before_any_grant() {
    let mut core = typed(Some(ready(7, &["m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    let admitted = core.handle(built(Some("m"), Vec::new())).expect("current");
    assert!(started(&admitted));
    assert_eq!(
        core.handle(ready(7, &[])),
        Ok(Vec::new()),
        "a run keeps the catalog its first build checked"
    );
    assert_eq!(
        core.handle(ready(8, &["m"])),
        Ok(failed(Some(reason(ErrorKey::SignInNeeded, Action::SignIn))))
    );
    assert_eq!(
        core.handle(Input::SendReady {
            key: SendKey::Build(key(1)),
            hold: None,
        }),
        Ok(vec![Effect::Rebuild(SendKey::Build(key(1)))]),
        "the old round's held ask is answered with no send"
    );
}

#[test]
fn an_accepted_sign_out_ends_the_run_with_its_reason() {
    let mut core = typed(Some(ready(7, &["m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    core.handle(built(Some("m"), Vec::new())).expect("current");
    let signing_out = reason(ErrorKey::SignInNeeded, Action::SignIn);
    assert_eq!(
        core.handle(Input::Engines(
            kumochi_protocol::message::ConnectionKind::ChatGpt,
            Availability::Unavailable(signing_out.clone())
        )),
        Ok(failed(Some(signing_out)))
    );
}

#[test]
fn a_model_the_catalog_doesnt_list_fails_the_run_and_a_listed_one_starts() {
    let unavailable = reason(ErrorKey::ModelUnavailable, Action::OpenSettings);
    for (models, choice) in [
        (vec!["m"], Some("other")),
        (vec!["m"], None),
        (Vec::new(), Some("m")),
    ] {
        let mut core = typed(Some(ready(7, &models)));
        core.handle(Input::TurnStored { run: R }).expect("current");
        assert_eq!(
            core.handle(built(choice, Vec::new())),
            Ok(failed(Some(unavailable.clone()))),
            "{models:?} {choice:?}"
        );
    }
    let mut core = typed(Some(ready(7, &["other", "m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    assert!(started(
        &core.handle(built(Some("m"), Vec::new())).expect("current")
    ));
}

#[test]
fn a_draw_the_request_didnt_offer_commits_nothing() {
    let mut core = typed(Some(ready(7, &["m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    core.handle(built(Some("m"), Vec::new())).expect("current");
    for event in [
        draw_call(),
        delta("head"),
        TurnEvent::ToolCallReady {
            call: super::call(),
            args: "head\n".to_owned(),
        },
    ] {
        assert_eq!(
            core.handle_without_work(super::engine(super::engine_key(&core, R), event)),
            Ok(Vec::new()),
            "no draw state is kept, so no step follows"
        );
    }
    assert_eq!(
        core.handle_without_work(super::engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Completed)
        )),
        Ok(vec![Effect::Store(StoreOp::RoundItems(RoundItems {
            thread: T,
            run: R,
            round: 1,
            connection: crate::context::Route {
                kind: kumochi_protocol::message::ConnectionKind::ChatGpt,
                tag: ConnectionTag(7)
            },
            text: None,
            items: Vec::new(),
            key_calls: Vec::new(),
            picture_model: None,
            calls: vec![(
                super::call(),
                crate::dispatch::ToolOutput::Error(crate::dispatch::ToolError::NotHere)
            )],
        }))]),
        "the registered but unoffered tool gets one refusal"
    );

    let mut core = typed(Some(ready(7, &["m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    core.handle(built(Some("m"), vec![draw_tool()]))
        .expect("current");
    assert_eq!(
        core.handle_without_work(super::engine(super::engine_key(&core, R), draw_call())),
        Ok(Vec::new())
    );
    let args = r#"{"records":[{"begin":{"v":1,"scene":"diagram","surface":"overlay","alt":"diagram"}},{"step":{"id":"s1"}},{"end":{}}]}"#;
    let mut effects = Vec::new();
    for event in [
        TurnEvent::ToolArgsDelta {
            call: super::call(),
            delta: args.to_owned(),
        },
        TurnEvent::ToolCallReady {
            call: super::call(),
            args: args.to_owned(),
        },
        TurnEvent::Finished(Finish::Completed),
    ] {
        effects.extend(
            core.handle(super::engine(super::engine_key(&core, R), event))
                .expect("current"),
        );
    }
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Store(StoreOp::Drawing { .. })))
            .count(),
        1,
        "the offered call's closed records reach the scene reducer"
    );
}

/// A round takes the bearer of its run's connection only while that run is current: once Stop
/// ends it, its late ask gets none, though the run stays bound while it ends. An absent job
/// cannot take the ready connection's bearer.
#[test]
fn a_send_takes_its_runs_connection_only_while_the_run_is_current() {
    let mut core = typed(Some(ready(7, &["m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    let round = SendKey::Build(key(1));
    let job = SendKey::Job(JobKey {
        thread: T,
        serial: 2,
    });
    assert_eq!(core.sending(round), None, "unbound before its first build");
    core.handle(built(Some("m"), Vec::new())).expect("current");
    assert_eq!(core.sending(round), Some(ConnectionTag(7)));
    assert_eq!(core.handle(ready(8, &["m"])).map(|_| ()), Ok(()));
    assert_eq!(core.sending(job), None);
    assert_eq!(
        core.sending(SendKey::Build(BuildKey {
            run: RunId(11),
            ..key(1)
        })),
        None,
        "another run's round"
    );

    let mut core = typed(Some(ready(7, &["m"])));
    core.handle(Input::TurnStored { run: R }).expect("current");
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .expect("current");
    assert_eq!(core.sending(round), None);

    let core = typed(None);
    assert_eq!(core.sending(job), None);
}

/// M159-1: a round the account gave no bearer fails with the account's own reason while the
/// account stays ready, so a refresh that couldn't connect keeps its Retry rather than asking
/// for a sign-in.
#[test]
fn an_access_failure_keeps_the_accounts_own_reason() {
    for (key, cause) in [
        (
            ErrorKey::AccountOffline,
            HistoryFailureCause::ChatGptUnreachable,
        ),
        (
            ErrorKey::CredentialsUnavailable,
            HistoryFailureCause::Refused,
        ),
    ] {
        let mut core = typed(Some(ready(7, &["m"])));
        core.handle(Input::TurnStored { run: R }).expect("current");
        assert!(started(
            &core.handle(built(Some("m"), Vec::new())).expect("current")
        ));
        let finish = Finish::Failed(EngineFailure::Access(Some(reason(key, Action::Retry))));
        assert_eq!(
            core.handle(Input::Engine {
                key: super::engine_key(&core, R),
                event: TurnEvent::Finished(finish),
            }),
            Ok(failed_as(Some(reason(key, Action::Retry)), not_sent(cause))),
            "{key:?}"
        );
    }
}

/// A turn's first build on a snapshot naming `slug` over `kind`.
fn built_on(kind: kumochi_protocol::message::ConnectionKind, slug: &str) -> Input {
    let Input::ContextBuilt(mut built) = built(Some(slug), Vec::new()) else {
        unreachable!("built builds a context");
    };
    if let Some(choice) = built
        .snapshot
        .as_mut()
        .and_then(|snapshot| snapshot.choice.as_mut())
    {
        choice.connection = kind;
    }
    Input::ContextBuilt(built)
}

const CLAUDE: kumochi_protocol::message::ConnectionKind =
    kumochi_protocol::message::ConnectionKind::ClaudeCode;
const R2: RunId = RunId(11);
/// How long a typed turn waits at its first build for Claude Code's next report.
const FINDING_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn claude(now: Availability) -> Input {
    Input::Engines(CLAUDE, now)
}

/// Claude Code ready under sign-in `tag`, offering haiku.
fn claude_ready(tag: u64) -> Input {
    claude(Availability::Ready(Ready {
        connection: ConnectionTag(tag),
        models: vec![info("haiku")],
        trusted_draw: false,
        images: Some(Vec::new()),
    }))
}

fn chatgpt_signed_out() -> Input {
    Input::Engines(
        kumochi_protocol::message::ConnectionKind::ChatGpt,
        Availability::Unavailable(sign_in()),
    )
}

fn open(key: ErrorKey) -> UserError {
    reason(key, Action::OpenSettings)
}

/// Run 10 typed in a new thread after `before`, its turn written and its first build out.
/// Records a local Ready's identity as the runtime does beside its report, so a turn typed
/// after it arrives under the whole identity.
fn note_local(core: &mut Coordinator, input: &Input) {
    if let Input::Engines(
        kumochi_protocol::message::ConnectionKind::LocalChat,
        Availability::Ready(ready),
    ) = input
    {
        core.set_local_arrival(Some(crate::coordinator::LocalArrival {
            tag: ready.connection.0,
            endpoint: crate::connections::local::endpoint::LoopbackEndpoint::for_tests(
                "127.0.0.1:1",
            ),
            model: kumochi_protocol::message::LocalModelId::new(
                ready
                    .models
                    .first()
                    .map_or("haiku", |model| model.slug.as_str()),
            )
            .unwrap(),
            screen: false,
            served: Some(crate::coordinator::Served::plain("haiku")),
        }));
    }
}

fn turn_after(before: Vec<Input>) -> Coordinator {
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    for input in before {
        note_local(&mut core, &input);
        assert_eq!(core.handle(input), Ok(Vec::new()));
    }
    let arrived = core
        .handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "hi".into(),
        })
        .expect("a turn is never stale")
        .split_off(3);
    assert_eq!(arrived, Vec::new(), "nothing fails at arrival");
    core.handle(Input::TurnStored { run: R }).expect("current");
    core
}

/// A turn typed on haiku over Claude Code after `before`, with `between` heard before its first
/// build, and what that build did.
fn claude_turn(before: Vec<Input>, between: Vec<Input>) -> (Coordinator, Vec<Effect>) {
    let mut core = turn_after(before);
    for input in between {
        assert_eq!(core.handle(input), Ok(Vec::new()));
    }
    let effects = core.handle(built_on(CLAUDE, "haiku")).expect("current");
    (core, effects)
}

impl Coordinator {
    pub(crate) fn sent_claude_turn() -> (Self, BuildKey) {
        let (mut core, effects) = claude_turn(vec![claude_ready(5)], Vec::new());
        assert!(started(&effects));
        let key = key(1);
        let granted = core
            .handle(Input::SendReady {
                key: SendKey::Build(key),
                hold: None,
            })
            .expect("a send on the admitted build");
        assert!(
            granted
                .iter()
                .any(|effect| matches!(effect, Effect::Grant(_)))
        );
        (core, key)
    }
}

/// A Claude Code turn typed after `before` while Claude Code was being found, waiting at its
/// first build.
fn waiting_after(before: Vec<Input>) -> Coordinator {
    let before = before
        .into_iter()
        .chain([claude(Availability::Finding)])
        .collect();
    let (core, effects) = claude_turn(before, Vec::new());
    assert_eq!(
        effects,
        vec![Effect::ArmDeadline {
            run: R,
            after: FINDING_WAIT,
        }],
        "the first build waits"
    );
    core
}

/// The usual waiting turn: `ChatGPT` signed out, so only Claude Code could answer it.
fn waiting() -> Coordinator {
    waiting_after(vec![chatgpt_signed_out()])
}

#[tokio::test(start_paused = true)]
async fn discovery_release_admits_a_real_store_read_after_the_original_run_deadline() {
    use std::time::Duration;
    use tokio::time::{Instant, advance};

    for (delay, release) in [(40, true), (60, false)] {
        let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
        core.tuning.wall_clock = Duration::from_secs(30);
        core.tuning.finding_wait = Duration::from_secs(60);
        core.handle(chatgpt_signed_out()).unwrap();
        core.handle(claude(Availability::Finding)).unwrap();
        core.handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "hi".into(),
        })
        .unwrap();
        core.handle(Input::TurnStored { run: R }).unwrap();
        core.handle(built_on(CLAUDE, "haiku")).unwrap();
        advance(Duration::from_secs(delay)).await;
        let now = Instant::now();
        let effects = core.handle(claude_ready(5)).unwrap();
        if !release {
            assert!(effects.is_empty(), "Ready at the finding deadline is stale");
            let expired = core.handle(Input::Deadline { run: R }).unwrap();
            assert_eq!(
                end_of(&expired, R),
                Some(not_sent(HistoryFailureCause::Refused))
            );
            continue;
        }
        let [
            Effect::ArmDeadlineAt { run: R, at },
            Effect::Store(StoreOp::BuildContext(build)),
        ] = effects.as_slice()
        else {
            panic!("discovery should release the run: {effects:?}");
        };
        assert_eq!(*at, now + Duration::from_secs(30));
        *build.control.test.time.lock().unwrap() = Some(now.into_std());
        let scratch = crate::test_support::Scratch::new("discovery-store-deadline");
        let store = crate::store::Store::open(&scratch.db()).unwrap();
        let side = store.side();
        assert_eq!(
            side.read_until(&build.control, |conn, _| {
                Ok::<_, crate::store::StoreError>(
                    conn.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))?,
                )
            })
            .unwrap(),
            1
        );
        assert_eq!(build.control.end, at.into_std());
        core.handle(Input::Stop {
            run: R,
            revealed: Vec::new(),
        })
        .unwrap();
        assert_eq!(build.control.check(), Err(crate::recall::Error::Ended));
        assert_eq!(core.handle(claude_ready(6)).unwrap().len(), 0);
    }
}

/// `input`, a build result, as `run`'s first-round attempt `attempt`.
fn keyed(input: Input, run: RunId, attempt: u64) -> Input {
    let Input::ContextBuilt(mut built) = input else {
        unreachable!("a build result");
    };
    built.key = BuildKey {
        run,
        round: 1,
        attempt,
    };
    Input::ContextBuilt(built)
}

/// `effects` give `run` the wall clock again and start its first build afresh, and do nothing
/// else.
fn released(effects: &[Effect], run: RunId) {
    let [
        Effect::ArmDeadlineAt { run: armed, at },
        Effect::Store(StoreOp::BuildContext(build)),
    ] = effects
    else {
        panic!("not a release: {effects:?}");
    };
    assert_eq!((*armed, build.key.run), (run, run));
    assert_eq!(at.into_std(), build.control.end);
    assert!(build.first && build.snapshot.is_none(), "a first build");
}

/// How `run` ended in `effects`, if it did.
fn end_of(effects: &[Effect], run: RunId) -> Option<RunEnd> {
    effects.iter().find_map(|effect| match effect {
        Effect::Store(StoreOp::EndRun {
            run: ended, end, ..
        }) if *ended == run => Some(*end),
        _ => None,
    })
}

/// The current run's route; it must be bound.
fn route(core: &Coordinator) -> Route {
    core.current
        .live()
        .and_then(|run| run.route)
        .expect("a bound current run")
}

fn on(kind: kumochi_protocol::message::ConnectionKind, tag: u64) -> Route {
    Route {
        kind,
        tag: ConnectionTag(tag),
    }
}

/// Another kind's Ready on `tag`, offering haiku.
fn kind_ready(kind: kumochi_protocol::message::ConnectionKind, tag: u64) -> Input {
    Input::Engines(
        kind,
        Availability::Ready(Ready {
            connection: ConnectionTag(tag),
            models: vec![info("haiku")],
            trusted_draw: false,
            images: Some(Vec::new()),
        }),
    )
}

/// OSC-760: a new Claude Code sign-in while an unbound run's first build is out fails the run
/// with Open Settings, never `ChatGPT`'s Sign in, and the late build is stale.
#[test]
fn a_new_claude_code_tag_before_the_bind_fails_the_run_with_open_settings() {
    let mut core = turn_after(vec![chatgpt_signed_out(), claude_ready(5)]);
    assert_eq!(
        core.handle(claude_ready(6)),
        Ok(failed(Some(model_unavailable())))
    );
    assert_eq!(core.handle(built_on(CLAUDE, "haiku")), Err(super::Stale));
}

/// OSC-760: a run bound to Claude Code or the Anthropic key ends with Open Settings when its kind
/// reports a new sign-in; `ChatGPT`'s own case keeps its Sign in
/// (`a_catalog_change_keeps_the_run_and_another_connection_ends_it_before_any_grant`).
#[test]
fn a_new_tag_on_a_bound_non_chatgpt_run_ends_it_with_open_settings() {
    for kind in [
        CLAUDE,
        kumochi_protocol::message::ConnectionKind::AnthropicKey,
    ] {
        let (mut core, effects) = turn_on(kind, vec![chatgpt_signed_out(), kind_ready(kind, 5)]);
        assert!(started(&effects), "{kind:?}");
        assert_eq!(route(&core), on(kind, 5));
        assert_eq!(
            core.handle(kind_ready(kind, 6)),
            Ok(failed(Some(model_unavailable()))),
            "{kind:?}"
        );
    }
}

/// OSC-840: the account's word that the key under the run's tag was refused ends a run bound to
/// that key with the rejected-key notice, whether it or the post's own 401 comes first, and the
/// route change after it is quiet. A run on another kind, or on the key under another tag, keeps
/// going.
#[test]
fn a_refused_key_ends_the_run_sending_on_it_with_the_rejected_key_notice() {
    use kumochi_protocol::Secret;
    use zeroize::Zeroizing;

    use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};

    let key = kumochi_protocol::message::ConnectionKind::AnthropicKey;
    let gone = || Input::Engines(key, Availability::Unavailable(model_unavailable()));
    // Told first, nothing was granted, so the refusal is saved as not sent.
    let rejected = |end| -> Result<Vec<Effect>, super::Stale> {
        Ok(failed_as(Some(open(ErrorKey::AnthropicKeyRejected)), end))
    };
    for engine_first in [false, true] {
        let (mut core, effects) = turn_on(key, vec![chatgpt_signed_out(), kind_ready(key, 5)]);
        assert!(started(&effects));
        let refused =
            ProviderFailure::answered(401, Secret::new(Zeroizing::new(Vec::new()))).expect("a 401");
        let post = super::engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Failed(EngineFailure::Anthropic(
                Anthropic::Provider(refused),
            ))),
        );
        let told = Input::KeyRefused(RefusedKey(ConnectionTag(5), None));
        let steps = if engine_first {
            [
                (post, rejected(RunEnd::Failed(Failure::Engine))),
                (told, Ok(Vec::new())),
                (gone(), Ok(Vec::new())),
            ]
        } else {
            [
                (told, rejected(not_sent(HistoryFailureCause::Refused))),
                (gone(), Ok(Vec::new())),
                (post, Err(super::Stale)),
            ]
        };
        for (input, expected) in steps {
            assert_eq!(core.handle(input), expected, "engine first: {engine_first}");
        }
    }

    let (mut core, effects) = turn_on(
        CLAUDE,
        vec![
            chatgpt_signed_out(),
            kind_ready(key, 5),
            kind_ready(CLAUDE, 5),
        ],
    );
    assert!(started(&effects));
    assert_eq!(
        core.handle(Input::KeyRefused(RefusedKey(ConnectionTag(5), None))),
        Ok(Vec::new())
    );
    assert_eq!(core.handle(gone()), Ok(Vec::new()));
    assert_eq!(route(&core), on(CLAUDE, 5), "a run on another kind");

    let (mut core, effects) = turn_on(key, vec![chatgpt_signed_out(), kind_ready(key, 6)]);
    assert!(started(&effects));
    assert_eq!(
        core.handle(Input::KeyRefused(RefusedKey(ConnectionTag(5), None))),
        Ok(Vec::new())
    );
    assert_eq!(
        route(&core),
        on(key, 6),
        "a run on the key under a newer tag"
    );
}

/// A turn typed on haiku over `kind` after `before`, and what its first build did.
fn turn_on(
    kind: kumochi_protocol::message::ConnectionKind,
    before: Vec<Input>,
) -> (Coordinator, Vec<Effect>) {
    let mut core = turn_after(before);
    let effects = core.handle(built_on(kind, "haiku")).expect("current");
    (core, effects)
}

/// OSC-753: a Claude-only user who types while Claude Code is still being found isn't failed at
/// the first build; it waits for the next report, and Ready answers it on that sign-in.
#[test]
fn a_turn_on_claude_code_while_it_is_being_found_waits_for_its_report() {
    let mut core = waiting();
    released(&core.handle(claude_ready(5)).expect("current"), R);
    assert!(started(
        &core
            .handle(keyed(built_on(CLAUDE, "haiku"), R, 2))
            .expect("current")
    ));
    assert_eq!(route(&core), on(CLAUDE, 5));
}

/// Claude Code turns Ready between the arrival, during Finding, and the first build: the build
/// binds that sign-in and answers.
#[test]
fn a_claude_code_found_ready_after_arrival_answers_the_run() {
    let (core, effects) = claude_turn(
        vec![chatgpt_signed_out(), claude(Availability::Finding)],
        vec![claude_ready(5)],
    );
    assert!(started(&effects));
    assert_eq!(route(&core), on(CLAUDE, 5));
}

/// A report that isn't Ready ends the wait with its own reason, and the failure stays.
#[test]
fn a_report_that_claude_code_is_not_found_refuses_the_waiting_turn_with_its_reason() {
    let mut core = waiting();
    let not_found = open(ErrorKey::ClaudeCodeNotFound);
    let report = claude(Availability::Unavailable(not_found.clone()));
    released(&core.handle(report).expect("current"), R);
    assert_eq!(
        core.handle(keyed(built_on(CLAUDE, "haiku"), R, 2)),
        Ok(failed(Some(not_found)))
    );
    assert_eq!(core.handle(claude_ready(5)), Ok(Vec::new()), "failed stays");
}

/// The runtime reports after every op and wake, so `Finding` repeats; only a report that isn't
/// `Finding` ends the wait.
#[test]
fn a_repeated_finding_report_leaves_the_wait_as_it_is() {
    let mut core = waiting();
    assert_eq!(core.handle(claude(Availability::Finding)), Ok(Vec::new()));
    released(&core.handle(claude_ready(5)).expect("current"), R);
}

#[test]
fn thirty_seconds_without_a_report_fail_the_waiting_turn_with_open_settings() {
    let mut core = waiting();
    assert_eq!(
        core.handle(Input::Deadline { run: R }),
        Ok(failed(Some(model_unavailable())))
    );
    assert_eq!(core.handle(claude_ready(5)), Ok(Vec::new()), "failed stays");
}

/// Once released, the run's deadline is its wall clock again.
#[test]
fn a_deadline_after_the_release_is_the_wall_clock() {
    let mut core = waiting();
    core.handle(claude_ready(5)).expect("current");
    let effects = core.handle(Input::Deadline { run: R }).expect("current");
    assert_eq!(end_of(&effects, R), Some(RunEnd::Failed(Failure::Budget)));
}

#[test]
fn esc_while_waiting_ends_the_turn_and_a_later_report_finds_nothing() {
    let mut core = waiting();
    let effects = core
        .handle(Input::Stop {
            run: R,
            revealed: Vec::new(),
        })
        .expect("current");
    assert_eq!(
        end_of(&effects, R),
        Some(RunEnd::Interrupted(
            crate::store::Interruption::StoppedUnsent
        ))
    );
    assert_eq!(core.handle(claude_ready(5)), Ok(Vec::new()));
    assert_eq!(
        core.handle(Input::Deadline { run: R }),
        Err(crate::coordinator::Stale)
    );
}

#[test]
fn deleting_the_thread_of_a_waiting_turn_ends_it_and_a_later_report_finds_nothing() {
    let mut core = waiting();
    let effects = core
        .handle(Input::Delete {
            thread: T,
            after_turns: 1,
            resend: false,
        })
        .expect("accepted");
    assert_eq!(
        end_of(&effects, R),
        Some(RunEnd::Interrupted(crate::store::Interruption::Deleted))
    );
    assert_eq!(core.handle(claude_ready(5)), Ok(Vec::new()));
}

#[test]
fn losing_the_shell_while_waiting_ends_the_turn_and_a_later_report_finds_nothing() {
    let mut core = waiting();
    let effects = core.handle(Input::ShellLost).expect("never stale");
    assert_eq!(
        end_of(&effects, R),
        Some(RunEnd::Interrupted(crate::store::Interruption::ShellLost))
    );
    assert_eq!(core.handle(claude_ready(5)), Ok(Vec::new()));
}

/// A second turn replaces the waiting one, as any turn replaces the current run; only the newer
/// waits, and Ready releases only it.
#[test]
fn of_two_turns_typed_while_claude_code_is_found_only_the_newer_waits_and_is_released() {
    let mut core = waiting();
    let effects = core
        .handle(Input::Turn {
            turn: 2,
            thread: Some(T),
            text: "again".into(),
        })
        .expect("a turn is never stale");
    assert_eq!(
        end_of(&effects, R),
        Some(RunEnd::Interrupted(
            crate::store::Interruption::ReplacedUnsent
        ))
    );
    core.handle(Input::TurnStored { run: R2 }).expect("current");
    assert_eq!(
        core.handle(keyed(built_on(CLAUDE, "haiku"), R2, 2)),
        Ok(vec![Effect::ArmDeadline {
            run: R2,
            after: FINDING_WAIT,
        }])
    );
    released(&core.handle(claude_ready(5)).expect("current"), R2);
}

/// Guard: a turn on another kind's choice is answered at its first build as before.
#[test]
fn a_turn_on_chatgpt_while_claude_code_is_found_is_answered_at_its_first_build() {
    let mut core = turn_after(vec![ready(7, &["m"]), claude(Availability::Finding)]);
    assert!(started(
        &core.handle(built(Some("m"), Vec::new())).expect("current")
    ));
}

/// Only a Claude Code choice waits: a turn on `ChatGPT`, signed out, fails at its first build
/// while Claude Code is being found.
#[test]
fn a_refused_turn_on_another_kind_fails_at_once_while_claude_code_is_found() {
    let mut core = turn_after(vec![chatgpt_signed_out(), claude(Availability::Finding)]);
    assert_eq!(
        core.handle(built(None, Vec::new())),
        Ok(failed(Some(sign_in())))
    );
}

/// Guard (#376): only `Finding` waits. Claude Code signed out at arrival and Ready before the first
/// build still refuses the run with Open Settings, and turned off refuses it without waiting.
#[test]
fn only_a_claude_code_being_found_makes_a_turn_wait() {
    let signed_out = claude(Availability::Unavailable(open(
        ErrorKey::ClaudeCodeSignedOut,
    )));
    let (_, effects) = claude_turn(
        vec![chatgpt_signed_out(), signed_out],
        vec![claude_ready(5)],
    );
    assert_eq!(effects, failed(Some(model_unavailable())), "signed out");

    let turned_off = claude(Availability::Unavailable(model_unavailable()));
    let (_, effects) = claude_turn(
        vec![chatgpt_signed_out(), turned_off],
        vec![claude_ready(5)],
    );
    assert_eq!(effects, failed(Some(model_unavailable())), "turned off");
}

/// Before the first build the newest report wins: a second sign-in replaces the first, `Finding`
/// again sends it back to waiting, and any other report refuses the run with its reason.
#[test]
fn before_the_first_build_the_newest_claude_code_report_wins() {
    let finding = || vec![chatgpt_signed_out(), claude(Availability::Finding)];
    let (core, effects) = claude_turn(finding(), vec![claude_ready(5), claude_ready(6)]);
    assert!(started(&effects));
    assert_eq!(route(&core), on(CLAUDE, 6));

    let (mut core, effects) = claude_turn(
        finding(),
        vec![claude_ready(5), claude(Availability::Finding)],
    );
    assert_eq!(
        effects,
        vec![Effect::ArmDeadline {
            run: R,
            after: FINDING_WAIT,
        }]
    );
    released(&core.handle(claude_ready(6)).expect("current"), R);
    assert!(started(
        &core
            .handle(keyed(built_on(CLAUDE, "haiku"), R, 2))
            .expect("current")
    ));
    assert_eq!(route(&core), on(CLAUDE, 6));

    let signed_out = open(ErrorKey::ClaudeCodeSignedOut);
    let (_, effects) = claude_turn(
        finding(),
        vec![
            claude_ready(5),
            claude(Availability::Unavailable(signed_out.clone())),
        ],
    );
    assert_eq!(effects, failed(Some(signed_out.clone())), "on Claude Code");

    // With no saved choice the first build ends it with the owner's rule (OSC-742), as on main.
    let mut core = turn_after(finding());
    for report in [
        claude_ready(5),
        claude(Availability::Unavailable(signed_out)),
    ] {
        assert_eq!(core.handle(report), Ok(Vec::new()));
    }
    assert_eq!(
        core.handle(built(None, Vec::new())),
        Ok(failed(Some(connection_needed())))
    );
}

/// The release build reads the choice again: a choice changed to a kind that was ready at
/// arrival is answered there, and one changed to a kind that turned ready later is refused.
#[test]
fn a_choice_changed_during_the_wait_routes_as_the_new_choice() {
    let mut core = waiting_after(vec![ready(7, &["m"])]);
    released(&core.handle(claude_ready(5)).expect("current"), R);
    assert!(started(
        &core
            .handle(keyed(built(Some("m"), Vec::new()), R, 2))
            .expect("current")
    ));
    assert_eq!(
        route(&core),
        on(kumochi_protocol::message::ConnectionKind::ChatGpt, 7)
    );

    let key = kumochi_protocol::message::ConnectionKind::AnthropicKey;
    let mut core = waiting();
    let later = Input::Engines(
        key,
        Availability::Ready(Ready {
            connection: ConnectionTag(8),
            models: vec![info("haiku")],
            trusted_draw: false,
            images: Some(Vec::new()),
        }),
    );
    assert_eq!(core.handle(later), Ok(Vec::new()));
    released(&core.handle(claude_ready(5)).expect("current"), R);
    assert_eq!(
        core.handle(keyed(built_on(key, "haiku"), R, 2)),
        Ok(failed(Some(model_unavailable())))
    );
}

pub(super) fn local_server() -> crate::coordinator::LocalArrival {
    crate::coordinator::LocalArrival {
        tag: 7,
        endpoint: crate::connections::local::endpoint::LoopbackEndpoint::for_tests("127.0.0.1:1"),
        model: kumochi_protocol::message::LocalModelId::new("m").expect("id"),
        screen: false,
        served: Some(crate::coordinator::Served::plain("m")),
    }
}

/// A turn sent on to a cloud model by name, or that arrived with a local server ready, keeps the model
/// it was stored for until its first build has read it: a change of its thread's model waits for that,
/// even through the wait for Claude Code, and any other turn's doesn't. Mutations: let the change
/// through once the turn is in the store; or wait for the named one alone.
#[test]
fn a_model_change_waits_for_a_turn_sent_on_by_name() {
    use kumochi_protocol::message::{ScreenRecipient, ThreadOp};
    let sets = |effects: &[Effect]| {
        let set = |effect: &&Effect| matches!(effect, Effect::Store(StoreOp::SetModel { .. }));
        effects.iter().filter(set).count()
    };
    let change = || {
        Input::ThreadOp(ThreadOp::SetModel {
            request: 1,
            thread: T,
            choice: None,
        })
    };
    for (named, local) in [(false, false), (true, false), (false, true)] {
        let mut core = Coordinator::new(ThreadId(1), T, RunId(9), Vec::new());
        core.set_local_arrival(local.then(local_server));
        core.handle(chatgpt_signed_out()).expect("current");
        core.handle(claude(Availability::Finding)).expect("current");
        core.handle(Input::LocalTurn {
            turn: 1,
            thread: Some(T),
            working: None,
            sent_on: named.then(|| ScreenRecipient {
                connection: CLAUDE,
                slug: ModelSlug::new("haiku").expect("valid"),
            }),
            text: "hi".into(),
        })
        .expect("a turn");
        core.handle(Input::TurnStored { run: R }).expect("current");
        let at = |effects: Vec<Effect>| sets(&effects);
        let now = usize::from(!named && !local);
        assert_eq!(at(core.handle(change()).expect("a change")), now, "{named}");
        let waits = core.handle(built_on(CLAUDE, "haiku")).expect("current");
        assert_eq!(at(waits), 0, "{named}: it waits for Claude Code");
        let found = core.handle(claude_ready(5)).expect("current");
        assert_eq!(at(found), 0, "{named}: its model is read again");
        let routed = core
            .handle(keyed(built_on(CLAUDE, "haiku"), R, 2))
            .expect("current");
        assert!(started(&routed));
        assert_eq!(at(routed), 1 - now, "{named}");
    }
}

/// A message sent after a change of its chat's model goes to the store after that change, so it never
/// goes to the model it replaced, however long the first one waits for Claude Code; a repeat in another
/// chat goes at once. Mutations: let a later message hold the change back; or store it first.
#[test]
fn a_message_sent_after_a_model_change_never_goes_to_the_old_model() {
    use kumochi_protocol::message::{EventId, RepeatHow, ThreadOp, WorkingTask};
    let written = |effects: &[Effect]| {
        let name = |effect: &Effect| match effect {
            Effect::Store(StoreOp::SetModel { .. }) => Some("change"),
            Effect::Store(StoreOp::BeginTurn { .. } | StoreOp::BeginRepeat { .. }) => {
                Some("message")
            }
            _ => None,
        };
        effects.iter().filter_map(name).collect::<Vec<_>>()
    };
    let main = ThreadId(1);
    for (thread, repeat, at_once) in [
        (T, false, vec!["change", "message"]),
        (main, false, vec!["change", "message"]),
        (main, true, vec!["message"]),
    ] {
        let mut core = Coordinator::new(main, T, RunId(9), Vec::new());
        core.set_local_arrival(Some(local_server()));
        core.handle(chatgpt_signed_out()).expect("current");
        core.handle(claude(Availability::Finding)).expect("current");
        core.handle(Input::Turn {
            turn: 1,
            thread: Some(T),
            text: "before".into(),
        })
        .expect("a turn");
        core.handle(Input::TurnStored { run: R }).expect("current");
        let change = core.handle(Input::ThreadOp(ThreadOp::SetModel {
            request: 1,
            thread: T,
            choice: None,
        }));
        assert_eq!(change, Ok(Vec::new()), "it waits for the first message");
        let working = (thread == main).then_some(WorkingTask { thread: T, run: R });
        let after = if repeat {
            Input::Repeat {
                turn: 2,
                thread,
                event: EventId(5),
                how: RepeatHow::TryAgain,
                working,
                sent_on: None,
            }
        } else {
            Input::LocalTurn {
                turn: 2,
                thread: Some(thread),
                working,
                sent_on: None,
                text: "after".into(),
            }
        };
        let sent = core.handle(after).expect("a message");
        assert_eq!(written(&sent), at_once, "{thread:?} {repeat}");
        if repeat {
            core.handle(claude_ready(5)).expect("current");
            let read = core.handle(built_on(CLAUDE, "haiku")).expect("current");
            assert_eq!(written(&read), ["change"], "the first message is read");
        }
    }
}

/// Asking a local server its context size may load the model, for minutes. A change of the model waits
/// only for the first build to read the turn's own, so it's stored before that question is answered, and
/// the build after the answer keeps the model read. Mutation: wait for the request to be built.
#[test]
fn a_model_change_never_waits_for_a_local_model_to_load() {
    use kumochi_protocol::message::ThreadOp;
    let local = ConnectionKind::LocalChat;
    let mut core = Coordinator::new(ThreadId(1), T, RunId(9), Vec::new());
    core.handle(kind_ready(local, 7)).expect("current");
    core.handle(claude_ready(5)).expect("current");
    core.set_local_arrival(Some(crate::coordinator::LocalArrival {
        served: None,
        ..local_server()
    }));
    core.handle(Input::Turn {
        turn: 1,
        thread: Some(T),
        text: "hi".into(),
    })
    .expect("a turn");
    core.handle(Input::TurnStored { run: R }).expect("current");
    let picked = core.handle(Input::ThreadOp(ThreadOp::SetModel {
        request: 1,
        thread: T,
        choice: None,
    }));
    assert_eq!(picked, Ok(Vec::new()), "the turn's model isn't read yet");
    let Input::ContextBuilt(read) = built_on(local, "haiku") else {
        unreachable!("a build result");
    };
    let (key, model) = (read.key, read.snapshot.clone());
    let asked = core
        .handle(Input::ContextBuilt(ContextBuilt {
            result: Err(crate::coordinator::Unbuilt::Unsized),
            ..read
        }))
        .expect("current");
    let has = |wanted: fn(&Effect) -> bool| asked.iter().any(wanted);
    assert!(has(|effect| matches!(effect, Effect::SizeLocal { .. })));
    assert!(has(|effect| matches!(
        effect,
        Effect::Store(StoreOp::SetModel { .. })
    )));
    let rebuilt = core
        .handle(Input::LocalSized {
            key,
            served: Ok(crate::coordinator::Served::plain("m:local")),
        })
        .expect("current");
    let [Effect::Store(StoreOp::BuildContext(build))] = rebuilt.as_slice() else {
        panic!("the request is built: {rebuilt:?}");
    };
    assert_eq!((build.first, &build.snapshot), (false, &model));
}

/// A held question never goes to the model its chat had before a change that was already waiting when
/// it began: the hold is refused as busy until that change goes to the store, ahead of its read, and
/// another chat's isn't, whether the change names a model or goes back to the default. Mutations: admit
/// it; refuse every chat's; count only a named model.
#[test]
fn a_hold_begun_behind_a_waiting_model_change_never_goes_to_the_old_model() {
    use kumochi_protocol::message::{GestureId, HoldFailure, ScreenRecipient, ThreadOp};
    use std::sync::{Arc, atomic::AtomicBool};
    let local = ConnectionKind::LocalChat;
    let named = ModelChoice {
        model: ModelSlug::new("haiku").expect("valid"),
        effort: Effort::Low,
        connection: local,
    };
    for choice in [Some(named), None] {
        let mut core = Coordinator::new(ThreadId(1), T, RunId(9), Vec::new());
        core.handle(chatgpt_signed_out()).expect("current");
        let here = kind_ready(local, 7);
        note_local(&mut core, &here);
        core.handle(here).expect("current");
        core.handle(claude_ready(5)).expect("current");
        core.handle(Input::LocalTurn {
            turn: 1,
            thread: Some(T),
            working: None,
            sent_on: Some(ScreenRecipient {
                connection: CLAUDE,
                slug: ModelSlug::new("haiku").expect("valid"),
            }),
            text: "hi".into(),
        })
        .expect("a turn");
        core.handle(Input::TurnStored { run: R }).expect("current");
        let Input::ContextBuilt(old) = built_on(CLAUDE, "haiku") else {
            unreachable!("a build result");
        };
        let cloud = old.snapshot.expect("a snapshot");
        let picked = core
            .handle(Input::ThreadOp(ThreadOp::SetModel {
                request: 1,
                thread: T,
                choice,
            }))
            .expect("a change");
        assert_eq!(picked, Vec::new(), "it waits for the turn");
        let hold = |core: &Coordinator, thread| {
            let key = crate::coordinator::HoldKey {
                epoch: 0,
                gesture: GestureId(1),
            };
            let cancel = Arc::new(AtomicBool::new(false));
            core.prepare_hold(key, Some(thread), 0, cloud.clone(), cancel)
                .map(|op| matches!(op, StoreOp::ReadHold(_)))
        };
        assert_eq!(hold(&core, T), Err(HoldFailure::Busy));
        assert_eq!(hold(&core, ThreadId(1)), Ok(true), "another chat");
        let routed = core.handle(built_on(CLAUDE, "haiku")).expect("current");
        let set = |effect: &Effect| matches!(effect, Effect::Store(StoreOp::SetModel { .. }));
        assert!(routed.iter().any(set), "{routed:?}");
        assert_eq!(hold(&core, T), Ok(true));
    }
}

/// A repeat sent on by name behind a running turn goes to the store with that name, and its thread's
/// model changes only once its own first build has read it, as with a local server ready. Mutations:
/// drop the name of a repeat that waits; let the change through while the store has the repeat; or
/// wait for the named one alone.
#[test]
fn a_model_change_waits_for_a_repeat_sent_on_by_name_behind_a_run() {
    use kumochi_protocol::message::{EventId, RepeatHow, ScreenRecipient, ThreadOp};
    let sets = |effects: &[Effect]| {
        let set = |effect: &&Effect| matches!(effect, Effect::Store(StoreOp::SetModel { .. }));
        effects.iter().filter(set).count()
    };
    for (named, local) in [(false, false), (true, false), (false, true)] {
        let mut core = Coordinator::new(ThreadId(1), T, RunId(9), Vec::new());
        core.set_local_arrival(local.then(local_server));
        core.handle(chatgpt_signed_out()).expect("current");
        core.handle(claude_ready(5)).expect("current");
        core.handle(Input::Turn {
            turn: 1,
            thread: Some(ThreadId(1)),
            text: "hi".into(),
        })
        .expect("a turn");
        core.handle(Input::TurnStored { run: R }).expect("current");
        let to = named.then(|| ScreenRecipient {
            connection: CLAUDE,
            slug: ModelSlug::new("haiku").expect("valid"),
        });
        let admitted = core
            .handle(Input::Repeat {
                turn: 2,
                thread: T,
                event: EventId(5),
                how: RepeatHow::TryAgain,
                working: None,
                sent_on: to.clone(),
            })
            .expect("a repeat");
        assert_eq!(core.current_run(), Some(R), "it waits for the store");
        let goes = to.map_or(
            crate::coordinator::Audience::Any,
            crate::coordinator::Audience::SentOn,
        );
        assert!(
            matches!(&admitted[..], [Effect::Store(StoreOp::BeginRepeat { run: R2, audience, .. })]
                if *audience == goes),
            "{named}: {admitted:?}"
        );
        let now = usize::from(!named && !local);
        let change = Input::ThreadOp(ThreadOp::SetModel {
            request: 1,
            thread: T,
            choice: None,
        });
        assert_eq!(
            sets(&core.handle(change).expect("a change")),
            now,
            "{named}"
        );
        let promoted = core.handle(Input::TurnStored { run: R2 }).expect("current");
        assert_eq!(sets(&promoted), 0, "{named}");
        assert_eq!(core.current_run(), Some(R2));
        let routed = core
            .handle(keyed(built_on(CLAUDE, "haiku"), R2, 2))
            .expect("current");
        assert!(started(&routed), "{named}: {routed:?}");
        assert_eq!(sets(&routed), 1 - now, "{named}");
    }
}

/// Once bound, found ready before its first build or released, the run follows today's rule for a
/// bound run: its kind being found again ends it.
#[test]
fn a_run_bound_to_claude_code_ends_when_it_is_found_again() {
    let (mut core, effects) = claude_turn(
        vec![chatgpt_signed_out(), claude(Availability::Finding)],
        vec![claude_ready(5)],
    );
    assert!(started(&effects));
    assert_eq!(
        core.handle(claude(Availability::Finding)),
        Ok(failed(Some(model_unavailable()))),
        "found before the first build"
    );

    let mut core = waiting();
    released(&core.handle(claude_ready(5)).expect("current"), R);
    assert!(started(
        &core
            .handle(keyed(built_on(CLAUDE, "haiku"), R, 2))
            .expect("current")
    ));
    assert_eq!(
        core.handle(claude(Availability::Finding)),
        Ok(failed(Some(model_unavailable())))
    );
}

/// The release build is a first build, so the model check (S4) runs on the released route.
#[test]
fn a_model_claude_code_doesnt_offer_is_refused_at_the_release_build() {
    let mut core = waiting();
    released(&core.handle(claude_ready(5)).expect("current"), R);
    assert_eq!(
        core.handle(keyed(built_on(CLAUDE, "opus"), R, 2)),
        Ok(failed(Some(model_unavailable())))
    );
}

/// A waiting run has no build, so a second result for the build it waited at is stale.
#[test]
fn a_second_result_for_the_waiting_build_is_stale() {
    let mut core = waiting();
    assert_eq!(
        core.handle(built_on(CLAUDE, "haiku")),
        Err(crate::coordinator::Stale)
    );
    released(&core.handle(claude_ready(5)).expect("current"), R);
}

/// A waiting run has no build, so a delete accepted and answered meanwhile builds nothing.
#[test]
fn a_delete_answered_during_the_wait_builds_nothing() {
    let mut core = waiting();
    let other = ThreadId(8);
    let delete = Input::Delete {
        thread: other,
        after_turns: 0,
        resend: false,
    };
    let answered = Input::Deleted {
        thread: other,
        outcome: kumochi_protocol::message::Deleted::Removed,
        last_run: None,
    };
    for input in [delete, answered] {
        let effects = core.handle(input).expect("accepted");
        assert!(
            !effects.iter().any(|effect| matches!(
                effect,
                Effect::Store(StoreOp::BuildContext(_))
                    | Effect::ArmDeadline { .. }
                    | Effect::ArmDeadlineAt { .. }
            )),
            "{effects:?}"
        );
    }
    released(&core.handle(claude_ready(5)).expect("current"), R);
}

/// Only the route's own listing says a model takes pictures: the dev fixture's trusted drawing
/// authorizes none, and a fixture listing a synthetic image model authorizes exactly that one.
#[test]
fn trusted_drawing_alone_takes_no_pictures_and_only_a_listed_model_does() {
    let chatgpt = kumochi_protocol::message::ConnectionKind::ChatGpt;
    let image = ModelSlug::new("synthetic-image").expect("valid");
    let text = ModelSlug::new("synthetic-text").expect("valid");
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.handle(Input::Engines(
        chatgpt,
        Availability::Ready(Ready::fixture()),
    ))
    .expect("never stale");
    assert!(core.trusted_draw());
    assert!(!core.takes_pictures(chatgpt, &image));
    core.handle(Input::Engines(
        chatgpt,
        Availability::Ready(Ready {
            models: vec![info("synthetic-image"), info("synthetic-text")],
            images: Some(vec![image.clone()]),
            ..Ready::fixture()
        }),
    ))
    .expect("never stale");
    assert!(core.takes_pictures(chatgpt, &image));
    assert!(!core.takes_pictures(chatgpt, &text));
}

#[test]
fn an_image_claim_for_an_unlisted_model_grants_no_picture_eligibility() {
    let kind = ConnectionKind::ChatGpt;
    let tag = ConnectionTag(7);
    let absent = ModelSlug::new("unlisted-image").unwrap();
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.handle(Input::Engines(
        kind,
        Availability::Ready(Ready {
            connection: tag,
            models: vec![info("listed-text")],
            images: Some(vec![absent.clone()]),
            trusted_draw: false,
        }),
    ))
    .unwrap();
    assert_eq!(
        (
            core.pictured(Route { kind, tag }, Some(&absent)),
            core.picture_models(),
        ),
        (false, Vec::new()),
    );
}

/// A turn that arrives while the account fences `ChatGPT`'s history, whether its check is pending
/// or refused, records the block, so its build reads no history for `ChatGPT`; the same report
/// without the fence doesn't. Only the account lifts the fence, not a ready report.
#[test]
fn a_turn_while_chatgpt_is_fenced_arrives_blocked_until_the_account_lifts_it() {
    let arrival = |core: &mut Coordinator| {
        core.handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "hi".into(),
        })
        .expect("a turn is never stale");
        core.handle(Input::TurnStored { run: R })
            .expect("current")
            .iter()
            .find_map(|effect| match effect {
                Effect::Store(StoreOp::BuildContext(build)) => Some(build.arrived.clone()),
                _ => None,
            })
            .expect("a build starts")
    };
    let chatgpt = kumochi_protocol::message::ConnectionKind::ChatGpt;
    for now in [Availability::Finding, Availability::Unavailable(sign_in())] {
        for unproved in [true, false] {
            let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
            core.handle(Input::Engines(chatgpt, now.clone()))
                .expect("never stale");
            if unproved {
                core.fence_chatgpt_reads();
            }
            assert_eq!(arrival(&mut core).chatgpt_blocked(), unproved, "{now:?}");
        }
    }
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.fence_chatgpt_reads();
    core.handle(ready(8, &["m"])).expect("never stale");
    assert!(
        arrival(&mut core).chatgpt_blocked(),
        "a ready report leaves it"
    );
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.fence_chatgpt_reads();
    core.lift_chatgpt_fence();
    assert!(
        !arrival(&mut core).chatgpt_blocked(),
        "the account lifts it"
    );
}

/// A saved local choice is refused at its first build with Open Settings, and nothing starts,
/// though `ChatGPT` is ready with the same model.
#[test]
fn a_local_choice_is_refused_and_never_answered_on_chatgpt() {
    let mut core = turn_after(vec![ready(7, &["haiku"])]);
    assert_eq!(
        core.handle(built_on(ConnectionKind::LocalChat, "haiku")),
        Ok(failed(Some(open(ErrorKey::ModelUnavailable))))
    );
}

/// A cold local server loads its model before its first output, so until then the run's deadline
/// holds that wait too; the first output starts the usual wall clock, once.
#[tokio::test(start_paused = true)]
async fn a_local_runs_wall_clock_starts_at_its_first_output() {
    let armed = |effects: Vec<Effect>| {
        effects.into_iter().find_map(|effect| match effect {
            Effect::ArmDeadlineAt { run: R, at } => {
                Some(at.duration_since(tokio::time::Instant::now()))
            }
            _ => None,
        })
    };
    let began = |core: &mut Coordinator| {
        core.handle(Input::Engine {
            key: key(1),
            event: TurnEvent::Began,
        })
        .expect("current")
    };
    for (kind, waits) in [
        (
            ConnectionKind::LocalChat,
            Some(crate::connections::local::FIRST_OUTPUT + WALL_CLOCK),
        ),
        (ConnectionKind::AnthropicKey, None),
    ] {
        let mut core = turn_after(vec![kind_ready(kind, 5)]);
        let effects = core.handle(built_on(kind, "haiku")).expect("current");
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::StartEngine { .. }))
        );
        assert_eq!(armed(effects), waits, "{kind:?}");
        assert_eq!(armed(began(&mut core)), waits.map(|_| WALL_CLOCK));
        assert_eq!(armed(began(&mut core)), None, "only the first output");
    }
}

/// The shell hears once, ten seconds after a turn went to the model on this computer, that it still
/// has no word: thinking is none. A word, a call, a stop or a lost shell ends the wait first, and a
/// cloud turn has none though a local model is ready. Mutations: say it for any route; say it again;
/// count thinking as a word; wait on past a word or a call.
#[tokio::test(start_paused = true)]
async fn the_shell_hears_once_that_a_local_turn_still_has_no_word() {
    let ten = std::time::Duration::from_secs(10);
    let local = ConnectionKind::LocalChat;
    let started = |kind| {
        let mut core = turn_after(vec![
            kind_ready(ConnectionKind::ChatGpt, 4),
            kind_ready(local, 5),
        ]);
        core.handle(built_on(kind, "haiku")).expect("current");
        core
    };
    let says = |core: &mut Coordinator, event| {
        core.handle(Input::Engine { key: key(1), event })
            .expect("current");
    };
    let due = |core: &Coordinator| {
        core.local_slow_at()
            .map(|at| at - tokio::time::Instant::now())
    };

    let mut core = started(local);
    assert_eq!(due(&core), Some(ten));
    says(&mut core, TurnEvent::Began);
    assert_eq!(due(&core), Some(ten), "thinking is no word");
    assert_eq!(
        core.handle(Input::LocalSlow),
        Ok(vec![Effect::Control(ControlToShell::LocalSlow { run: R })])
    );
    assert_eq!(due(&core), None, "once");
    assert_eq!(core.handle(Input::LocalSlow), Ok(Vec::new()));

    let word = TurnEvent::TextDelta("Hi".to_owned());
    let call = TurnEvent::ToolCallStarted {
        call: crate::engines::CallId::new("call_0").expect("call"),
        name: crate::engines::ToolName::Draw,
    };
    for event in [word, call] {
        let mut core = started(local);
        says(&mut core, event.clone());
        assert_eq!(due(&core), None, "{event:?}");
    }
    let stop = Input::Stop {
        run: R,
        revealed: Vec::new(),
    };
    for input in [stop, Input::ShellLost] {
        let mut core = started(local);
        core.handle(input).expect("current");
        assert_eq!(due(&core), None);
    }
    assert_eq!(due(&started(ConnectionKind::ChatGpt)), None, "a cloud turn");
}

#[test]
fn a_local_round_that_ends_untold_is_unfinished_never_retried() {
    let core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    let unfinished = kumochi_protocol::message::UserError::from(
        kumochi_protocol::message::ErrorKey::LocalUnfinished,
    );
    assert_eq!(
        core.engine_reason(Some(on(ConnectionKind::LocalChat, 5)), Finish::Truncated),
        Some(unfinished)
    );
    assert_ne!(
        core.engine_reason(Some(on(ConnectionKind::ChatGpt, 5)), Finish::Truncated)
            .map(|error| error.key()),
        Some(kumochi_protocol::message::ErrorKey::LocalUnfinished)
    );
}

/// A local server that can't be reached for a later round already had the turn in the first, so only
/// the first says it was never reached.
#[test]
fn only_a_first_round_says_the_local_server_was_not_reached() {
    let core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    for (round, expected) in [
        (1, ErrorKey::LocalNotAnswering),
        (2, ErrorKey::LocalUnfinished),
    ] {
        let unreached = Finish::Failed(EngineFailure::Local(
            crate::connections::local::Failure::Unreachable,
        ));
        let reason = core.round_reason(BuildKey { round, ..key(1) }, unreached);
        assert_eq!(
            reason.map(|reason| reason.key()),
            Some(expected),
            "round {round}"
        );
    }
}

/// A Claude Code round that ends without its own reason still tells the shell it failed, so the
/// run never ends `Failed` with no error; another route's provider failure stays untold.
#[test]
fn a_claude_code_round_that_fails_untold_is_claude_code_failed() {
    let core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    let claude = Some(on(ConnectionKind::ClaudeCode, 5));
    for failure in [
        EngineFailure::Provider,
        EngineFailure::ClaudeStream(crate::engines::ClaudeStreamFailure::NotJson),
    ] {
        assert_eq!(
            core.engine_reason(claude, Finish::Failed(failure)),
            Some(UserError::from(ErrorKey::ClaudeCodeFailed))
        );
    }
    assert_eq!(
        core.engine_reason(claude, Finish::Failed(EngineFailure::TurnCap)),
        None
    );
    assert_eq!(
        core.engine_reason(
            Some(on(ConnectionKind::ChatGpt, 5)),
            Finish::Failed(EngineFailure::Provider)
        ),
        None
    );
}

/// The shipped route follows its facts row, but only an authorized model can receive a picture.
#[test]
fn a_shipped_local_route_requires_an_authorized_image_model() {
    use crate::connections::facts::{self, KINDS};
    use crate::coordinator::PictureRoutes;
    for kind in KINDS {
        assert_eq!(
            PictureRoutes::SHIPPED.allows(kind),
            facts::of(kind).pictures,
            "{kind:?}"
        );
    }
    assert!(PictureRoutes::SHIPPED.allows(ConnectionKind::LocalChat));
    let haiku = ModelSlug::new("haiku").expect("valid");
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    for kind in [ConnectionKind::ChatGpt, ConnectionKind::LocalChat] {
        core.handle(Input::Engines(
            kind,
            Availability::Ready(Ready {
                connection: ConnectionTag(5),
                models: vec![info("haiku")],
                trusted_draw: false,
                images: Some(vec![haiku.clone()]),
            }),
        ))
        .expect("never stale");
    }
    assert!(core.takes_pictures(ConnectionKind::ChatGpt, &haiku));
    assert!(core.pictured(on(ConnectionKind::ChatGpt, 5), Some(&haiku)));
    assert!(core.takes_pictures(ConnectionKind::LocalChat, &haiku));
    assert!(core.pictured(on(ConnectionKind::LocalChat, 5), Some(&haiku)));
    core.set_pictures(PictureRoutes::new(true, true));
    assert!(!core.takes_pictures(ConnectionKind::LocalChat, &haiku));
    assert!(!core.pictured(on(ConnectionKind::LocalChat, 5), Some(&haiku)));
}

/// A local run is bound to the server it arrived under: its engine is built only for that
/// server's tag, a replaced server ends it with Open Settings, and the new server never answers
/// it.
#[test]
fn a_replaced_local_server_ends_the_run_bound_to_the_old_one() {
    let local = kumochi_protocol::message::ConnectionKind::LocalChat;
    let (mut core, effects) = turn_on(local, vec![chatgpt_signed_out(), kind_ready(local, 5)]);
    let request = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::StartEngine { request } => Some(request.clone()),
            _ => None,
        })
        .expect("the engine starts");
    assert_eq!(route(&core), on(local, 5));
    assert_eq!(core.local_tag(&request).map(|local| local.tag), Some(5));
    assert_eq!(
        core.handle(kind_ready(local, 9)),
        Ok(failed_as(
            Some(local_moved()),
            not_sent(HistoryFailureCause::LocalMoved)
        ))
    );
    assert_eq!(core.local_tag(&request), None);
}

/// A run whose server gives no context size in its list asks for it once its first build is
/// accepted, and builds again with the answer; a build after that asks nothing. Only the answer to
/// the build that waits counts, once. The shell hears of a slow turn ten seconds after that question,
/// which may load the model, not after the request. Mutation: start the wait again at the request.
#[tokio::test(start_paused = true)]
async fn a_local_run_builds_with_the_answer_to_its_own_question_about_the_context() {
    use crate::context::window::Window;

    let local = kumochi_protocol::message::ConnectionKind::LocalChat;
    let ready = kind_ready(local, 5);
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    note_local(&mut core, &ready);
    core.handle(ready).expect("never stale");
    let unasked = crate::coordinator::LocalArrival {
        served: None,
        ..core.local_arrival().expect("arrived").clone()
    };
    core.set_local_arrival(Some(unasked.clone()));
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "hi".into(),
    })
    .expect("a turn is never stale");
    core.handle(Input::TurnStored { run: R }).expect("current");
    let Input::ContextBuilt(unsized_build) = built_on(local, "haiku") else {
        unreachable!("a build result");
    };
    let unsized_build = ContextBuilt {
        result: Err(crate::coordinator::Unbuilt::Unsized),
        ..unsized_build
    };
    let key = unsized_build.key;
    let asked = core
        .handle(Input::ContextBuilt(unsized_build))
        .expect("current");
    assert!(
        matches!(asked.as_slice(), [Effect::ArmDeadlineAt { run: R, .. }, Effect::SizeLocal { key: asked, local }]
            if *asked == key && *local == unasked),
        "{asked:?}"
    );
    let slow_at = core.local_slow_at();
    let ten = std::time::Duration::from_secs(10);
    assert_eq!(slow_at, Some(tokio::time::Instant::now() + ten));
    tokio::time::advance(ten / 2).await;
    let answer = |key, size| Input::LocalSized {
        key,
        served: Ok(crate::coordinator::Served {
            window: Window::of(size),
            ..crate::coordinator::Served::plain("m:local")
        }),
    };
    let displaced = BuildKey {
        attempt: key.attempt + 1,
        ..key
    };
    assert_eq!(
        core.handle(answer(displaced, Some(8_192))),
        Err(crate::coordinator::Stale)
    );
    let rebuilt = core.handle(answer(key, Some(32_768))).expect("current");
    let [Effect::Store(StoreOp::BuildContext(build))] = rebuilt.as_slice() else {
        panic!("the request is built: {rebuilt:?}");
    };
    assert_eq!(build.arrived.window(), Some(Window::of(Some(32_768))));
    let key_built = build.key;
    let Input::ContextBuilt(sized_build) = built_on(local, "haiku") else {
        unreachable!("a build result");
    };
    core.handle(Input::ContextBuilt(ContextBuilt {
        key: key_built,
        ..sized_build
    }))
    .expect("current");
    assert_eq!(core.local_slow_at(), slow_at, "one wait");
    assert_eq!(
        core.handle(answer(key, Some(4_096))),
        Err(crate::coordinator::Stale),
        "an answer counts once"
    );
    assert_eq!(
        core.arrived_now().window(),
        None,
        "the next run asks for itself"
    );
}

/// A turn to a saved server that is down outlives the only cloud connection there was, lost before its
/// first build or while it waits for the server. Mutation: end it once no kind it arrived with is ready.
#[test]
fn a_turn_waiting_for_its_local_server_outlives_an_unrelated_connection() {
    use kumochi_protocol::message::ConnectionKind::{AnthropicKey, LocalChat};
    for waiting in [false, true] {
        let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
        note_local(&mut core, &kind_ready(LocalChat, 5));
        core.handle(kind_ready(AnthropicKey, 6))
            .expect("never stale");
        core.handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "hi".into(),
        })
        .expect("a turn is never stale");
        core.handle(Input::TurnStored { run: R }).expect("current");
        let Input::ContextBuilt(read) = built_on(LocalChat, "haiku") else {
            unreachable!("a build result");
        };
        let key = read.key;
        let asks = Input::ContextBuilt(ContextBuilt {
            result: Err(crate::coordinator::Unbuilt::Unsized),
            ..read
        });
        let gone = Input::Engines(
            AnthropicKey,
            Availability::Unavailable(ErrorKey::ModelUnavailable.into()),
        );
        let (first, second) = if waiting { (asks, gone) } else { (gone, asks) };
        core.handle(first).expect("current");
        core.handle(second).expect("the turn goes on");
        let rebuilt = core
            .handle(Input::LocalSized {
                key,
                served: Ok(crate::coordinator::Served::plain("m:local")),
            })
            .expect("the turn still waits");
        assert!(
            matches!(
                rebuilt.as_slice(),
                [Effect::Store(StoreOp::BuildContext(_))]
            ),
            "{rebuilt:?}"
        );
    }
}

/// A turn pinned to `ChatGPT` arrived while only the local server was ready. Retiring it before
/// the first build must not claim the run was local: the build refuses the `ChatGPT` choice.
#[test]
fn retiring_a_candidate_before_the_first_build_never_claims_the_runs_route() {
    let local = kumochi_protocol::message::ConnectionKind::LocalChat;
    let mut core = turn_after(vec![chatgpt_signed_out(), kind_ready(local, 5)]);
    assert_eq!(
        core.handle(Input::Engines(
            local,
            Availability::Unavailable(ErrorKey::LocalOff.into())
        )),
        Ok(Vec::new()),
        "a run pinned to ChatGPT is not told it was local"
    );
    assert_eq!(
        core.handle(built(None, Vec::new())),
        Ok(failed(Some(sign_in())))
    );
}

/// A turn pinned to the local server arrived while `ChatGPT` was ready too. Retiring that server
/// before the first build refuses the local choice as moved, not as an unbound turn.
#[test]
fn a_local_choice_whose_server_retired_before_the_build_is_moved() {
    let local = kumochi_protocol::message::ConnectionKind::LocalChat;
    let mut core = turn_after(vec![ready(7, &["m"]), kind_ready(local, 5)]);
    assert_eq!(
        core.handle(Input::Engines(
            local,
            Availability::Unavailable(ErrorKey::LocalOff.into())
        )),
        Ok(Vec::new())
    );
    assert_eq!(
        core.handle(built_on(local, "local-model")),
        Ok(failed_as(
            Some(local_moved()),
            not_sent(HistoryFailureCause::LocalMoved)
        ))
    );
}

/// A local route still being checked gives a typed turn no tag, so its store write refuses it as
/// `LocalOff` with nothing kept; only a Ready server's tag binds a turn.
#[test]
fn a_local_route_being_checked_gives_a_turn_no_tag() {
    let local = kumochi_protocol::message::ConnectionKind::LocalChat;
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.handle(Input::Engines(local, Availability::Finding))
        .expect("never stale");
    assert_eq!(core.arrived_now().get(local), None);
    core.handle(kind_ready(local, 5)).expect("never stale");
    assert_eq!(core.arrived_now().get(local), Some(ConnectionTag(5)));
}

/// A local server that no longer offers the run's model, under the same tag, takes no send.
#[test]
fn a_local_send_goes_only_to_a_model_its_server_offers_now() {
    let local = kumochi_protocol::message::ConnectionKind::LocalChat;
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.handle(kind_ready(local, 5)).expect("never stale");
    assert!(core.offered(on(local, 5), Some("haiku"), None));
    core.handle(Input::Engines(
        local,
        Availability::Ready(Ready {
            connection: ConnectionTag(5),
            models: vec![info("other")],
            trusted_draw: false,
            images: Some(Vec::new()),
        }),
    ))
    .expect("never stale");
    assert!(!core.offered(on(local, 5), Some("haiku"), None));
}

/// What a catalog tells the shell of which models take an image: only listed models the route's
/// switch and fresh fact allow, unknown while the listing or fact can't say, and a kind owed only
/// when its availability or the switches change. Mutations: owe nothing, owe an unchanged answer,
/// keep an unlisted model, ignore the switch, or answer "none" instead of unknown.
#[test]
fn each_catalogs_image_answer_is_picture_models_and_unknown_while_it_cant_say() {
    use crate::coordinator::PictureRoutes;

    let slugs = |slugs: &[&str]| -> Vec<ModelSlug> {
        slugs
            .iter()
            .map(|slug| ModelSlug::new(slug).expect("valid"))
            .collect()
    };
    let infos =
        |slugs: &[&str]| -> Vec<ModelInfo> { slugs.iter().map(|slug| info(slug)).collect() };
    let ready = |kind, models: &[&str], images: Option<&[&str]>| {
        Input::Engines(
            kind,
            Availability::Ready(Ready {
                connection: ConnectionTag(7),
                models: infos(models),
                trusted_draw: false,
                images: images.map(slugs),
            }),
        )
    };
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.set_pictures(PictureRoutes::new(false, true));
    assert_eq!(
        core.take_image_models().len(),
        4,
        "a switch change owes every kind"
    );
    assert_eq!(core.take_image_models(), []);

    core.handle(ready(
        ConnectionKind::ChatGpt,
        &["a", "b"],
        Some(&["b", "unlisted"]),
    ))
    .expect("never stale");
    assert_eq!(core.take_image_models(), [ConnectionKind::ChatGpt]);
    assert_eq!(
        core.image_models(ConnectionKind::ChatGpt, &infos(&["a", "b"])),
        Some(slugs(&["b"]))
    );
    assert_eq!(
        core.image_models(ConnectionKind::ChatGpt, &infos(&["b", "z"])),
        None,
        "a model the listing doesn't hold has no answer"
    );
    assert_eq!(core.image_models(ConnectionKind::ChatGpt, &[]), None);
    core.handle(ready(
        ConnectionKind::ChatGpt,
        &["a", "b"],
        Some(&["b", "unlisted"]),
    ))
    .expect("never stale");
    assert_eq!(core.take_image_models(), [], "the same answer is owed once");

    core.handle(ready(ConnectionKind::AnthropicKey, &["c"], Some(&["c"])))
        .expect("never stale");
    core.handle(ready(ConnectionKind::ClaudeCode, &["d", "e"], Some(&["e"])))
        .expect("never stale");
    assert_eq!(
        core.take_image_models(),
        [ConnectionKind::AnthropicKey, ConnectionKind::ClaudeCode]
    );
    assert_eq!(
        core.image_models(ConnectionKind::AnthropicKey, &infos(&["c"])),
        Some(Vec::new()),
        "a route whose switch is off takes none"
    );
    assert_eq!(
        core.image_models(ConnectionKind::ClaudeCode, &infos(&["d", "e"])),
        Some(slugs(&["e"]))
    );

    core.handle(Input::Engines(
        ConnectionKind::ChatGpt,
        Availability::Unavailable(sign_in()),
    ))
    .expect("never stale");
    core.handle(ready(ConnectionKind::ClaudeCode, &["d", "e"], None))
        .expect("never stale");
    assert_eq!(
        core.take_image_models(),
        [ConnectionKind::ChatGpt, ConnectionKind::ClaudeCode]
    );
    assert_eq!(
        core.image_models(ConnectionKind::ChatGpt, &infos(&["a", "b"])),
        None,
        "unknown, never none"
    );
    assert_eq!(
        core.image_models(ConnectionKind::ClaudeCode, &infos(&["d", "e"])),
        None,
        "an unconfirmed fact is unknown, never none"
    );
}
