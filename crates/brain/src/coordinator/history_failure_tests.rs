use kumochi_protocol::message::{
    DeliveryProof, ErrorKey, HistoryFailure, HistoryFailureCause, SceneCuts,
};

use super::{
    Coordinator, Effect, Failure, Input, Interruption, R, RunEnd, SendKey, StoreOp, T, TurnEvent,
    end_run, engine_key, fresh, started,
};
use crate::connections::model::error::{Failure as Responses, ProviderError, RejectionOrigin};
use crate::engines::{EngineFailure, Finish};

const INVALID_USER: &[u8] =
    include_bytes!("../../fixtures/responses/subscription_sharing_invalid_user.json");
const USAGE_LIMIT: &[u8] =
    include_bytes!("../../fixtures/responses/subscription_sharing_usage_limit_exceeded.json");

fn grant(core: &mut Coordinator) {
    let key = SendKey::Build(engine_key(core, R));
    let effects = core.handle(Input::SendReady { key, hold: None }).unwrap();
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Grant(lease) if lease.key == key))
    );
}

fn finish(core: &mut Coordinator, failure: EngineFailure) -> Vec<Effect> {
    core.handle(Input::Engine {
        key: engine_key(core, R),
        event: TurnEvent::Finished(Finish::Failed(failure)),
    })
    .unwrap()
}

fn saved(cause: HistoryFailureCause, delivery: DeliveryProof) -> RunEnd {
    RunEnd::Failed(Failure::Connection(HistoryFailure { cause, delivery }))
}

#[test]
fn first_responses_http_rejections_keep_the_wire_cause_and_are_not_not_sent() {
    for (status, body, cause) in [
        (401, INVALID_USER, HistoryFailureCause::ChatGptSignIn),
        (429, USAGE_LIMIT, HistoryFailureCause::ChatGptUsageLimit),
    ] {
        let mut core = started();
        grant(&mut core);
        let refusal = Responses::Provider(ProviderError {
            origin: RejectionOrigin::AfterUpload,
            ..ProviderError::answered(status, body)
        });
        let effects = finish(&mut core, EngineFailure::Stream(refusal));
        assert!(effects.contains(&end_run(
            None,
            None,
            saved(cause, DeliveryProof::NotAccepted)
        )));
    }
}

#[test]
fn a_usage_limit_with_no_delivery_proof_keeps_its_cause_as_unproven() {
    // Before the upload finished, and inside the stream with no answer text.
    for status in [429, 200] {
        let mut core = started();
        grant(&mut core);
        let refusal = ProviderError::answered(status, USAGE_LIMIT);
        assert_eq!(refusal.origin, RejectionOrigin::Unproven);
        let effects = finish(
            &mut core,
            EngineFailure::Stream(Responses::Provider(refusal)),
        );
        assert!(
            effects.contains(&end_run(
                None,
                None,
                saved(
                    HistoryFailureCause::ChatGptUsageLimit,
                    DeliveryProof::Unproven
                )
            )),
            "{status}"
        );
    }
}

#[test]
fn a_provider_error_after_answer_text_keeps_the_partial_answer() {
    let mut core = started();
    grant(&mut core);
    core.handle(Input::Engine {
        key: engine_key(&core, R),
        event: TurnEvent::TextDelta("a partial answer".into()),
    })
    .unwrap();
    let refusal = Responses::Provider(ProviderError::answered(200, USAGE_LIMIT));
    let effects = finish(&mut core, EngineFailure::Stream(refusal));
    assert!(effects.contains(&end_run(
        Some("a partial answer"),
        None,
        saved(
            HistoryFailureCause::ChatGptUsageLimit,
            DeliveryProof::PartialAnswer
        )
    )));
}

#[test]
fn a_spent_live_budget_keeps_its_cause() {
    let mut core = started();
    grant(&mut core);
    let effects = finish(&mut core, EngineFailure::Stream(Responses::Spent));
    assert!(effects.contains(&end_run(
        None,
        None,
        saved(
            HistoryFailureCause::LiveBudgetSpent,
            DeliveryProof::Unproven
        )
    )));

    let mut core = started();
    let effects = finish(&mut core, EngineFailure::Stream(Responses::Spent));
    assert!(effects.contains(&end_run(
        None,
        None,
        saved(HistoryFailureCause::LiveBudgetSpent, DeliveryProof::NotSent)
    )));
}

#[test]
fn a_spent_budget_keeps_its_cause_on_every_route() {
    use crate::connections::{anthropic, local};
    use crate::coordinator::history_failure;

    for failure in [
        EngineFailure::Stream(Responses::Spent),
        EngineFailure::Anthropic(anthropic::error::Failure::Spent),
        EngineFailure::Local(local::Failure::Spent),
    ] {
        assert_eq!(
            history_failure::cause(&failure),
            Some((
                HistoryFailureCause::LiveBudgetSpent,
                Some(DeliveryProof::NotSent)
            )),
            "{failure:?}"
        );
    }
}

#[test]
fn ambiguous_delivery_after_a_grant_never_becomes_not_sent() {
    let session_ended = EngineFailure::Access(Some(ErrorKey::SessionEnded.into()));
    for refusal in [
        EngineFailure::Stream(Responses::Transport),
        EngineFailure::Stream(Responses::Provider(ProviderError::answered(
            401,
            INVALID_USER,
        ))),
        EngineFailure::ClaudeSignedOut {
            notice: ErrorKey::ClaudeCodeSignedOut.into(),
        },
        session_ended.clone(),
    ] {
        let mut core = started();
        grant(&mut core);
        let effects = finish(&mut core, refusal);
        assert!(effects.contains(&end_run(None, None, RunEnd::Failed(Failure::Engine))));
    }

    let mut core = started();
    let effects = finish(&mut core, session_ended);
    assert!(effects.contains(&end_run(
        None,
        None,
        saved(HistoryFailureCause::ChatGptSignIn, DeliveryProof::NotSent)
    )));
}

/// A route change that refuses the run saves it as not sent only while no grant could have
/// carried the turn; after one, the refusal keeps the generic failure, as nothing proves where
/// the request got.
#[test]
fn a_refusal_is_not_sent_only_before_any_grant() {
    use kumochi_protocol::message::ConnectionKind;

    use crate::coordinator::Availability;

    for granted in [false, true] {
        let mut core = started();
        if granted {
            grant(&mut core);
        }
        let effects = core
            .handle(Input::Engines(
                ConnectionKind::ChatGpt,
                Availability::Unavailable(ErrorKey::ModelUnavailable.into()),
            ))
            .unwrap();
        let end = if granted {
            RunEnd::Failed(Failure::Engine)
        } else {
            saved(HistoryFailureCause::Refused, DeliveryProof::NotSent)
        };
        assert!(effects.contains(&end_run(None, None, end)), "{granted}");
    }
}

/// A turn that replaces a run saves the replaced message as not sent only while no grant could
/// have carried it. Mutation: save every replaced run as not sent, or none.
#[test]
fn a_replaced_message_is_not_sent_only_before_any_grant() {
    for (granted, why) in [
        (false, Interruption::ReplacedUnsent),
        (true, Interruption::Replaced),
    ] {
        let mut core = started();
        if granted {
            grant(&mut core);
        }
        let effects = core
            .handle(Input::Turn {
                turn: 2,
                thread: Some(T),
                text: "ok".into(),
            })
            .unwrap();
        assert!(
            effects.contains(&end_run(None, None, RunEnd::Interrupted(why))),
            "{granted}"
        );
    }
}

/// Esc and Stop reach the brain as `Stop`, or as `StopScenes` while a drawing shows. Either saves
/// the message as not sent only while no grant could have carried it, its turn stored or not.
/// Mutation: save every stopped run as not sent, or none.
#[test]
fn a_stopped_message_is_not_sent_only_before_any_grant() {
    let stops: [fn() -> Input; 2] = [
        || Input::Stop {
            run: R,
            revealed: Vec::new(),
        },
        || Input::StopScenes {
            run: R,
            cuts: SceneCuts::new(Vec::new()).expect("no cuts"),
        },
    ];
    let unstored = || {
        let mut core = fresh();
        core.handle(Input::Turn {
            turn: 1,
            thread: Some(T),
            text: "hi".into(),
        })
        .expect("turn");
        core
    };
    let granted = || {
        let mut core = started();
        grant(&mut core);
        core
    };
    for (state, why) in [
        ("unstored", Interruption::StoppedUnsent),
        ("ungranted", Interruption::StoppedUnsent),
        ("granted", Interruption::Stop),
    ] {
        for stop in stops {
            let mut core = match state {
                "unstored" => unstored(),
                "granted" => granted(),
                _ => started(),
            };
            let mut effects = core.handle(stop()).expect("current");
            if state == "unstored" {
                effects.extend(core.handle(Input::TurnStored { run: R }).expect("ending"));
            }
            let ends: Vec<_> = effects
                .iter()
                .filter_map(|effect| match effect {
                    Effect::Store(StoreOp::EndRun { end, .. }) => Some(*end),
                    _ => None,
                })
                .collect();
            assert_eq!(ends, [RunEnd::Interrupted(why)], "{state}: {:?}", stop());
        }
    }
}
