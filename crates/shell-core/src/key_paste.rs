//! One explicit paste through the brain's authority and the shell's credential writer.

use std::fmt;
use std::mem;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kumochi_protocol::Secret;
use kumochi_protocol::message::{
    ConnectionOp, ControlToShell, KeyRecoveryRead, KeyRejection, KeyRemovalFailure,
    KeyStageFailure, KeyStageId, KeyView,
};
use zeroize::Zeroizing;

use crate::platform::clipboard::{
    ClipboardRefusal, KeyClipboardRead, KeyClipboardResult, MAX_KEY_CLIPBOARD_BYTES,
    key_paste_admitted,
};
use crate::platform::credential::{PastedAnthropicKey, StageError, StagePermit, write_key_stage};
use crate::strings::Text;

const PASTE_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether this build offers the key row's Paste; see [`key_paste_admitted`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasteAdmission {
    Admitted,
    Unavailable,
}

impl Default for PasteAdmission {
    fn default() -> Self {
        if key_paste_admitted() {
            Self::Admitted
        } else {
            Self::Unavailable
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub session: u64,
    pub request: u64,
    pub deadline: Instant,
}

pub struct ClipboardAttempt {
    at: Attempt,
    live: Weak<()>,
}

impl ClipboardAttempt {
    pub fn attempt(&self) -> Attempt {
        self.at
    }

    pub fn is_current(&self) -> bool {
        self.live.strong_count() != 0
    }

    /// Runs the read captured at the paste action, off the UI thread. A stale or expired attempt
    /// never reads.
    pub fn read(
        self,
        read: Result<KeyClipboardRead, ClipboardRefusal>,
    ) -> (Attempt, KeyClipboardResult) {
        self.read_at(Instant::now(), |deadline, is_current| {
            read.and_then(|read| read.read(deadline, is_current))
        })
    }

    fn read_at(
        self,
        now: Instant,
        read: impl FnOnce(Instant, &dyn Fn() -> bool) -> KeyClipboardResult,
    ) -> (Attempt, KeyClipboardResult) {
        let at = self.at;
        if !self.is_current() || now >= at.deadline {
            return (at, Err(ClipboardRefusal::Unavailable));
        }
        (at, read(at.deadline, &|| self.is_current()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteFailure {
    Clipboard,
    TooLong,
    Rejected(KeyRejection),
    Unsaved,
    Unconfirmed,
    Offline,
    RemovalChanged,
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Reading {
        at: Attempt,
        _live: Arc<()>,
    },
    Asked(Attempt, PastedAnthropicKey),
    Writing(Attempt, KeyStageId),
    Saving(Attempt, KeyStageId),
}

impl Stage {
    fn attempt(&self) -> Option<Attempt> {
        match self {
            Self::Idle => None,
            Self::Reading { at, .. }
            | Self::Asked(at, _)
            | Self::Writing(at, _)
            | Self::Saving(at, _) => Some(*at),
        }
    }
}

pub struct KeyWriteJob {
    at: Attempt,
    plan: KeyStageId,
    permit: StagePermit,
    key: PastedAnthropicKey,
    /// Held until the write returns, so [`KeyPaste::writing`] sees the permit outlive a disconnect.
    live: Arc<()>,
}

pub struct KeyWriteResult {
    at: Attempt,
    plan: KeyStageId,
    result: Result<(), StageError>,
}

impl KeyWriteJob {
    pub fn run(self) -> KeyWriteResult {
        self.run_with(Instant::now(), write_key_stage)
    }

    /// Completes a staged write in shell tests without calling the credential store.
    #[cfg(any(test, feature = "test-support"))]
    pub fn simulate_write(self, now: Instant) -> KeyWriteResult {
        let plan = self.plan;
        self.run_with(now, |_, _| Ok(plan))
    }

    fn run_with(
        self,
        now: Instant,
        write: impl FnOnce(StagePermit, PastedAnthropicKey) -> Result<KeyStageId, StageError>,
    ) -> KeyWriteResult {
        let Self {
            at,
            plan,
            permit,
            key,
            live: _live,
        } = self;
        KeyWriteResult {
            at,
            plan,
            result: if now >= at.deadline {
                Err(StageError::Expired)
            } else {
                write(permit, key).and_then(|written| {
                    if written == plan {
                        Ok(())
                    } else {
                        Err(StageError::IdentityMismatch)
                    }
                })
            },
        }
    }
}

/// Which saved key the brain last named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedKey {
    /// Not said, as while the key is read again.
    Unknown,
    Missing,
    /// The key at this authority revision.
    At(u64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Removal {
    #[default]
    None,
    Waiting,
    Retry,
}

enum RemovalAttempt {
    Waiting { request: u64, revision: u64 },
    Retry { revision: u64 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CheckFor {
    PasteRecovery,
    Connection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemovalConfirmation {
    authority_revision: u64,
    epoch: u64,
}

#[derive(Default)]
pub struct KeyPaste {
    stage: Stage,
    request: u64,
    confirmation_epoch: u64,
    authority_revision: Option<u64>,
    view: Option<KeyView>,
    saved: bool,
    removal: Option<RemovalAttempt>,
    reconciliation: Option<(u64, CheckFor)>,
    recovery_read: bool,
    failure: Option<PasteFailure>,
    writer: Weak<()>,
}

impl fmt::Debug for KeyPaste {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyPaste")
            .field("busy", &self.saving())
            .field("view", &self.view)
            .field("removal", &self.removal())
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

impl KeyPaste {
    pub fn receive(&mut self, view: KeyView, authority_revision: Option<u64>) -> bool {
        let authority_changed = self.authority_revision != authority_revision;
        let changed = self.view != Some(view) || authority_changed;
        self.recovery_read &= !changed && view == KeyView::Checking;
        self.view = Some(view);
        self.authority_revision = authority_revision;
        if matches!(view, KeyView::Missing) {
            self.saved = false;
        } else if view == KeyView::UnsupportedPlatform {
            self.saved = authority_revision.is_some();
            self.stage = Stage::Idle;
            self.reconciliation = None;
        } else if matches!(view, KeyView::Ready | KeyView::Rejected(_)) {
            self.saved = true;
        }
        if authority_changed {
            self.confirmation_epoch = self.confirmation_epoch.wrapping_add(1);
        }
        changed
    }

    pub fn disconnected(&mut self) {
        let unknown = self.failure == Some(PasteFailure::Unconfirmed)
            || matches!(self.stage, Stage::Saving(..));
        *self = Self {
            request: self.request,
            confirmation_epoch: self.confirmation_epoch.wrapping_add(1),
            failure: unknown.then_some(PasteFailure::Unconfirmed),
            writer: mem::take(&mut self.writer),
            ..Self::default()
        };
    }

    /// A [`KeyWriteJob`] still holds its permit, so the credential store may be written.
    pub fn writing(&self) -> bool {
        self.writer.strong_count() != 0
    }

    pub fn view(&self) -> Option<KeyView> {
        self.view
    }
    pub fn saved(&self) -> bool {
        self.saved && self.failure != Some(PasteFailure::Unconfirmed)
    }
    pub fn failure(&self) -> Option<PasteFailure> {
        self.failure
    }

    pub(crate) fn unknown_save(&mut self) {
        self.failure = Some(PasteFailure::Unconfirmed);
    }

    pub(crate) fn clear_offline(&mut self) {
        if self.failure == Some(PasteFailure::Offline) {
            self.failure = None;
        }
    }

    pub fn removal(&self) -> Removal {
        match self.removal {
            None => Removal::None,
            Some(RemovalAttempt::Waiting { .. }) => Removal::Waiting,
            Some(RemovalAttempt::Retry { .. }) => Removal::Retry,
        }
    }
    pub fn saving(&self) -> bool {
        self.stage.attempt().is_some()
    }

    /// The paste in flight, whose deadline [`Self::expire`] holds.
    pub fn attempt(&self) -> Option<Attempt> {
        self.stage.attempt()
    }

    /// A matching reply always leaves its phase, even on refusal or expiry.
    pub(crate) fn pending_reply(&self) -> impl Eq + use<> {
        (
            mem::discriminant(&self.stage),
            self.removal(),
            self.reconciling(),
        )
    }

    pub fn can_paste(&self) -> bool {
        self.available()
            && self.view != Some(KeyView::UnsupportedPlatform)
            && self.failure != Some(PasteFailure::Unconfirmed)
    }

    fn available(&self) -> bool {
        self.view
            .is_some_and(|view| view != KeyView::Checking || self.recovery_read)
            && !self.saving()
            && !self.writing()
            && self.removal.is_none()
            && self.reconciliation.is_none()
    }

    /// Whether the brain says the saved key works, with none being saved, checked or removed and no
    /// save unconfirmed.
    pub(crate) fn settled(&self) -> bool {
        self.available()
            && self.view == Some(KeyView::Ready)
            && self.failure != Some(PasteFailure::Unconfirmed)
    }

    pub(crate) fn saved_key(&self) -> SavedKey {
        match (self.view, self.authority_revision) {
            (Some(KeyView::Missing), _) => SavedKey::Missing,
            (_, Some(revision)) => SavedKey::At(revision),
            (_, None) => SavedKey::Unknown,
        }
    }

    pub fn start_read(&mut self, session: u64, now: Instant) -> Option<ClipboardAttempt> {
        if !self.can_paste() {
            return None;
        }
        let at = self.open_attempt(session, now)?;
        let live = Arc::new(());
        let pending = ClipboardAttempt {
            at,
            live: Arc::downgrade(&live),
        };
        self.stage = Stage::Reading { at, _live: live };
        Some(pending)
    }

    pub(crate) fn next_request(&mut self) -> Option<u64> {
        self.request = self.request.checked_add(1)?;
        Some(self.request)
    }

    fn open_attempt(&mut self, session: u64, now: Instant) -> Option<Attempt> {
        let request = self.next_request()?;
        self.confirmation_epoch = self.confirmation_epoch.wrapping_add(1);
        self.failure = None;
        Some(Attempt {
            session,
            request,
            deadline: now + PASTE_TIMEOUT,
        })
    }

    pub fn clipboard_read(
        &mut self,
        at: Attempt,
        result: KeyClipboardResult,
        now: Instant,
        send: impl FnOnce(ConnectionOp) -> bool,
    ) -> bool {
        if !matches!(self.stage, Stage::Reading { at: reading, .. } if reading == at)
            || self.expire(at, now)
        {
            return false;
        }
        self.stage = Stage::Idle;
        match result {
            Ok(text) if !text.is_empty() => self.accept(at, Secret::new(text), send),
            Err(ClipboardRefusal::TooLong) => {
                self.failure = Some(PasteFailure::TooLong);
                false
            }
            _ => {
                self.failure = Some(PasteFailure::Clipboard);
                false
            }
        }
    }

    /// A key typed into the row's entry field: one attempt from the submit, through the same checks
    /// and plan as a paste. Returns the attempt whose deadline the caller wakes for.
    pub(crate) fn entered(
        &mut self,
        session: u64,
        text: Secret<Zeroizing<String>>,
        now: Instant,
        send: impl FnOnce(ConnectionOp) -> bool,
    ) -> Option<Attempt> {
        if text.expose().is_empty() || !self.can_paste() {
            return None;
        }
        let at = self.open_attempt(session, now)?;
        self.accept(at, text, send).then_some(at)
    }

    /// Bounds the raw text, validates it as a key and asks the brain for a plan; the key then waits
    /// in [`Stage::Asked`].
    fn accept(
        &mut self,
        at: Attempt,
        text: Secret<Zeroizing<String>>,
        send: impl FnOnce(ConnectionOp) -> bool,
    ) -> bool {
        if text.expose().len() > MAX_KEY_CLIPBOARD_BYTES {
            self.failure = Some(PasteFailure::TooLong);
            return false;
        }
        let key = match PastedAnthropicKey::new(text) {
            Ok(key) => key,
            Err(reason) => {
                self.failure = Some(PasteFailure::Rejected(reason));
                return false;
            }
        };
        if !send(ConnectionOp::BeginAnthropicKeyStage {
            request: at.request,
            len: key.len(),
        }) {
            self.failure = Some(PasteFailure::Offline);
            return false;
        }
        self.stage = Stage::Asked(at, key);
        true
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn begin(
        &mut self,
        text: Option<Zeroizing<String>>,
        session: u64,
        now: Instant,
        send: impl FnOnce(ConnectionOp) -> bool,
    ) -> Option<Attempt> {
        let at = self.start_read(session, now)?.attempt();
        self.clipboard_read(at, text.ok_or(ClipboardRefusal::Invalid), now, send)
            .then_some(at)
    }

    pub fn planned(
        &mut self,
        session: u64,
        reply: &ControlToShell,
        now: Instant,
    ) -> Option<KeyWriteJob> {
        let ControlToShell::AnthropicKeyStage { request, result } = reply else {
            return None;
        };
        let Stage::Asked(at, _) = self.stage else {
            return None;
        };
        if at.session != session || at.request != *request || self.expire(at, now) {
            return None;
        }
        let Stage::Asked(_, key) = mem::take(&mut self.stage) else {
            return None;
        };
        match *result {
            Ok(plan) => {
                self.stage = Stage::Writing(at, plan.id);
                let live = Arc::new(());
                self.writer = Arc::downgrade(&live);
                Some(KeyWriteJob {
                    at,
                    plan: plan.id,
                    permit: StagePermit::new(plan),
                    key,
                    live,
                })
            }
            Err(error) => {
                self.stage_failed(error);
                None
            }
        }
    }

    pub fn written(
        &mut self,
        result: &KeyWriteResult,
        now: Instant,
        send: impl FnOnce(ConnectionOp) -> bool,
    ) {
        let KeyWriteResult {
            at,
            plan,
            ref result,
        } = *result;
        if !matches!(self.stage, Stage::Writing(writing, expected) if writing == at && expected == plan)
            || self.expire(at, now)
        {
            return;
        }
        self.stage = Stage::Idle;
        if result.is_err() {
            self.failure = Some(PasteFailure::Unsaved);
        } else if send(ConnectionOp::AnthropicKeyStaged { plan }) {
            self.stage = Stage::Saving(at, plan);
        } else {
            self.failure = Some(PasteFailure::Offline);
        }
    }

    pub fn done(&mut self, session: u64, reply: &ControlToShell, now: Instant) {
        let ControlToShell::AnthropicKeyStageDone { plan, result } = reply else {
            return;
        };
        let Stage::Saving(at, expected) = self.stage else {
            return;
        };
        if at.session != session || expected != *plan || self.expire(at, now) {
            return;
        }
        self.stage = Stage::Idle;
        match *result {
            Ok(()) => {
                self.saved = true;
                self.view = Some(KeyView::Checking);
                self.recovery_read = false;
            }
            Err(error) => self.stage_failed(error),
        }
    }

    fn stage_failed(&mut self, error: KeyStageFailure) {
        self.failure = Some(match error {
            KeyStageFailure::Rejected(reason) => PasteFailure::Rejected(reason),
            KeyStageFailure::Unavailable
            | KeyStageFailure::InvalidLength
            | KeyStageFailure::Changed => PasteFailure::Unsaved,
        });
    }

    pub fn expire(&mut self, at: Attempt, now: Instant) -> bool {
        if now < at.deadline || self.stage.attempt() != Some(at) {
            return false;
        }
        self.failure = Some(match self.stage {
            Stage::Reading { .. } => PasteFailure::Clipboard,
            Stage::Saving(..) => PasteFailure::Unconfirmed,
            _ => PasteFailure::Unsaved,
        });
        self.stage = Stage::Idle;
        true
    }

    pub fn check_available(&self) -> bool {
        if self.view == Some(KeyView::UnsupportedPlatform) {
            return self.removal() == Removal::Retry;
        }
        if self.failure == Some(PasteFailure::Unconfirmed) {
            return self.view.is_some() && self.reconciliation.is_none();
        }
        self.removal() == Removal::Retry
            || (self.available() && self.view == Some(KeyView::Unconfirmed))
    }

    pub(crate) fn can_check_connection(&self) -> bool {
        self.removal.is_none()
            && self.reconciliation.is_none()
            && (self.check_available() || self.can_recheck_saved())
    }

    fn can_recheck_saved(&self) -> bool {
        self.available()
            && self.authority_revision.is_some()
            && matches!(self.view, Some(KeyView::Ready | KeyView::Rejected(_)))
            && self.failure != Some(PasteFailure::Unconfirmed)
    }

    pub(crate) fn reconciling(&self) -> bool {
        self.reconciliation.is_some()
    }

    pub(crate) fn check_connection(&mut self, send: impl FnOnce(ConnectionOp) -> bool) {
        if self.can_check_connection() && !self.reconcile(CheckFor::Connection, send) {
            self.failure.get_or_insert(PasteFailure::Offline);
        }
    }

    fn reconcile(&mut self, purpose: CheckFor, send: impl FnOnce(ConnectionOp) -> bool) -> bool {
        let Some(request) = self.next_request() else {
            return false;
        };
        if !send(ConnectionOp::ReconcileAnthropicKey { request }) {
            return false;
        }
        self.reconciliation = Some((request, purpose));
        true
    }

    pub fn check(&mut self, send: impl FnOnce(ConnectionOp) -> bool) {
        if !self.check_available() {
            return;
        }
        if let Some(RemovalAttempt::Retry { revision }) = self.removal {
            self.send_remove(revision, send);
            return;
        }
        if self.failure == Some(PasteFailure::Unconfirmed) {
            self.reconcile(CheckFor::PasteRecovery, send);
            return;
        }
        if send(ConnectionOp::CheckAnthropicKey) {
            self.failure = None;
            self.receive(KeyView::Checking, self.authority_revision);
        } else {
            self.failure = Some(PasteFailure::Offline);
        }
    }

    pub fn reconciled(&mut self, reply: &ControlToShell) {
        let ControlToShell::AnthropicKeyReconciled { request, read } = *reply else {
            return;
        };
        let Some((expected, purpose)) = self.reconciliation else {
            return;
        };
        if expected != request {
            return;
        }
        self.reconciliation = None;
        if purpose == CheckFor::Connection {
            self.failure = read.is_none().then_some(PasteFailure::Offline);
            return;
        }
        let Some(read) = read else {
            return;
        };
        self.failure = None;
        self.saved = false;
        match read {
            KeyRecoveryRead::Missing => {
                self.receive(KeyView::Missing, None);
            }
            KeyRecoveryRead::Present {
                revision,
                rejection,
            } => {
                self.receive(
                    rejection.map_or(KeyView::Checking, KeyView::Rejected),
                    Some(revision),
                );
                self.recovery_read = rejection.is_none();
            }
        }
    }

    pub fn removal_confirmation(&self) -> Option<RemovalConfirmation> {
        if !self.available()
            || self.failure == Some(PasteFailure::Unconfirmed)
            || self.view == Some(KeyView::Missing)
        {
            return None;
        }
        Some(RemovalConfirmation {
            authority_revision: self.authority_revision?,
            epoch: self.confirmation_epoch,
        })
    }

    pub fn remove(
        &mut self,
        confirmation: RemovalConfirmation,
        send: impl FnOnce(ConnectionOp) -> bool,
    ) {
        if self.removal_confirmation() != Some(confirmation) {
            return;
        }
        self.confirmation_epoch = self.confirmation_epoch.wrapping_add(1);
        self.send_remove(confirmation.authority_revision, send);
    }

    fn send_remove(&mut self, revision: u64, send: impl FnOnce(ConnectionOp) -> bool) {
        if let Some(request) = self.next_request()
            && send(ConnectionOp::RemoveAnthropicKey { revision, request })
        {
            self.failure = None;
            self.removal = Some(RemovalAttempt::Waiting { request, revision });
            if self.view != Some(KeyView::UnsupportedPlatform) {
                self.receive(KeyView::Checking, self.authority_revision);
            }
        } else {
            self.failure = Some(PasteFailure::Offline);
        }
    }

    pub fn removed(&mut self, reply: &ControlToShell) {
        let ControlToShell::AnthropicKeyRemoved { request, result } = *reply else {
            return;
        };
        let Some(RemovalAttempt::Waiting {
            request: expected,
            revision,
        }) = self.removal
        else {
            return;
        };
        if request != expected {
            return;
        }
        match result {
            Ok(()) => {
                self.removal = None;
                let view = if self.view == Some(KeyView::UnsupportedPlatform) {
                    KeyView::UnsupportedPlatform
                } else {
                    KeyView::Missing
                };
                self.receive(view, None);
            }
            Err(KeyRemovalFailure::Changed) => {
                self.removal = None;
                self.saved = false;
                self.failure = Some(PasteFailure::RemovalChanged);
            }
            Err(KeyRemovalFailure::Unconfirmed) => {
                self.removal = Some(RemovalAttempt::Retry { revision });
            }
        }
    }
}

impl KeyPaste {
    /// What every key row says under its title, in order.
    pub const NOTES: [Text; 3] = [
        Text::AnthropicIntro,
        Text::AnthropicDisclosure,
        Text::AnthropicBilling,
    ];

    pub fn status_text(&self) -> Text {
        match self.removal() {
            Removal::Waiting => return Text::AnthropicRemoving,
            Removal::Retry => return Text::AnthropicRemovePending,
            Removal::None => {}
        }
        if self.view == Some(KeyView::UnsupportedPlatform) {
            return Text::UnsupportedPlatform;
        }
        if self.saving() {
            return Text::AnthropicSaving;
        }
        if self.failure == Some(PasteFailure::Unconfirmed) {
            return Text::AnthropicSaveUnconfirmed;
        }
        match self.view {
            None => Text::Failed,
            Some(KeyView::Missing) => Text::AnthropicMissing,
            Some(KeyView::Checking) => Text::AnthropicChecking,
            Some(KeyView::Ready) => Text::AnthropicReady,
            Some(KeyView::Rejected(_)) => Text::AnthropicRejected,
            Some(KeyView::Unconfirmed) => Text::AnthropicUnconfirmed,
            Some(KeyView::UnsupportedPlatform) => Text::UnsupportedPlatform,
        }
    }

    /// The line saying a key is stored while its check hasn't settled and no removal runs.
    pub fn saved_line(&self) -> Option<Text> {
        (self.saved()
            && self.removal() == Removal::None
            && matches!(self.view, Some(KeyView::Checking | KeyView::Unconfirmed)))
        .then_some(Text::AnthropicSaved)
    }

    /// Why the last check, paste or removal failed, beyond [`Self::status_text`].
    pub fn notice(&self) -> Option<Text> {
        self.notice_for_build(PasteAdmission::Admitted)
    }

    pub(crate) fn notice_for_build(&self, paste: PasteAdmission) -> Option<Text> {
        match self.failure {
            Some(PasteFailure::Clipboard) => Some(Text::AnthropicClipboardInvalid),
            Some(PasteFailure::TooLong) => Some(Text::AnthropicClipboardTooLong),
            Some(PasteFailure::Unsaved) => Some(Text::AnthropicSaveFailed),
            Some(PasteFailure::Unconfirmed) => None,
            Some(PasteFailure::Offline) => Some(Text::AccountSendFailed),
            Some(PasteFailure::RemovalChanged) => Some(Text::AnthropicRemoveChanged),
            Some(PasteFailure::Rejected(reason)) => Some(rejection(reason, paste)),
            None => match self.view {
                Some(KeyView::Rejected(reason)) => Some(rejection(reason, paste)),
                _ => None,
            },
        }
    }
}

/// The reason without instructions to use the legacy Paste button.
pub fn rejection_reason(reason: KeyRejection) -> Text {
    rejection(reason, PasteAdmission::Unavailable)
}

fn rejection(reason: KeyRejection, paste: PasteAdmission) -> Text {
    use PasteAdmission::{Admitted, Unavailable};

    match (reason, paste) {
        (KeyRejection::Format, _) => Text::AnthropicFormat,
        (KeyRejection::SubscriptionToken, Admitted) => Text::AnthropicSubscriptionToken,
        (KeyRejection::SubscriptionToken, Unavailable) => Text::AnthropicSubscriptionTokenReason,
        (KeyRejection::AdminKey, Admitted) => Text::AnthropicAdminKey,
        (KeyRejection::AdminKey, Unavailable) => Text::AnthropicAdminKeyReason,
        (KeyRejection::WorkspaceRequired, Admitted) => Text::AnthropicWorkspaceRequired,
        (KeyRejection::WorkspaceRequired, Unavailable) => Text::AnthropicWorkspaceRequiredReason,
        (KeyRejection::Refused, Admitted) => Text::AnthropicRefused,
        (KeyRejection::Refused, Unavailable) => Text::AnthropicRefusedReason,
        (KeyRejection::Credit | KeyRejection::RateLimited, _) => Text::AnthropicUnconfirmed,
    }
}

#[cfg(test)]
#[path = "key_paste_tests.rs"]
mod tests;
