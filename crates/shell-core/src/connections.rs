//! The portable Settings section. The account owners still gate every operation.

use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::Secret;
use kumochi_protocol::message::{
    AccountOp, AccountView, ClaudeCodeView, Cleanup, ConnectionKind, ConnectionOp, ControlToBrain,
    ControlToShell, ErrorKey, GitHubOp, GitHubView, KeyView, PlanState, UserError,
};
use zeroize::Zeroizing;

use crate::accounts::{Accounts, StatusLine};
use crate::claude_accounts::ClaudeAccounts;
use crate::github_connections::GitHubConnections;
use crate::key_paste::{
    Attempt, ClipboardAttempt, KeyPaste, KeyWriteJob, KeyWriteResult, PasteAdmission, Removal,
    RemovalConfirmation, SavedKey,
};
use crate::link::LinkEvent;
use crate::platform::clipboard::KeyClipboardResult;
use crate::sign_in_mark::SignInMark;
use crate::strings::Text;
use github::GitHubAdmission;
pub use github::RepoChoices;
pub use key_entry::{Draft, EntryView, Lent, Taken, Ticket};

/// The connections supported as engines or integrations in this build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    ChatGptPlan,
    ClaudePlan,
    ClaudeKey,
    GitHub,
}

impl Provider {
    const ALL: [Self; 4] = [
        Self::ChatGptPlan,
        Self::ClaudePlan,
        Self::ClaudeKey,
        Self::GitHub,
    ];

    const fn index(self) -> usize {
        match self {
            Self::ChatGptPlan => 0,
            Self::ClaudePlan => 1,
            Self::ClaudeKey => 2,
            Self::GitHub => 3,
        }
    }

    /// The row heading.
    pub const fn title(self) -> Text {
        match self {
            Self::ChatGptPlan => Text::ConnectionChatGptPlan,
            Self::ClaudePlan => Text::ConnectionClaudePlan,
            Self::ClaudeKey => Text::AnthropicTitle,
            Self::GitHub => Text::GitHubProvider,
        }
    }
}

/// A row's top-level status, independent of the action it can take next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Empty,
    Checking,
    Connected,
    Failed,
}

impl Status {
    /// The localized status label.
    pub const fn text(self) -> Text {
        match self {
            Self::Empty => Text::ConnectionEmpty,
            Self::Checking => Text::ConnectionChecking,
            Self::Connected => Text::ConnectionConnected,
            Self::Failed => Text::ConnectionFailed,
        }
    }
}

/// What the control does. Disconnect is only dispatched after user confirmation. `SignIn` starts,
/// replaces or enables a plan sign-in, starts GitHub's Connect, or first shows Claude Code's notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionKind {
    PasteKey,
    Check,
    Disconnect,
    CopyCode,
    SignIn,
    CancelSignIn,
}

/// A control bound to the row it was displayed for, not just its provider.
#[derive(Clone, Debug)]
pub struct Action {
    provider: Provider,
    kind: ActionKind,
    label: Text,
    origin: Arc<()>,
}

impl Action {
    /// What the user can do with this control.
    pub const fn kind(&self) -> ActionKind {
        self.kind
    }

    /// The localized control label, chosen with the view it was drawn for.
    pub const fn label(&self) -> Text {
        self.label
    }
}

impl PartialEq for Action {
    fn eq(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.kind == other.kind
            && self.label == other.label
            && Arc::ptr_eq(&self.origin, &other.origin)
    }
}

impl Eq for Action {}

/// The key row's notes while it offers Paste: the replace note follows the others.
const KEY_NOTES: [Text; 4] = {
    let [intro, disclosure, billing] = KeyPaste::NOTES;
    [intro, disclosure, billing, Text::AnthropicReplaceNote]
};

/// Claude Code's notes while its Connect is reviewed, and while it signs in.
const CLAUDE_BEFORE: [Text; 4] = {
    let [before, _, fallback] = crate::platform::CLAUDE_NOTES;
    [
        Text::ClaudePolicyNotice,
        before,
        fallback,
        Text::ClaudeDeadline,
    ]
};
const CLAUDE_DURING: [Text; 4] = {
    let [_, during, fallback] = crate::platform::CLAUDE_NOTES;
    [
        Text::ClaudePolicyNotice,
        during,
        fallback,
        Text::ClaudeDeadline,
    ]
};

/// Which host pressed. Only Welcome's dismissal cancels a sign-in, and only one it asked for:
/// Settings hides whenever the browser or Claude Code's window takes the foreground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Settings,
    Welcome,
}

/// A line of a row's status copy, announced with it. Errors hold a key and numbers only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Text(Text),
    Error(UserError),
    /// Why Claude Code can't be used, in [`Strings::claude_status`]'s words.
    ///
    /// [`Strings::claude_status`]: crate::strings::Strings::claude_status
    Claude(ClaudeCodeView),
}

/// A provider's status and the controls currently available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub provider: Provider,
    pub status: Status,
    pub needs_you: bool,
    pub actions: Vec<Action>,
    /// Lines under the title, in order.
    pub notes: &'static [Text],
    /// The status as shown: the account's own heading where it has one.
    pub heading: Text,
    /// The account's status copy under the heading, announced with it.
    pub lines: Vec<Line>,
    /// That a key is stored, announced with its status.
    pub saved: Option<Text>,
    /// Why a failed row failed, or the GitHub row's missing client ID, announced with its status.
    pub notice: Option<Text>,
}

enum Intent {
    ChatGpt(AccountOp),
    Claude(ConnectionOp),
    /// Show Claude Code's notice and its Connect; nothing is sent.
    ReviewClaude,
    CheckKey,
    RetryKeyRemoval,
    RemoveKey(RemovalConfirmation),
    GitHub(GitHubOp),
}

/// The section's account projections and visit lifecycle. No network, credential or clipboard I/O.
#[derive(Default)]
pub struct Connections {
    session: Option<u64>,
    open: bool,
    origins: [Arc<()>; 4],
    chatgpt: Accounts,
    claude: ClaudeAccounts,
    key: KeyPaste,
    entry: key_entry::KeyEntry,
    paste: PasteAdmission,
    github: GitHubConnections,
    github_admitted: GitHubAdmission,
    /// A visible host shows the GitHub row, so the automatic listing may run.
    github_shown: bool,
    /// The plan sign-ins Welcome asked for, by provider index.
    welcome: [SignInMark; 2],
}

impl Connections {
    /// Apply the link lifecycle before delivering messages from a new session.
    pub fn set_session(&mut self, current: Option<u64>) {
        if self.session == current {
            return;
        }
        if self.session.is_some() {
            self.github.disconnected();
        }
        self.entry_disconnected();
        self.session = current;
        self.origins = Default::default();
        self.chatgpt.disconnected();
        self.claude.disconnected();
        self.key.disconnected();
        if let Some(generation) = current {
            self.github.connected(generation);
        }
    }

    /// Enter the section from one host. Only a Settings host shows the GitHub row, so only it
    /// starts the automatic listing of the saved account's repositories.
    pub fn open(&mut self, surface: Surface, send: impl FnOnce(ControlToBrain) -> bool) {
        self.open = true;
        self.resume_key_notice();
        if surface == Surface::Settings && !self.github_shown {
            self.github_shown = true;
            self.github.open_accounts_visit(self.session);
            self.list_repositories(send);
        }
    }

    /// End the last host's visit and retire controls from the closed view.
    pub fn close(&mut self) {
        self.retire_entry_check();
        self.open = false;
        self.origins = Default::default();
        self.github_hidden();
    }

    /// No visible host shows the GitHub row: drop the unsent listing intent. A listing
    /// already sent keeps running.
    pub fn github_hidden(&mut self) {
        self.github_shown = false;
        self.github.close_accounts_visit();
    }

    /// Accept ordered link events, ignoring answers from a replaced session. A paste plan's reply
    /// returns the write it admits, for the shell to run off the UI thread.
    pub fn receive(
        &mut self,
        event: &LinkEvent,
        now: Instant,
        mut send: impl FnMut(ControlToBrain) -> bool,
    ) -> Option<KeyWriteJob> {
        match event {
            LinkEvent::Connected(session) if self.session == Some(session.generation()) => {
                self.admit_key_entry(session);
            }
            LinkEvent::Account { generation, view } if self.session == Some(*generation) => {
                self.chatgpt
                    .receive(self.session, *generation, view.clone());
                self.invalidate(Provider::ChatGptPlan);
                self.seen(Provider::ChatGptPlan, *generation, send);
            }
            LinkEvent::Error { generation, error } if self.session == Some(*generation) => {
                // An error offering only Retry comes from a renewal or a refused start: it ends nothing.
                if matches!(
                    error.key(),
                    ErrorKey::BrowserUnavailable
                        | ErrorKey::SignInTimedOut
                        | ErrorKey::SignInFailed
                        | ErrorKey::SignInOtherAccount
                        | ErrorKey::AccountOffline
                        | ErrorKey::CredentialsUnavailable
                ) && error
                    .actions()
                    .contains(&kumochi_protocol::message::Action::SignIn)
                {
                    self.welcome[Provider::ChatGptPlan.index()].failed();
                }
                let previous = self.chatgpt.error.clone();
                self.chatgpt.error(error);
                if self.chatgpt.error != previous {
                    self.invalidate(Provider::ChatGptPlan);
                }
            }
            LinkEvent::Connections { generation, view } if self.session == Some(*generation) => {
                let claude_changed =
                    self.claude.view != Some(view.claude_code) || self.claude.pending().is_some();
                self.claude
                    .receive(self.session, *generation, view.claude_code);
                if claude_changed {
                    self.invalidate(Provider::ClaudePlan);
                }
                self.seen(Provider::ClaudePlan, *generation, &mut send);
                let previous = self.key.view();
                if self.key.receive(view.anthropic, view.anthropic_revision) {
                    self.invalidate(Provider::ClaudeKey);
                }
                self.entry_snapshot(view.anthropic_revision, previous, send);
            }
            LinkEvent::KeyStage { generation, reply } if self.session == Some(*generation) => {
                if let ControlToShell::AnthropicKeyCheck { request, outcome } = *reply {
                    self.key_reply(request, outcome, now);
                    return None;
                }
                return self.complete_key(|key| match reply {
                    ControlToShell::AnthropicKeyStage { .. } => {
                        key.planned(*generation, reply, now)
                    }
                    ControlToShell::AnthropicKeyRemoved { .. } => {
                        key.removed(reply);
                        None
                    }
                    ControlToShell::AnthropicKeyReconciled { .. } => {
                        key.reconciled(reply);
                        None
                    }
                    ControlToShell::AnthropicKeyStageDone { .. } => {
                        key.done(*generation, reply, now);
                        None
                    }
                    _ => None,
                });
            }
            LinkEvent::GitHub {
                generation,
                view,
                received_at,
            } if self.session == Some(*generation) => {
                self.github
                    .receive(self.session, *generation, view.clone(), *received_at);
                self.invalidate(Provider::GitHub);
                self.list_repositories(send);
            }
            LinkEvent::GitHubError { generation, error } if self.session == Some(*generation) => {
                self.github
                    .receive_error(self.session, *generation, error.clone());
                self.invalidate(Provider::GitHub);
            }
            _ => {}
        }
        None
    }

    /// Rows in Settings order. Closed sections have no live controls.
    pub fn rows(&self, now: Instant) -> [Row; 4] {
        Provider::ALL.map(|provider| {
            let (status, needs_you) = self.status(provider, now);
            let actions = [
                ActionKind::CancelSignIn,
                ActionKind::SignIn,
                ActionKind::PasteKey,
                ActionKind::Check,
                ActionKind::Disconnect,
                ActionKind::CopyCode,
            ]
            .into_iter()
            .filter(|_| self.open)
            .filter_map(|kind| {
                let label = match kind {
                    ActionKind::CopyCode => (provider == Provider::GitHub
                        && self.device_code(now).is_some())
                    .then_some(Text::GitHubCopyCode),
                    ActionKind::PasteKey => (provider == Provider::ClaudeKey && self.pastes())
                        .then_some(Text::AnthropicPaste),
                    _ => self
                        .intent(provider, kind)
                        .filter(|intent| self.allowed(intent))
                        .map(|intent| self.label(kind, &intent)),
                }?;
                Some(Action {
                    provider,
                    kind,
                    label,
                    origin: Arc::clone(&self.origins[provider.index()]),
                })
            })
            .collect::<Vec<_>>();
            let (notes, saved, notice): (&[Text], _, _) = match provider {
                Provider::ClaudeKey => {
                    let offered = actions
                        .iter()
                        .any(|action| action.kind == ActionKind::PasteKey);
                    (
                        if self.paste == PasteAdmission::Unavailable {
                            &[
                                Text::AnthropicPasteUnavailable,
                                Text::AnthropicSavedKeyDisclosure,
                                Text::AnthropicBilling,
                            ]
                        } else if offered {
                            &KEY_NOTES
                        } else {
                            &KeyPaste::NOTES
                        },
                        self.key.saved_line(),
                        (status == Status::Failed).then(|| {
                            self.key
                                .notice_for_build(self.paste)
                                .unwrap_or_else(|| self.key.status_text())
                        }),
                    )
                }
                Provider::GitHub => (&[], None, self.github_notice(status)),
                Provider::ClaudePlan => (
                    match self.claude.view {
                        Some(ClaudeCodeView::SigningIn) => &CLAUDE_DURING,
                        _ if self.claude.signed_out() && self.claude.connect_screen => {
                            &CLAUDE_BEFORE
                        }
                        _ => &[],
                    },
                    None,
                    self.claude.send_failed.then_some(Text::AccountSendFailed),
                ),
                Provider::ChatGptPlan => (&[], None, None),
            };
            let (heading, lines) = match provider {
                Provider::ChatGptPlan => self.account_copy(status),
                Provider::GitHub => self.github_copy(status),
                Provider::ClaudePlan => (status.text(), self.claude_reason(status)),
                Provider::ClaudeKey => (status.text(), Vec::new()),
            };
            Row {
                provider,
                status,
                needs_you,
                actions,
                notes,
                heading,
                lines,
                saved,
                notice,
            }
        })
    }

    /// Why Claude Code isn't connected, while nothing is asked of it and it isn't only signed out.
    /// A request that couldn't be sent has its own notice; what came before it is no reason. A
    /// sign-in that didn't finish is a reason where the platform says so, until Connect is
    /// reviewed again.
    fn claude_reason(&self, status: Status) -> Vec<Line> {
        let reason = self.claude.view.filter(|view| {
            matches!(status, Status::Empty | Status::Failed)
                && !self.claude.send_failed
                && match view {
                    ClaudeCodeView::SignedOut { .. } => false,
                    ClaudeCodeView::SignInUnfinished { .. } => {
                        crate::platform::CLAUDE_SAYS_UNFINISHED && !self.claude.connect_screen
                    }
                    _ => true,
                }
        });
        reason.map(Line::Claude).into_iter().collect()
    }

    /// The key row's paste, for readers outside Connections: a write in flight holds the erase.
    pub fn key_paste(&self) -> &KeyPaste {
        &self.key
    }

    /// The saved Anthropic key a check may find replaced; a check alone changes no account.
    pub fn saved_key(&self) -> SavedKey {
        self.key.saved_key()
    }

    /// Whether `kind`'s account is the one its listed models are for. While a change to it is
    /// asked for, running or unconfirmed, the lists held here may still be the account before.
    pub fn settled(&self, kind: ConnectionKind) -> bool {
        match kind {
            ConnectionKind::ChatGpt => {
                self.chatgpt.waiting.is_none()
                    && matches!(self.chatgpt.view, Some(AccountView::SignedIn { .. }))
            }
            ConnectionKind::ClaudeCode => {
                self.claude.pending().is_none()
                    && matches!(self.claude.view, Some(ClaudeCodeView::Ready { .. }))
            }
            ConnectionKind::AnthropicKey => !self.entry_saving() && self.key.settled(),
            ConnectionKind::LocalChat => true,
        }
    }

    /// The public link waits for the next account snapshot, not for sign-in to finish.
    pub fn can_manage_usage(&self) -> bool {
        self.chatgpt.waiting.is_none()
    }

    /// Whether every engine's state has arrived and none is set up, being checked or failing:
    /// nothing is connected that could answer.
    pub fn no_engine(&self, now: Instant) -> bool {
        self.chatgpt.view.is_some()
            && self.claude.view.is_some()
            && self.key.view().is_some()
            && [
                Provider::ChatGptPlan,
                Provider::ClaudePlan,
                Provider::ClaudeKey,
            ]
            .into_iter()
            .all(|provider| self.status(provider, now).0 == Status::Empty)
    }

    /// The account's own heading and copy; before its first view, and while an op waits, the
    /// row's status instead.
    fn account_copy(&self, status: Status) -> (Text, Vec<Line>) {
        let (heading, lines) = self.chatgpt.status(None);
        let texts = |texts: &[Text]| texts.iter().copied().map(Line::Text).collect::<Vec<_>>();
        let lines = lines
            .into_iter()
            .flat_map(|line| match line {
                StatusLine::Note(text) | StatusLine::SendFailed(text) => texts(&[text]),
                StatusLine::Local {
                    heading,
                    error,
                    help,
                } => texts(&[heading, error, help]),
                StatusLine::Remote { heading, note } => texts(&[heading, note]),
                StatusLine::Backlog {
                    lead,
                    followups: [retry, expiry, recovery],
                } => texts(&[lead, retry, expiry, recovery]),
                StatusLine::Error(error) => vec![Line::Error(error.clone())],
            })
            .collect();
        if self.chatgpt.view.is_none() || self.chatgpt.waiting.is_some() {
            (status.text(), lines)
        } else {
            (heading, lines)
        }
    }

    /// Whether to mark Settings even when the section isn't mounted.
    pub fn needs_you(&self, now: Instant) -> bool {
        Provider::ALL
            .into_iter()
            .any(|provider| self.status(provider, now).1)
    }

    /// Start the current Paste's one read, for the shell to capture and run off the UI thread.
    pub fn paste(&mut self, action: &Action, now: Instant) -> Option<ClipboardAttempt> {
        if !self.paste_allowed(action) {
            return None;
        }
        let read = self.key.start_read(self.session?, now)?;
        self.invalidate(Provider::ClaudeKey);
        Some(read)
    }

    /// A key typed into the row's field, under the row's current Paste: a typed key is taken exactly
    /// where a paste is. Returns the attempt whose deadline the caller wakes for.
    pub fn enter_key(
        &mut self,
        action: &Action,
        key: Secret<Zeroizing<String>>,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) -> Option<Attempt> {
        if !self.paste_allowed(action) {
            return None;
        }
        let at = self.key.entered(self.session?, key, now, |op| {
            send(ControlToBrain::Connection(op))
        });
        self.invalidate(Provider::ClaudeKey);
        at
    }

    /// The paste's clipboard text, or why there is none; a stale attempt's is ignored.
    pub fn key_clipboard_read(
        &mut self,
        at: Attempt,
        result: KeyClipboardResult,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        self.complete_key(|key| {
            key.clipboard_read(at, result, now, |op| send(ControlToBrain::Connection(op)));
        });
    }

    /// The staged write returned; only the current plan's success sends Staged.
    pub fn key_written(
        &mut self,
        result: &KeyWriteResult,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        self.complete_key(|key| {
            key.written(result, now, |op| send(ControlToBrain::Connection(op)));
        });
    }

    fn complete_key<T>(&mut self, complete: impl FnOnce(&mut KeyPaste) -> T) -> T {
        let pending = self.key.pending_reply();
        let result = complete(&mut self.key);
        if self.key.pending_reply() != pending {
            self.entry_recovered();
            self.invalidate(Provider::ClaudeKey);
        }
        result
    }

    /// End the paste in flight at its deadline.
    pub fn expire_key(&mut self, now: Instant) -> bool {
        if self.expire_entry(now) {
            return true;
        }
        if !self
            .key
            .attempt()
            .is_some_and(|at| self.key.expire(at, now))
        {
            return false;
        }
        self.invalidate(Provider::ClaudeKey);
        true
    }

    /// Dispatch the current Check. A refused send consumes the control too.
    pub fn check(&mut self, action: &Action, send: impl FnOnce(ControlToBrain) -> bool) -> bool {
        self.activate(action, ActionKind::Check, send)
    }

    /// Dispatch the current Disconnect only after the user confirms it.
    pub fn disconnect_confirmed(
        &mut self,
        action: &Action,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) -> bool {
        self.activate(action, ActionKind::Disconnect, send)
    }

    fn activate(
        &mut self,
        action: &Action,
        kind: ActionKind,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) -> bool {
        if action.kind != kind || !self.current(action) {
            return false;
        }
        let Some(intent) = self.intent(action.provider, action.kind) else {
            return false;
        };
        self.invalidate(action.provider);
        match intent {
            Intent::ChatGpt(op) => self
                .chatgpt
                .send(op, |op| send(ControlToBrain::AccountOp(op))),
            Intent::Claude(op) => self
                .claude
                .send(op, |op| send(ControlToBrain::Connection(op))),
            Intent::GitHub(op) => self
                .github
                .send(self.session, op, |op| send(ControlToBrain::GitHub(op))),
            Intent::ReviewClaude => {
                self.claude.open_connect();
                false
            }
            Intent::CheckKey | Intent::RetryKeyRemoval | Intent::RemoveKey(_) => {
                self.retire_key();
                let mut queued = false;
                let record = |op| {
                    queued = send(ControlToBrain::Connection(op));
                    queued
                };
                if let Intent::RemoveKey(confirmation) = intent {
                    self.key.remove(confirmation, record);
                } else if matches!(intent, Intent::RetryKeyRemoval)
                    || self.entry.enabled && self.key.check_available()
                {
                    self.key.check(record);
                } else if self.entry.enabled {
                    if let SavedKey::At(revision) = self.saved_key()
                        && record(ConnectionOp::CheckAnthropicKey)
                    {
                        self.key.clear_offline();
                        self.key.receive(KeyView::Checking, Some(revision));
                    } else {
                        self.entry.check_offline = true;
                    }
                } else {
                    self.key.check_connection(record);
                }
                queued
            }
        }
    }

    fn pastes(&self) -> bool {
        self.paste == PasteAdmission::Admitted && !self.entry_saving() && self.key.can_paste()
    }

    /// The row's current Paste, the one authority for both a paste and a typed key.
    fn paste_allowed(&self, action: &Action) -> bool {
        action.kind == ActionKind::PasteKey && self.current(action) && self.pastes()
    }

    /// Offer Paste in a test whatever the build's gate says.
    #[cfg(any(test, feature = "test-support"))]
    pub fn admit_key_paste(&mut self) {
        self.paste = PasteAdmission::Admitted;
    }

    /// Refuse Paste in a test whatever the build's gate says.
    #[cfg(any(test, feature = "test-support"))]
    pub fn refuse_key_paste(&mut self) {
        self.paste = PasteAdmission::Unavailable;
    }

    fn current(&self, action: &Action) -> bool {
        self.open && Arc::ptr_eq(&action.origin, &self.origins[action.provider.index()])
    }

    fn invalidate(&mut self, provider: Provider) {
        self.origins[provider.index()] = Arc::default();
    }

    /// Whether the owner would take the intent now; sign-in intents are chosen from the view
    /// alone, so the owner's send stays their one gate at press time.
    fn allowed(&self, intent: &Intent) -> bool {
        match *intent {
            Intent::ChatGpt(op) => self.chatgpt.allows(op),
            Intent::Claude(op) => self.claude.allows(op),
            Intent::ReviewClaude => self.claude.allows(ConnectionOp::FindClaudeCode),
            _ => true,
        }
    }

    /// A control's label, for the view its intent was chosen from.
    fn label(&self, kind: ActionKind, intent: &Intent) -> Text {
        match (kind, intent) {
            (ActionKind::Check, Intent::CheckKey) if self.entry_retry() => Text::AnthropicCheck,
            (ActionKind::Check, Intent::Claude(_)) => Text::ClaudeFind,
            (ActionKind::Check, Intent::GitHub(_)) => {
                if matches!(self.github.view, Some(GitHubView::NotVerified { .. })) {
                    Text::GitHubCheckAgain
                } else {
                    Text::GitHubRefresh
                }
            }
            (ActionKind::Check, Intent::ChatGpt(AccountOp::CheckSavedSignIn)) => {
                Text::AccountCheckAgain
            }
            (ActionKind::Check, Intent::ChatGpt(AccountOp::LoadModels)) => Text::AccountLoadModels,
            (ActionKind::Check, Intent::ChatGpt(AccountOp::Retry))
                if matches!(self.chatgpt.view, Some(AccountView::Busy)) =>
            {
                Text::AccountTryAgain
            }
            (ActionKind::Check | ActionKind::Disconnect, Intent::ChatGpt(AccountOp::Retry)) => {
                Text::Retry
            }
            (ActionKind::Disconnect, Intent::ChatGpt(AccountOp::ForgetSavedSignIn(_))) => {
                Text::AccountForget
            }
            (ActionKind::Disconnect, _) => Text::ConnectionDisconnect,
            (ActionKind::CancelSignIn, _) => Text::AccountCancel,
            (ActionKind::SignIn, Intent::ReviewClaude) => Text::ClaudeReview,
            (ActionKind::SignIn, Intent::Claude(_)) => Text::ClaudeConnect,
            (ActionKind::SignIn, Intent::ChatGpt(AccountOp::EnablePlan)) => Text::AccountEnable,
            (ActionKind::SignIn, Intent::GitHub(_)) => {
                if matches!(self.github.view, Some(GitHubView::NeedsSignIn { .. })) {
                    Text::GitHubSignInAgain
                } else {
                    Text::GitHubConnect
                }
            }
            (ActionKind::SignIn, _) => match self.chatgpt.view {
                Some(AccountView::SigningIn) => Text::AccountOpenAgain,
                Some(AccountView::SignedIn { .. }) => Text::AccountSignInAgain,
                _ => Text::AccountContinue,
            },
            // Check is the only other kind with an intent.
            _ => Text::ConnectionCheck,
        }
    }

    fn intent(&self, provider: Provider, kind: ActionKind) -> Option<Intent> {
        let intent = match (provider, kind) {
            (Provider::ChatGptPlan, ActionKind::SignIn) => {
                Intent::ChatGpt(match self.chatgpt.view {
                    Some(AccountView::SignedIn {
                        plan: PlanState::Declined,
                        recovery: None,
                        ..
                    }) if !self.chatgpt.sign_in_again() => AccountOp::EnablePlan,
                    Some(_) => AccountOp::SignIn,
                    None => return None,
                })
            }
            (Provider::ChatGptPlan, ActionKind::CancelSignIn) => {
                Intent::ChatGpt(AccountOp::CancelSignIn)
            }
            (Provider::ClaudePlan, ActionKind::SignIn) if self.claude.connect_screen => {
                Intent::Claude(ConnectionOp::ConnectClaudeCode)
            }
            (Provider::ClaudePlan, ActionKind::SignIn) if self.claude.signed_out() => {
                Intent::ReviewClaude
            }
            (Provider::ClaudePlan, ActionKind::CancelSignIn) => {
                Intent::Claude(ConnectionOp::CancelClaudeSignIn)
            }
            (Provider::ClaudePlan, ActionKind::Check)
                if self.claude.view != Some(ClaudeCodeView::CleanupPending) =>
            {
                Intent::Claude(ConnectionOp::FindClaudeCode)
            }
            // An unfinished sign-out's Retry finishes it, so Disconnect asks first.
            (Provider::ChatGptPlan, ActionKind::Check)
                if !matches!(self.chatgpt.view, Some(AccountView::SigningOut { .. })) =>
            {
                [
                    AccountOp::CheckSavedSignIn,
                    AccountOp::LoadModels,
                    AccountOp::Retry,
                ]
                .into_iter()
                .find(|op| self.chatgpt.allows(*op))
                .map(Intent::ChatGpt)?
            }
            (Provider::ChatGptPlan, ActionKind::Disconnect) => {
                let op = match self.chatgpt.view {
                    Some(AccountView::SavedSignInUnavailable {
                        forget: Some(revision),
                        ..
                    }) => AccountOp::ForgetSavedSignIn(revision),
                    Some(AccountView::SigningOut { .. }) => AccountOp::Retry,
                    _ => AccountOp::SignOut,
                };
                self.chatgpt.allows(op).then_some(Intent::ChatGpt(op))?
            }
            (Provider::ClaudePlan, ActionKind::Disconnect) => {
                let op = if self.claude.view == Some(ClaudeCodeView::CleanupPending) {
                    ConnectionOp::FindClaudeCode
                } else {
                    ConnectionOp::DisconnectClaudeCode
                };
                self.claude.allows(op).then_some(Intent::Claude(op))?
            }
            (Provider::ClaudeKey, _) if self.entry_saving() => return None,
            (Provider::ClaudeKey, ActionKind::Check) if self.key.can_check_connection() => {
                Intent::CheckKey
            }
            (Provider::ClaudeKey, ActionKind::Disconnect) => {
                if self.key.removal() == Removal::Retry {
                    Intent::RetryKeyRemoval
                } else {
                    Intent::RemoveKey(self.key.removal_confirmation()?)
                }
            }
            (Provider::GitHub, ActionKind::SignIn) if self.github_admitted.0 => {
                Intent::GitHub(GitHubOp::Connect)
            }
            (Provider::GitHub, ActionKind::CancelSignIn) => Intent::GitHub(GitHubOp::CancelConnect),
            (Provider::GitHub, ActionKind::Check) => Intent::GitHub(GitHubOp::RefreshRepos),
            (Provider::GitHub, ActionKind::Disconnect) => {
                let op = if matches!(self.github.view, Some(GitHubView::SignedOut { .. })) {
                    GitHubOp::RetryCleanup
                } else {
                    GitHubOp::SignOut
                };
                Intent::GitHub(op)
            }
            _ => return None,
        };
        if let Intent::GitHub(op) = &intent
            && !self.github.allows(self.session, op)
        {
            return None;
        }
        Some(intent)
    }

    fn status(&self, provider: Provider, now: Instant) -> (Status, bool) {
        use Status::{Checking, Connected, Empty, Failed};
        let status = match provider {
            Provider::ChatGptPlan if self.chatgpt.waiting.is_some() => Checking,
            Provider::ChatGptPlan if self.chatgpt.error.is_some() || self.chatgpt.send_failed => {
                Failed
            }
            Provider::ChatGptPlan => match self.chatgpt.view {
                None
                | Some(AccountView::SignedOut {
                    revocation_unconfirmed: false,
                }) => Empty,
                Some(
                    AccountView::SigningIn
                    | AccountView::SigningOut {
                        cleanup: Cleanup::Running,
                        ..
                    }
                    | AccountView::SavedSignInUnavailable { checking: true, .. },
                ) => Checking,
                Some(AccountView::SignedIn {
                    plan: PlanState::Enabled,
                    recovery: None,
                    ..
                }) => Connected,
                Some(_) => Failed,
            },
            Provider::ClaudePlan if self.claude.pending().is_some() => Checking,
            Provider::ClaudePlan if self.claude.send_failed => Failed,
            Provider::ClaudePlan => match self.claude.view {
                None
                | Some(
                    ClaudeCodeView::NotFound
                    | ClaudeCodeView::TurnedOff
                    | ClaudeCodeView::SignedOut { .. }
                    | ClaudeCodeView::SignInUnfinished { .. },
                ) => Empty,
                Some(
                    ClaudeCodeView::Finding
                    | ClaudeCodeView::SigningIn
                    | ClaudeCodeView::Disconnecting,
                ) => Checking,
                Some(ClaudeCodeView::Ready { .. }) => Connected,
                Some(_) => Failed,
            },
            Provider::ClaudeKey
                if self.key.removal() == Removal::Waiting
                    || self.key.saving()
                    || self.key.reconciling() =>
            {
                Checking
            }
            Provider::ClaudeKey
                if self.key.removal() == Removal::Retry || self.key.failure().is_some() =>
            {
                Failed
            }
            Provider::ClaudeKey => match self.key.view() {
                None | Some(KeyView::Missing) => Empty,
                Some(KeyView::Checking) => Checking,
                Some(KeyView::Ready) => Connected,
                Some(KeyView::UnsupportedPlatform) if !self.key.saved() => Empty,
                Some(_) => Failed,
            },
            Provider::GitHub if self.github.disconnecting() => Checking,
            Provider::GitHub if self.github.error.is_some() || self.github.send_failed => Failed,
            Provider::GitHub if self.github.pending().is_some() => Checking,
            Provider::GitHub => match self.github.view {
                None | Some(GitHubView::SignedOut { cleanup: None }) => Empty,
                Some(GitHubView::AwaitingUser { .. }) => {
                    return (
                        if self.github.code(self.session, now).is_some() {
                            Checking
                        } else {
                            Failed
                        },
                        true,
                    );
                }
                Some(
                    GitHubView::Requesting
                    | GitHubView::ConnectedUnlisted { listing: true, .. }
                    | GitHubView::SignedOut {
                        cleanup: Some(Cleanup::Running),
                    },
                ) => Checking,
                Some(GitHubView::Connected { .. } | GitHubView::ConnectedUnlisted { .. }) => {
                    Connected
                }
                Some(_) => Failed,
            },
        };
        (status, status == Failed)
    }
}

mod github;
mod key_entry;
mod sign_in;
#[cfg(test)]
mod tests;
