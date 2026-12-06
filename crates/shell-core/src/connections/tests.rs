use std::time::Duration;

use kumochi_protocol::message::{
    AccountRecovery, ClaudeVersion, ConnectionsView, ErrorKey, GitHubLogin, KeyRecoveryRead,
    KeyRejection, KeyRemovalFailure, SavedSignInFailure,
};
use kumochi_scene::text::Bounded;

use super::{
    AccountOp, AccountView, Action, ActionKind, ClaudeCodeView, Cleanup, ConnectionOp, Connections,
    ControlToBrain, ControlToShell, GitHubOp, GitHubView, Instant, KeyView, LinkEvent, PlanState,
    Provider, RepoName, Status, UserCode,
};

const CURRENT: u64 = 4;
const VERSION: ClaudeVersion = ClaudeVersion {
    major: 2,
    minor: 1,
    patch: 306,
};
const CHAT_OUT: AccountView = AccountView::SignedOut {
    revocation_unconfirmed: false,
};
const CHAT_READY: AccountView = AccountView::SignedIn {
    plan: PlanState::Enabled,
    email: None,
    recovery: None,
};
const CLAUDE_OUT: ClaudeCodeView = ClaudeCodeView::SignedOut { version: VERSION };
const CLAUDE_READY: ClaudeCodeView = ClaudeCodeView::Ready { version: VERSION };
const GITHUB_OUT: GitHubView = GitHubView::SignedOut { cleanup: None };

fn unexpected(_: ControlToBrain) -> bool {
    panic!("no operation should be sent");
}

fn opened() -> Connections {
    let mut model = Connections::default();
    model.set_session(Some(CURRENT));
    model.open(unexpected);
    model
}

fn account(generation: u64, view: AccountView) -> LinkEvent {
    LinkEvent::Account { generation, view }
}

fn claude(generation: u64, claude_code: ClaudeCodeView, anthropic: KeyView) -> LinkEvent {
    LinkEvent::Connections {
        generation,
        view: ConnectionsView {
            anthropic_revision: (anthropic != KeyView::Missing).then_some(11),
            anthropic,
            claude_code,
        },
    }
}

fn github(generation: u64, view: GitHubView) -> LinkEvent {
    github_at(generation, view, Instant::now())
}

fn github_at(generation: u64, view: GitHubView, received_at: Instant) -> LinkEvent {
    LinkEvent::GitHub {
        generation,
        view,
        received_at,
    }
}

fn login() -> GitHubLogin {
    GitHubLogin::new("example").unwrap()
}

fn unlisted() -> GitHubView {
    GitHubView::ConnectedUnlisted {
        login: login(),
        listing: false,
    }
}

fn listed() -> GitHubView {
    GitHubView::Connected {
        login: login(),
        repos: Bounded::new(vec![RepoName::new("example/repository").unwrap()]).unwrap(),
        default: None,
        truncated: false,
    }
}

fn action(model: &Connections, now: Instant, provider: Provider, kind: ActionKind) -> Action {
    model.rows(now)[provider.index()]
        .actions
        .iter()
        .find(|action| action.kind() == kind)
        .unwrap_or_else(|| panic!("missing {provider:?} {kind:?}"))
        .clone()
}

fn assert_row(
    model: &Connections,
    now: Instant,
    provider: Provider,
    expected: Status,
    kinds: &[ActionKind],
) {
    let row = &model.rows(now)[provider.index()];
    assert_eq!(row.status, expected, "{provider:?}");
    assert_eq!(
        row.actions.iter().map(Action::kind).collect::<Vec<_>>(),
        kinds,
        "{provider:?}"
    );
}

#[test]
fn absent_connections_are_empty_without_a_dot_or_an_openai_key_row() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(&account(CURRENT, CHAT_OUT), unexpected);
    model.receive(&claude(CURRENT, CLAUDE_OUT, KeyView::Missing), unexpected);
    model.receive(&github(CURRENT, GITHUB_OUT), unexpected);
    assert_eq!(
        model
            .rows(now)
            .map(|row| (row.provider, row.status, row.needs_you)),
        [
            (Provider::ChatGptPlan, Status::Empty, false),
            (Provider::ClaudePlan, Status::Empty, false),
            (Provider::ClaudeKey, Status::Empty, false),
            (Provider::GitHub, Status::Empty, false),
        ]
    );
    assert!(!model.needs_you(now));
}

#[test]
fn chatgpt_recovers_and_disconnects_only_through_its_account_owner() {
    let now = Instant::now();
    let provider = Provider::ChatGptPlan;
    let mut model = opened();
    let broken = AccountView::SavedSignInUnavailable {
        reason: SavedSignInFailure::Unavailable,
        checkable: true,
        forget: None,
        checking: false,
        revocation_unconfirmed: false,
    };
    model.receive(&account(CURRENT, broken), unexpected);
    assert_row(&model, now, provider, Status::Failed, &[ActionKind::Check]);
    let check = action(&model, now, provider, ActionKind::Check);
    assert!(model.check(&check, |op| {
        assert_eq!(op, ControlToBrain::AccountOp(AccountOp::CheckSavedSignIn));
        true
    }));
    assert!(!model.check(&check, unexpected));
    model.receive(&account(CURRENT - 1, CHAT_READY), unexpected);
    assert_row(&model, now, provider, Status::Checking, &[]);
    let recovered = AccountView::SignedIn {
        plan: PlanState::Enabled,
        email: None,
        recovery: Some(AccountRecovery::LoadModels),
    };
    model.receive(&account(CURRENT, recovered), unexpected);
    assert!(
        model.check(&action(&model, now, provider, ActionKind::Check), |op| {
            assert_eq!(op, ControlToBrain::AccountOp(AccountOp::LoadModels));
            true
        })
    );
    model.receive(&account(CURRENT, CHAT_READY), unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Disconnect],
    );
    assert!(!model.needs_you(now));
    let disconnect = action(&model, now, provider, ActionKind::Disconnect);
    assert!(!model.disconnect_confirmed(&disconnect, |_| false));
    assert!(!model.disconnect_confirmed(&disconnect, unexpected));
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Disconnect],
    );
    assert!(model.disconnect_confirmed(
        &action(&model, now, provider, ActionKind::Disconnect),
        |op| {
            assert_eq!(op, ControlToBrain::AccountOp(AccountOp::SignOut));
            true
        }
    ));
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(&account(CURRENT, CHAT_OUT), unexpected);
    assert_row(&model, now, provider, Status::Empty, &[]);
}

#[test]
fn claude_plan_distinguishes_disconnect_progress_from_cleanup_failure() {
    let now = Instant::now();
    let provider = Provider::ClaudePlan;
    let mut model = opened();
    model.receive(&claude(CURRENT, CLAUDE_OUT, KeyView::Missing), unexpected);
    assert_row(&model, now, provider, Status::Empty, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Finding, KeyView::Missing),
        unexpected,
    );
    model.receive(
        &claude(CURRENT - 1, CLAUDE_READY, KeyView::Missing),
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Failed, KeyView::Missing),
        unexpected,
    );
    assert_row(&model, now, provider, Status::Failed, &[]);
    model.receive(&claude(CURRENT, CLAUDE_READY, KeyView::Missing), unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Disconnect],
    );
    let disconnect = action(&model, now, provider, ActionKind::Disconnect);
    assert!(!model.disconnect_confirmed(&disconnect, |_| false));
    assert!(!model.disconnect_confirmed(&disconnect, unexpected));
    assert!(model.needs_you(now));
    let disconnect = action(&model, now, provider, ActionKind::Disconnect);
    assert!(model.disconnect_confirmed(&disconnect, |op| {
        assert_eq!(
            op,
            ControlToBrain::Connection(ConnectionOp::DisconnectClaudeCode)
        );
        true
    }));
    model.receive(&claude(CURRENT, CLAUDE_READY, KeyView::Ready), unexpected);
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Disconnecting, KeyView::Ready),
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    assert!(!model.needs_you(now));
    model.receive(
        &claude(CURRENT, ClaudeCodeView::CleanupPending, KeyView::Ready),
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Disconnect],
    );
    assert!(model.disconnect_confirmed(
        &action(&model, now, provider, ActionKind::Disconnect),
        |op| {
            assert_eq!(op, ControlToBrain::Connection(ConnectionOp::FindClaudeCode));
            true
        }
    ));
    model.receive(
        &claude(CURRENT, ClaudeCodeView::CleanupPending, KeyView::Checking),
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Disconnecting, KeyView::Missing),
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::TurnedOff, KeyView::Missing),
        unexpected,
    );
    assert_row(&model, now, provider, Status::Empty, &[]);
}

#[test]
fn claude_key_rechecks_only_its_saved_key() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = opened();
    model.receive(&claude(CURRENT, CLAUDE_OUT, KeyView::Ready), unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
    let old_disconnect = action(&model, now, provider, ActionKind::Disconnect);
    assert!(!model.check(&old_disconnect, unexpected));
    assert!(
        model.check(&action(&model, now, provider, ActionKind::Check), |op| {
            assert_eq!(
                op,
                ControlToBrain::Connection(ConnectionOp::ReconcileAnthropicKey { request: 1 })
            );
            true
        })
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    assert!(!model.disconnect_confirmed(&old_disconnect, unexpected));
    model.receive(&claude(CURRENT - 1, CLAUDE_OUT, KeyView::Ready), unexpected);
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(&claude(CURRENT, CLAUDE_OUT, KeyView::Checking), unexpected);
    model.receive(
        &LinkEvent::KeyStage {
            generation: CURRENT,
            reply: ControlToShell::AnthropicKeyReconciled {
                request: 1,
                read: Some(KeyRecoveryRead::Present {
                    revision: 11,
                    rejection: None,
                }),
            },
        },
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(&claude(CURRENT, CLAUDE_OUT, KeyView::Ready), unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Rejected(KeyRejection::Credit)),
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
}

#[test]
fn checks_never_retry_credential_mutations_hidden_behind_failed_views() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(
        &account(
            CURRENT,
            AccountView::SignedIn {
                plan: PlanState::Enabled,
                email: None,
                recovery: Some(AccountRecovery::Retry),
            },
        ),
        unexpected,
    );
    assert_row(
        &model,
        now,
        Provider::ChatGptPlan,
        Status::Failed,
        &[ActionKind::Disconnect],
    );
    model.set_session(Some(CURRENT + 1));
    model.receive(
        &claude(CURRENT + 1, ClaudeCodeView::InUse, KeyView::Unconfirmed),
        unexpected,
    );
    assert_row(&model, now, Provider::ClaudePlan, Status::Failed, &[]);
    let key = action(&model, now, Provider::ClaudeKey, ActionKind::Check);
    assert!(model.check(&key, |op| {
        assert_eq!(
            op,
            ControlToBrain::Connection(ConnectionOp::ReconcileAnthropicKey { request: 1 })
        );
        true
    }));
    model.receive(
        &LinkEvent::KeyStage {
            generation: CURRENT + 1,
            reply: ControlToShell::AnthropicKeyReconciled {
                request: 1,
                read: None,
            },
        },
        unexpected,
    );
    assert_row(
        &model,
        now,
        Provider::ClaudeKey,
        Status::Failed,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
}

#[test]
fn claude_key_disconnect_needs_the_current_revision_and_a_matching_reply() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = opened();
    model.receive(&claude(CURRENT, CLAUDE_OUT, KeyView::Ready), unexpected);
    let stale = action(&model, now, provider, ActionKind::Disconnect);
    model.receive(
        &LinkEvent::Connections {
            generation: CURRENT,
            view: ConnectionsView {
                anthropic: KeyView::Ready,
                anthropic_revision: Some(12),
                claude_code: CLAUDE_OUT,
            },
        },
        unexpected,
    );
    assert!(!model.disconnect_confirmed(&stale, unexpected));
    let mut request = None;
    assert!(model.disconnect_confirmed(
        &action(&model, now, provider, ActionKind::Disconnect),
        |op| {
            let ControlToBrain::Connection(ConnectionOp::RemoveAnthropicKey {
                revision,
                request: id,
            }) = op
            else {
                panic!("only the confirmed saved key may be removed");
            };
            assert_eq!(revision, 12);
            request = Some(id);
            true
        }
    ));
    let request = request.unwrap();
    let reply = |generation, request, result| LinkEvent::KeyStage {
        generation,
        reply: ControlToShell::AnthropicKeyRemoved { request, result },
    };
    model.receive(&reply(CURRENT - 1, request, Ok(())), unexpected);
    model.receive(&reply(CURRENT, request + 1, Ok(())), unexpected);
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &reply(CURRENT, request, Err(KeyRemovalFailure::Unconfirmed)),
        unexpected,
    );
    model.receive(&reply(CURRENT, request, Ok(())), unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Disconnect],
    );
    assert!(model.disconnect_confirmed(
        &action(&model, now, provider, ActionKind::Disconnect),
        |op| {
            assert_eq!(
                op,
                ControlToBrain::Connection(ConnectionOp::RemoveAnthropicKey {
                    revision: 12,
                    request: request + 1
                })
            );
            true
        }
    ));
    model.receive(&reply(CURRENT, request + 1, Ok(())), unexpected);
    assert_row(&model, now, provider, Status::Empty, &[]);
}

#[test]
fn github_lists_on_entry_not_on_background_receipt_or_failed_visit_retry() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = Connections::default();
    model.set_session(Some(CURRENT));
    model.receive(&github(CURRENT, unlisted()), unexpected);
    assert_eq!(model.repositories(), None);
    model.open(|op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted));
        false
    });
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
    model.open(unexpected);
    model.close();
    model.open(|op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted));
        true
    });
    model.receive(
        &github(
            CURRENT,
            GitHubView::ConnectedUnlisted {
                login: login(),
                listing: true,
            },
        ),
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Checking,
        &[ActionKind::Disconnect],
    );
    model.receive(&github(CURRENT, listed()), unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
    assert_eq!(
        model.repositories().unwrap()[0].as_str(),
        "example/repository"
    );
    model.close();
    model.open(unexpected);
}

#[test]
fn open_before_first_snapshot_lists_once_but_never_replays_on_a_replacement_link() {
    let mut model = Connections::default();
    model.open(unexpected);
    model.set_session(Some(CURRENT));
    model.receive(&github(CURRENT - 1, unlisted()), unexpected);
    model.receive(&github(CURRENT, unlisted()), |op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted));
        true
    });
    model.set_session(Some(CURRENT + 1));
    model.receive(&github(CURRENT + 1, unlisted()), unexpected);
    assert_eq!(model.repositories(), None);
}

#[test]
fn github_disconnect_supersedes_a_check_without_showing_its_late_repositories() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = opened();
    model.receive(&github(CURRENT, listed()), unexpected);
    assert!(
        model.check(&action(&model, now, provider, ActionKind::Check), |op| {
            assert_eq!(op, ControlToBrain::GitHub(GitHubOp::RefreshRepos));
            true
        })
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Checking,
        &[ActionKind::Disconnect],
    );
    let disconnect = action(&model, now, provider, ActionKind::Disconnect);
    assert!(model.disconnect_confirmed(&disconnect, |op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::SignOut));
        true
    }));
    for event in [
        LinkEvent::GitHubError {
            generation: CURRENT,
            error: ErrorKey::RequestRefused.into(),
        },
        github(CURRENT, listed()),
        github(CURRENT - 1, GITHUB_OUT),
    ] {
        model.receive(&event, unexpected);
        assert_row(&model, now, provider, Status::Checking, &[]);
        assert_eq!(model.repositories(), None);
    }
    model.receive(
        &github(
            CURRENT,
            GitHubView::SignedOut {
                cleanup: Some(Cleanup::Refused),
            },
        ),
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Disconnect],
    );
    assert!(!model.disconnect_confirmed(&disconnect, unexpected));
    assert!(model.disconnect_confirmed(
        &action(&model, now, provider, ActionKind::Disconnect),
        |op| {
            assert_eq!(op, ControlToBrain::GitHub(GitHubOp::RetryCleanup));
            true
        }
    ));
    model.receive(&github(CURRENT, GITHUB_OUT), unexpected);
    assert_row(&model, now, provider, Status::Empty, &[]);
    assert!(!model.needs_you(now));
}

#[test]
fn copy_resolves_only_the_live_code_at_the_click_time_and_never_logs_it() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = opened();
    let challenge = github_at(
        CURRENT,
        GitHubView::AwaitingUser {
            user_code: UserCode::new("ABCD-1234").unwrap(),
            expires_in_s: 2,
        },
        now,
    );
    model.receive(&challenge, unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Checking,
        &[ActionKind::CopyCode],
    );
    assert!(model.needs_you(now));
    let click = action(&model, now, provider, ActionKind::CopyCode);
    assert_eq!(
        model
            .copy_code(&click, now + Duration::from_millis(1999))
            .map(UserCode::as_str),
        Some("ABCD-1234")
    );
    assert_eq!(model.copy_code(&click, now + Duration::from_secs(2)), None);
    model.receive(&challenge, unexpected);
    assert_row(
        &model,
        now + Duration::from_secs(2),
        provider,
        Status::Failed,
        &[],
    );
    let debug = format!("{:?}", model.rows(now));
    assert!(!debug.contains("ABCD-1234"));
    assert!(!debug.contains(&format!("{:?}", b"ABCD-1234")));
    model.close();
    assert_eq!(model.copy_code(&click, now + Duration::from_secs(2)), None);
    assert!(model.needs_you(now + Duration::from_secs(2)));
}

#[test]
fn a_new_github_attempt_has_its_own_deadline_but_old_copy_clicks_do_not_follow_it() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = opened();
    let challenge = |value, received_at| {
        github_at(
            CURRENT,
            GitHubView::AwaitingUser {
                user_code: UserCode::new(value).unwrap(),
                expires_in_s: 2,
            },
            received_at,
        )
    };
    model.receive(&challenge("ABCD-1234", now), unexpected);
    let old_copy = action(&model, now, provider, ActionKind::CopyCode);
    let later = now + Duration::from_secs(3);
    model.receive(&github(CURRENT, GITHUB_OUT), unexpected);
    model.receive(&github(CURRENT, GitHubView::Requesting), unexpected);
    model.receive(&challenge("ABCD-5678", later), unexpected);
    assert_eq!(model.copy_code(&old_copy, later), None);
    let copy = action(&model, later, provider, ActionKind::CopyCode);
    assert_eq!(
        model.copy_code(&copy, later).map(UserCode::as_str),
        Some("ABCD-5678")
    );
    model.set_session(Some(CURRENT + 1));
    model.receive(&challenge("ABCD-5678", later), unexpected);
    assert_eq!(model.copy_code(&copy, later), None);
    assert_eq!(model.device_code(later), None);
}

#[test]
fn the_first_challenge_does_not_gain_time_while_waiting_in_the_ui_queue() {
    let processed_at = Instant::now();
    let received_at = processed_at
        .checked_sub(Duration::from_secs(3))
        .expect("three seconds fit");
    let mut model = opened();
    model.receive(
        &github_at(
            CURRENT,
            GitHubView::AwaitingUser {
                user_code: UserCode::new("ABCD-1234").unwrap(),
                expires_in_s: 2,
            },
            received_at,
        ),
        unexpected,
    );
    assert_eq!(model.device_challenge(processed_at), None);
    assert_row(&model, processed_at, Provider::GitHub, Status::Failed, &[]);
}

#[test]
fn destructive_controls_expire_on_close_and_do_not_cross_sessions() {
    let now = Instant::now();
    let provider = Provider::ChatGptPlan;
    let mut model = opened();
    model.receive(&account(CURRENT, CHAT_READY), unexpected);
    let before_close = action(&model, now, provider, ActionKind::Disconnect);
    model.close();
    model.open(unexpected);
    assert!(!model.disconnect_confirmed(&before_close, unexpected));
    let before_reconnect = action(&model, now, provider, ActionKind::Disconnect);
    model.set_session(Some(CURRENT + 1));
    model.receive(&account(CURRENT + 1, CHAT_READY), unexpected);
    assert!(!model.disconnect_confirmed(&before_reconnect, unexpected));
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Disconnect],
    );
}
