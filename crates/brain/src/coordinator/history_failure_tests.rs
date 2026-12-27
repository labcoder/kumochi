use kumochi_protocol::message::{
    DeliveryProof, ErrorKey, HistoryFailure, HistoryFailureCause, SceneCuts,
};

use super::super::history_failure::{delivery, from_finish};
use super::{
    BuildKey, Coordinator, Effect, Failure, Input, Interruption, R, RunEnd, SendKey, StoreOp, T,
    TurnEvent, end_run, engine_key, fresh, started,
};
use crate::connections::local::Failure as LocalFailure;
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
fn a_chatgpt_capability_refusal_is_not_an_unnamed_retry() {
    let body =
        include_bytes!("../../fixtures/responses/subscription_sharing_unsupported_capability.json");
    for (status, origin, proof) in [
        (400, RejectionOrigin::Whole, DeliveryProof::NotAccepted),
        (200, RejectionOrigin::Unproven, DeliveryProof::Unproven),
    ] {
        let mut core = started();
        grant(&mut core);
        let refusal = ProviderError {
            origin,
            ..ProviderError::answered(status, body)
        };
        let effects = finish(
            &mut core,
            EngineFailure::Stream(Responses::Provider(refusal)),
        );
        let end = saved(HistoryFailureCause::ChatGptUnsupported, proof);
        assert!(effects.contains(&end_run(None, None, end)), "{status}");
    }
}

#[test]
fn a_temporary_refusal_needs_a_whole_first_response_to_offer_try_again() {
    let body =
        include_bytes!("../../fixtures/responses/subscription_sharing_usage_unavailable.json");
    let mut core = started();
    grant(&mut core);
    let first = engine_key(&core, R);
    let run = core.current.live().unwrap();
    for (round, origin, proof) in [
        (1, RejectionOrigin::Whole, DeliveryProof::NotAccepted),
        (1, RejectionOrigin::AfterUpload, DeliveryProof::Unproven),
        (2, RejectionOrigin::Whole, DeliveryProof::Unproven),
    ] {
        let refusal = ProviderError {
            origin,
            ..ProviderError::answered(429, body)
        };
        let finish = Finish::Failed(EngineFailure::Stream(Responses::Provider(refusal)));
        let failure = from_finish(BuildKey { round, ..first }, run, &finish);
        assert_eq!(
            RunEnd::Failed(failure),
            saved(HistoryFailureCause::ChatGptPlanOffline, proof),
            "round {round} {origin:?}"
        );
    }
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
fn a_spend_cap_before_the_upload_finishes_proves_no_delivery_or_fallback() {
    use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
    use kumochi_protocol::Secret;
    use zeroize::Zeroizing;

    let body = include_bytes!("../../fixtures/anthropic/spend-limit.json");
    let cap = ProviderFailure::answered(429, Secret::new(Zeroizing::new(body.to_vec()))).unwrap();
    let mut core = started();
    grant(&mut core);
    let failure = EngineFailure::Anthropic(Anthropic::Provider(cap));
    assert_eq!(
        delivery(engine_key(&core, R), core.current.live().unwrap(), &failure),
        None
    );
    let end = saved(
        HistoryFailureCause::AnthropicSpendLimit,
        DeliveryProof::Unproven,
    );
    assert!(finish(&mut core, failure).contains(&end_run(None, None, end)));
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

    for failure in [
        EngineFailure::Stream(Responses::Spent),
        EngineFailure::Anthropic(anthropic::error::Failure::Spent),
        EngineFailure::Local(local::Failure::Spent),
    ] {
        let effects = finish(&mut started(), failure.clone());
        assert!(
            effects.contains(&end_run(
                None,
                None,
                saved(HistoryFailureCause::LiveBudgetSpent, DeliveryProof::NotSent)
            )),
            "{failure:?}"
        );
    }
}

fn anthropic(status: u16, origin: RejectionOrigin) -> EngineFailure {
    use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
    use kumochi_protocol::Secret;
    use zeroize::Zeroizing;

    let mut refusal =
        ProviderFailure::answered(status, Secret::new(Zeroizing::new(Vec::new()))).unwrap();
    refusal.origin = origin;
    EngineFailure::Anthropic(Anthropic::Provider(refusal))
}

fn responses(status: u16, origin: RejectionOrigin) -> EngineFailure {
    EngineFailure::Stream(Responses::Provider(ProviderError {
        origin,
        ..ProviderError::answered(status, b"")
    }))
}

/// Mutations: take a refusal that isn't whole; take `Transport` as not sent.
#[test]
fn only_a_finished_refusal_or_an_unopened_connection_proves_a_granted_request_undelivered() {
    use crate::connections::anthropic::error::Failure as Anthropic;
    use DeliveryProof::{NotAccepted, NotSent};
    use RejectionOrigin::{AfterUpload, Unproven, Whole};

    let mut core = started();
    grant(&mut core);
    let key = engine_key(&core, R);
    let mut cases = vec![
        (EngineFailure::Stream(Responses::Unreachable), Some(NotSent)),
        (
            EngineFailure::Anthropic(Anthropic::Unreachable),
            Some(NotSent),
        ),
        (EngineFailure::Stream(Responses::Transport), None),
        (EngineFailure::Anthropic(Anthropic::Transport), None),
        (EngineFailure::Stream(Responses::Truncated), None),
        (EngineFailure::Anthropic(Anthropic::Truncated), None),
        (EngineFailure::Stream(Responses::Spent), None),
        (EngineFailure::Stream(Responses::Request), None),
        (EngineFailure::Access(None), None),
        (EngineFailure::Provider, None),
        (
            EngineFailure::ClaudeSignedOut {
                notice: ErrorKey::ClaudeCodeSignedOut.into(),
            },
            None,
        ),
        (responses(200, Unproven), None),
        (anthropic(200, Unproven), None),
    ];
    for status in [401, 402, 403, 429, 500, 502, 503, 504, 529] {
        cases.push((responses(status, Whole), Some(NotAccepted)));
        cases.push((anthropic(status, Whole), Some(NotAccepted)));
        for origin in [AfterUpload, Unproven] {
            cases.push((responses(status, origin), None));
            cases.push((anthropic(status, origin), None));
        }
    }
    for (failure, proof) in cases {
        let run = core.current.live().unwrap();
        assert_eq!(delivery(key, run, &failure), proof, "{failure:?}");
        for other in [
            BuildKey { round: 2, ..key },
            BuildKey {
                attempt: key.attempt + 1,
                ..key
            },
        ] {
            assert_eq!(
                delivery(other, run, &failure),
                None,
                "{other:?} {failure:?}"
            );
        }
    }
}

/// Before a grant only a failure that stopped the send itself says anything: a refusal then
/// answered another request, such as a compaction's.
#[test]
fn before_any_grant_only_a_send_that_never_started_proves_not_sent() {
    let core = started();
    let (key, run) = (engine_key(&core, R), core.current.live().unwrap());
    for (failure, proof) in [
        (EngineFailure::Access(None), Some(DeliveryProof::NotSent)),
        (
            EngineFailure::Stream(Responses::Spent),
            Some(DeliveryProof::NotSent),
        ),
        (
            EngineFailure::Stream(Responses::Request),
            Some(DeliveryProof::NotSent),
        ),
        (
            EngineFailure::Anthropic(crate::connections::anthropic::error::Failure::Request),
            Some(DeliveryProof::NotSent),
        ),
        (
            EngineFailure::Local(LocalFailure::Request),
            Some(DeliveryProof::NotSent),
        ),
        (responses(429, RejectionOrigin::Whole), None),
        (EngineFailure::Stream(Responses::Transport), None),
    ] {
        assert_eq!(delivery(key, run, &failure), proof, "{failure:?}");
        let later = BuildKey { round: 2, ..key };
        assert_eq!(delivery(later, run, &failure), None, "{failure:?}");
    }
}

/// History keeps a 4xx's cause as not accepted whatever its body was, as it always has, and a 5xx
/// that names one only when the refusal is whole. Mutations: save only whole refusals; save every
/// status.
#[test]
fn a_4xx_keeps_its_cause_without_a_whole_body_and_a_5xx_needs_one() {
    use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
    use RejectionOrigin::{AfterUpload, Unproven, Whole};
    use kumochi_protocol::Secret;
    use zeroize::Zeroizing;

    const BILLING: &[u8] = include_bytes!("../../fixtures/anthropic/billing-error.json");
    let kept = saved(
        HistoryFailureCause::AnthropicBilling,
        DeliveryProof::NotAccepted,
    );
    let generic = RunEnd::Failed(Failure::Engine);
    for (status, origin, end) in [
        (402, Whole, kept),
        (402, AfterUpload, kept),
        (402, Unproven, generic),
        (503, Whole, kept),
        (503, AfterUpload, generic),
        (503, Unproven, generic),
    ] {
        let mut core = started();
        grant(&mut core);
        let body = Secret::new(Zeroizing::new(BILLING.to_vec()));
        let mut refusal = ProviderFailure::answered(status, body).unwrap();
        refusal.origin = origin;
        let failure = EngineFailure::Anthropic(Anthropic::Provider(refusal));
        let effects = finish(&mut core, failure);
        assert!(
            effects.contains(&end_run(None, None, end)),
            "{status} {origin:?}: {effects:?}"
        );
    }
}

/// A refusal with no cause of its own is saved as not accepted only when the provider provably turned
/// the whole request down. A server error, a gateway's page or a cut body, an answer before the upload
/// ended, an error inside the stream and a stalled, dropped or unreadable connection stay generic.
/// Mutations: save every proven refusal; save every 4xx; save every failure.
#[test]
fn a_refusal_with_no_cause_is_not_accepted_only_when_a_4xx_is_whole() {
    use crate::connections::anthropic::error::Failure as Anthropic;
    use RejectionOrigin::{AfterUpload, Unproven, Whole};

    let refused = saved(HistoryFailureCause::Refused, DeliveryProof::NotAccepted);
    let generic = RunEnd::Failed(Failure::Engine);
    let mut cases = vec![
        (responses(200, Unproven), generic),
        (anthropic(200, Unproven), generic),
    ];
    for status in [400, 403, 429] {
        for (origin, end) in [
            (Whole, refused),
            (AfterUpload, generic),
            (Unproven, generic),
        ] {
            cases.push((responses(status, origin), end));
            cases.push((anthropic(status, origin), end));
        }
    }
    for status in [500, 502, 503, 504, 529] {
        for origin in [Whole, AfterUpload, Unproven] {
            cases.push((responses(status, origin), generic));
            cases.push((anthropic(status, origin), generic));
        }
    }
    for failure in [
        Responses::Transport,
        Responses::Truncated,
        Responses::Protocol,
        Responses::Incomplete,
    ] {
        cases.push((EngineFailure::Stream(failure), generic));
    }
    for failure in [
        Anthropic::Transport,
        Anthropic::Truncated,
        Anthropic::Protocol,
    ] {
        cases.push((EngineFailure::Anthropic(failure), generic));
    }
    for (failure, end) in cases {
        let mut core = started();
        grant(&mut core);
        let effects = finish(&mut core, failure.clone());
        assert!(
            effects.contains(&end_run(None, None, end)),
            "{failure:?}: {effects:?}"
        );
    }
}

/// A model server on this computer that can't be reached is saved as that, with nothing sent, but only
/// for the first round: a later round's server had the turn, and may have answered part of it.
/// Mutations: save it as the generic failure; save it for every round.
#[test]
fn an_unreachable_local_server_is_saved_as_the_cause_for_the_first_round_only() {
    let unreachable = EngineFailure::Local(LocalFailure::Unreachable);
    let mut core = started();
    grant(&mut core);
    let end = saved(
        HistoryFailureCause::LocalNotAnswering,
        DeliveryProof::NotSent,
    );
    let effects = finish(&mut core, unreachable.clone());
    assert!(effects.contains(&end_run(None, None, end)), "{effects:?}");

    let mut core = started();
    grant(&mut core);
    let key = BuildKey {
        round: 2,
        ..engine_key(&core, R)
    };
    for wrote_reply in [false, true] {
        let run = core.current.live_mut().unwrap();
        run.progress.wrote_reply = wrote_reply;
        let failed = Finish::Failed(unreachable.clone());
        assert_eq!(from_finish(key, run, &failed), Failure::Engine);
    }
}

/// A turn whose bearer never came wasn't sent, and is saved so, naming `ChatGPT` when that is what
/// couldn't be reached. Once a grant could carry the turn it proves nothing. Mutations: save it as
/// the generic failure; save it after a grant.
#[test]
fn a_turn_with_no_bearer_is_saved_as_not_sent() {
    for (notice, cause) in [
        (
            Some(ErrorKey::AccountOffline),
            HistoryFailureCause::ChatGptUnreachable,
        ),
        (
            Some(ErrorKey::CredentialsUnavailable),
            HistoryFailureCause::Refused,
        ),
        (None, HistoryFailureCause::Refused),
    ] {
        let failure = EngineFailure::Access(notice.map(Into::into));
        let effects = finish(&mut started(), failure.clone());
        let end = saved(cause, DeliveryProof::NotSent);
        assert!(effects.contains(&end_run(None, None, end)), "{effects:?}");

        let mut core = started();
        grant(&mut core);
        let key = engine_key(&core, R);
        for wrote_reply in [false, true] {
            let run = core.current.live_mut().unwrap();
            run.progress.wrote_reply = wrote_reply;
            let failed = Finish::Failed(failure.clone());
            assert_eq!(from_finish(key, run, &failed), Failure::Engine);
        }
    }
}

/// A turn refused before it could go keeps what is wrong with the model on this computer, or the
/// provider that couldn't be reached, and any other refusal stays generic. Mutation: save every
/// refusal as `Refused`.
#[test]
fn a_refusal_keeps_what_is_wrong_with_its_model() {
    use HistoryFailureCause as Cause;

    for (reason, cause) in [
        (ErrorKey::LocalNotAnswering, Cause::LocalNotAnswering),
        (ErrorKey::LocalModelGone, Cause::LocalModelGone),
        (ErrorKey::LocalTooLong, Cause::LocalTooLong),
        (ErrorKey::LocalRemote, Cause::LocalRemote),
        (ErrorKey::LocalOllamaOld, Cause::LocalOllamaOld),
        (ErrorKey::LocalMoved, Cause::LocalMoved),
        (ErrorKey::AccountOffline, Cause::ChatGptUnreachable),
        (ErrorKey::AnthropicUnreachable, Cause::AnthropicUnreachable),
        (ErrorKey::ModelUnavailable, Cause::Refused),
    ] {
        let mut core = started();
        let mut effects = Vec::new();
        core.fail_with(R, Failure::Engine, reason.into(), &mut effects)
            .expect("the run is current");
        let end = saved(cause, DeliveryProof::NotSent);
        assert!(
            effects.contains(&end_run(None, None, end)),
            "{reason:?}: {effects:?}"
        );
    }
}

/// A provider that couldn't be reached is saved by name, with nothing sent, but only for the first
/// round: a later one's provider had the turn. Its notice is a dropped connection's. Mutations: save
/// it as the generic failure; save it for every round.
#[test]
fn an_unreachable_provider_is_saved_by_name_for_the_first_round_only() {
    use crate::connections::anthropic::error::Failure as Anthropic;

    for (failure, cause) in [
        (
            EngineFailure::Stream(Responses::Unreachable),
            HistoryFailureCause::ChatGptUnreachable,
        ),
        (
            EngineFailure::Anthropic(Anthropic::Unreachable),
            HistoryFailureCause::AnthropicUnreachable,
        ),
    ] {
        let mut core = started();
        grant(&mut core);
        let effects = finish(&mut core, failure.clone());
        let end = saved(cause, DeliveryProof::NotSent);
        assert!(effects.contains(&end_run(None, None, end)), "{effects:?}");

        let mut core = started();
        grant(&mut core);
        let key = BuildKey {
            round: 2,
            ..engine_key(&core, R)
        };
        for wrote_reply in [false, true] {
            let run = core.current.live_mut().unwrap();
            run.progress.wrote_reply = wrote_reply;
            let failed = Finish::Failed(failure.clone());
            assert_eq!(from_finish(key, run, &failed), Failure::Engine);
        }
    }
    assert_eq!(
        Responses::Unreachable.user_error(),
        Responses::Transport.user_error()
    );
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
        session_ended.clone(),
    ] {
        let mut core = started();
        grant(&mut core);
        let effects = finish(&mut core, refusal);
        assert!(effects.contains(&end_run(None, None, RunEnd::Failed(Failure::Engine))));
    }

    for (refusal, cause) in [
        (
            EngineFailure::ClaudeSignedOut {
                notice: ErrorKey::ClaudeCodeSignedOut.into(),
            },
            HistoryFailureCause::ClaudeCodeSignedOut,
        ),
        (
            EngineFailure::ClaudeProvider(ErrorKey::ClaudeCodeBilling),
            HistoryFailureCause::ClaudeCodeBilling,
        ),
    ] {
        let mut core = started();
        grant(&mut core);
        let effects = finish(&mut core, refusal);
        assert!(effects.contains(&end_run(None, None, saved(cause, DeliveryProof::Unproven))));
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
