//! Synthetic errors shaped from the public reference; not scrubbed provider recordings.

use super::{Failure, Kind, ProviderFailure};
use crate::connections::{error::Recovery, model};
use kumochi_protocol::{
    Secret,
    message::{Action, ErrorKey},
};
use serde_json::{Value, json};
use zeroize::Zeroizing;

fn answered(status: u16, value: &Value) -> ProviderFailure {
    ProviderFailure::answered(
        status,
        Secret::new(Zeroizing::new(serde_json::to_vec(value).unwrap())),
    )
    .expect("bounded error")
}

fn check(error: &Failure, key: ErrorKey, actions: &[Action], recovery: Recovery) {
    let user = error.user_error();
    assert_eq!(user.key(), key);
    assert_eq!(user.actions(), actions);
    assert_eq!(user.args(), &[]);
    assert_eq!(error.recovery(), recovery);
}

#[test]
fn spending_limits_are_not_temporary_throttles_or_ordinary_invalid_requests() {
    let mut cap: Value =
        serde_json::from_str(include_str!("../../../fixtures/anthropic/spend-limit.json")).unwrap();
    for code in [
        "enforced_spend_limit_reached",
        "contract_spend_limit_reached",
    ] {
        cap["error"]["details"]["error_code"] = json!(code);
        let refusal = answered(429, &cap);
        assert_eq!(refusal.kind(), Kind::SpendLimit);
        assert!(!format!("{refusal:?}").contains("PRIVATE_SPEND_MARKER"));
        check(
            &Failure::Provider(refusal),
            ErrorKey::AnthropicSpendLimit,
            &[],
            Recovery::FixRequest,
        );
        assert_ne!(answered(400, &cap).kind(), Kind::SpendLimit);
    }
    cap["error"]["details"]["error_code"] = json!("ramp_limit_exceeded");
    assert_eq!(answered(429, &cap).kind(), Kind::RateLimited);
    for message in [
        "You have reached your specified API usage limits. PRIVATE_SPEND_MARKER",
        "You have reached your specified workspace API usage limits: PRIVATE_SPEND_MARKER",
    ] {
        let event =
            json!({"type":"error","error":{"type":"invalid_request_error","message":message}});
        check(
            &Failure::Provider(answered(400, &event)),
            ErrorKey::AnthropicSpendLimit,
            &[],
            Recovery::FixRequest,
        );
        assert_eq!(answered(404, &event).kind(), Kind::InvalidRequest);
        assert_eq!(
            Failure::streamed(&event).user_error().key(),
            ErrorKey::AnthropicInvalid
        );
        let other = json!({"type":"error","error":{"type":"other","message":message}});
        assert_eq!(answered(400, &other).kind(), Kind::Other);
    }
    for message in [
        "You reached your specified API usage limits.",
        "You have reached your specified API usage limits_extra",
        "You have reached your specified workspace API usage limitsX",
        "PRIVATE: You have reached your specified workspace API usage limits",
    ] {
        let event =
            json!({"type":"error","error":{"type":"invalid_request_error","message":message}});
        check(
            &Failure::Provider(answered(400, &event)),
            ErrorKey::AnthropicInvalid,
            &[],
            Recovery::FixRequest,
        );
    }
}

#[test]
fn authentication_billing_and_invalid_request_recovery() {
    check_cases(&[
        (
            401,
            "authentication_error",
            Kind::Authentication,
            ErrorKey::AnthropicKeyRejected,
            Some(Action::OpenSettings),
            Recovery::FixRequest,
        ),
        (
            403,
            "permission_error",
            Kind::Permission,
            ErrorKey::AnthropicPermission,
            None,
            Recovery::FixRequest,
        ),
        (
            402,
            "billing_error",
            Kind::Billing,
            ErrorKey::AnthropicBilling,
            None,
            Recovery::FixRequest,
        ),
        (
            413,
            "request_too_large",
            Kind::TooLarge,
            ErrorKey::AnthropicTooLarge,
            None,
            Recovery::FixRequest,
        ),
        (
            400,
            "invalid_request_error",
            Kind::InvalidRequest,
            ErrorKey::AnthropicInvalid,
            None,
            Recovery::FixRequest,
        ),
        (
            404,
            "new_error_type",
            Kind::Other,
            ErrorKey::RequestRefused,
            None,
            Recovery::FixRequest,
        ),
    ]);
}

#[test]
fn transient_http_and_stream_recovery() {
    check_cases(&[
        (
            429,
            "rate_limit_error",
            Kind::RateLimited,
            ErrorKey::AnthropicRateLimited,
            Some(Action::Retry),
            Recovery::RetryLater,
        ),
        (
            529,
            "overloaded_error",
            Kind::Overloaded,
            ErrorKey::AnthropicBusy,
            Some(Action::Retry),
            Recovery::RetryLater,
        ),
        (
            500,
            "api_error",
            Kind::Api,
            ErrorKey::AnthropicUnreachable,
            Some(Action::Retry),
            Recovery::RetryLater,
        ),
        (
            504,
            "timeout_error",
            Kind::Api,
            ErrorKey::AnthropicUnreachable,
            Some(Action::Retry),
            Recovery::RetryLater,
        ),
    ]);
}

type Case<'a> = (u16, &'a str, Kind, ErrorKey, Option<Action>, Recovery);

fn check_cases(cases: &[Case<'_>]) {
    for &(status, name, kind, key, action, recovery) in cases {
        let event = json!({"type":"error","error":{"type":name,"message":"synthetic"}});
        let error = answered(status, &event);
        assert_eq!(error.status(), status);
        assert_eq!(error.kind(), kind);
        let actions: Vec<_> = action.into_iter().collect();
        check(&Failure::Provider(error), key, &actions, recovery);
        check(&Failure::streamed(&event), key, &actions, recovery);
        let fallback = answered(status, &json!({}));
        if status == 400 {
            assert_eq!(fallback.kind(), Kind::Other);
            check(
                &Failure::Provider(fallback),
                ErrorKey::RequestRefused,
                &[],
                Recovery::FixRequest,
            );
            continue;
        }
        assert_eq!(fallback.kind(), kind);
        check(&Failure::Provider(fallback), key, &actions, recovery);
    }
}

#[test]
fn malformed_and_unknown_errors_do_not_invent_diagnoses() {
    for event in [
        json!(null),
        json!({"type":"error"}),
        json!({"type":"error","error":{"type":1,"message":"synthetic"}}),
        json!({"type":"error","error":{"type":"api_error","message":1}}),
        json!({"type":"other","error":{"type":"api_error","message":"synthetic"}}),
    ] {
        assert!(
            matches!(Failure::streamed(&event), Failure::Protocol),
            "malformed error event is a protocol failure"
        );
    }
    let malformed =
        ProviderFailure::answered(400, Secret::new(Zeroizing::new(b"{".to_vec()))).unwrap();
    assert_eq!(malformed.kind(), Kind::Other);
    for message in [
        "credit",
        "invalid credit field",
        "Your credit balance is sufficient",
        "billing_error",
    ] {
        let error = answered(
            400,
            &json!({"type":"error","error":{"type":"invalid_request_error","message":message}}),
        );
        check(
            &Failure::Provider(error),
            ErrorKey::AnthropicInvalid,
            &[],
            Recovery::FixRequest,
        );
    }
    let unknown = json!({"type":"error","error":{"type":"model_context_window_exceeded","message":"synthetic"}});
    assert_eq!(answered(400, &unknown).kind(), Kind::Other);
    let Failure::Provider(error) = Failure::streamed(&unknown) else {
        panic!("unknown provider category");
    };
    assert_eq!(error.kind(), Kind::Other);
}

#[test]
fn legacy_credit_requires_the_exact_documented_http_error() {
    let message = "Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits.";
    let event = json!({"type":"error","error":{"type":"invalid_request_error","message":message}});
    check(
        &Failure::Provider(answered(400, &event)),
        ErrorKey::AnthropicCredit,
        &[],
        Recovery::FixRequest,
    );
    for (status, kind, text) in [
        (400, "invalid_request_error", format!("{message} ")),
        (400, "invalid_request_error", message.to_lowercase()),
        (
            400,
            "invalid_request_error",
            "Your credit balance is too low".to_owned(),
        ),
        (400, "new_error", message.to_owned()),
        (404, "invalid_request_error", message.to_owned()),
    ] {
        let near = json!({"type":"error","error":{"type":kind,"message":text}});
        check(
            &Failure::Provider(answered(status, &near)),
            if kind == "invalid_request_error" {
                ErrorKey::AnthropicInvalid
            } else {
                ErrorKey::RequestRefused
            },
            &[],
            Recovery::FixRequest,
        );
    }
    check(
        &Failure::streamed(&event),
        ErrorKey::AnthropicInvalid,
        &[],
        Recovery::FixRequest,
    );
}

const RETENTION: &str = "In order to access this model, your organization or workspace must have data retention enabled.";

/// Anthropic documents one sentence for a key without the 30-day retention a model needs, with
/// "workspace" in the API reference and "Workspace" in its help center. Any other 400 stays a
/// plain refusal. Mutations: match on "data retention" alone, or on any status.
#[test]
fn a_model_that_needs_data_retention_says_so_only_for_the_documented_error() {
    let error =
        |kind: &str, text: &str| json!({"type":"error","error":{"type":kind,"message":text}});
    for text in [
        RETENTION.to_owned(),
        RETENTION.replace("workspace", "Workspace"),
    ] {
        let refused = answered(400, &error("invalid_request_error", &text));
        assert_eq!(refused.kind(), Kind::Retention);
        check(
            &Failure::Provider(refused),
            ErrorKey::AnthropicRetention,
            &[],
            Recovery::FixRequest,
        );
    }
    for (status, kind, text) in [
        (400, "invalid_request_error", format!("{RETENTION} More.")),
        (
            400,
            "invalid_request_error",
            "data retention: field not allowed".to_owned(),
        ),
        (400, "new_error", RETENTION.to_owned()),
        (404, "invalid_request_error", RETENTION.to_owned()),
    ] {
        check(
            &Failure::Provider(answered(status, &error(kind, &text))),
            if kind == "invalid_request_error" {
                ErrorKey::AnthropicInvalid
            } else {
                ErrorKey::RequestRefused
            },
            &[],
            Recovery::FixRequest,
        );
    }
}

#[test]
fn provider_body_bound_and_outermost_formatters_are_content_free() {
    let exact = Secret::new(Zeroizing::new(vec![b'x'; 1024 * 1024]));
    assert_eq!(
        ProviderFailure::answered(500, exact).unwrap().kind(),
        Kind::Api
    );
    let over = Secret::new(Zeroizing::new(vec![b'x'; 1024 * 1024 + 1]));
    assert!(
        matches!(ProviderFailure::answered(500, over), Err(Failure::Protocol)),
        "oversized body is refused"
    );
    for status in [0, 199, 201, 302, 399, 600] {
        assert!(
            matches!(
                ProviderFailure::answered(status, Secret::new(Zeroizing::new(Vec::new()))),
                Err(Failure::Protocol)
            ),
            "non-error status is refused"
        );
    }
    let marker = "PRIVATE_PROVIDER_MARKER";
    let value =
        json!({"type":"error","error":{"type":marker,"message":marker},"request_id":marker});
    let error = Failure::Provider(answered(400, &value));
    let byte_marker = format!("{:?}", marker.as_bytes());
    for formatted in [
        format!("{error:?}"),
        format!("{error}"),
        format!(
            "{:?}",
            crate::engines::Finish::Failed(crate::engines::EngineFailure::Anthropic(error))
        ),
    ] {
        crate::test_support::assert_no_preview(&formatted, marker);
        assert!(
            !formatted.contains(byte_marker.trim_matches(['[', ']'])),
            "provider bytes are redacted"
        );
    }
}

#[test]
fn local_and_reused_transport_failures_remain_closed() {
    check(
        &Failure::Exhausted,
        ErrorKey::AnthropicAnswerLimit,
        &[],
        Recovery::FixRequest,
    );
    for error in [Failure::Request, Failure::Spent, Failure::Refused] {
        check(&error, ErrorKey::RequestRefused, &[], Recovery::FixRequest);
    }
    check(
        &Failure::Credential,
        ErrorKey::AnthropicKeyRejected,
        &[Action::OpenSettings],
        Recovery::FixRequest,
    );
    for error in [
        Failure::Unreachable,
        Failure::Transport,
        Failure::Truncated,
        Failure::Rebuild,
        Failure::BackpressureTimeout,
    ] {
        check(
            &error,
            ErrorKey::AnthropicUnreachable,
            &[Action::Retry],
            Recovery::RetryLater,
        );
    }
    check(
        &Failure::Protocol,
        ErrorKey::ResponseUnreadable,
        &[Action::Retry],
        Recovery::RetryLater,
    );
    check(
        &Failure::Withheld,
        ErrorKey::ScreenPictureStopped,
        &[],
        Recovery::FixRequest,
    );
    for (source, expected) in [
        (model::error::Failure::Request, Failure::Request),
        (model::error::Failure::Credential, Failure::Credential),
        (model::error::Failure::Spent, Failure::Spent),
        (model::error::Failure::Rebuild, Failure::Rebuild),
        (model::error::Failure::Unreachable, Failure::Unreachable),
        (model::error::Failure::Transport, Failure::Transport),
        (model::error::Failure::Withheld, Failure::Withheld),
        (model::error::Failure::Incomplete, Failure::Truncated),
        (model::error::Failure::Truncated, Failure::Truncated),
        (model::error::Failure::Protocol, Failure::Protocol),
        (
            model::error::Failure::Provider(model::error::ProviderError {
                status: 401,
                code: None,
                param: None,
                origin: model::error::RejectionOrigin::Unproven,
            }),
            Failure::Protocol,
        ),
    ] {
        assert_eq!(Failure::from(source), expected);
    }
}

#[test]
fn every_anthropic_failure_renders_without_naming_chatgpt() {
    use fluent_bundle::{FluentBundle, FluentResource};
    let source = include_str!("../../../../../locales/en/shell.ftl");
    let resource = FluentResource::try_new(source.to_owned()).expect("English catalog");
    let mut bundle = FluentBundle::new(vec!["en".parse().expect("English locale")]);
    bundle.add_resource(resource).expect("unique catalog keys");
    let mut failures = vec![
        Failure::Request,
        Failure::Credential,
        Failure::Rebuild,
        Failure::Spent,
        Failure::Unreachable,
        Failure::Transport,
        Failure::Protocol,
        Failure::Truncated,
        Failure::Refused,
        Failure::BackpressureTimeout,
    ];
    failures.push(Failure::Exhausted);
    for status in [401, 403, 402, 429, 529, 500, 400, 404] {
        failures.push(Failure::Provider(answered(status, &json!({}))));
    }
    failures.push(Failure::Provider(answered(
        400,
        &json!({"type":"error","error":{"type":"invalid_request_error","message":RETENTION}}),
    )));
    for failure in failures {
        let id = match failure.user_error().key() {
            ErrorKey::RequestRefused => "error-request-refused",
            ErrorKey::ResponseUnreadable => "error-response-unreadable",
            ErrorKey::AnthropicKeyRejected => "error-anthropic-key-rejected",
            ErrorKey::AnthropicUnreachable => "error-anthropic-unreachable",
            ErrorKey::AnthropicRateLimited => "error-anthropic-rate-limited",
            ErrorKey::AnthropicCredit => "error-anthropic-credit",
            ErrorKey::AnthropicBilling => "error-anthropic-billing",
            ErrorKey::AnthropicPermission => "error-anthropic-permission",
            ErrorKey::AnthropicBusy => "error-anthropic-busy",
            ErrorKey::AnthropicAnswerLimit => "error-anthropic-answer-limit",
            ErrorKey::AnthropicRetention => "error-anthropic-retention",
            _ => panic!("new Anthropic error key needs a rendering fixture"),
        };
        let pattern = bundle
            .get_message(id)
            .expect("catalog key")
            .value()
            .expect("catalog value");
        let mut errors = Vec::new();
        let rendered = bundle.format_pattern(pattern, None, &mut errors);
        assert!(errors.is_empty(), "catalog value formats without arguments");
        assert!(!rendered.is_empty());
        assert!(
            !rendered.contains("ChatGPT"),
            "{id} names the wrong provider"
        );
    }
}
