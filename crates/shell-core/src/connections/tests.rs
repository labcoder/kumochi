use std::time::Duration;

use kumochi_protocol::message::{
    AccountRecovery, Action as ErrorAction, ClaudeVersion, ConnectionsView, ErrorKey, GitHubLogin,
    KeyRecoveryRead, KeyRejection, KeyRemovalFailure, KeyStageFailure, KeyStageId, KeyStagePlan,
    RepoName, SavedSignInFailure, UserCode, UserError,
};
use kumochi_scene::text::Bounded;
use zeroize::Zeroizing;

use super::{
    AccountOp, AccountView, Action, ActionKind, ClaudeCodeView, Cleanup, ConnectionOp, Connections,
    ControlToBrain, ControlToShell, GitHubOp, GitHubView, Instant, KeyView, Line, LinkEvent,
    PlanState, Provider, Status, Surface, Text,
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
    model.open(Surface::Settings, unexpected);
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
    assert_row(&model, now, provider, Status::Empty, &[ActionKind::SignIn]);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one Claude row walked through every view"
)]
fn claude_plan_distinguishes_disconnect_progress_from_cleanup_failure() {
    let now = Instant::now();
    let provider = Provider::ClaudePlan;
    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    assert_row(
        &model,
        now,
        provider,
        Status::Empty,
        &[ActionKind::SignIn, ActionKind::Check],
    );
    let find = action(&model, now, provider, ActionKind::Check);
    assert_eq!(find.label(), Text::ClaudeFind);
    let mut sent = Vec::new();
    assert!(model.check(&find, recorded(&mut sent)));
    assert_eq!(
        sent,
        [ControlToBrain::Connection(ConnectionOp::FindClaudeCode)]
    );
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
    assert_row(&model, now, provider, Status::Failed, &[ActionKind::Check]);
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
fn a_refused_claude_folder_can_be_checked_or_disconnected_but_not_twice() {
    let now = Instant::now();
    let mut model = opened();
    let provider = Provider::ClaudePlan;
    let refused = ClaudeCodeView::FolderUnavailable;
    model.receive(&claude(CURRENT, refused, KeyView::Missing), now, unexpected);
    assert_row(
        &model,
        now,
        provider,
        Status::Failed,
        &[ActionKind::Check, ActionKind::Disconnect],
    );
    assert_eq!(model.rows(now)[1].lines, [Line::Claude(refused)]);
    let remove = action(&model, now, provider, ActionKind::Disconnect);
    let mut sent = Vec::new();
    assert!(model.check(
        &action(&model, now, provider, ActionKind::Check),
        recorded(&mut sent)
    ));
    model.receive(&claude(CURRENT, refused, KeyView::Ready), now, unexpected);
    assert!(!model.disconnect_confirmed(&remove, unexpected));
    assert!(model.disconnect_confirmed(
        &action(&model, now, provider, ActionKind::Disconnect),
        recorded(&mut sent),
    ));
    assert_eq!(
        sent,
        [
            ControlToBrain::Connection(ConnectionOp::FindClaudeCode),
            ControlToBrain::Connection(ConnectionOp::DisconnectClaudeCode),
        ]
    );
    model.receive(
        &claude(CURRENT, refused, KeyView::Checking),
        now,
        unexpected,
    );
    assert_row(&model, now, provider, Status::Checking, &[]);
}

/// Mutations: keep the reason back while disconnected; give one while only signed out.
#[test]
fn an_unusable_claude_code_says_why_and_a_missing_one_offers_another_look() {
    let now = Instant::now();
    let mut model = opened();
    for (view, reason, looks) in [
        (ClaudeCodeView::NotFound, true, true),
        (ClaudeCodeView::TurnedOff, true, false),
        (ClaudeCodeView::InUse, true, true),
        (ClaudeCodeView::Unavailable, true, false),
        (ClaudeCodeView::CleanupPending, true, false),
        (CLAUDE_OUT, false, true),
        (ClaudeCodeView::Finding, false, false),
    ] {
        model.receive(&claude(CURRENT, view, KeyView::Missing), now, unexpected);
        let [_, row, ..] = model.rows(now);
        assert_eq!(row.provider, Provider::ClaudePlan);
        let lines: Vec<_> = reason.then_some(Line::Claude(view)).into_iter().collect();
        assert_eq!(row.lines, lines, "{view:?}");
        let look = |action: &Action| action.label() == Text::ClaudeFind;
        assert_eq!(row.actions.iter().any(look), looks, "{view:?}");
    }
}

/// A sign-in that ended by itself signed out leaves the row as signed out does, so Connect can
/// be reviewed and sent again. Only the Mac says it didn't finish: its sign-in has no window
/// the person closed. Mutations: leave the view out of `signed_out`; say so on every platform.
#[test]
fn an_unfinished_sign_in_is_signed_out_again_and_the_mac_says_so() {
    let now = Instant::now();
    let provider = Provider::ClaudePlan;
    let unfinished = ClaudeCodeView::SignInUnfinished { version: VERSION };
    let mut model = opened();
    model.receive(
        &claude(CURRENT, unfinished, KeyView::Missing),
        now,
        unexpected,
    );
    let row = |model: &Connections| model.rows(now)[provider.index()].clone();
    assert_eq!(row(&model).status, Status::Empty);
    let said: Vec<_> = cfg!(target_os = "macos")
        .then_some(Line::Claude(unfinished))
        .into_iter()
        .collect();
    assert_eq!(row(&model).lines, said);
    assert_eq!(row(&model).notes, []);
    assert_eq!(
        sign_ins(&model, now, provider),
        [(ActionKind::SignIn, Text::ClaudeReview)]
    );
    let review = action(&model, now, provider, ActionKind::SignIn);
    assert!(!model.sign_in(&review, Surface::Settings, unexpected));
    assert_eq!(row(&model).lines, [], "the review's notes replace it");
    assert_eq!(row(&model).notes.len(), 4);
    assert_eq!(
        press(
            &mut model,
            now,
            provider,
            ActionKind::SignIn,
            Surface::Settings
        ),
        [ControlToBrain::Connection(ConnectionOp::ConnectClaudeCode)]
    );
}

/// The Mac's sign-in opens no window, shows no link and takes no pasted code, and Console
/// sign-ins are refused there until one is seen: Windows' notes would promise all of them.
#[test]
#[cfg(target_os = "macos")]
fn the_macs_sign_in_notes_promise_no_window_and_no_console() {
    let strings = crate::strings::Strings::english();
    for text in super::CLAUDE_BEFORE.into_iter().chain(super::CLAUDE_DURING) {
        let said = strings.get(text);
        for absent in ["window", "Console", "this PC"] {
            assert!(!said.contains(absent), "{text:?} says {absent}");
        }
    }
}

/// Mutation: keep giving the reason once a request couldn't be sent.
#[test]
fn a_claude_request_that_wasn_t_sent_gives_no_older_reason() {
    let now = Instant::now();
    let provider = Provider::ClaudePlan;
    for (view, kind) in [
        (CLAUDE_READY, ActionKind::Disconnect),
        (ClaudeCodeView::NotFound, ActionKind::Check),
    ] {
        let mut model = opened();
        model.receive(&claude(CURRENT, view, KeyView::Missing), now, unexpected);
        let press = action(&model, now, provider, kind);
        let sent = match kind {
            ActionKind::Disconnect => model.disconnect_confirmed(&press, |_| false),
            _ => model.check(&press, |_| false),
        };
        assert!(!sent);
        let [_, row, ..] = model.rows(now);
        assert_eq!(
            (row.status, row.lines, row.notice),
            (Status::Failed, Vec::new(), Some(Text::AccountSendFailed)),
            "{view:?}"
        );
    }
}

#[test]
fn claude_key_rechecks_only_its_saved_key() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = opened();
    model.entry.enabled = false;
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
fn a_check_never_finishes_a_sign_out_or_changes_a_saved_key() {
    let now = Instant::now();
    let mut model = opened();
    model.entry.enabled = false;
    model.receive(
        &account(
            CURRENT,
            AccountView::SigningOut {
                cleanup: Cleanup::Refused,
                revocation_unconfirmed: false,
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
    let finish = action(&model, now, Provider::ChatGptPlan, ActionKind::Disconnect);
    assert_eq!(finish.label(), Text::Retry);
    assert!(!model.check(&finish, unexpected));
    model.set_session(Some(CURRENT + 1));
    model.receive(
        &claude(CURRENT + 1, ClaudeCodeView::InUse, KeyView::Unconfirmed),
        now,
        unexpected,
    );
    assert_row(
        &model,
        now,
        Provider::ClaudePlan,
        Status::Failed,
        &[ActionKind::Check],
    );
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

/// The row offers the one move its sentence names, and a press asks only for that. Mutations: leave
/// Retry out of Check; send `SignOut` for it; label every Check alike.
#[test]
fn chatgpt_offers_the_recovery_its_sentence_names_and_sends_only_that() {
    use ActionKind::{Check, Disconnect, SignIn};
    let now = Instant::now();
    let provider = Provider::ChatGptPlan;
    let signed_in = |recovery| AccountView::SignedIn {
        plan: PlanState::Enabled,
        email: None,
        recovery,
    };
    let unavailable = AccountView::SavedSignInUnavailable {
        reason: SavedSignInFailure::Unavailable,
        checkable: true,
        forget: None,
        checking: false,
        revocation_unconfirmed: false,
    };
    let offline = |key| Some(UserError::new(key, vec![], vec![ErrorAction::Retry]).unwrap());
    let cases = [
        (
            signed_in(Some(AccountRecovery::Retry)),
            None,
            vec![Check, Disconnect],
            Text::Retry,
            AccountOp::Retry,
        ),
        (
            signed_in(None),
            offline(ErrorKey::AccountOffline),
            vec![Check, Disconnect],
            Text::Retry,
            AccountOp::Retry,
        ),
        (
            CHAT_OUT,
            offline(ErrorKey::AccountOffline),
            vec![SignIn, Check],
            Text::Retry,
            AccountOp::Retry,
        ),
        (
            CHAT_OUT,
            offline(ErrorKey::RevocationBacklog),
            vec![Check],
            Text::Retry,
            AccountOp::Retry,
        ),
        (
            AccountView::Busy,
            None,
            vec![Check],
            Text::AccountTryAgain,
            AccountOp::Retry,
        ),
        (
            unavailable,
            None,
            vec![Check],
            Text::AccountCheckAgain,
            AccountOp::CheckSavedSignIn,
        ),
        (
            signed_in(Some(AccountRecovery::LoadModels)),
            None,
            vec![Check, Disconnect],
            Text::AccountLoadModels,
            AccountOp::LoadModels,
        ),
    ];
    for (view, error, kinds, label, op) in cases {
        let mut model = opened();
        model.receive(&account(CURRENT, view.clone()), now, unexpected);
        if let Some(error) = error {
            model.receive(
                &LinkEvent::Error {
                    generation: CURRENT,
                    error,
                },
                now,
                unexpected,
            );
        }
        assert_row(&model, now, provider, Status::Failed, &kinds);
        let check = action(&model, now, provider, Check);
        assert_eq!(check.label(), label, "{view:?}");
        let mut sent = Vec::new();
        assert!(model.check(&check, recorded(&mut sent)));
        assert!(!model.check(&check, unexpected), "one press, one request");
        assert_eq!(sent, [ControlToBrain::AccountOp(op)], "{view:?}");
        assert_row(&model, now, provider, Status::Checking, &[]);
    }
}

/// The control that asks first is named for what confirming it sends. Mutation: label it Disconnect
/// whatever its request is.
#[test]
fn chatgpts_confirmed_control_is_named_for_the_request_it_sends() {
    let now = Instant::now();
    let missing = AccountView::SavedSignInUnavailable {
        reason: SavedSignInFailure::Missing,
        checkable: true,
        forget: Some(4),
        checking: false,
        revocation_unconfirmed: false,
    };
    let leaving = AccountView::SigningOut {
        cleanup: Cleanup::NotDurable,
        revocation_unconfirmed: false,
    };
    for (view, label, op) in [
        (CHAT_READY, Text::ConnectionDisconnect, AccountOp::SignOut),
        (
            missing,
            Text::AccountForget,
            AccountOp::ForgetSavedSignIn(4),
        ),
        (leaving, Text::Retry, AccountOp::Retry),
    ] {
        let mut model = opened();
        model.receive(&account(CURRENT, view), now, unexpected);
        let control = action(&model, now, Provider::ChatGptPlan, ActionKind::Disconnect);
        assert_eq!(control.label(), label);
        let mut sent = Vec::new();
        assert!(model.disconnect_confirmed(&control, recorded(&mut sent)));
        assert_eq!(sent, [ControlToBrain::AccountOp(op)]);
    }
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
    assert_eq!(model.repo_choices(), None);
    model.open(Surface::Settings, |op| {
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
    model.open(Surface::Settings, unexpected);
    model.close();
    model.open(Surface::Settings, |op| {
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
        model.repo_choices().unwrap().repos[0].as_str(),
        "example/repository"
    );
    model.close();
    assert_eq!(
        model.repo_choices(),
        None,
        "a closed visit offers no choice"
    );
    model.open(Surface::Settings, unexpected);
}

/// Only a Settings host shows the GitHub row: Welcome starts no listing, and leaving
/// Settings before the listing is sent drops the intent.
#[test]
fn github_lists_only_while_a_settings_host_shows_it() {
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(CURRENT));
    model.open(Surface::Welcome, unexpected);
    model.open(Surface::Settings, unexpected);
    model.github_hidden();
    // An eligible snapshot would list now if the visit were still waiting.
    model.receive(&github(CURRENT, unlisted()), now, unexpected);
    model.open(Surface::Settings, |op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted));
        true
    });
}

#[test]
fn open_before_first_snapshot_lists_once_but_never_replays_on_a_replacement_link() {
    let now = Instant::now();
    let mut model = Connections::default();
    model.open(Surface::Settings, unexpected);
    model.set_session(Some(CURRENT));
    model.receive(&github(CURRENT - 1, unlisted()), now, unexpected);
    model.receive(&github(CURRENT, unlisted()), now, |op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted));
        true
    });
    model.set_session(Some(CURRENT + 1));
    model.receive(&github(CURRENT + 1, unlisted()), now, unexpected);
    assert_eq!(model.repo_choices(), None);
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
        assert_eq!(model.repo_choices(), None);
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
    assert_row(&model, now, provider, Status::Empty, &[ActionKind::SignIn]);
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
        &[ActionKind::CancelSignIn, ActionKind::CopyCode],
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
        &[ActionKind::CancelSignIn],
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
    assert_row(
        &model,
        processed_at,
        Provider::GitHub,
        Status::Failed,
        &[ActionKind::CancelSignIn],
    );
}

#[test]
fn destructive_controls_expire_on_close_and_do_not_cross_sessions() {
    let now = Instant::now();
    let provider = Provider::ChatGptPlan;
    let mut model = opened();
    model.receive(&account(CURRENT, CHAT_READY), now, unexpected);
    let before_close = action(&model, now, provider, ActionKind::Disconnect);
    model.close();
    model.open(Surface::Settings, unexpected);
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

fn recorded(sent: &mut Vec<ControlToBrain>) -> impl FnMut(ControlToBrain) -> bool + '_ {
    |op| {
        sent.push(op);
        true
    }
}

#[test]
fn only_windows_and_the_mac_acceptance_build_offer_paste_by_default() {
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(CURRENT));
    model.open(Surface::Settings, unexpected);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    let admitted = cfg!(any(
        windows,
        all(
            target_os = "macos",
            feature = "first-light",
            feature = "key-paste-acceptance"
        )
    ));
    let paste: &[ActionKind] = if admitted {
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
    model.open(Surface::Settings, unexpected);
    assert!(model.paste(&paste, now).is_none(), "a closed visit's Paste");
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    let read = model.paste(&paste, now).expect("the current Paste");
    assert_eq!(read.attempt().session, CURRENT);
    assert_eq!(read.attempt().deadline, now + Duration::from_secs(30));
    assert!(model.paste(&paste, now).is_none(), "one read per press");
    assert_row(&model, now, provider, Status::Checking, &[]);
}

/// A typed key takes the row's current Paste as its authority: a Check, a closed visit's Paste,
/// an unadmitted build or a Paste already spent on a refused send starts nothing. Mutations: accept
/// any action kind; skip the origin check; ignore admission; keep the action after a refused send.
#[test]
fn a_typed_key_needs_the_current_paste_action() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let key = || kumochi_protocol::Secret::new(pasted());
    let mut model = pasting(now, KeyView::Ready);
    let check = action(&model, now, provider, ActionKind::Check);
    assert_eq!(model.enter_key(&check, key(), now, unexpected), None);
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    model.close();
    model.open(Surface::Settings, unexpected);
    assert_eq!(model.enter_key(&paste, key(), now, unexpected), None);
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    model.refuse_key_paste();
    assert_eq!(model.enter_key(&paste, key(), now, unexpected), None);
    model.admit_key_paste();
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    assert_eq!(model.enter_key(&paste, key(), now, |_| false), None);
    assert_eq!(
        model.enter_key(&paste, key(), now, unexpected),
        None,
        "a refused send spends the press"
    );
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    let mut sent = Vec::new();
    let at = model
        .enter_key(&paste, key(), now, recorded(&mut sent))
        .expect("the current Paste");
    assert_eq!(
        (at.session, at.deadline),
        (CURRENT, now + Duration::from_secs(30))
    );
    assert_eq!(
        sent,
        [ControlToBrain::Connection(
            ConnectionOp::BeginAnthropicKeyStage {
                request: 2,
                len: 100
            }
        )]
    );
    assert_eq!(
        model.enter_key(&paste, key(), now, unexpected),
        None,
        "one attempt per press"
    );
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
fn a_timed_out_read_cannot_retire_the_next_paste() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = pasting(now, KeyView::Missing);
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    let old = model.paste(&paste, now).unwrap().attempt();
    assert!(model.expire_key(old.deadline));
    let next = action(&model, old.deadline, provider, ActionKind::PasteKey);
    let refused = Err(ClipboardRefusal::Changed);
    model.key_clipboard_read(old, refused, old.deadline, unexpected);
    let read = model.paste(&next, old.deadline).expect("the new Paste");
    model.key_clipboard_read(old, Ok(pasted()), old.deadline, unexpected);
    assert!(read.is_current());
    assert_eq!(read.attempt().request, old.request + 1);
    let denied = Err(ClipboardRefusal::TooLong);
    model.key_clipboard_read(read.attempt(), denied, old.deadline, unexpected);
    assert!(!read.is_current());
    assert_eq!(
        key_lines(&model, old.deadline).1,
        Some(Text::AnthropicClipboardTooLong)
    );
}

#[test]
fn a_timed_out_write_cannot_retire_the_next_paste() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = pasting(now, KeyView::Missing);
    let paste = action(&model, now, provider, ActionKind::PasteKey);
    let old = model.paste(&paste, now).unwrap().attempt();
    model.key_clipboard_read(old, Ok(pasted()), now, |_| true);
    let write = model
        .receive(&key_reply(CURRENT, planned(old.request)), now, unexpected)
        .unwrap()
        .simulate_write(now);
    assert!(model.expire_key(old.deadline));
    let next = action(&model, old.deadline, provider, ActionKind::PasteKey);
    model.key_written(&write, old.deadline, unexpected);
    let read = model.paste(&next, old.deadline).expect("the new Paste");
    assert_eq!(read.attempt().request, old.request + 1);
}

#[test]
fn ignored_key_replies_preserve_the_current_paste() {
    let now = Instant::now();
    let mut model = pasting(now, KeyView::Ready);
    let paste = action(&model, now, Provider::ClaudeKey, ActionKind::PasteKey);
    for reply in [
        planned(1),
        ControlToShell::AnthropicKeyStageDone {
            plan: PLAN,
            result: Ok(()),
        },
        ControlToShell::AnthropicKeyRemoved {
            request: 1,
            result: Ok(()),
        },
        ControlToShell::AnthropicKeyReconciled {
            request: 1,
            read: None,
        },
    ] {
        assert!(
            model
                .receive(&key_reply(CURRENT, reply), now, unexpected)
                .is_none()
        );
        assert_eq!(
            action(&model, now, Provider::ClaudeKey, ActionKind::PasteKey),
            paste
        );
    }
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
fn the_key_row_explains_when_the_build_cannot_paste() {
    let now = Instant::now();
    for view in [KeyView::Missing, KeyView::Ready] {
        let mut model = opened();
        model.receive(&claude(CURRENT, CLAUDE_OUT, view), now, unexpected);
        let notes = vec![
            Text::AnthropicPasteUnavailable,
            Text::AnthropicSavedKeyDisclosure,
            Text::AnthropicBilling,
        ];
        assert_eq!(key_lines(&model, now), (notes, None), "{view:?}");
    }
}

#[test]
fn saved_key_rejection_explains_the_reason_with_recovery_the_build_can_offer() {
    let now = Instant::now();
    for (reason, without_paste, with_paste) in [
        (
            KeyRejection::Refused,
            Text::AnthropicRefusedReason,
            Text::AnthropicRefused,
        ),
        (
            KeyRejection::WorkspaceRequired,
            Text::AnthropicWorkspaceRequiredReason,
            Text::AnthropicWorkspaceRequired,
        ),
        (
            KeyRejection::SubscriptionToken,
            Text::AnthropicSubscriptionTokenReason,
            Text::AnthropicSubscriptionToken,
        ),
        (
            KeyRejection::AdminKey,
            Text::AnthropicAdminKeyReason,
            Text::AnthropicAdminKey,
        ),
    ] {
        let view = KeyView::Rejected(reason);
        let mut model = opened();
        model.receive(&claude(CURRENT, CLAUDE_OUT, view), now, unexpected);
        let notes = vec![
            Text::AnthropicPasteUnavailable,
            Text::AnthropicSavedKeyDisclosure,
            Text::AnthropicBilling,
        ];
        assert_eq!(
            key_lines(&model, now),
            (notes, Some(without_paste)),
            "{reason:?} without Paste"
        );

        let model = pasting(now, view);
        let notes = vec![
            Text::AnthropicIntro,
            Text::AnthropicDisclosure,
            Text::AnthropicBilling,
            Text::AnthropicReplaceNote,
        ];
        assert_eq!(
            key_lines(&model, now),
            (notes, Some(with_paste)),
            "{reason:?} with Paste"
        );
    }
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

    let model = pasting(now, KeyView::Checking);
    assert_eq!(
        key_lines(&model, now),
        (notes.to_vec(), None),
        "waiting for key status in a Paste-enabled build"
    );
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

fn signing_error(key: ErrorKey) -> UserError {
    UserError::new(key, Vec::new(), vec![ErrorAction::SignIn]).unwrap()
}

fn sign_ins(model: &Connections, now: Instant, provider: Provider) -> Vec<(ActionKind, Text)> {
    model.rows(now)[provider.index()]
        .actions
        .iter()
        .filter(|action| matches!(action.kind(), ActionKind::SignIn | ActionKind::CancelSignIn))
        .map(|action| (action.kind(), action.label()))
        .collect()
}

/// A Settings press of the row's current control of `kind`, and what it sent.
fn press(
    model: &mut Connections,
    now: Instant,
    provider: Provider,
    kind: ActionKind,
    from: Surface,
) -> Vec<ControlToBrain> {
    let control = action(model, now, provider, kind);
    let mut sent = Vec::new();
    model.sign_in(&control, from, recorded(&mut sent));
    sent
}

#[test]
fn chatgpt_rows_offer_each_sign_in_control_with_its_label_only_where_allowed() {
    use ActionKind::{CancelSignIn, SignIn};
    let now = Instant::now();
    let signed_in = |plan, recovery| AccountView::SignedIn {
        plan,
        email: None,
        recovery,
    };
    let unavailable = AccountView::SavedSignInUnavailable {
        reason: SavedSignInFailure::Unavailable,
        checkable: true,
        forget: None,
        checking: false,
        revocation_unconfirmed: false,
    };
    let cases = [
        (
            CHAT_OUT,
            None,
            vec![(SignIn, Text::AccountContinue, AccountOp::SignIn)],
        ),
        (
            AccountView::SigningIn,
            None,
            vec![
                (CancelSignIn, Text::AccountCancel, AccountOp::CancelSignIn),
                (SignIn, Text::AccountOpenAgain, AccountOp::SignIn),
            ],
        ),
        (
            signed_in(PlanState::Enabled, Some(AccountRecovery::SignInAgain)),
            None,
            vec![(SignIn, Text::AccountSignInAgain, AccountOp::SignIn)],
        ),
        (
            signed_in(PlanState::Declined, None),
            None,
            vec![(SignIn, Text::AccountEnable, AccountOp::EnablePlan)],
        ),
        (CHAT_OUT, Some(ErrorKey::RevocationBacklog), vec![]),
        (CHAT_READY, None, vec![]),
        (AccountView::Busy, None, vec![]),
        (
            AccountView::SigningOut {
                cleanup: Cleanup::Running,
                revocation_unconfirmed: false,
            },
            None,
            vec![],
        ),
        (unavailable, None, vec![]),
    ];
    for (view, error, expected) in cases {
        let setup = || {
            let mut model = opened();
            model.receive(&account(CURRENT, view.clone()), now, unexpected);
            if let Some(key) = error {
                let error = UserError::from(key);
                model.receive(
                    &LinkEvent::Error {
                        generation: CURRENT,
                        error,
                    },
                    now,
                    unexpected,
                );
            }
            model
        };
        assert_eq!(
            sign_ins(&setup(), now, Provider::ChatGptPlan),
            expected
                .iter()
                .map(|(kind, label, _)| (*kind, *label))
                .collect::<Vec<_>>(),
            "{view:?}"
        );
        for (kind, _, op) in expected {
            assert_eq!(
                press(
                    &mut setup(),
                    now,
                    Provider::ChatGptPlan,
                    kind,
                    Surface::Settings
                ),
                [ControlToBrain::AccountOp(op)],
                "{view:?} {kind:?}"
            );
        }
    }
}

#[test]
fn claude_connect_reviews_the_notice_before_it_sends() {
    let now = Instant::now();
    let provider = Provider::ClaudePlan;
    let notes = |model: &Connections| model.rows(now)[provider.index()].notes;
    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    assert_eq!(notes(&model), []);
    assert_eq!(
        sign_ins(&model, now, provider),
        [(ActionKind::SignIn, Text::ClaudeReview)]
    );
    let review = action(&model, now, provider, ActionKind::SignIn);
    assert!(!model.sign_in(&review, Surface::Settings, unexpected));
    let [policy, before, during, fallback] = if cfg!(target_os = "macos") {
        [
            Text::ClaudePolicyNoticeMacos,
            Text::ClaudeBeforeMacos,
            Text::ClaudeDuringMacos,
            Text::ClaudeFallbackMacos,
        ]
    } else {
        [
            Text::ClaudePolicyNotice,
            Text::ClaudeBefore,
            Text::ClaudeDuring,
            Text::ClaudeFallback,
        ]
    };
    assert_eq!(
        notes(&model),
        [policy, before, fallback, Text::ClaudeDeadline]
    );
    assert_eq!(
        sign_ins(&model, now, provider),
        [(ActionKind::SignIn, Text::ClaudeConnect)]
    );
    assert_eq!(
        press(
            &mut model,
            now,
            provider,
            ActionKind::SignIn,
            Surface::Settings
        ),
        [ControlToBrain::Connection(ConnectionOp::ConnectClaudeCode)]
    );
    model.receive(
        &claude(CURRENT, ClaudeCodeView::SigningIn, KeyView::Missing),
        now,
        unexpected,
    );
    assert_eq!(
        notes(&model),
        [policy, during, fallback, Text::ClaudeDeadline]
    );
    assert_eq!(
        sign_ins(&model, now, provider),
        [(ActionKind::CancelSignIn, Text::AccountCancel)]
    );
    assert_eq!(
        press(
            &mut model,
            now,
            provider,
            ActionKind::CancelSignIn,
            Surface::Settings
        ),
        [ControlToBrain::Connection(ConnectionOp::CancelClaudeSignIn)]
    );
}

/// The one test for the gate: a control still current when its owner starts refusing sends
/// nothing, because the owner's own send is the only check at press time.
#[test]
fn a_sign_in_press_sends_nothing_while_the_account_refuses_it() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    let start = action(&model, now, Provider::ChatGptPlan, ActionKind::SignIn);
    model.chatgpt.waiting = Some(AccountOp::SignIn);
    let mut sent = Vec::new();
    assert!(!model.sign_in(&start, Surface::Settings, recorded(&mut sent)));
    assert_eq!(sent, []);
}

#[test]
fn a_refused_send_marks_the_row_failed_with_the_send_failed_notice() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    let start = action(&model, now, Provider::ChatGptPlan, ActionKind::SignIn);
    assert!(!model.sign_in(&start, Surface::Settings, |_| false));
    let row = &model.rows(now)[Provider::ChatGptPlan.index()];
    assert_eq!(
        (row.status, row.heading, row.lines.clone()),
        (
            Status::Failed,
            Text::AccountSignedOut,
            vec![
                Line::Text(Text::AccountUsePlan),
                Line::Text(Text::AccountSendFailed)
            ]
        )
    );
    assert_eq!(
        sign_ins(&model, now, Provider::ChatGptPlan),
        [(ActionKind::SignIn, Text::AccountContinue)]
    );

    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    let review = action(&model, now, Provider::ClaudePlan, ActionKind::SignIn);
    model.sign_in(&review, Surface::Settings, unexpected);
    let connect = action(&model, now, Provider::ClaudePlan, ActionKind::SignIn);
    assert!(!model.sign_in(&connect, Surface::Settings, |_| false));
    let row = &model.rows(now)[Provider::ClaudePlan.index()];
    assert_eq!(
        (row.status, row.notice),
        (Status::Failed, Some(Text::AccountSendFailed))
    );
    assert_eq!(
        sign_ins(&model, now, Provider::ClaudePlan),
        [(ActionKind::SignIn, Text::ClaudeConnect)]
    );
}

#[test]
fn a_sign_in_failure_shows_its_error_and_offers_continue_again() {
    let now = Instant::now();
    let provider = Provider::ChatGptPlan;
    let mut model = opened();
    model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    let error = signing_error(ErrorKey::BrowserUnavailable);
    model.receive(
        &LinkEvent::Error {
            generation: CURRENT,
            error: error.clone(),
        },
        now,
        unexpected,
    );
    let row = &model.rows(now)[provider.index()];
    assert_eq!(
        (row.status, row.lines.clone()),
        (
            Status::Failed,
            vec![Line::Text(Text::AccountUsePlan), Line::Error(error)]
        )
    );
    assert_eq!(
        press(
            &mut model,
            now,
            provider,
            ActionKind::SignIn,
            Surface::Settings
        ),
        [ControlToBrain::AccountOp(AccountOp::SignIn)]
    );
    assert_eq!(
        model.rows(now)[provider.index()].lines,
        [Line::Text(Text::AccountUsePlan)],
        "an accepted send clears the error"
    );
}

#[test]
fn welcome_dismissal_cancels_only_its_own_unfinished_sign_in_once() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    press(
        &mut model,
        now,
        Provider::ChatGptPlan,
        ActionKind::SignIn,
        Surface::Welcome,
    );
    model.receive(&account(CURRENT, AccountView::SigningIn), now, unexpected);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    press(
        &mut model,
        now,
        Provider::ClaudePlan,
        ActionKind::SignIn,
        Surface::Welcome,
    );
    press(
        &mut model,
        now,
        Provider::ClaudePlan,
        ActionKind::SignIn,
        Surface::Welcome,
    );
    model.receive(
        &claude(CURRENT, ClaudeCodeView::SigningIn, KeyView::Missing),
        now,
        unexpected,
    );
    let mut sent = Vec::new();
    model.welcome_dismissed(|message| {
        sent.push(message);
        true
    });
    assert_eq!(
        sent,
        [
            ControlToBrain::AccountOp(AccountOp::CancelSignIn),
            ControlToBrain::Connection(ConnectionOp::CancelClaudeSignIn)
        ]
    );
    model.welcome_dismissed(unexpected);

    let mut settings = opened();
    settings.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
    press(
        &mut settings,
        now,
        Provider::ChatGptPlan,
        ActionKind::SignIn,
        Surface::Settings,
    );
    settings.receive(&account(CURRENT, AccountView::SigningIn), now, unexpected);
    settings.welcome_dismissed(unexpected);
}

#[test]
fn a_cancel_owed_across_a_closed_pair_goes_at_the_next_waiting_view_or_is_dropped() {
    let now = Instant::now();
    let dismissed_offline = || {
        let mut model = opened();
        model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
        press(
            &mut model,
            now,
            Provider::ChatGptPlan,
            ActionKind::SignIn,
            Surface::Welcome,
        );
        model.receive(&account(CURRENT, AccountView::SigningIn), now, unexpected);
        model.set_session(None);
        model.welcome_dismissed(unexpected);
        model.set_session(Some(CURRENT + 1));
        model
    };
    let mut model = dismissed_offline();
    let mut sent = Vec::new();
    model.receive(
        &account(CURRENT + 1, AccountView::SigningIn),
        now,
        recorded(&mut sent),
    );
    assert_eq!(sent, [ControlToBrain::AccountOp(AccountOp::CancelSignIn)]);
    model.receive(
        &account(CURRENT + 1, AccountView::SigningIn),
        now,
        unexpected,
    );

    let mut model = dismissed_offline();
    model.receive(&account(CURRENT + 1, CHAT_OUT), now, unexpected);
    model.receive(
        &account(CURRENT + 1, AccountView::SigningIn),
        now,
        unexpected,
    );
}

#[test]
fn a_claude_cancel_owed_across_a_closed_pair_goes_at_the_next_waiting_view() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    for _ in 0..2 {
        press(
            &mut model,
            now,
            Provider::ClaudePlan,
            ActionKind::SignIn,
            Surface::Welcome,
        );
    }
    model.receive(
        &claude(CURRENT, ClaudeCodeView::SigningIn, KeyView::Missing),
        now,
        unexpected,
    );
    model.set_session(None);
    model.welcome_dismissed(unexpected);
    model.set_session(Some(CURRENT + 1));
    let mut sent = Vec::new();
    model.receive(
        &claude(CURRENT + 1, ClaudeCodeView::SigningIn, KeyView::Missing),
        now,
        recorded(&mut sent),
    );
    assert_eq!(
        sent,
        [ControlToBrain::Connection(ConnectionOp::CancelClaudeSignIn)]
    );
    model.receive(
        &claude(CURRENT + 1, ClaudeCodeView::SigningIn, KeyView::Missing),
        now,
        unexpected,
    );
}

/// Leaving Connect forward, and a sign-in the brain ended with an error, each leave Welcome
/// nothing to cancel.
#[test]
fn welcome_hand_over_keeps_its_sign_in_running() {
    let now = Instant::now();
    let asked = || {
        let mut model = opened();
        model.receive(&account(CURRENT, CHAT_OUT), now, unexpected);
        press(
            &mut model,
            now,
            Provider::ChatGptPlan,
            ActionKind::SignIn,
            Surface::Welcome,
        );
        model.receive(&account(CURRENT, AccountView::SigningIn), now, unexpected);
        model
    };
    let mut model = asked();
    model.welcome_handed_over();
    model.welcome_dismissed(unexpected);

    let mut model = asked();
    model.receive(
        &LinkEvent::Error {
            generation: CURRENT,
            error: signing_error(ErrorKey::SignInTimedOut),
        },
        now,
        unexpected,
    );
    model.welcome_dismissed(unexpected);
}

#[test]
fn a_control_drawn_before_cancel_cannot_fire_after_it() {
    let now = Instant::now();
    let provider = Provider::ChatGptPlan;
    let mut model = opened();
    model.receive(&account(CURRENT, AccountView::SigningIn), now, unexpected);
    let cancel = action(&model, now, provider, ActionKind::CancelSignIn);
    let open_again = action(&model, now, provider, ActionKind::SignIn);
    assert!(!model.sign_in(&cancel, Surface::Settings, |_| false));
    let mut sent = Vec::new();
    assert!(!model.sign_in(&open_again, Surface::Settings, recorded(&mut sent)));
    assert_eq!(sent, []);
    assert_eq!(
        press(
            &mut model,
            now,
            provider,
            ActionKind::SignIn,
            Surface::Settings
        ),
        [ControlToBrain::AccountOp(AccountOp::SignIn)],
        "the redrawn Open again still works"
    );
}

fn github_kinds(model: &Connections, now: Instant) -> Vec<ActionKind> {
    model.rows(now)[Provider::GitHub.index()]
        .actions
        .iter()
        .map(Action::kind)
        .collect()
}

#[test]
fn github_connect_cancel_and_sign_in_again_follow_the_owner_gate() {
    use ActionKind::{CancelSignIn, SignIn};
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = opened();
    model.receive(&github(CURRENT, GITHUB_OUT), now, unexpected);
    assert_eq!(
        sign_ins(&model, now, provider),
        [(SignIn, Text::GitHubConnect)]
    );
    assert_eq!(
        press(&mut model, now, provider, SignIn, Surface::Settings),
        [ControlToBrain::GitHub(GitHubOp::Connect)]
    );
    assert_eq!(
        sign_ins(&model, now, provider),
        [(CancelSignIn, Text::AccountCancel)],
        "no second Connect while the first waits"
    );
    model.receive(&github(CURRENT, GitHubView::Requesting), now, unexpected);
    assert_eq!(
        press(&mut model, now, provider, CancelSignIn, Surface::Settings),
        [ControlToBrain::GitHub(GitHubOp::CancelConnect)]
    );
    assert_eq!(sign_ins(&model, now, provider), []);
    model.receive(
        &github(CURRENT, GitHubView::NeedsSignIn { login: login() }),
        now,
        unexpected,
    );
    assert_eq!(
        sign_ins(&model, now, provider),
        [(SignIn, Text::GitHubSignInAgain)]
    );
    assert_eq!(
        press(&mut model, now, provider, SignIn, Surface::Settings),
        [ControlToBrain::GitHub(GitHubOp::Connect)]
    );
}

#[test]
fn github_sign_in_never_touches_welcome_marks_or_skips_disconnect_confirmation() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = opened();
    model.receive(&github(CURRENT, GITHUB_OUT), now, unexpected);
    assert_eq!(
        press(
            &mut model,
            now,
            provider,
            ActionKind::SignIn,
            Surface::Welcome
        ),
        [ControlToBrain::GitHub(GitHubOp::Connect)]
    );
    model.receive(&github(CURRENT, GitHubView::Requesting), now, unexpected);
    model.welcome_dismissed(unexpected);
    model.receive(&github(CURRENT, listed()), now, unexpected);
    let disconnect = action(&model, now, provider, ActionKind::Disconnect);
    assert!(!model.sign_in(&disconnect, Surface::Settings, unexpected));
    assert!(model.disconnect_confirmed(&disconnect, |op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::SignOut));
        true
    }));
}

#[test]
fn github_row_explains_expiry_timeout_refusal_and_misconfiguration() {
    let now = Instant::now();
    let provider = Provider::GitHub;
    let mut model = opened();
    let awaiting = GitHubView::AwaitingUser {
        user_code: UserCode::new("ABCD-1234").unwrap(),
        expires_in_s: 2,
    };
    model.receive(&github_at(CURRENT, awaiting, now), now, unexpected);
    let expired = now + Duration::from_secs(2);
    let row = &model.rows(expired)[provider.index()];
    assert_eq!(
        (row.status, row.heading, row.notice),
        (
            Status::Failed,
            Text::GitHubAwaiting,
            Some(Text::GitHubCodeExpired)
        )
    );
    assert_eq!(github_kinds(&model, expired), [ActionKind::CancelSignIn]);
    for (key, notice) in [
        (ErrorKey::SignInTimedOut, Text::GitHubTimeout),
        (ErrorKey::SignInFailed, Text::GitHubFailure),
        (ErrorKey::AccountMisconfigured, Text::GitHubConfiguration),
    ] {
        let error = LinkEvent::GitHubError {
            generation: CURRENT,
            error: key.into(),
        };
        model.receive(&error, now, unexpected);
        model.receive(&github(CURRENT, GITHUB_OUT), now, unexpected);
        let row = &model.rows(now)[provider.index()];
        assert_eq!((row.status, row.notice), (Status::Failed, Some(notice)));
        assert_eq!(
            sign_ins(&model, now, provider),
            [(ActionKind::SignIn, Text::GitHubConnect)]
        );
    }
}

#[test]
fn choosing_a_default_sends_once_for_the_current_listing() {
    let now = Instant::now();
    let repo = |name: &str| RepoName::new(name).unwrap();
    let connected = |default: &str, truncated| GitHubView::Connected {
        login: login(),
        repos: Bounded::new(vec![repo("example/a"), repo("example/b")]).unwrap(),
        default: Some(repo(default)),
        truncated,
    };
    let mut model = opened();
    model.receive(
        &github(CURRENT, connected("example/a", false)),
        now,
        unexpected,
    );
    let shown = model.repo_choices().expect("a complete listing");
    assert_eq!(
        (&shown.repos[..], shown.default.as_ref()),
        (
            &[repo("example/a"), repo("example/b")][..],
            Some(&repo("example/a"))
        )
    );
    let mut sent = Vec::new();
    assert!(model.choose_repository(&shown, &repo("example/b"), recorded(&mut sent)));
    assert!(!model.choose_repository(&shown, &repo("example/b"), unexpected));
    assert_eq!(
        sent,
        [ControlToBrain::GitHub(GitHubOp::SetDefaultRepo(repo(
            "example/b"
        )))]
    );
    assert_eq!(
        model.rows(now)[Provider::GitHub.index()].heading,
        Text::GitHubSavingDefault
    );
    let refused = LinkEvent::GitHubError {
        generation: CURRENT,
        error: ErrorKey::SettingsRefused.into(),
    };
    model.receive(&refused, now, unexpected);
    assert_eq!(
        model.rows(now)[Provider::GitHub.index()].notice,
        Some(Text::GitHubDefaultRetained)
    );
    assert!(
        !model.choose_repository(&shown, &repo("example/b"), unexpected),
        "the same listing from a replaced view"
    );
    let current = model.repo_choices().expect("the listing again");
    let mut sent = Vec::new();
    assert!(model.choose_repository(&current, &repo("example/b"), recorded(&mut sent)));
    assert_eq!(
        sent,
        [ControlToBrain::GitHub(GitHubOp::SetDefaultRepo(repo(
            "example/b"
        )))]
    );
    model.receive(
        &github(CURRENT, connected("example/b", true)),
        now,
        unexpected,
    );
    assert_eq!(model.repo_choices(), None);
    assert_eq!(
        model.rows(now)[Provider::GitHub.index()].lines,
        [Line::Text(Text::GitHubTruncatedRepositories)]
    );
}

#[test]
fn unregistered_builds_offer_no_connect() {
    let now = Instant::now();
    let mut model = opened();
    model.refuse_github_connect();
    model.receive(&github(CURRENT, GITHUB_OUT), now, unexpected);
    assert_eq!(github_kinds(&model, now), []);
    assert_eq!(
        model.rows(now)[Provider::GitHub.index()].notice,
        Some(Text::GitHubConfiguration)
    );
    model.receive(
        &github(CURRENT, GitHubView::NeedsSignIn { login: login() }),
        now,
        unexpected,
    );
    assert_eq!(github_kinds(&model, now), [ActionKind::Disconnect]);
}

fn github_lines(model: &Connections, now: Instant) -> Vec<Line> {
    model.rows(now)[Provider::GitHub.index()].lines.clone()
}

#[test]
fn github_row_says_why_there_is_no_repository_to_choose_and_stays_quiet_while_an_op_waits() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(&github(CURRENT, unlisted()), now, |_| true);
    model.receive(&github(CURRENT, unlisted()), now, unexpected);
    assert_eq!(
        github_lines(&model, now),
        [Line::Text(Text::GitHubUnlistedRepositories)]
    );
    let listed_with = |repos: Vec<RepoName>, truncated| GitHubView::Connected {
        login: login(),
        repos: Bounded::new(repos).unwrap(),
        default: None,
        truncated,
    };
    model.receive(
        &github(CURRENT, listed_with(vec![], false)),
        now,
        unexpected,
    );
    assert_eq!(
        github_lines(&model, now),
        [Line::Text(Text::GitHubEmptyRepositories)]
    );
    assert_eq!(model.repo_choices(), None);
    model.receive(&github(CURRENT, listed()), now, unexpected);
    assert_eq!(github_lines(&model, now), []);
    model.receive(
        &github(CURRENT, listed_with(vec![], false)),
        now,
        unexpected,
    );
    let refresh = action(&model, now, Provider::GitHub, ActionKind::Check);
    assert!(model.check(&refresh, |_| true));
    assert_eq!(
        github_lines(&model, now),
        [],
        "no listing note while a refresh waits"
    );
}

#[test]
fn an_unverified_github_account_offers_check_again_not_refresh() {
    let now = Instant::now();
    let mut model = opened();
    model.receive(
        &github(CURRENT, GitHubView::NotVerified { login: login() }),
        now,
        unexpected,
    );
    let check = action(&model, now, Provider::GitHub, ActionKind::Check);
    assert_eq!(check.label(), Text::GitHubCheckAgain);
    assert!(model.check(&check, |op| {
        assert_eq!(op, ControlToBrain::GitHub(GitHubOp::RefreshRepos));
        true
    }));
    model.receive(&github(CURRENT, listed()), now, unexpected);
    assert_eq!(
        action(&model, now, Provider::GitHub, ActionKind::Check).label(),
        Text::GitHubRefresh
    );
}

/// Whether the key row offers Paste, and whether it warns that a paste can replace a saved key.
fn paste_offered(model: &Connections, now: Instant) -> (bool, bool) {
    let row = &model.rows(now)[Provider::ClaudeKey.index()];
    (
        row.actions
            .iter()
            .any(|action| action.kind() == ActionKind::PasteKey),
        row.notes.contains(&Text::AnthropicReplaceNote),
    )
}

/// An admitted row offers Paste only once the live link has told what the vault holds, always
/// with the replace note, and never on a snapshot after a save whose end went unheard: only that
/// link's Check reading the vault unlocks it. Mutations: offer Paste whatever the key can take;
/// let a snapshot end an unconfirmed save; offer Paste without the replace note.
#[test]
fn paste_waits_for_the_live_link_s_vault_read_and_always_warns_it_can_replace() {
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let mut model = opened();
    model.admit_key_paste();
    assert_eq!(paste_offered(&model, now), (false, false), "nothing heard");
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Checking),
        now,
        unexpected,
    );
    assert_eq!(
        paste_offered(&model, now),
        (false, false),
        "the read is out"
    );
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Missing),
        now,
        unexpected,
    );
    assert_eq!(paste_offered(&model, now), (true, true), "nothing saved");
    model.set_session(None);
    assert_eq!(
        paste_offered(&model, now),
        (false, false),
        "the link is down"
    );
    model.set_session(Some(CURRENT));
    assert_eq!(
        paste_offered(&model, now),
        (false, false),
        "a new link not heard"
    );
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
    assert_eq!(paste_offered(&model, now), (true, true), "a saved key");

    let read = model
        .paste(&action(&model, now, provider, ActionKind::PasteKey), now)
        .expect("the current Paste");
    model.key_clipboard_read(read.attempt(), Ok(pasted()), now, |_| true);
    let job = model
        .receive(&key_reply(CURRENT, planned(1)), now, unexpected)
        .expect("the plan's write");
    model.key_written(&job.simulate_write(now), now, |_| true);
    assert_eq!(paste_offered(&model, now), (false, false), "saving");
    let next = CURRENT + 1;
    model.set_session(Some(next));
    model.receive(&claude(next, CLAUDE_OUT, KeyView::Ready), now, unexpected);
    assert_eq!(
        paste_offered(&model, now),
        (false, false),
        "a snapshot can't tell whether the unheard save landed"
    );
    let mut sent = Vec::new();
    let check = action(&model, now, provider, ActionKind::Check);
    assert!(model.check(&check, recorded(&mut sent)));
    assert_eq!(
        sent,
        [ControlToBrain::Connection(
            ConnectionOp::ReconcileAnthropicKey { request: 2 }
        )]
    );
    model.receive(
        &key_reply(
            next,
            ControlToShell::AnthropicKeyReconciled {
                request: 2,
                read: Some(KeyRecoveryRead::Present {
                    revision: 12,
                    rejection: None,
                }),
            },
        ),
        now,
        unexpected,
    );
    assert_eq!(
        paste_offered(&model, now),
        (true, true),
        "the vault was read"
    );
}

/// The marker key: valid, 100 bytes, with a marker no row, Debug, sent op or log may carry.
const MARKER: &str = "sk-ant-api-SENTINEL";

fn marked() -> Zeroizing<String> {
    Zeroizing::new(format!("{MARKER}{}", "x".repeat(100 - MARKER.len())))
}

/// Everything the key row shows, as text: its Debug and each line rendered.
fn shown(model: &Connections, now: Instant) -> String {
    let strings = crate::strings::Strings::english();
    let row = &model.rows(now)[Provider::ClaudeKey.index()];
    let mut text = format!("{row:?}");
    for line in row
        .notes
        .iter()
        .chain([&row.heading])
        .chain(&row.saved)
        .chain(&row.notice)
    {
        text.push_str(&strings.get(*line));
    }
    for line in &row.lines {
        text.push_str(&match line {
            Line::Text(line) => strings.get(*line),
            Line::Error(error) => strings.error(error),
            Line::Claude(view) => strings.claude_status(Some(*view)),
        });
    }
    for action in &row.actions {
        text.push_str(&strings.get(action.label()));
    }
    text
}

/// A pasted key reaches no row, Debug, sent op or log line, through a save, a refused plan, a
/// refused send and an expiry. Mutation: name the key in the key row's Debug.
#[test]
fn a_pasted_key_reaches_no_row_debug_op_or_log_on_save_failure_or_expiry() {
    use std::fmt::Write as _;

    let dir = crate::scratch::dir("key-paste-log");
    let subscriber = crate::logging::file_subscriber(&dir, "shell").expect("a log");
    let now = Instant::now();
    let provider = Provider::ClaudeKey;
    let seen = tracing::subscriber::with_default(subscriber, || {
        let mut seen = String::new();
        let mut sent = Vec::new();
        let paste = |model: &mut Connections,
                     send: bool,
                     seen: &mut String,
                     sent: &mut Vec<ControlToBrain>| {
            let read = model
                .paste(&action(model, now, provider, ActionKind::PasteKey), now)
                .expect("the current Paste");
            write!(seen, "{:?}", read.attempt()).expect("a String takes text");
            model.key_clipboard_read(read.attempt(), Ok(marked()), now, |op| {
                sent.push(op);
                send
            });
            seen.push_str(&shown(model, now));
            read.attempt()
        };

        let mut model = pasting(now, KeyView::Missing);
        paste(&mut model, true, &mut seen, &mut sent);
        let job = model
            .receive(&key_reply(CURRENT, planned(1)), now, unexpected)
            .expect("the plan's write");
        seen.push_str(&shown(&model, now));
        model.key_written(&job.simulate_write(now), now, |op| {
            sent.push(op);
            true
        });
        let done = ControlToShell::AnthropicKeyStageDone {
            plan: PLAN,
            result: Ok(()),
        };
        model.receive(&key_reply(CURRENT, done), now, unexpected);
        model.receive(
            &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
            now,
            unexpected,
        );
        seen.push_str(&shown(&model, now));

        let mut model = pasting(now, KeyView::Ready);
        paste(&mut model, true, &mut seen, &mut sent);
        let refused = ControlToShell::AnthropicKeyStage {
            request: 1,
            result: Err(KeyStageFailure::Unavailable),
        };
        model.receive(&key_reply(CURRENT, refused), now, unexpected);
        seen.push_str(&shown(&model, now));

        let mut model = pasting(now, KeyView::Missing);
        paste(&mut model, false, &mut seen, &mut sent);

        let mut model = pasting(now, KeyView::Missing);
        let at = paste(&mut model, true, &mut seen, &mut sent);
        assert!(model.expire_key(at.deadline));
        seen.push_str(&shown(&model, now));
        write!(seen, "{sent:?}").expect("a String takes text");
        seen
    });
    let log: String = std::fs::read_dir(&dir)
        .expect("the log folder")
        .map(|entry| std::fs::read_to_string(entry.expect("a log").path()).expect("its text"))
        .collect();
    for text in [&seen, &log] {
        assert!(!text.contains(MARKER), "{text}");
        assert!(
            !text.contains(&format!("{:?}", MARKER.as_bytes())),
            "{text}"
        );
        assert!(
            !text.contains(&format!("{:?}", marked().as_bytes())),
            "{text}"
        );
    }
    assert!(seen.contains("BeginAnthropicKeyStage"), "{seen}");
    assert!(seen.contains("AnthropicKeyStaged"), "{seen}");
}

/// Who a listed model belongs to is known only between an account's changes: not while one is
/// asked for, runs or went unanswered, nor while the brain can't say the key works. Mutations: ask
/// only the brain's view; let a save that timed out count as answered; accept an unconfirmed key.
#[test]
fn an_account_is_settled_only_between_its_changes() {
    use kumochi_protocol::message::ConnectionKind::{AnthropicKey, ChatGpt, ClaudeCode, LocalChat};

    let now = Instant::now();
    let mut model = opened();
    model.entry.enabled = false;
    model.admit_key_paste();
    let settled = |model: &Connections| {
        [ChatGpt, ClaudeCode, AnthropicKey, LocalChat].map(|kind| model.settled(kind))
    };
    let working = |model: &mut Connections| {
        model.receive(&account(CURRENT, CHAT_READY), now, unexpected);
        let ready = claude(CURRENT, CLAUDE_READY, KeyView::Ready);
        model.receive(&ready, now, unexpected);
    };
    assert_eq!(
        settled(&model),
        [false, false, false, true],
        "nothing heard"
    );
    working(&mut model);
    assert_eq!(settled(&model), [true; 4]);

    for provider in [Provider::ChatGptPlan, Provider::ClaudePlan] {
        let control = action(&model, now, provider, ActionKind::Disconnect);
        assert!(model.disconnect_confirmed(&control, |_| true));
    }
    assert_eq!(settled(&model), [false, false, true, true], "asked for");
    model.receive(&account(CURRENT, AccountView::SigningIn), now, unexpected);
    model.receive(
        &claude(CURRENT, CLAUDE_OUT, KeyView::Ready),
        now,
        unexpected,
    );
    assert_eq!(settled(&model), [false, false, true, true], "running");
    working(&mut model);
    assert_eq!(settled(&model), [true; 4]);

    let check = action(&model, now, Provider::ClaudeKey, ActionKind::Check);
    assert!(model.check(&check, |_| true));
    assert!(!model.settled(AnthropicKey), "a check rereads the key");
    let read = ControlToShell::AnthropicKeyReconciled {
        request: 1,
        read: Some(KeyRecoveryRead::Present {
            revision: 11,
            rejection: None,
        }),
    };
    model.receive(&key_reply(CURRENT, read), now, unexpected);
    assert!(model.settled(AnthropicKey));
    for (view, known) in [
        (KeyView::Unconfirmed, false),
        (KeyView::Rejected(KeyRejection::Refused), false),
        (KeyView::Missing, false),
        (KeyView::Ready, true),
    ] {
        model.receive(&claude(CURRENT, CLAUDE_READY, view), now, unexpected);
        assert_eq!(model.settled(AnthropicKey), known, "{view:?}");
    }

    let paste = action(&model, now, Provider::ClaudeKey, ActionKind::PasteKey);
    let at = (model.enter_key(&paste, kumochi_protocol::Secret::new(pasted()), now, |_| {
        true
    }))
    .expect("an attempt");
    let job = (model.receive(&key_reply(CURRENT, planned(2)), now, unexpected)).expect("a write");
    model.key_written(&job.simulate_write(now), now, |_| true);
    assert!(!model.settled(AnthropicKey), "saving");
    assert!(model.expire_key(at.deadline));
    working(&mut model);
    assert_eq!(settled(&model), [true, true, false, true], "unconfirmed");
}
