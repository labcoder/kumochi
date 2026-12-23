use kumochi_protocol::message::{DeliveryProof, HistoryFailure, HistoryFailureCause};

pub(super) const MAX_REASON_BYTES: u32 = 48;

/// The reason of a run replaced before any grant could carry its turn. The run is `interrupted`,
/// not `failed`, so its task still reads as stopped.
pub(super) const REPLACED_UNSENT: &str = "connection/replaced/not_sent";

/// SQL for the recorded failure a page may show for the user event `e` of run `r`: a failed run's
/// reason, and [`REPLACED_UNSENT`] while no later turn of the thread may have sent the message as
/// history. A later turn recorded as not sent carried nothing, and a repeated message is left out
/// of the history, as is one sent on to a cloud model that never got it, but for a local model.
macro_rules! shown_reason {
    () => {
        "CASE WHEN r.state = 'failed' THEN r.reason
              WHEN r.state = 'interrupted' AND r.reason = 'connection/replaced/not_sent' AND (
                  EXISTS (SELECT 1 FROM runs x WHERE x.repeats = e.id)
                  OR NOT EXISTS (SELECT 1 FROM runs l WHERE l.thread = r.thread AND l.id > r.id
                                 AND coalesce(l.reason, '') NOT GLOB 'connection/*/not_sent'
                                 AND (r.sent_on IS NULL OR l.local_tag IS NOT NULL)))
              THEN r.reason END"
    };
}
pub(super) use shown_reason;

pub(super) fn encode(failure: HistoryFailure) -> String {
    let cause = match failure.cause {
        HistoryFailureCause::ChatGptSignIn => "chatgpt_sign_in",
        HistoryFailureCause::ChatGptUsageLimit => "chatgpt_usage_limit",
        HistoryFailureCause::AnthropicKeyRejected => "anthropic_key_rejected",
        HistoryFailureCause::AnthropicCredit => "anthropic_credit",
        HistoryFailureCause::ClaudeCodeSignedOut => "claude_code_signed_out",
        HistoryFailureCause::LiveBudgetSpent => "live_budget_spent",
        HistoryFailureCause::Refused => "refused",
        HistoryFailureCause::AnthropicRetention => "anthropic_retention",
        HistoryFailureCause::Replaced => "replaced",
    };
    let delivery = match failure.delivery {
        DeliveryProof::NotSent => "not_sent",
        DeliveryProof::NotAccepted => "not_accepted",
        DeliveryProof::PartialAnswer => "partial_answer",
        DeliveryProof::Unproven => "unproven",
    };
    format!("connection/{cause}/{delivery}")
}

pub(super) fn decode(reason: &[u8]) -> Option<HistoryFailure> {
    let (cause, delivery) = std::str::from_utf8(reason)
        .ok()?
        .strip_prefix("connection/")?
        .split_once('/')?;
    Some(HistoryFailure {
        cause: match cause {
            "chatgpt_sign_in" => HistoryFailureCause::ChatGptSignIn,
            "chatgpt_usage_limit" => HistoryFailureCause::ChatGptUsageLimit,
            "anthropic_key_rejected" => HistoryFailureCause::AnthropicKeyRejected,
            "anthropic_credit" => HistoryFailureCause::AnthropicCredit,
            "claude_code_signed_out" => HistoryFailureCause::ClaudeCodeSignedOut,
            "live_budget_spent" => HistoryFailureCause::LiveBudgetSpent,
            "refused" => HistoryFailureCause::Refused,
            "anthropic_retention" => HistoryFailureCause::AnthropicRetention,
            "replaced" => HistoryFailureCause::Replaced,
            _ => return None,
        },
        delivery: match delivery {
            "not_sent" => DeliveryProof::NotSent,
            "not_accepted" => DeliveryProof::NotAccepted,
            "partial_answer" => DeliveryProof::PartialAnswer,
            "unproven" => DeliveryProof::Unproven,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_codec_keeps_closed_codes_within_the_read_bound() {
        let causes = [
            (HistoryFailureCause::ChatGptSignIn, "chatgpt_sign_in"),
            (
                HistoryFailureCause::ChatGptUsageLimit,
                "chatgpt_usage_limit",
            ),
            (
                HistoryFailureCause::AnthropicKeyRejected,
                "anthropic_key_rejected",
            ),
            (HistoryFailureCause::AnthropicCredit, "anthropic_credit"),
            (
                HistoryFailureCause::ClaudeCodeSignedOut,
                "claude_code_signed_out",
            ),
            (HistoryFailureCause::LiveBudgetSpent, "live_budget_spent"),
            (HistoryFailureCause::Refused, "refused"),
            (
                HistoryFailureCause::AnthropicRetention,
                "anthropic_retention",
            ),
            (HistoryFailureCause::Replaced, "replaced"),
        ];
        let mut largest = 0;
        for (cause, code) in causes {
            for (delivery, suffix) in [
                (DeliveryProof::NotSent, "not_sent"),
                (DeliveryProof::NotAccepted, "not_accepted"),
                (DeliveryProof::PartialAnswer, "partial_answer"),
                (DeliveryProof::Unproven, "unproven"),
            ] {
                let failure = HistoryFailure { cause, delivery };
                let reason = encode(failure);
                assert_eq!(reason, format!("connection/{code}/{suffix}"));
                largest = largest.max(reason.len());
                assert_eq!(decode(reason.as_bytes()), Some(failure));
            }
        }
        assert_eq!(largest, usize::try_from(MAX_REASON_BYTES).unwrap());
        for reason in [
            b"".as_slice(),
            b"engine",
            b"crash",
            b"connection/chatgpt_sign_in",
            b"connection/chatgpt_sign_in/timeout",
            b"connection/not_a_cause/not_sent",
            b"connection/chatgpt_sign_in/not_sent/extra",
            b"connection/chatgpt_sign_in/not_sent\0",
            b"connection/chatgpt_sign_in/\xff",
        ] {
            assert_eq!(decode(reason), None);
        }
    }
}
