use kumochi_protocol::message::{DeliveryProof, HistoryFailure, HistoryFailureCause};

pub(super) const MAX_REASON_BYTES: u32 = 55;

/// The reason of a run replaced before any grant could carry its turn. The run is `interrupted`,
/// not `failed`, so its task still reads as stopped.
pub(super) const REPLACED_UNSENT: &str = "connection/replaced/not_sent";

/// The reason of a run the user stopped before any grant could carry its turn, `interrupted` too.
pub(super) const STOPPED_UNSENT: &str = "connection/stopped/not_sent";

/// SQL for whether a page marks the user event `e` of run `r` as failed: the run failed, or was
/// stopped or replaced unsent. A message recorded as not sent or not accepted is marked only while
/// no later turn of the thread may have delivered it as history. A turn recorded as not sent carried
/// nothing, and one not accepted left the app but delivered no more than a message not accepted
/// itself. A turn carries only what its model may read, as `Snapshot::conversation` picks it: a
/// cloud one the cloud's messages, and a local server's also its own and ones sent on that never
/// reached a cloud model. A repeated message is left out of the history.
macro_rules! shown_failed {
    () => {
        "(r.state = 'failed' OR coalesce(r.reason, '') GLOB 'connection/*/not_sent') AND (
             (coalesce(r.reason, '') NOT GLOB 'connection/*/not_sent'
              AND coalesce(r.reason, '') NOT GLOB 'connection/*/not_accepted')
             OR EXISTS (SELECT 1 FROM runs x WHERE x.repeats = e.id)
             OR NOT EXISTS (SELECT 1 FROM runs l WHERE l.thread = r.thread AND l.id > r.id
                            AND (r.cloud = 1 OR (l.local_tag IS NOT NULL
                                 AND (r.sent_on IS NOT NULL OR r.local_tag IS l.local_tag)))
                            AND coalesce(l.reason, '') NOT GLOB 'connection/*/not_sent'
                            AND (r.reason GLOB 'connection/*/not_sent'
                                 OR coalesce(l.reason, '') NOT GLOB 'connection/*/not_accepted')))"
    };
}
pub(super) use shown_failed;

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
        HistoryFailureCause::Stopped => "stopped",
        HistoryFailureCause::LocalNotAnswering => "local_not_answering",
        HistoryFailureCause::LocalModelGone => "local_model_gone",
        HistoryFailureCause::LocalTooLong => "local_too_long",
        HistoryFailureCause::LocalRemote => "local_remote",
        HistoryFailureCause::LocalOllamaOld => "local_ollama_old",
        HistoryFailureCause::LocalMoved => "local_moved",
        HistoryFailureCause::ChatGptUnreachable => "chatgpt_unreachable",
        HistoryFailureCause::AnthropicUnreachable => "anthropic_unreachable",
        HistoryFailureCause::ChatGptPlanOffline => "chatgpt_plan_offline",
        HistoryFailureCause::ChatGptUnsupported => "chatgpt_unsupported",
        HistoryFailureCause::ChatGptInvalid => "chatgpt_invalid",
        HistoryFailureCause::AnthropicSpendLimit => "anthropic_spend_limit",
        HistoryFailureCause::AnthropicBilling => "anthropic_billing",
        HistoryFailureCause::AnthropicPermission => "anthropic_permission",
        HistoryFailureCause::AnthropicTooLarge => "anthropic_too_large",
        HistoryFailureCause::AnthropicInvalid => "anthropic_invalid",
        HistoryFailureCause::AnthropicBusy => "anthropic_busy",
        HistoryFailureCause::ClaudeCodeBilling => "claude_code_billing",
        HistoryFailureCause::ClaudeCodeAuth => "claude_code_auth",
        HistoryFailureCause::ClaudeCodeAccess => "claude_code_access",
        HistoryFailureCause::ClaudeCodeRateLimited => "claude_code_rate_limited",
        HistoryFailureCause::ClaudeCodeInvalid => "claude_code_invalid",
        HistoryFailureCause::ClaudeCodeOverloaded => "claude_code_overloaded",
        HistoryFailureCause::PlanUnavailable => "chatgpt_plan_unavailable",
        HistoryFailureCause::AccountMisconfigured => "chatgpt_account_misconfigured",
        HistoryFailureCause::AnthropicRateLimited => "anthropic_rate_limited",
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
            "stopped" => HistoryFailureCause::Stopped,
            "local_not_answering" => HistoryFailureCause::LocalNotAnswering,
            "local_model_gone" => HistoryFailureCause::LocalModelGone,
            "local_too_long" => HistoryFailureCause::LocalTooLong,
            "local_remote" => HistoryFailureCause::LocalRemote,
            "local_ollama_old" => HistoryFailureCause::LocalOllamaOld,
            "local_moved" => HistoryFailureCause::LocalMoved,
            "chatgpt_unreachable" => HistoryFailureCause::ChatGptUnreachable,
            "anthropic_unreachable" => HistoryFailureCause::AnthropicUnreachable,
            "chatgpt_plan_offline" => HistoryFailureCause::ChatGptPlanOffline,
            "chatgpt_unsupported" => HistoryFailureCause::ChatGptUnsupported,
            "chatgpt_invalid" => HistoryFailureCause::ChatGptInvalid,
            "anthropic_spend_limit" => HistoryFailureCause::AnthropicSpendLimit,
            "anthropic_billing" => HistoryFailureCause::AnthropicBilling,
            "anthropic_permission" => HistoryFailureCause::AnthropicPermission,
            "anthropic_too_large" => HistoryFailureCause::AnthropicTooLarge,
            "anthropic_invalid" => HistoryFailureCause::AnthropicInvalid,
            "anthropic_busy" => HistoryFailureCause::AnthropicBusy,
            "claude_code_billing" => HistoryFailureCause::ClaudeCodeBilling,
            "claude_code_auth" => HistoryFailureCause::ClaudeCodeAuth,
            "claude_code_access" => HistoryFailureCause::ClaudeCodeAccess,
            "claude_code_rate_limited" => HistoryFailureCause::ClaudeCodeRateLimited,
            "claude_code_invalid" => HistoryFailureCause::ClaudeCodeInvalid,
            "claude_code_overloaded" => HistoryFailureCause::ClaudeCodeOverloaded,
            "chatgpt_plan_unavailable" => HistoryFailureCause::PlanUnavailable,
            "chatgpt_account_misconfigured" => HistoryFailureCause::AccountMisconfigured,
            "anthropic_rate_limited" => HistoryFailureCause::AnthropicRateLimited,
            _ if !cause.is_empty()
                && cause
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') =>
            {
                HistoryFailureCause::Refused
            }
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
        use HistoryFailureCause as Cause;
        let causes = [
            (Cause::ChatGptPlanOffline, "chatgpt_plan_offline"),
            (Cause::ChatGptUnsupported, "chatgpt_unsupported"),
            (Cause::ChatGptInvalid, "chatgpt_invalid"),
            (Cause::AnthropicSpendLimit, "anthropic_spend_limit"),
            (Cause::AnthropicBilling, "anthropic_billing"),
            (Cause::AnthropicPermission, "anthropic_permission"),
            (Cause::AnthropicTooLarge, "anthropic_too_large"),
            (Cause::AnthropicInvalid, "anthropic_invalid"),
            (Cause::AnthropicBusy, "anthropic_busy"),
            (Cause::ClaudeCodeBilling, "claude_code_billing"),
            (Cause::ClaudeCodeAuth, "claude_code_auth"),
            (Cause::ClaudeCodeAccess, "claude_code_access"),
            (Cause::ClaudeCodeRateLimited, "claude_code_rate_limited"),
            (Cause::ClaudeCodeInvalid, "claude_code_invalid"),
            (Cause::ClaudeCodeOverloaded, "claude_code_overloaded"),
            (Cause::PlanUnavailable, "chatgpt_plan_unavailable"),
            (Cause::AccountMisconfigured, "chatgpt_account_misconfigured"),
            (Cause::AnthropicRateLimited, "anthropic_rate_limited"),
            (Cause::ChatGptSignIn, "chatgpt_sign_in"),
            (Cause::ChatGptUsageLimit, "chatgpt_usage_limit"),
            (Cause::AnthropicKeyRejected, "anthropic_key_rejected"),
            (Cause::AnthropicCredit, "anthropic_credit"),
            (Cause::ClaudeCodeSignedOut, "claude_code_signed_out"),
            (Cause::LiveBudgetSpent, "live_budget_spent"),
            (Cause::Refused, "refused"),
            (Cause::AnthropicRetention, "anthropic_retention"),
            (Cause::Replaced, "replaced"),
            (Cause::Stopped, "stopped"),
            (Cause::LocalNotAnswering, "local_not_answering"),
            (Cause::LocalModelGone, "local_model_gone"),
            (Cause::LocalTooLong, "local_too_long"),
            (Cause::LocalRemote, "local_remote"),
            (Cause::LocalOllamaOld, "local_ollama_old"),
            (Cause::LocalMoved, "local_moved"),
            (Cause::ChatGptUnreachable, "chatgpt_unreachable"),
            (Cause::AnthropicUnreachable, "anthropic_unreachable"),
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
            b"connection//not_sent",
            b"connection/not a cause/not_sent",
            b"connection/chatgpt_sign_in/not_sent/extra",
            b"connection/chatgpt_sign_in/not_sent\0",
            b"connection/chatgpt_sign_in/\xff",
        ] {
            assert_eq!(decode(reason), None);
        }
    }
}
