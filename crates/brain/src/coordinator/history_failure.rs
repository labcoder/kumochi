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
    let Some((cause, first)) = cause(failure) else {
        return Failure::Engine;
    };
    let first = match first {
        Some(DeliveryProof::NotSent) if key.round == 1 && run.progress.first_grant.is_none() => {
            first
        }
        Some(DeliveryProof::NotAccepted)
            if key.round == 1 && run.progress.first_grant == Some(key) =>
        {
            first
        }
        _ => None,
    };
    from_evidence(run, cause, first)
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

/// The cause a failed finish proves, with the first attempt's delivery when it proves one.
pub(super) fn cause(
    failure: &EngineFailure,
) -> Option<(HistoryFailureCause, Option<DeliveryProof>)> {
    let pair = match failure {
        EngineFailure::Access(Some(notice)) if needs_chatgpt_sign_in(notice.key()) => (
            HistoryFailureCause::ChatGptSignIn,
            Some(DeliveryProof::NotSent),
        ),
        EngineFailure::Stream(Responses::Provider(error)) => {
            let attempt = belongs_to_attempt(error.status, error.origin);
            let cause = match (error.code, error.status) {
                (Some(Code::UsageLimit), _) => HistoryFailureCause::ChatGptUsageLimit,
                (Some(Code::InvalidUser), _) | (None | Some(Code::Other), 401) if attempt => {
                    HistoryFailureCause::ChatGptSignIn
                }
                _ => return None,
            };
            (cause, http_rejection(error.status).filter(|_| attempt))
        }
        EngineFailure::Anthropic(Anthropic::Provider(error))
            if belongs_to_attempt(error.status(), error.origin) =>
        {
            let cause = match error.kind() {
                Kind::Authentication => HistoryFailureCause::AnthropicKeyRejected,
                Kind::Credit => HistoryFailureCause::AnthropicCredit,
                Kind::Retention => HistoryFailureCause::AnthropicRetention,
                _ => return None,
            };
            (cause, http_rejection(error.status()))
        }
        EngineFailure::ClaudeSignedOut { .. } => (HistoryFailureCause::ClaudeCodeSignedOut, None),
        EngineFailure::Stream(Responses::Spent)
        | EngineFailure::Anthropic(Anthropic::Spent)
        | EngineFailure::Local(Local::Spent) => (
            HistoryFailureCause::LiveBudgetSpent,
            Some(DeliveryProof::NotSent),
        ),
        _ => return None,
    };
    Some(pair)
}

fn belongs_to_attempt(status: u16, origin: RejectionOrigin) -> bool {
    status == 200 || origin == RejectionOrigin::AfterUpload
}

fn http_rejection(status: u16) -> Option<DeliveryProof> {
    (400..500)
        .contains(&status)
        .then_some(DeliveryProof::NotAccepted)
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

/// The delivery a cause keeps when nothing proves it: a usage limit and a spent budget are
/// session state, whatever became of the request, so they're saved as `Unproven`; any other
/// cause stays generic.
fn unproven(cause: HistoryFailureCause) -> Option<DeliveryProof> {
    matches!(
        cause,
        HistoryFailureCause::ChatGptUsageLimit | HistoryFailureCause::LiveBudgetSpent
    )
    .then_some(DeliveryProof::Unproven)
}
