//! Closed recovery from the public errors reference, read 2026-11-05:
//! <https://platform.claude.com/docs/en/api/errors> (including 402 `billing_error`).
//! Data retention refusal, read 2026-12-22 in that reference's "Data retention required" and in
//! <https://platform.claude.com/docs/en/manage-claude/api-and-data-retention>.
//! Legacy credit text: <https://platform.claude.com/docs/en/about-claude/api-credits-for-subscribers>.
//! Spend limits: <https://platform.claude.com/docs/en/api/rate-limits#spend-limits> and
//! <https://platform.claude.com/docs/en/api/messages/create>.

use std::fmt;

use kumochi_protocol::{
    Secret,
    message::{Action, ErrorKey, UserError},
};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::connections::{error::Recovery, http_client::MAX_BODY_BYTES, model};

const CREDIT_MESSAGE: &str = "Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits.";
const RETENTION_MESSAGE: &str = "In order to access this model, your organization or workspace must have data retention enabled.";

/// Provider categories whose text never reaches diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The key was refused.
    Authentication,
    /// The key lacks permission.
    Permission,
    /// A rate limit was reached.
    RateLimited,
    /// The provider is overloaded.
    Overloaded,
    /// Billing needs attention.
    Billing,
    /// The account is out of API credit.
    Credit,
    /// A limit set in the console was reached (400).
    SpendLimit,
    /// A tier or contract cap was reached (429).
    SpendCap,
    /// The request is too large.
    TooLarge,
    /// The model runs only where data is kept for 30 days.
    Retention,
    /// A transient provider failure.
    Api,
    /// The request cannot be used as sent.
    InvalidRequest,
    /// No recognized category.
    Other,
}

/// One bounded provider refusal. Only its classification survives the read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderFailure {
    status: u16,
    kind: Kind,
    whole: bool,
    pub(crate) origin: model::error::RejectionOrigin,
}

impl ProviderFailure {
    /// Classifies HTTP and SSE refusals without retaining parse diagnostics.
    ///
    /// # Errors
    /// Protocol for an oversized body or invalid status.
    pub fn answered(status: u16, body: Secret<Zeroizing<Vec<u8>>>) -> Result<Self, Failure> {
        if body.expose().len() > MAX_BODY_BYTES || !(status == 200 || (400..600).contains(&status))
        {
            return Err(Failure::Protocol);
        }
        let value = serde_json::from_slice::<Value>(body.expose()).ok();
        drop(body);
        Ok(Self {
            status,
            kind: classify(status, value.as_ref()),
            whole: value.as_ref().is_some_and(|value| {
                named(value).is_some()
                    && value.as_object().is_some_and(|fields| {
                        fields
                            .keys()
                            .all(|field| matches!(field.as_str(), "type" | "error" | "request_id"))
                    })
            }),
            origin: model::error::RejectionOrigin::Unproven,
        })
    }

    /// Whether the body is a whole Messages error object and nothing else: not an answer, one with
    /// an error beside it, a gateway's page or bytes that stop early.
    pub(crate) fn is_whole(&self) -> bool {
        self.whole
    }

    /// The HTTP status, or 200 for an SSE refusal.
    #[must_use]
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The closed provider category.
    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Advice only: never retries or mutates credentials.
    #[must_use]
    pub fn recovery(&self) -> Recovery {
        match self.kind {
            Kind::RateLimited | Kind::Overloaded | Kind::Api => Recovery::RetryLater,
            _ => Recovery::FixRequest,
        }
    }

    /// A content-free catalog key and at most one action.
    #[must_use]
    pub fn user_error(&self) -> UserError {
        let (key, action) = match self.kind {
            Kind::Authentication => (ErrorKey::AnthropicKeyRejected, Some(Action::OpenSettings)),
            Kind::Permission => (ErrorKey::AnthropicPermission, None),
            Kind::Credit => (ErrorKey::AnthropicCredit, None),
            Kind::Billing => (ErrorKey::AnthropicBilling, None),
            Kind::SpendCap => (ErrorKey::AnthropicSpendCap, None),
            Kind::SpendLimit => (ErrorKey::AnthropicSpendLimit, None),
            Kind::TooLarge => (ErrorKey::AnthropicTooLarge, None),
            // No wire action opens the model picker; the saved message's row in Chat does.
            Kind::Retention => (ErrorKey::AnthropicRetention, None),
            Kind::RateLimited => (ErrorKey::AnthropicRateLimited, Some(Action::Retry)),
            Kind::Overloaded => (ErrorKey::AnthropicBusy, Some(Action::Retry)),
            Kind::Api => (ErrorKey::AnthropicUnreachable, Some(Action::Retry)),
            Kind::InvalidRequest => (ErrorKey::AnthropicInvalid, None),
            Kind::Other => (ErrorKey::RequestRefused, None),
        };
        user_error(key, action)
    }
}

/// The type a Messages error object names, or `None` when `value` isn't one.
fn named(value: &Value) -> Option<&str> {
    (value["type"] == "error" && value["error"]["message"].is_string())
        .then(|| value["error"]["type"].as_str())
        .flatten()
}

/// The closed category for a refusal's status and, when it parsed, its JSON.
fn classify(status: u16, value: Option<&Value>) -> Kind {
    let kind = value.and_then(named);
    match (status, kind) {
        (401, _) | (_, Some("authentication_error")) => Kind::Authentication,
        (403, _) | (_, Some("permission_error")) => Kind::Permission,
        (402, _) | (_, Some("billing_error")) => Kind::Billing,
        (413, _) | (_, Some("request_too_large")) => Kind::TooLarge,
        (429, Some("rate_limit_error"))
            if matches!(
                value.and_then(|v| v["error"]["details"]["error_code"].as_str()),
                Some("enforced_spend_limit_reached" | "contract_spend_limit_reached")
            ) =>
        {
            Kind::SpendCap
        }
        (400, Some("invalid_request_error")) => {
            match value.and_then(|v| v["error"]["message"].as_str()) {
                Some(CREDIT_MESSAGE) => Kind::Credit,
                Some(text) if text.eq_ignore_ascii_case(RETENTION_MESSAGE) => Kind::Retention,
                Some(text) if spend_limit(text) => Kind::SpendLimit,
                _ => Kind::InvalidRequest,
            }
        }
        (429, _) | (_, Some("rate_limit_error")) => Kind::RateLimited,
        (529, _) | (_, Some("overloaded_error")) => Kind::Overloaded,
        (500..=599, _) | (_, Some("api_error" | "timeout_error")) => Kind::Api,
        (_, Some("invalid_request_error")) => Kind::InvalidRequest,
        _ => Kind::Other,
    }
}

fn spend_limit(message: &str) -> bool {
    [
        "You have reached your specified API usage limits",
        "You have reached your specified workspace API usage limits",
    ]
    .iter()
    .any(|start| {
        message
            .strip_prefix(start)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '.', ':', ',']))
    })
}

impl fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the provider refused the request")
    }
}

impl std::error::Error for ProviderFailure {}

/// One failed attempt, without foreign diagnostics or automatic recovery actions.
#[derive(Clone, PartialEq, Eq)]
pub enum Failure {
    /// Invalid envelope or request bound exceeded; nothing was sent.
    Request,
    /// The credential cannot be sent.
    Credential,
    /// Admission requires rebuilding the request.
    Rebuild,
    /// A request budget has been spent.
    Spent,
    /// No connection opened in time, or it failed before a write was attempted; nothing was sent.
    Unreachable,
    /// I/O failed or stalled after a write may have sent some of the request.
    Transport,
    /// The send's own lease stopped admitting writes after one may have written. Only its
    /// picture's grant refuses, so the coordinator names why; it's never sent again on its own.
    Withheld,
    /// Invalid framing, event shape or byte bound.
    Protocol,
    /// The transport ended before the answer completed.
    Truncated,
    /// The answer reached the request's token or context limit.
    Exhausted,
    /// The model explicitly refused.
    Refused,
    /// The consumer did not accept events before its deadline.
    BackpressureTimeout,
    /// An HTTP or streamed provider error.
    Provider(ProviderFailure),
}

impl Failure {
    /// Classifies a bounded SSE error event using the HTTP error mapping.
    #[must_use]
    pub fn streamed(event: &Value) -> Self {
        if event["type"] != "error"
            || !event["error"]["type"].is_string()
            || !event["error"]["message"].is_string()
        {
            return Self::Protocol;
        }
        if super::request::encode(event, MAX_BODY_BYTES).is_err() {
            return Self::Protocol;
        }
        Self::Provider(ProviderFailure {
            status: 200,
            kind: classify(200, Some(event)),
            whole: false,
            origin: model::error::RejectionOrigin::Unproven,
        })
    }

    /// Advice only: never retries or mutates credentials.
    #[must_use]
    pub fn recovery(&self) -> Recovery {
        match self {
            Self::Provider(error) => error.recovery(),
            Self::Unreachable
            | Self::Transport
            | Self::Truncated
            | Self::Rebuild
            | Self::Protocol
            | Self::BackpressureTimeout => Recovery::RetryLater,
            _ => Recovery::FixRequest,
        }
    }

    /// A content-free catalog key and at most one action.
    #[must_use]
    pub fn user_error(&self) -> UserError {
        match self {
            Self::Provider(error) => error.user_error(),
            Self::Credential => {
                user_error(ErrorKey::AnthropicKeyRejected, Some(Action::OpenSettings))
            }
            Self::Unreachable
            | Self::Transport
            | Self::Truncated
            | Self::Rebuild
            | Self::BackpressureTimeout => {
                user_error(ErrorKey::AnthropicUnreachable, Some(Action::Retry))
            }
            Self::Protocol => user_error(ErrorKey::ResponseUnreadable, Some(Action::Retry)),
            Self::Withheld => user_error(ErrorKey::ScreenPictureStopped, None),
            Self::Exhausted => user_error(ErrorKey::AnthropicAnswerLimit, None),
            Self::Request | Self::Spent | Self::Refused => {
                user_error(ErrorKey::RequestRefused, None)
            }
        }
    }
}

fn user_error(key: ErrorKey, action: Option<Action>) -> UserError {
    UserError::new(key, Vec::new(), action.into_iter().collect()).expect("at most one action")
}

impl From<model::error::Failure> for Failure {
    fn from(error: model::error::Failure) -> Self {
        match error {
            model::error::Failure::Request => Self::Request,
            model::error::Failure::Credential => Self::Credential,
            model::error::Failure::Rebuild => Self::Rebuild,
            model::error::Failure::Spent => Self::Spent,
            model::error::Failure::Unreachable => Self::Unreachable,
            model::error::Failure::Transport => Self::Transport,
            model::error::Failure::Withheld => Self::Withheld,
            model::error::Failure::Incomplete | model::error::Failure::Truncated => Self::Truncated,
            model::error::Failure::Protocol | model::error::Failure::Provider(_) => Self::Protocol,
        }
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider(error) => f.debug_tuple("Provider").field(error).finish(),
            Self::Request => f.write_str("Request"),
            Self::Credential => f.write_str("Credential"),
            Self::Rebuild => f.write_str("Rebuild"),
            Self::Spent => f.write_str("Spent"),
            Self::Unreachable => f.write_str("Unreachable"),
            Self::Transport => f.write_str("Transport"),
            Self::Withheld => f.write_str("Withheld"),
            Self::Protocol => f.write_str("Protocol"),
            Self::Truncated => f.write_str("Truncated"),
            Self::Exhausted => f.write_str("Exhausted"),
            Self::Refused => f.write_str("Refused"),
            Self::BackpressureTimeout => f.write_str("BackpressureTimeout"),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for Failure {}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
