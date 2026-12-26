//! The line that says a model on this computer took a turn its cloud model couldn't, and why.

use kumochi_protocol::message::{ConnectionKind, EventId, FallbackReason, PageEventKind};

use super::Threads;
use crate::strings::{Strings, Text};

/// The line of a `FellBack` event, and none for any other: what stopped `from`, then the `model` the
/// turn moved to, whether or not it got to answer, since the person may have stopped it first. The
/// brain stores one reason for several causes, so a sentence has to be true of them all. A reason
/// `from` has no sentence of its own for reads as it not having been available, which is true of
/// every one. A turn that went without its screenshot says so, whether or not the cloud model had it.
#[must_use]
pub fn fell_back_line(strings: &Strings, kind: &PageEventKind) -> Option<String> {
    let PageEventKind::FellBack {
        why,
        from,
        model,
        without_screen,
    } = kind
    else {
        return None;
    };
    let from = *from;
    let named = |text| strings.with_provider(text, provider(from));
    let why = match (*why, from) {
        (FallbackReason::SignedOut, ConnectionKind::ChatGpt) => {
            strings.get(Text::FellBackSignInUnusable)
        }
        (FallbackReason::SignedOut, ConnectionKind::ClaudeCode) => {
            strings.get(Text::PeekClaudeSignedOut)
        }
        (FallbackReason::SignedOut, ConnectionKind::AnthropicKey) => {
            strings.get(Text::FellBackNoAnthropicKey)
        }
        (FallbackReason::PlanUsedUp, ConnectionKind::ChatGpt) => {
            strings.get(Text::PeekChatGptLimit)
        }
        (FallbackReason::PlanUnavailable, ConnectionKind::ChatGpt) => {
            strings.get(Text::FellBackPlanUnavailable)
        }
        (FallbackReason::KeyRefused, ConnectionKind::AnthropicKey) => {
            strings.get(Text::PeekAnthropicKeyRejected)
        }
        (FallbackReason::OutOfCredit, ConnectionKind::AnthropicKey) => {
            strings.get(Text::PeekAnthropicCredit)
        }
        (FallbackReason::AnthropicPermission, ConnectionKind::AnthropicKey) => {
            strings.get(Text::PeekAnthropicPermission)
        }
        (FallbackReason::AnthropicBilling, ConnectionKind::AnthropicKey) => {
            strings.get(Text::PeekAnthropicBilling)
        }
        (FallbackReason::AnthropicSpendLimit, ConnectionKind::AnthropicKey) => {
            strings.get(Text::PeekAnthropicSpendLimit)
        }
        (FallbackReason::Unreachable, _) => named(Text::FellBackUnreachable),
        (FallbackReason::Outage, _) => named(Text::FellBackOutage),
        (FallbackReason::NotWorking, _) => named(Text::FellBackNotWorking),
        _ => named(Text::FellBackUnavailable),
    };
    let text = if *without_screen {
        Text::ChatFellBackNoScreen
    } else {
        Text::ChatFellBack
    };
    Some(strings.fell_back(text, &why, model.as_str()))
}

const fn provider(connection: ConnectionKind) -> Text {
    match connection {
        ConnectionKind::ChatGpt => Text::AccountProvider,
        ConnectionKind::AnthropicKey => Text::AnthropicProvider,
        ConnectionKind::ClaudeCode => Text::ClaudeProvider,
        ConnectionKind::LocalChat => Text::LocalProvider,
    }
}

impl Threads {
    /// Whether the model on this computer took the turn `event` instead of its cloud model.
    #[must_use]
    pub fn fell_back(&self, event: EventId) -> bool {
        let run = (self.events.iter())
            .find(|kept| kept.id == event)
            .and_then(|kept| kept.run);
        run.is_some()
            && (self.events.iter())
                .any(|kept| kept.run == run && matches!(kept.kind, PageEventKind::FellBack { .. }))
    }
}
