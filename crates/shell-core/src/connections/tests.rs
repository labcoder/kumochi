use std::time::Duration;

use kumochi_protocol::message::{
    AccountRecovery, ClaudeVersion, ConnectionsView, ErrorKey, GitHubLogin, KeyRecoveryRead,
    KeyRejection, KeyRemovalFailure, KeyStageFailure, KeyStageId, KeyStagePlan, SavedSignInFailure,
};
use kumochi_scene::text::Bounded;
use zeroize::Zeroizing;

use super::{
    AccountOp, AccountView, Action, ActionKind, ClaudeCodeView, Cleanup, ConnectionOp, Connections,
    ControlToBrain, ControlToShell, GitHubOp, GitHubView, Instant, KeyView, LinkEvent, PlanState,
    Provider, RepoName, Status, Text, UserCode,
};
use crate::platform::clipboard::ClipboardRefusal;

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
    model.refuse_key_paste();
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

#[test]
fn no_engine_waits_for_every_engine_and_holds_only_while_none_is_set_up() {
    let now = Instant::now();
    let mut model = opened();
    assert!(!model.no_engine(now), "nothing heard yet");
    model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    assert!(
        !model.no_engine(now),
        "Claude Code and the key not heard yet"
    );
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    assert!(model.no_engine(now));
    for (chatgpt, claude_code, key) in [
        (CHAT_READY, CLAUDE_OUT, KeyView::Missing),
        (CHAT_OUT, CLAUDE_READY, KeyView::Missing),
        (CHAT_OUT, CLAUDE_OUT, KeyView::Ready),
        (CHAT_OUT, ClaudeCodeView::Finding, KeyView::Missing),
        (CHAT_OUT, CLAUDE_OUT, KeyView::Checking),
    ] {
        let mut model = opened();
        model.receive(&account(CURRENT, chatgpt.clone()), now, unexpected);
        model.receive(&claude(CURRENT, claude_code, key), now, unexpected);
        assert!(!model.no_engine(now), "{chatgpt:?} {claude_code:?} {key:?}");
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
    model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    model.receive(&github(CURRENT, GITHUB_OUT), now, unexpected);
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
    model.receive(&account(CURRENT, broken), now, unexpected);
    assert_row(&model, now, provider, Status::Failed, &[ActionKind::Check]);
    let check = action(&model, now, provider, ActionKind::Check);
    assert!(model.check(&check, |op| {
        assert_eq!(op, ControlToBrain::AccountOp(AccountOp::CheckSavedSignIn));
        true
    }));
    assert!(!model.check(&check, unexpected));
    model.receive(&account(CURRENT - 1, CHAT_READY), now, unexpected);
    assert_row(&model, now, provider, Status::Checking, &[]);
    let recovered = AccountView::SignedIn {
        plan: PlanState::Enabled,
        email: None,
        recovery: Some(AccountRecovery::LoadModels),
    };
    model.receive(&account(CURRENT, recovered), now, unexpected);
    assert!(
        model.check(&action(&model, now, provider, ActionKind::Check), |op| {
            assert_eq!(op, ControlToBrain::AccountOp(AccountOp::LoadModels));
            true
        })
    );
    model.receive(&account(CURRENT, CHAT_READY), now, unexpected);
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
    model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    assert_row(&model, now, provider, Status::Empty, &[]);
}

#[test]
fn claude_plan_distinguishes_disconnect_progress_from_cleanup_failure() {
    let now = Instant::now();
    let provider = Provider::ClaudePlan;
    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Empty, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Finding, KeyView::Missing),
        now,
        unexpected,
    );
    model.receive(
        &claude(CURRENT - 1, CLAUDE_READY, KeyView::Missing),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Failed, KeyView::Missing),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Failed, &[]);
    model.receive(
        &claude(CURRENT, CLAUDE_READY, KeyView::Missing),
        now,
        unexpected,
    );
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
    model.receive(
        &claude(CURRENT, CLAUDE_READY, KeyView::Ready),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Disconnecting, KeyView::Ready),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    assert!(!model.needs_you(now));
    model.receive(
        &claude(CURRENT, ClaudeCodeView::CleanupPending, KeyView::Ready),
        now,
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
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::Disconnecting, KeyView::Missing),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, ClaudeCodeView::TurnedOff, KeyView::Missing),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Empty, &[]);
}

#[test]
fn claude_key_rechecks_only_its_saved_key() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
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
    model.receive(
        &claude(CURRENT - 1, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Checking),
        now,
        unexpected,
    );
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
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Rejected(KeyRejection::Credit)),
        now,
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
        now,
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
        now,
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
        now,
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
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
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
        now,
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
    model.receive(&reply(CURRENT - 1, request, Ok(())), now, unexpected);
    model.receive(&reply(CURRENT, request + 1, Ok(())), now, unexpected);
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &reply(CURRENT, request, Err(KeyRemovalFailure::Unconfirmed)),
        now,
        unexpected,
    );
    model.receive(&reply(CURRENT, request, Ok(())), now, unexpected);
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
    model.receive(&reply(CURRENT, request + 1, Ok(())), now, unexpected);
    assert_row(&model, now, provider, Status::Empty, &[]);
}

#[test]
fn github_lists_on_entry_not_on_background_receipt_or_failed_visit_retry() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = Connections::default();
    model.set_session(Some(CURRENT));
    model.receive(&github(CURRENT, unlisted()), now, unexpected);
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
        now,
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Checking,
        &[ActionKind::Disconnect],
    );
    model.receive(&github(CURRENT, listed()), now, unexpected);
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
    let now = Instant::now();
    let mut model = Connections::default();
    model.open(unexpected);
    model.set_session(Some(CURRENT));
    model.receive(&github(CURRENT - 1, unlisted()), now, unexpected);
    model.receive(&github(CURRENT, unlisted()), now, |op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted));
        true
    });
    model.set_session(Some(CURRENT + 1));
    model.receive(&github(CURRENT + 1, unlisted()), now, unexpected);
    assert_eq!(model.repositories(), None);
}

#[test]
fn github_disconnect_supersedes_a_check_without_showing_its_late_repositories() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = opened();
    model.receive(&github(CURRENT, listed()), now, unexpected);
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
        model.receive(&event, now, unexpected);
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
        now,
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
    model.receive(&github(CURRENT, GITHUB_OUT), now, unexpected);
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
    model.receive(&challenge, now, unexpected);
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
    model.receive(&challenge, now, unexpected);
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
    model.receive(&challenge("ABCD-1234", now), now, unexpected);
    let old_copy = action(&model, now, provider, ActionKind::CopyCode);
    let later = now + Duration::from_secs(3);
    model.receive(&github(CURRENT, GITHUB_OUT), now, unexpected);
    model.receive(&github(CURRENT, GitHubView::Requesting), now, unexpected);
    model.receive(&challenge("ABCD-5678", later), now, unexpected);
    assert_eq!(model.copy_code(&old_copy, later), None);
    let copy = action(&model, later, provider, ActionKind::CopyCode);
    assert_eq!(
        model.copy_code(&copy, later).map(UserCode::as_str),
        Some("ABCD-5678")
    );
    model.set_session(Some(CURRENT + 1));
    model.receive(&challenge("ABCD-5678", later), now, unexpected);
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
        processed_at,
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
    model.receive(&account(CURRENT, CHAT_READY), now, unexpected);
    let before_close = action(&model, now, provider, ActionKind::Disconnect);
    model.close();
    model.open(unexpected);
    assert!(!model.disconnect_confirmed(&before_close, unexpected));
    let before_reconnect = action(&model, now, provider, ActionKind::Disconnect);
    model.set_session(Some(CURRENT + 1));
    model.receive(&account(CURRENT + 1, CHAT_READY), now, unexpected);
    assert!(!model.disconnect_confirmed(&before_reconnect, unexpected));
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[ActionKind::Disconnect],
    );
}

const PLAN: KeyStageId = KeyStageId([17; 16]);

fn pasted() -> zeroize::Zeroizing<String> {
    zeroize::Zeroizing::new(format!("sk-ant-api{}", "x".repeat(90)))
}

fn key_reply(generation: u64, reply: ControlToShell) -> LinkEvent {
    LinkEvent::KeyStage { generation, reply }
}

fn planned(request: u64) -> ControlToShell {
    ControlToShell::AnthropicKeyStage {
        request,
        result: Ok(KeyStagePlan { id: PLAN, len: 100 }),
    }
}

fn pasting(now: Instant, key: KeyView) -> Connections {
    let mut model = opened();
    model.admit_key_paste();
    model.receive(&claude(CURRENT, CLAUDE_OUT, key), now, unexpected);
    model
}

fn recorded(sent: &mut Vec<ControlToBrain>) -> impl FnOnce(ControlToBrain) -> bool + '_ {
    |op| {
        sent.push(op);
        true
    }
}

#[test]
fn only_the_mac_acceptance_build_offers_paste_by_default() {
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(CURRENT));
    model.open(unexpected);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    let acceptance = cfg!(all(
        target_os = "macos",
        feature = "first-light",
        feature = "key-paste-acceptance"
    ));
    let paste: &[ActionKind] = if acceptance {
        &[ActionKind::PasteKey]
    } else {
        &[]
    };
    assert_row(&model, now, Provider::ClaudeKey, Status::Empty, paste);
}

#[test]
fn paste_is_offered_only_when_admitted_and_the_key_can_take_one() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Empty, &[]);
    model.admit_key_paste();
    assert_row(
        &model,
        now,
        provider,
        Status::Empty,
        &[ActionKind::PasteKey],
    );
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::UnsupportedPlatform),
        now,
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Disconnect],
    );

    let model = pasting(now, KeyView::Ready);
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[
            ActionKind::PasteKey,
            ActionKind::Check,
            ActionKind::Disconnect,
        ],
    );
}

#[test]
fn only_the_current_paste_action_starts_a_read() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = pasting(now, KeyView::Ready);
    let check = action(&model, now, provider, ActionKind::Check);
    assert!(model.paste(&check, now).is_none(), "a Check is not a Paste");
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    model.close();
    model.open(unexpected);
    assert!(model.paste(&paste, now).is_none(), "a closed visit's Paste");
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    let read = model.paste(&paste, now).expect("the current Paste");
    assert_eq!(read.attempt().session, CURRENT);
    assert_eq!(read.attempt().deadline, now + Duration::from_secs(30));
    assert!(model.paste(&paste, now).is_none(), "one read per press");
    assert_row(&model, now, provider, Status::Checking, &[]);
}

#[test]
fn a_paste_reads_asks_writes_and_saves_through_the_model_past_stale_and_duplicate_plans() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = pasting(now, KeyView::Missing);
    let read = model
        .paste(&action(&model, now, provider, ActionKind::PasteKey), now)
        .expect("the current Paste");
    let mut sent = Vec::new();
    model.key_clipboard_read(read.attempt(), Ok(pasted()), now, recorded(&mut sent));
    assert_eq!(
        sent,
        [ControlToBrain::Connection(
            ConnectionOp::BeginAnthropicKeyStage {
                request: 1,
                len: 100
            }
        )]
    );
    let plan = |model: &mut Connections, generation| {
        model.receive(&key_reply(generation, planned(1)), now, unexpected)
    };
    assert!(
        plan(&mut model, CURRENT - 1).is_none(),
        "a replaced session's plan"
    );
    let job = plan(&mut model, CURRENT).expect("the plan's write");
    assert!(
        plan(&mut model, CURRENT).is_none(),
        "a duplicate while the write is out"
    );
    assert!(
        plan(&mut model, CURRENT - 1).is_none(),
        "a stale one while the write is out"
    );
    assert_row(&model, now, provider, Status::Checking, &[]);

    sent.clear();
    model.key_written(&job.simulate_write(now), now, recorded(&mut sent));
    assert_eq!(
        sent,
        [ControlToBrain::Connection(
            ConnectionOp::AnthropicKeyStaged { plan: PLAN }
        )]
    );
    model.receive(
        &key_reply(
            CURRENT,
            ControlToShell::AnthropicKeyStageDone {
                plan: PLAN,
                result: Ok(()),
            },
        ),
        now,
        unexpected,
    );
    assert!(!model.expire_key(now + Duration::from_secs(30)), "settled");
    assert_row(&model, now, provider, Status::Checking, &[]);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Connected,
        &[
            ActionKind::PasteKey,
            ActionKind::Check,
            ActionKind::Disconnect,
        ],
    );
}

#[test]
fn a_paste_expires_at_its_deadline_and_its_late_write_sends_nothing() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = pasting(now, KeyView::Missing);
    let read = model
        .paste(&action(&model, now, provider, ActionKind::PasteKey), now)
        .expect("the current Paste");
    let deadline = read.attempt().deadline;
    model.key_clipboard_read(read.attempt(), Ok(pasted()), now, |_| true);
    let job = model
        .receive(&key_reply(CURRENT, planned(1)), now, unexpected)
        .expect("the plan's write");
    assert!(
        !model.expire_key(
            deadline
                .checked_sub(Duration::from_nanos(1))
                .expect("just before the deadline")
        )
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
    assert!(model.expire_key(deadline));
    assert!(!model.expire_key(deadline), "expires once");
    model.key_written(&job.simulate_write(deadline), deadline, unexpected);
    assert_row(
        &model,
        deadline,
        provider,
        Status::Failed,
        &[ActionKind::PasteKey],
    );

    let read = model
        .paste(
            &action(&model, deadline, provider, ActionKind::PasteKey),
            deadline,
        )
        .expect("a new Paste");
    let late = read.attempt().deadline;
    model.key_clipboard_read(read.attempt(), Ok(pasted()), deadline, |_| true);
    let job = model
        .receive(&key_reply(CURRENT, planned(2)), deadline, unexpected)
        .expect("the plan's write");
    model.key_written(&job.simulate_write(deadline), deadline, |_| true);
    model.receive(
        &key_reply(
            CURRENT - 1,
            ControlToShell::AnthropicKeyStageDone {
                plan: PLAN,
                result: Ok(()),
            },
        ),
        deadline,
        unexpected,
    );
    assert!(
        model.expire_key(late),
        "a replaced session's reply settles nothing"
    );
    assert_row(&model, late, provider, Status::Failed, &[ActionKind::Check]);
}

fn key_lines(model: &Connections, now: Instant) -> (Vec<Text>, Option<Text>) {
    let row = &model.rows(now)[Provider::ClaudeKey.index()];
    (row.notes.to_vec(), row.notice)
}

#[test]
fn the_key_row_warns_before_a_paste_replaces_a_saved_key_and_names_each_failure() {
    let now = Instant::now();
    let notes = [
        Text::AnthropicIntro,
        Text::AnthropicDisclosure,
        Text::AnthropicBilling,
    ];
    let mut warned = notes.to_vec();
    warned.push(Text::AnthropicReplaceNote);

    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
    assert_eq!(key_lines(&model, now), (notes.to_vec(), None), "no Paste");
    let model = pasting(now, KeyView::Ready);
    assert_eq!(key_lines(&model, now), (warned.clone(), None), "saved key");

    let failures = [
        (
            Err(ClipboardRefusal::Invalid),
            Text::AnthropicClipboardInvalid,
        ),
        (
            Err(ClipboardRefusal::TooLong),
            Text::AnthropicClipboardTooLong,
        ),
        (
            Ok(Zeroizing::new(String::new())),
            Text::AnthropicClipboardInvalid,
        ),
        (
            Ok(Zeroizing::new("not a key".to_owned())),
            Text::AnthropicFormat,
        ),
    ];
    for (result, notice) in failures {
        let mut model = pasting(now, KeyView::Ready);
        let paste = action(&model, now, Provider::ClaudeKey, ActionKind::PasteKey);
        let read = model.paste(&paste, now).expect("the current Paste");
        model.key_clipboard_read(read.attempt(), result, now, unexpected);
        assert_eq!(key_lines(&model, now), (warned.clone(), Some(notice)));
    }
    let mut model = pasting(now, KeyView::Missing);
    let paste = action(&model, now, Provider::ClaudeKey, ActionKind::PasteKey);
    let read = model.paste(&paste, now).expect("the current Paste");
    model.key_clipboard_read(read.attempt(), Ok(pasted()), now, |_| false);
    assert_eq!(
        key_lines(&model, now),
        (warned.clone(), Some(Text::AccountSendFailed))
    );

    let mut model = pasting(now, KeyView::Ready);
    let paste = action(&model, now, Provider::ClaudeKey, ActionKind::PasteKey);
    let read = model.paste(&paste, now).expect("the current Paste");
    model.key_clipboard_read(read.attempt(), Ok(pasted()), now, |_| true);
    assert_eq!(key_lines(&model, now), (notes.to_vec(), None), "saving");
    let refused = ControlToShell::AnthropicKeyStage {
        request: 1,
        result: Err(KeyStageFailure::Unavailable),
    };
    assert!(
        model
            .receive(&key_reply(CURRENT, refused), now, unexpected)
            .is_none()
    );
    assert_eq!(
        key_lines(&model, now),
        (warned.clone(), Some(Text::AnthropicSaveFailed))
    );

    for (view, notice) in [
        (
            KeyView::Rejected(KeyRejection::Refused),
            Text::AnthropicRefused,
        ),
        (KeyView::Unconfirmed, Text::AnthropicUnconfirmed),
    ] {
        let model = pasting(now, view);
        assert_eq!(key_lines(&model, now).1, Some(notice), "{view:?}");
    }
}

#[test]
fn the_key_row_says_a_key_is_saved_only_while_its_check_is_open() {
    let now = Instant::now();
    let saved = |model: &Connections| model.rows(now)[Provider::ClaudeKey.index()].saved;
    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Checking),
        now,
        unexpected,
    );
    assert_eq!(saved(&model), None, "nothing stored yet");
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
    assert_eq!(saved(&model), None, "accepted says so itself");
    for view in [KeyView::Checking, KeyView::Unconfirmed] {
        model.receive(&claude(CURRENT, CLAUDE_OUT, view), now, unexpected);
        assert_eq!(saved(&model), Some(Text::AnthropicSaved), "{view:?}");
    }
    assert!(model.disconnect_confirmed(
        &action(&model, now, Provider::ClaudeKey, ActionKind::Disconnect),
        |_| true
    ));
    assert_eq!(saved(&model), None, "a removal is running");
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    assert_eq!(saved(&model), None, "removed");
    assert_eq!(model.rows(now)[Provider::ClaudePlan.index()].saved, None);
}
