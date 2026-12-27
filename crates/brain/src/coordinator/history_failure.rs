use kumochi_protocol::message::{DeliveryProof, ErrorKey, HistoryFailure, HistoryFailureCause};

use crate::connections::{
    anthropic::error::{Failure as Anthropic, Kind},
    local::Failure as Local,
    model::error::{Code, Failure as Responses, RejectionOrigin},
};
use crate::engines::{EngineFailure, Finish};
use crate::store::{Failure, Interruption, RunEnd};

use super::{BuildKey, Run};

pub(super) fn needs_chatgpt_sign_in(key: ErrorKey) -> bool {
    matches!(key, ErrorKey::SessionEnded | ErrorKey::RenewalUnconfirmed)
}

pub(super) fn from_finish(key: BuildKey, run: &Run, finish: &Finish) -> Failure {
    let Finish::Failed(failure) = finish else {
        return Failure::Engine;
    };
    let proof = delivery(key, run, failure).or_else(|| compacting(run));
    // A later round's server had the turn in the first, so reaching it isn't all there is to do.
    let first_round = |cause: &_| {
        key.round == 1
            || !matches!(
                cause,
                HistoryFailureCause::LocalNotAnswering
                    | HistoryFailureCause::ChatGptUnreachable
                    | HistoryFailureCause::AnthropicUnreachable
            )
    };
    let cause = cause(failure).filter(first_round);
    let Some(cause) = cause.or_else(|| uncaused(failure, proof)) else {
        return Failure::Engine;
    };
    let first = proof.or_else(|| named_refusal(key, run, failure, cause));
    from_evidence(run, cause, first)
}

/// What a failed summary rewrite proves of a turn no grant could carry yet: the rewrite sent the
/// thread's old summary, never the turn.
fn compacting(run: &Run) -> Option<DeliveryProof> {
    let rewrite = (run.build.as_ref()).is_some_and(|build| build.inline.is_some());
    (rewrite && run.progress.first_grant.is_none()).then_some(DeliveryProof::NotSent)
}

/// The cause saved for a turn that was never sent, or that a whole 4xx turned down, when [`cause`]
/// has none. A server's own error stays generic, though a whole one lets the turn fall back.
fn uncaused(failure: &EngineFailure, proof: Option<DeliveryProof>) -> Option<HistoryFailureCause> {
    match (proof?, failure) {
        (DeliveryProof::NotSent, EngineFailure::Access(Some(notice))) => {
            Some(refused(notice.key()))
        }
        (DeliveryProof::NotSent, _) => Some(HistoryFailureCause::Refused),
        (DeliveryProof::NotAccepted, _) => refusal(failure)
            .filter(|(status, _)| (400..500).contains(status))
            .map(|_| HistoryFailureCause::Refused),
        _ => None,
    }
}

/// A stream or continuation can explain a failure but never prove the first request was refused.
fn named_refusal(
    key: BuildKey,
    run: &Run,
    failure: &EngineFailure,
    cause: HistoryFailureCause,
) -> Option<DeliveryProof> {
    if matches!(
        failure,
        EngineFailure::ClaudeProvider(_) | EngineFailure::ClaudeSignedOut { .. }
    ) {
        return Some(DeliveryProof::Unproven);
    }
    let (status, origin) = refusal(failure)?;
    if status == 200 || (key.round > 1 && origin == RejectionOrigin::Whole) {
        return Some(DeliveryProof::Unproven);
    }
    if key.round != 1
        || run.progress.first_grant != Some(key)
        || !(400..500).contains(&status)
        || origin != RejectionOrigin::AfterUpload
    {
        return None;
    }
    Some(if cause.temporary() {
        DeliveryProof::Unproven
    } else {
        DeliveryProof::NotAccepted
    })
}

fn refusal(failure: &EngineFailure) -> Option<(u16, RejectionOrigin)> {
    match failure {
        EngineFailure::Stream(Responses::Provider(error)) => Some((error.status, error.origin)),
        EngineFailure::Anthropic(Anthropic::Provider(error)) => {
            Some((error.status(), error.origin))
        }
        _ => None,
    }
}

/// What `failure`, which ended the round `key` started, proves became of the request that first
/// carried the user's turn. It never looks at the cause, so a failure with none to save has its
/// proof too. `None` proves nothing.
pub(super) fn delivery(key: BuildKey, run: &Run, failure: &EngineFailure) -> Option<DeliveryProof> {
    if key.round != 1 {
        return None;
    }
    let (proof, first) = match failure {
        // A body that can't be built or is too large is refused before the send is asked for.
        EngineFailure::Access(_)
        | EngineFailure::Stream(Responses::Request | Responses::Spent)
        | EngineFailure::Anthropic(Anthropic::Request | Anthropic::Spent)
        | EngineFailure::Local(Local::Request | Local::Spent) => (DeliveryProof::NotSent, None),
        EngineFailure::Stream(Responses::Unreachable)
        | EngineFailure::Anthropic(Anthropic::Unreachable)
        | EngineFailure::Local(Local::Unreachable) => (DeliveryProof::NotSent, Some(key)),
        _ if refusal(failure).is_some_and(|(_, origin)| origin == RejectionOrigin::Whole) => {
            (DeliveryProof::NotAccepted, Some(key))
        }
        _ => return None,
    };
    (run.progress.first_grant == first).then_some(proof)
}

/// `outcome`, saying so when the user stopped `run`, or a newer turn replaced it, before any grant
/// could carry its words. The fixture engine answers with no grant, so an answer counts as sent too.
pub(super) fn proven_end(run: &Run, outcome: RunEnd) -> RunEnd {
    if run.progress.first_grant.is_some() || run.progress.answered {
        return outcome;
    }
    match outcome {
        RunEnd::Interrupted(Interruption::Stop) => RunEnd::Interrupted(Interruption::StoppedUnsent),
        RunEnd::Interrupted(Interruption::Replaced) => {
            RunEnd::Interrupted(Interruption::ReplacedUnsent)
        }
        outcome => outcome,
    }
}

/// The cause a failed finish proves.
pub(super) fn cause(failure: &EngineFailure) -> Option<HistoryFailureCause> {
    let cause = match failure {
        EngineFailure::Access(Some(notice)) if needs_chatgpt_sign_in(notice.key()) => {
            HistoryFailureCause::ChatGptSignIn
        }
        EngineFailure::Stream(Responses::Provider(error)) => {
            let attempt = belongs_to_attempt(error.status, error.origin);
            match (error.code, error.status) {
                (Some(Code::UsageLimit), _) => HistoryFailureCause::ChatGptUsageLimit,
                (Some(Code::InvalidUser), _) | (None | Some(Code::Other), 401) if attempt => {
                    HistoryFailureCause::ChatGptSignIn
                }
                _ if !attempt => return None,
                (Some(Code::Unavailable), _) => HistoryFailureCause::ChatGptPlanOffline,
                (Some(Code::NotEligible), _) => HistoryFailureCause::PlanUnavailable,
                (Some(Code::NotAuthorized), _) => HistoryFailureCause::AccountMisconfigured,
                (Some(Code::Unsupported | Code::RouteRefused), _) => {
                    HistoryFailureCause::ChatGptUnsupported
                }
                (Some(Code::InvalidRequest), 200 | 400) => HistoryFailureCause::ChatGptInvalid,
                _ => return None,
            }
        }
        EngineFailure::Anthropic(Anthropic::Provider(error))
            if error.kind() == Kind::SpendLimit =>
        {
            HistoryFailureCause::AnthropicSpendLimit
        }
        EngineFailure::Anthropic(Anthropic::Provider(error))
            if belongs_to_attempt(error.status(), error.origin) =>
        {
            match error.kind() {
                Kind::Authentication => HistoryFailureCause::AnthropicKeyRejected,
                Kind::Credit => HistoryFailureCause::AnthropicCredit,
                Kind::Retention => HistoryFailureCause::AnthropicRetention,
                Kind::Billing => HistoryFailureCause::AnthropicBilling,
                _ if !error.is_whole() && error.status() != 200 => return None,
                Kind::Permission => HistoryFailureCause::AnthropicPermission,
                Kind::RateLimited => HistoryFailureCause::AnthropicRateLimited,
                Kind::Overloaded => HistoryFailureCause::AnthropicBusy,
                Kind::TooLarge => HistoryFailureCause::AnthropicTooLarge,
                Kind::InvalidRequest => HistoryFailureCause::AnthropicInvalid,
                _ => return None,
            }
        }
        EngineFailure::ClaudeSignedOut { .. } => HistoryFailureCause::ClaudeCodeSignedOut,
        EngineFailure::ClaudeProvider(key) => match key {
            ErrorKey::ClaudeCodeAuth => HistoryFailureCause::ClaudeCodeAuth,
            ErrorKey::ClaudeCodeAccess => HistoryFailureCause::ClaudeCodeAccess,
            ErrorKey::ClaudeCodeBilling => HistoryFailureCause::ClaudeCodeBilling,
            ErrorKey::ClaudeCodeRateLimited => HistoryFailureCause::ClaudeCodeRateLimited,
            ErrorKey::ClaudeCodeInvalid => HistoryFailureCause::ClaudeCodeInvalid,
            ErrorKey::ClaudeCodeOverloaded => HistoryFailureCause::ClaudeCodeOverloaded,
            _ => return None,
        },
        EngineFailure::Stream(Responses::Spent)
        | EngineFailure::Anthropic(Anthropic::Spent)
        | EngineFailure::Local(Local::Spent) => HistoryFailureCause::LiveBudgetSpent,
        EngineFailure::Local(Local::Unreachable) => HistoryFailureCause::LocalNotAnswering,
        EngineFailure::Stream(Responses::Unreachable) => HistoryFailureCause::ChatGptUnreachable,
        EngineFailure::Anthropic(Anthropic::Unreachable) => {
            HistoryFailureCause::AnthropicUnreachable
        }
        _ => return None,
    };
    Some(cause)
}

/// The cause saved for a turn refused for `reason` before any grant could carry it: what is wrong with
/// the model on this computer, or the provider that couldn't be reached, which the chat says under the
/// message, or else only that it was refused.
pub(super) fn refused(reason: ErrorKey) -> HistoryFailureCause {
    match reason {
        ErrorKey::LocalNotAnswering => HistoryFailureCause::LocalNotAnswering,
        ErrorKey::LocalModelGone => HistoryFailureCause::LocalModelGone,
        ErrorKey::LocalTooLong => HistoryFailureCause::LocalTooLong,
        ErrorKey::LocalRemote => HistoryFailureCause::LocalRemote,
        ErrorKey::LocalOllamaOld => HistoryFailureCause::LocalOllamaOld,
        ErrorKey::LocalMoved => HistoryFailureCause::LocalMoved,
        ErrorKey::AccountOffline => HistoryFailureCause::ChatGptUnreachable,
        ErrorKey::AnthropicUnreachable => HistoryFailureCause::AnthropicUnreachable,
        _ => HistoryFailureCause::Refused,
    }
}

fn belongs_to_attempt(status: u16, origin: RejectionOrigin) -> bool {
    status == 200 || origin != RejectionOrigin::Unproven
}

pub(super) fn from_evidence(
    run: &Run,
    cause: HistoryFailureCause,
    first: Option<DeliveryProof>,
) -> Failure {
    let delivery = if run.progress.wrote_reply || run.unstored.has_reply() {
        DeliveryProof::PartialAnswer
    } else if let Some(proof) = first.or(unproven(cause)) {
        proof
    } else {
        return Failure::Engine;
    };
    Failure::Connection(HistoryFailure { cause, delivery })
}

/// The delivery a cause keeps when nothing proves it: usage and spending limits and a spent budget are
/// session state, whatever became of the request, so they're saved as `Unproven`; any other
/// cause stays generic.
fn unproven(cause: HistoryFailureCause) -> Option<DeliveryProof> {
    matches!(
        cause,
        HistoryFailureCause::ChatGptUsageLimit
            | HistoryFailureCause::AnthropicSpendLimit
            | HistoryFailureCause::LiveBudgetSpent
    )
    .then_some(DeliveryProof::Unproven)
}
