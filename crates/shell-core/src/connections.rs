//! The portable Settings section. The account owners still gate every operation.

use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::message::{
    AccountOp, AccountView, ClaudeCodeView, Cleanup, ConnectionOp, ControlToBrain, ControlToShell,
    ErrorKey, GitHubOp, GitHubView, KeyView, PlanState, RepoName, UserCode, UserError,
};

use crate::accounts::{Accounts, StatusLine};
use crate::claude_accounts::ClaudeAccounts;
use crate::github_connections::GitHubConnections;
use crate::key_paste::{
    Attempt, ClipboardAttempt, KeyPaste, KeyWriteJob, KeyWriteResult, Removal, RemovalConfirmation,
};
use crate::link::LinkEvent;
use crate::platform::clipboard::{KeyClipboardResult, key_paste_admitted};
use crate::sign_in_mark::{Seen, Shows, SignInMark};
use crate::strings::Text;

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
/// replaces or enables a plan sign-in, or first shows Claude Code's notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
const CLAUDE_BEFORE: [Text; 4] = [
    Text::ClaudePolicyNotice,
    Text::ClaudeBefore,
    Text::ClaudeFallback,
    Text::ClaudeDeadline,
];
const CLAUDE_DURING: [Text; 4] = [
    Text::ClaudePolicyNotice,
    Text::ClaudeDuring,
    Text::ClaudeFallback,
    Text::ClaudeDeadline,
];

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
    /// Why a failed row failed, announced with its status.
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

/// Whether this build offers the key row's Paste; see [`key_paste_admitted`].
struct PasteAdmission(bool);

impl Default for PasteAdmission {
    fn default() -> Self {
        Self(key_paste_admitted())
    }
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
    paste: PasteAdmission,
    github: GitHubConnections,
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
        self.session = current;
        self.origins = Default::default();
        self.chatgpt.disconnected();
        self.claude.disconnected();
        self.key.disconnected();
        if let Some(generation) = current {
            self.github.connected(generation);
        }
    }

    /// Enter the section and request the saved GitHub account's repositories if unlisted.
    pub fn open(&mut self, send: impl FnOnce(ControlToBrain) -> bool) {
        if !self.open {
            self.open = true;
            self.github.open_accounts_visit(self.session);
            self.list_repositories(send);
        }
    }

    /// End the visit and retire controls from the closed view.
    pub fn close(&mut self) {
        self.open = false;
        self.origins = Default::default();
        self.github.close_accounts_visit();
    }

    /// Accept ordered link events, ignoring answers from a replaced session. A paste plan's reply
    /// returns the write it admits, for the shell to run off the UI thread.
    pub fn receive(
        &mut self,
        event: &LinkEvent,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) -> Option<KeyWriteJob> {
        match event {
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
                self.seen(Provider::ClaudePlan, *generation, send);
                if self.key.receive(view.anthropic, view.anthropic_revision) {
                    self.invalidate(Provider::ClaudeKey);
                }
            }
            LinkEvent::KeyStage { generation, reply } if self.session == Some(*generation) => {
                let job = match reply {
                    ControlToShell::AnthropicKeyStage { .. } => {
                        self.key.planned(*generation, reply, now)
                    }
                    ControlToShell::AnthropicKeyRemoved { .. } => {
                        self.key.removed(reply);
                        None
                    }
                    ControlToShell::AnthropicKeyReconciled { .. } => {
                        self.key.reconciled(reply);
                        None
                    }
                    ControlToShell::AnthropicKeyStageDone { .. } => {
                        self.key.done(*generation, reply, now);
                        None
                    }
                    _ => return None,
                };
                self.invalidate(Provider::ClaudeKey);
                return job;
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

    fn list_repositories(&mut self, send: impl FnOnce(ControlToBrain) -> bool) {
        if self.github.list_on_accounts_visit(self.session) {
            self.invalidate(Provider::GitHub);
            self.github
                .send(self.session, GitHubOp::ListReposIfUnlisted, |op| {
                    send(ControlToBrain::GitHub(op))
                });
        }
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
                        if offered {
                            &KEY_NOTES
                        } else {
                            &KeyPaste::NOTES
                        },
                        self.key.saved_line(),
                        (status == Status::Failed)
                            .then(|| self.key.notice().unwrap_or_else(|| self.key.status_text())),
                    )
                }
                Provider::ClaudePlan => (
                    match self.claude.view {
                        Some(ClaudeCodeView::SigningIn) => &CLAUDE_DURING,
                        Some(ClaudeCodeView::SignedOut { .. }) if self.claude.connect_screen => {
                            &CLAUDE_BEFORE
                        }
                        _ => &[],
                    },
                    None,
                    self.claude.send_failed.then_some(Text::AccountSendFailed),
                ),
                _ => (&[], None, None),
            };
            let (heading, lines) = if provider == Provider::ChatGptPlan {
                self.account_copy(status)
            } else {
                (status.text(), Vec::new())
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

    /// The current code for display, with seconds remaining, for this open section only.
    pub fn device_code(&self, now: Instant) -> Option<(&UserCode, u64)> {
        self.open
            .then(|| self.github.code(self.session, now))
            .flatten()
    }

    /// The current code and its exact expiry, only during an open visit.
    pub fn device_challenge(&self, now: Instant) -> Option<(&UserCode, Instant)> {
        if !self.open {
            return None;
        }
        self.github.active_challenge(self.session, now)
    }

    /// Resolve a Copy click at the time of the click; never put code text in the action itself.
    pub fn copy_code(&self, action: &Action, now: Instant) -> Option<&UserCode> {
        if action.kind != ActionKind::CopyCode || !self.current(action) {
            return None;
        }
        self.device_code(now).map(|(code, _)| code)
    }

    /// The last listed repositories, or none while unlisted or disconnecting.
    pub fn repositories(&self) -> Option<&[RepoName]> {
        if self.github.disconnecting() {
            return None;
        }
        match self.github.view.as_ref() {
            Some(GitHubView::Connected { repos, .. }) => Some(repos),
            _ => None,
        }
    }

    /// Start the current Paste's one read, for the shell to capture and run off the UI thread.
    pub fn paste(&mut self, action: &Action, now: Instant) -> Option<ClipboardAttempt> {
        if action.kind != ActionKind::PasteKey || !self.current(action) || !self.pastes() {
            return None;
        }
        let read = self.key.start_read(self.session?, now)?;
        self.invalidate(Provider::ClaudeKey);
        Some(read)
    }

    /// The paste's clipboard text, or why there is none; a stale attempt's is ignored.
    pub fn key_clipboard_read(
        &mut self,
        at: Attempt,
        result: KeyClipboardResult,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        self.key
            .clipboard_read(at, result, now, |op| send(ControlToBrain::Connection(op)));
        self.invalidate(Provider::ClaudeKey);
    }

    /// The staged write returned; only the current plan's success sends Staged.
    pub fn key_written(
        &mut self,
        result: &KeyWriteResult,
        now: Instant,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        self.key
            .written(result, now, |op| send(ControlToBrain::Connection(op)));
        self.invalidate(Provider::ClaudeKey);
    }

    /// End the paste in flight at its deadline.
    pub fn expire_key(&mut self, now: Instant) -> bool {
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

    /// Dispatch the current sign-in control; true once an op is queued. The account owner's own
    /// send is the only gate. Welcome's start marks the attempt as Welcome's to cancel; any other
    /// press leaves it to the app.
    pub fn sign_in(
        &mut self,
        action: &Action,
        from: Surface,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) -> bool {
        if !matches!(
            action.provider,
            Provider::ChatGptPlan | Provider::ClaudePlan
        ) || !matches!(action.kind, ActionKind::SignIn | ActionKind::CancelSignIn)
        {
            return false;
        }
        let shown = self.shows(action.provider) == Shows::Waiting;
        if !self.activate(action, action.kind, send) {
            return false;
        }
        let mark = &mut self.welcome[action.provider.index()];
        match (from, action.kind, self.session) {
            (Surface::Welcome, ActionKind::SignIn, Some(generation)) => {
                mark.sent(generation);
                // Open again replaces a wait already shown, without a new view.
                if shown {
                    mark.view(generation, Shows::Waiting);
                }
            }
            _ => *mark = SignInMark::Settled,
        }
        true
    }

    /// Welcome was dismissed: cancel each sign-in it asked for that hasn't ended, once. Off the
    /// mark's connection the cancel is owed until the next one shows the wait.
    pub fn welcome_dismissed(&mut self, mut send: impl FnMut(ControlToBrain) -> bool) {
        for provider in [Provider::ChatGptPlan, Provider::ClaudePlan] {
            if self.welcome[provider.index()].take_on(self.session)
                && self.cancel(provider, &mut send)
            {
                self.welcome[provider.index()].cancel_sent();
            }
        }
    }

    /// Welcome left its Connect step without a dismissal: its sign-ins are the app's now.
    pub fn welcome_handed_over(&mut self) {
        self.welcome.iter_mut().for_each(SignInMark::hand_over);
    }

    fn shows(&self, provider: Provider) -> Shows {
        let waiting = match provider {
            Provider::ChatGptPlan => self.chatgpt.view == Some(AccountView::SigningIn),
            Provider::ClaudePlan => self.claude.view == Some(ClaudeCodeView::SigningIn),
            Provider::ClaudeKey | Provider::GitHub => false,
        };
        if waiting {
            Shows::Waiting
        } else {
            Shows::Other
        }
    }

    /// An accepted sign-in view: an owed cancel goes now.
    fn seen(
        &mut self,
        provider: Provider,
        generation: u64,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        let shows = self.shows(provider);
        if self.welcome[provider.index()].view(generation, shows) == Seen::SendCancel
            && self.cancel(provider, send)
        {
            self.welcome[provider.index()].cancel_sent();
        }
    }

    /// The ungated cancel: the brain may not have shown the sign-in yet.
    fn cancel(&mut self, provider: Provider, send: impl FnOnce(ControlToBrain) -> bool) -> bool {
        self.invalidate(provider);
        if provider == Provider::ChatGptPlan {
            self.chatgpt
                .cancel_sign_in(|op| send(ControlToBrain::AccountOp(op)))
        } else {
            self.claude
                .cancel_sign_in(|op| send(ControlToBrain::Connection(op)))
        }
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
                let mut queued = false;
                let record = |op| {
                    queued = send(ControlToBrain::Connection(op));
                    queued
                };
                if let Intent::RemoveKey(confirmation) = intent {
                    self.key.remove(confirmation, record);
                } else if matches!(intent, Intent::RetryKeyRemoval) {
                    self.key.check(record);
                } else {
                    self.key.check_connection(record);
                }
                queued
            }
        }
    }

    fn pastes(&self) -> bool {
        self.paste.0 && self.key.can_paste()
    }

    /// Offer Paste in a test whatever the build's gate says.
    #[cfg(any(test, feature = "test-support"))]
    pub fn admit_key_paste(&mut self) {
        self.paste.0 = true;
    }

    /// Refuse Paste in a test whatever the build's gate says.
    #[cfg(any(test, feature = "test-support"))]
    pub fn refuse_key_paste(&mut self) {
        self.paste.0 = false;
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
            (ActionKind::Check, Intent::Claude(_)) => Text::ClaudeFind,
            (ActionKind::Disconnect, _) => Text::ConnectionDisconnect,
            (ActionKind::CancelSignIn, _) => Text::AccountCancel,
            (ActionKind::SignIn, Intent::ReviewClaude) => Text::ClaudeReview,
            (ActionKind::SignIn, Intent::Claude(_)) => Text::ClaudeConnect,
            (ActionKind::SignIn, Intent::ChatGpt(AccountOp::EnablePlan)) => Text::AccountEnable,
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
            (Provider::ClaudePlan, ActionKind::SignIn)
                if matches!(self.claude.view, Some(ClaudeCodeView::SignedOut { .. })) =>
            {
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
            (Provider::ChatGptPlan, ActionKind::Check) => {
                [AccountOp::CheckSavedSignIn, AccountOp::LoadModels]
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
                    | ClaudeCodeView::SignedOut { .. },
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

#[cfg(test)]
mod tests;
