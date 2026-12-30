//! Anthropic connection work shares the account worker without entering its token state machine.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use kumochi_protocol::Secret;
use kumochi_protocol::message::{
    ClaudeCodeView, ConnectionKind, ConnectionOp, ConnectionsView, ControlToShell, FallbackReason,
    KeyRecoveryRead, KeyRejection, KeyRemovalFailure, KeyStageFailure, KeyStageId, KeyStagePlan,
    KeyView, RunId,
};
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant};

use crate::config::tuning::ModelTuning;
use crate::connections::anthropic::{
    KeyError, KeyOp, KeyResult,
    fence::Fence,
    key::AnthropicKey,
    models::{BUILT_INS, CatalogModel, CheckError},
    route::{Transport, Verified},
};
use crate::connections::model::{budget::Budget, error::RejectionOrigin};
use crate::context::ConnectionTag;
use crate::coordinator::{Availability, Input, Ready, RefusedKey, SendKey, model_unavailable};
use crate::engines::anthropic::live::Live;
use crate::engines::{Engine, RunRequest};

use super::account::{Accounts, Event, Work};
use super::{Brain, Full, Link};

mod question;
pub(super) mod replacement;
use replacement::{Attempt, KeyEntryMode, Outcome};

const KEY_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) enum ConnectionEvent {
    Op(ConnectionOp),
    StagePlan {
        epoch: u64,
        request: u64,
        result: Result<(u64, KeyStagePlan), KeyStageFailure>,
    },
    StageDone {
        epoch: u64,
        generation: u64,
        plan: KeyStageId,
        result: Result<(u64, Secret<AnthropicKey>), KeyStageFailure>,
    },
    Loaded {
        generation: u64,
        result: KeyResult,
    },
    LoadExpired(u64),
    Checked {
        generation: u64,
        result: Result<Vec<CatalogModel>, CheckError>,
    },
    /// A Messages post on the authority tagged `tag` got a 401; its fence is already closed.
    Refused {
        tag: ConnectionTag,
        attempt: Option<(SendKey, RejectionOrigin)>,
    },
}

pub(super) enum StageWork {
    Begin {
        epoch: u64,
        request: u64,
        len: u16,
    },
    Adopt {
        epoch: u64,
        generation: u64,
        plan: KeyStageId,
    },
}

impl fmt::Debug for StageWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Begin { .. } => "StageWork::Begin",
            Self::Adopt { .. } => "StageWork::Adopt",
        })
    }
}

fn stage_error(error: &KeyError) -> KeyStageFailure {
    match error {
        KeyError::Rejected(reason) => KeyStageFailure::Rejected(*reason),
        KeyError::Changed => KeyStageFailure::Changed,
        KeyError::Vault(_) => KeyStageFailure::Unavailable,
    }
}

impl StageWork {
    pub(super) fn run<S: crate::platform::credential::CredentialStore>(
        self,
        worker: &mut crate::connections::account::Worker<S>,
    ) -> ConnectionEvent {
        match self {
            Self::Begin {
                epoch,
                request,
                len,
            } => ConnectionEvent::StagePlan {
                epoch,
                request,
                result: worker
                    .begin_key_paste(usize::from(len))
                    .map(|plan| {
                        (
                            plan.base,
                            KeyStagePlan {
                                id: plan.generation.stage_id(),
                                len: u16::try_from(plan.bytes).expect("a paste length fits u16"),
                            },
                        )
                    })
                    .map_err(|error| {
                        if matches!(
                            error,
                            KeyError::Vault(crate::connections::error::VaultError::Bounds)
                        ) {
                            KeyStageFailure::InvalidLength
                        } else {
                            stage_error(&error)
                        }
                    }),
            },
            Self::Adopt {
                epoch,
                generation,
                plan,
            } => ConnectionEvent::StageDone {
                epoch,
                generation,
                plan,
                result: worker
                    .adopt_key_paste(crate::connections::authority::Generation::from_stage_id(
                        plan,
                    ))
                    .map_err(|error| match error {
                        crate::connections::vault::staging::PasteError::Changed => {
                            KeyStageFailure::Changed
                        }
                        crate::connections::vault::staging::PasteError::Key(error) => {
                            stage_error(&error)
                        }
                    }),
            },
        }
    }
}

impl fmt::Debug for ConnectionEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ConnectionEvent")
    }
}

pub(super) struct Connections {
    /// Boxed: inline, it pushes the brain's futures past clippy's `large_futures` bound.
    pub(super) replacement: Box<replacement::Replacement>,
    generation: u64,
    key: Option<Secret<AnthropicKey>>,
    transport: Option<Transport>,
    verified: Option<Arc<Verified>>,
    checking: Option<Fence>,
    adopting: Option<(u64, Option<u64>)>,
    recovering: Option<u64>,
    #[cfg(test)]
    before_key_mutation: Option<Box<dyn Fn() + Send + Sync>>,
    view: ConnectionsView,
    models: Vec<CatalogModel>,
    reviewed: BTreeSet<String>,
    /// The current key's last Check verified it, so `models`' picture facts are current. Every
    /// inconclusive path clears it; only a verifying Check of the current generation sets it.
    // shortcut: after an inconclusive Check, pictures are omitted, with a truthful notice, until
    // the next conclusive Check.
    fresh: bool,
    unsent: bool,
    /// The tag of the authority a refusal just retired, for the coordinator to hear first.
    refused: Option<RefusedKey>,
    /// Why the newest key work left no models, when that's known. `Unconfirmed` alone doesn't say:
    /// it's also a key that changed or was never sent.
    unlisted: Option<FallbackReason>,
    read: Option<JoinHandle<()>>,
    loading: bool,
    load_by: Option<Instant>,
    /// A Remove is admitted but hasn't committed (design §5): every key op retries it.
    // shortcut: the pending fence is process-local, so a restart before the removal commits can
    // reload the key; a durable pending intent is needed only if removal must survive that exit.
    removing: Option<u64>,
    remove_request: Option<(u64, u64)>,
    check_request: Option<(u64, u64)>,
    stage_link: Option<u64>,
    stage_request: Option<u64>,
    stage_admission: Option<KeyStageId>,
}

impl Default for Connections {
    fn default() -> Self {
        Self {
            replacement: Box::default(),
            generation: 0,
            key: None,
            transport: None,
            verified: None,
            checking: None,
            adopting: None,
            recovering: None,
            #[cfg(test)]
            before_key_mutation: None,
            view: ConnectionsView {
                anthropic: KeyView::Missing,
                anthropic_revision: None,
                claude_code: ClaudeCodeView::NotFound,
            },
            models: Vec::new(),
            reviewed: BTreeSet::new(),
            fresh: false,
            unsent: false,
            refused: None,
            unlisted: None,
            read: None,
            loading: false,
            load_by: None,
            removing: None,
            remove_request: None,
            check_request: None,
            stage_link: None,
            stage_request: None,
            stage_admission: None,
        }
    }
}

impl fmt::Debug for Connections {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connections")
            .field("generation", &self.generation)
            .field("view", &self.view)
            .field("models", &self.models.len())
            .finish_non_exhaustive()
    }
}

impl Connections {
    #[cfg(test)]
    pub(super) fn use_test_transport(&mut self, transport: Transport) {
        self.transport = Some(transport);
    }

    /// Off Windows a native route would read the host's trust store; tests get an offline one.
    #[cfg(all(test, not(windows)))]
    pub(super) fn use_offline_route(&mut self) {
        self.use_test_transport(Transport::offline(
            crate::connections::anthropic::tls::Scripted(Arc::default()),
            0,
            0,
        ));
    }

    pub(super) fn configure_transport(&mut self, model: ModelTuning, messages_budget: Budget) {
        #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
        if super::credit_fixture::active() {
            return;
        }
        if self.transport.is_none() {
            self.transport = Transport::native(model, messages_budget);
        }
    }

    pub(super) fn review(&mut self, ids: Vec<String>) -> bool {
        let reviewed = ids.into_iter().collect();
        if self.reviewed == reviewed {
            return false;
        }
        self.reviewed = reviewed;
        let changed = self.granted();
        self.unsent |= changed;
        changed
    }

    fn offered(&self) -> impl Iterator<Item = &CatalogModel> {
        self.models.iter().filter(|model| {
            let id = model.info.slug.as_str();
            if self.reviewed.is_empty() {
                BUILT_INS.contains(&id)
            } else {
                self.reviewed.contains(id)
            }
        })
    }

    fn route_input(&self) -> Option<Input> {
        self.transport.as_ref()?;
        let availability = self.verified.as_ref().map_or_else(
            || Availability::Unavailable(model_unavailable()),
            |verified| {
                Availability::Ready(Ready {
                    connection: verified.tag,
                    models: self.offered().map(|model| model.info.clone()).collect(),
                    #[cfg(any(test, debug_assertions, feature = "gate-fixture"))]
                    trusted_draw: false,
                    // An unconfirmed recheck keeps the catalog for text, and can't say which
                    // models take pictures.
                    images: (self.fresh && verified.fence.open()).then(|| {
                        self.offered()
                            .filter(|model| model.capabilities.images)
                            .map(|model| model.info.slug.clone())
                            .collect()
                    }),
                })
            },
        );
        Some(Input::Engines(ConnectionKind::AnthropicKey, availability))
    }

    /// Why no model of a saved key is listed, when that's known.
    fn unread(&self) -> Option<FallbackReason> {
        self.unlisted.filter(|_| self.verified.is_none())
    }

    /// What the saved key's catalog read says of it.
    fn checked(&mut self, result: Result<Vec<CatalogModel>, CheckError>) {
        match result {
            Ok(models) => {
                if self.verify() {
                    self.models = models;
                    self.fresh = true;
                    self.view.anthropic = KeyView::Ready;
                } else {
                    self.view.anthropic = KeyView::Unconfirmed;
                }
            }
            Err(CheckError::Rejected(reason)) => {
                if self.transport.is_some() {
                    self.refuse(None);
                    self.key = None;
                }
                self.view.anthropic = KeyView::Rejected(reason);
                self.unlisted = Some(match reason {
                    KeyRejection::Refused => FallbackReason::KeyRefused,
                    KeyRejection::Credit => FallbackReason::OutOfCredit,
                    KeyRejection::RateLimited => FallbackReason::Unavailable,
                    KeyRejection::Format
                    | KeyRejection::SubscriptionToken
                    | KeyRejection::AdminKey
                    | KeyRejection::WorkspaceRequired => FallbackReason::SignedOut,
                });
            }
            Err(CheckError::Unconfirmed) => {
                if self.transport.is_some() {
                    self.key = None;
                }
                self.unavailable();
            }
        }
    }

    fn unavailable(&mut self) {
        self.view.anthropic = KeyView::Unconfirmed;
        self.unlisted = Some(FallbackReason::Unavailable);
    }

    /// A refusal retires the key, and the account hears which connection it was.
    fn refuse(&mut self, attempt: Option<(SendKey, RejectionOrigin)>) {
        self.refused = self
            .verified
            .as_ref()
            .map(|verified| RefusedKey(verified.tag, attempt));
        self.retire();
        self.models.clear();
    }

    fn retire(&mut self) {
        self.fresh = false;
        if let Some(verified) = self.verified.take() {
            verified.fence.revoke();
        }
        self.cancel();
    }

    fn verify(&mut self) -> bool {
        if self.transport.is_none() {
            return false;
        }
        let key = self.key.take();
        if let Some(verified) = &self.verified {
            // A post already found it refused; the account hears that next and retires it.
            return verified.fence.open();
        }
        let (Some(revision), Some(key)) = (self.view.anthropic_revision, key) else {
            return false;
        };
        self.verified = Verified::new(revision, key).map(Arc::new);
        self.verified.is_some()
    }

    /// A pasted key's plan is being made or waits for the shell's write, so its names may still
    /// be written.
    pub(super) fn pasting(&self) -> bool {
        self.stage_request.is_some() || self.stage_admission.is_some()
    }

    pub(super) fn stage_session(&mut self, epoch: Option<u64>) {
        self.replacement.session(epoch);
        self.stage_link = epoch;
        self.stage_request = None;
        self.stage_admission = None;
        self.check_request = None;
    }
    pub(super) fn cancel(&mut self) {
        if let Some(checking) = self.checking.take() {
            checking.revoke();
        }
        if let Some(read) = self.read.take() {
            read.abort();
        }
    }

    pub(super) fn close(&mut self) {
        self.replacement.session(None);
        if self.transport.is_some() {
            self.retire();
            self.advance();
            self.loading = false;
        } else {
            self.cancel();
        }
    }

    /// The key's half of the view; the runtime puts it together with Claude Code's.
    pub(super) fn anthropic(&self) -> KeyView {
        self.view.anthropic
    }

    fn frame(&self) -> ControlToShell {
        ControlToShell::Connections(ConnectionsView {
            anthropic: self.anthropic(),
            ..self.view
        })
    }

    pub(super) fn anthropic_revision(&self) -> Option<u64> {
        self.view.anthropic_revision
    }

    pub(super) fn connected(&mut self) -> ControlToShell {
        self.unsent |= self.granted();
        self.frame()
    }

    /// Whether [`Self::models_unsent`] has one to give.
    pub(super) fn models_owed(&self) -> bool {
        self.unsent
    }

    /// The key's catalog, if the shell hasn't heard it.
    pub(super) fn models_unsent(&mut self) -> Option<Vec<kumochi_protocol::message::ModelInfo>> {
        // A 401 closes the fence before the account hears it, so withhold the models here too.
        let granted = self.granted();
        std::mem::take(&mut self.unsent).then(|| {
            self.offered()
                .filter(|_| granted)
                .map(|model| model.info.clone())
                .collect()
        })
    }

    #[cfg(test)]
    pub(in crate::runtime) fn tag(&self) -> Option<ConnectionTag> {
        self.verified.as_ref().map(|verified| verified.tag)
    }

    fn granted(&self) -> bool {
        self.verified
            .as_ref()
            .is_some_and(|verified| verified.fence.open())
    }

    pub(super) fn take_refused(&mut self) -> Option<RefusedKey> {
        self.refused.take()
    }

    fn advance(&mut self) -> u64 {
        self.replacement.supersede();
        self.cancel();
        self.load_by = None;
        self.generation = self
            .generation
            .checked_add(1)
            .expect("key generation cannot exhaust u64 in one process");
        self.key = None;
        self.unlisted = None;
        self.adopting = None;
        self.recovering = None;
        if self.verified.is_none() {
            self.unsent |= !self.models.is_empty() || self.view.anthropic == KeyView::Ready;
            self.models.clear();
        }
        self.generation
    }

    pub(super) fn key_waiting(&self) -> bool {
        self.load_by.is_some() || self.replacement.waiting()
    }

    pub(super) async fn next_key(&mut self, stopped: impl Future<Output = ()>) -> Event {
        let Some(by) = self.load_by else {
            return Event::Replacement(self.next_replacement(stopped).await);
        };
        tokio::select! {
            () = tokio::time::sleep_until(by) => Event::Connection(ConnectionEvent::LoadExpired(self.generation)),
            receipt = self.next_replacement(stopped), if self.replacement.waiting() => Event::Replacement(receipt),
        }
    }

    fn load_failed(&mut self) {
        self.loading = false;
        self.load_by = None;
        self.fresh = false;
        self.view.anthropic_revision = self.verified.as_ref().map(|key| key.revision);
        self.unavailable();
    }
}

impl Drop for Connections {
    fn drop(&mut self) {
        self.replacement.interrupt();
        self.retire();
    }
}

impl Accounts {
    fn send_key_work(&self, work: Work) -> bool {
        let Some(jobs) = &self.jobs else {
            return false;
        };
        #[cfg(test)]
        if matches!(
            work,
            Work::Stage(StageWork::Adopt { .. })
                | Work::Key {
                    op: KeyOp::Remove(_),
                    ..
                }
        ) && let Some(observe) = &self.connections.before_key_mutation
        {
            observe();
        }
        jobs.send(work).is_ok()
    }

    pub(super) fn stage_op(&mut self, epoch: u64, op: ConnectionOp) -> Vec<ControlToShell> {
        let work = match op {
            ConnectionOp::BeginAnthropicKeyStage { request, len } => {
                if self.connections.removing.is_some()
                    || self.connections.check_request.is_some()
                    || self.connections.stage_link != Some(epoch)
                {
                    return vec![ControlToShell::AnthropicKeyStage {
                        request,
                        result: Err(KeyStageFailure::Unavailable),
                    }];
                }
                self.connections.stage_admission = None;
                self.connections.stage_request = Some(request);
                StageWork::Begin {
                    epoch,
                    request,
                    len,
                }
            }
            ConnectionOp::AnthropicKeyStaged { plan } => {
                if self.connections.removing.is_some()
                    || self.connections.adopting.is_some()
                    || self.connections.check_request.is_some()
                    || self.connections.stage_link != Some(epoch)
                    || self.connections.stage_admission != Some(plan)
                {
                    return vec![ControlToShell::AnthropicKeyStageDone {
                        plan,
                        result: Err(KeyStageFailure::Changed),
                    }];
                }
                self.connections.stage_admission = None;
                if self.connections.transport.is_some() {
                    let base = self
                        .connections
                        .verified
                        .as_ref()
                        .map(|key| key.revision)
                        .or(self.connections.view.anthropic_revision);
                    self.connections.retire();
                    let generation = self.connections.advance();
                    self.connections.adopting = Some((generation, base));
                    self.connections.view.anthropic = KeyView::Checking;
                }
                StageWork::Adopt {
                    epoch,
                    generation: self.connections.generation,
                    plan,
                }
            }
            _ => return Vec::new(),
        };
        if !self.send_key_work(Work::Stage(work)) {
            return match op {
                ConnectionOp::BeginAnthropicKeyStage { request, .. } => {
                    vec![ControlToShell::AnthropicKeyStage {
                        request,
                        result: Err(KeyStageFailure::Unavailable),
                    }]
                }
                ConnectionOp::AnthropicKeyStaged { plan } => {
                    let mut frames = Vec::new();
                    if self.connections.adopting.take().is_some() {
                        self.connections.unavailable();
                        frames.push(self.connections.frame());
                    }
                    frames.push(ControlToShell::AnthropicKeyStageDone {
                        plan,
                        result: Err(KeyStageFailure::Unavailable),
                    });
                    frames
                }
                _ => Vec::new(),
            };
        }
        Vec::new()
    }
    pub(super) fn start_key(&mut self, result: KeyResult) {
        if matches!(result.1, Ok(None)) {
            self.connections.unlisted = Some(FallbackReason::SignedOut);
            return;
        }
        let generation = self.connections.advance();
        self.connections.loading = true;
        self.connections.view.anthropic = KeyView::Checking;
        self.connections.view.anthropic_revision = result.0;
        self.reads_tx
            .send(Event::Connection(ConnectionEvent::Loaded {
                generation,
                result,
            }))
            .ok();
    }

    pub(super) fn load_key(&mut self, op: KeyOp) {
        if matches!(op, KeyOp::Remove(_)) {
            self.connections.retire();
        }
        let generation = self.connections.advance();
        self.connections.view.anthropic = KeyView::Checking;
        self.connections.view.anthropic_revision = None;
        self.connections.loading = true;
        if matches!(op, KeyOp::Load) {
            self.connections.load_by = Some(Instant::now() + KEY_TIMEOUT);
        }
        let work = Work::Key { generation, op };
        if !self.send_key_work(work) {
            self.connections.load_failed();
        }
    }

    fn removal_reply(&mut self, result: Result<(), KeyRemovalFailure>) -> Option<ControlToShell> {
        let (epoch, request) = self.connections.remove_request.take()?;
        (self.connections.stage_link == Some(epoch))
            .then_some(ControlToShell::AnthropicKeyRemoved { request, result })
    }

    /// A recovery check under `Verified`: one local read through the replacement slot.
    fn reconcile(&mut self, request: u64) -> Vec<ControlToShell> {
        let read = match self.connections.stage_link {
            Some(epoch) => match self.reconcile_key(Attempt { epoch, request }) {
                Ok(()) => return Vec::new(),
                Err(Outcome::Reconciled(read)) => read,
                Err(_) => None,
            },
            None => None,
        };
        vec![ControlToShell::AnthropicKeyReconciled { request, read }]
    }

    fn recovery_check(&mut self, request: u64) -> Vec<ControlToShell> {
        self.connections.replacement.supersede();
        if self.connections.stage_link.is_none() {
            return Vec::new();
        }
        let refused = ControlToShell::AnthropicKeyReconciled {
            request,
            read: None,
        };
        if self.connections.removing.is_some()
            || self.connections.check_request.is_some()
            || self.connections.replacement.local_recovery()
        {
            return vec![refused];
        }
        self.load_key(KeyOp::Load);
        let snapshot = self.connections.frame();
        if self.connections.loading {
            self.connections.check_request = Some((self.connections.generation, request));
            vec![snapshot]
        } else {
            vec![snapshot, refused]
        }
    }

    fn recovery_reply(
        &mut self,
        generation: u64,
        read: Option<KeyRecoveryRead>,
    ) -> Option<ControlToShell> {
        let (_, request) = self
            .connections
            .check_request
            .take_if(|(expected, _)| *expected == generation)?;
        Some(ControlToShell::AnthropicKeyReconciled { request, read })
    }

    fn local_read(result: &KeyResult) -> Option<KeyRecoveryRead> {
        match (result.0, &result.1) {
            (_, Ok(None)) => Some(KeyRecoveryRead::Missing),
            (Some(revision), Ok(Some(_))) => Some(KeyRecoveryRead::Present {
                revision,
                rejection: None,
            }),
            (Some(revision), Err(KeyError::Rejected(reason))) => Some(KeyRecoveryRead::Present {
                revision,
                rejection: Some(*reason),
            }),
            _ => None,
        }
    }

    fn stage_done(
        &mut self,
        epoch: u64,
        generation: u64,
        plan: KeyStageId,
        result: Result<(u64, Secret<AnthropicKey>), KeyStageFailure>,
    ) -> Vec<ControlToShell> {
        let before = self.connections.view;
        let adopted = self
            .connections
            .adopting
            .take_if(|(expected, _)| *expected == generation);
        let outcome = match result {
            Ok((revision, key)) => {
                if generation == self.connections.generation {
                    self.start_key((Some(revision), Ok(Some(key))));
                }
                Ok(())
            }
            Err(error) => {
                if let Some((_, base)) = adopted {
                    self.connections.unavailable();
                    if self.connections.removing.is_none()
                        && let Some(base) = base
                    {
                        self.load_key(KeyOp::Load);
                        self.connections.recovering = Some(base);
                    }
                }
                Err(error)
            }
        };
        let mut frames = Vec::new();
        if outcome.is_err() && before != self.connections.view {
            frames.push(self.connections.frame());
        }
        if self.connections.stage_link == Some(epoch) {
            frames.push(ControlToShell::AnthropicKeyStageDone {
                plan,
                result: outcome,
            });
        }
        frames
    }

    fn key_loaded(
        &mut self,
        generation: u64,
        (revision, result): KeyResult,
    ) -> Option<ControlToShell> {
        let mut removal = None;
        self.connections.loading = false;
        if self.connections.removing.is_some() {
            if matches!(result, Err(KeyError::Changed)) {
                self.connections.removing = None;
                if self.connections.replacement.local_recovery() {
                    self.connections.view.anthropic = KeyView::Unconfirmed;
                } else {
                    self.load_key(KeyOp::Load);
                }
                return self.removal_reply(Err(KeyRemovalFailure::Changed));
            }
            self.connections.stage_request = None;
            self.connections.stage_admission = None;
            if matches!(result, Ok(None)) {
                self.connections.removing = None;
                removal = self.removal_reply(Ok(()));
            } else {
                removal = self.removal_reply(Err(KeyRemovalFailure::Unconfirmed));
            }
        }
        self.connections.view.anthropic_revision = if matches!(result, Ok(None)) {
            None
        } else {
            revision
        };
        if let Some(old) = &self.connections.verified
            && (revision != Some(old.revision) || !matches!(result, Ok(Some(_))))
        {
            self.connections.retire();
            self.connections.unsent = true;
            self.connections.models.clear();
        }
        if self.connections.transport.is_some()
            && (self.connections.removing.is_some()
                || (revision.is_none() && matches!(result, Ok(Some(_))))
                || self
                    .connections
                    .recovering
                    .take()
                    .is_some_and(|base| revision != Some(base)))
        {
            self.connections.unavailable();
            return removal;
        }
        match result {
            Ok(Some(key)) => {
                let Some(transport) = self.connections.transport.clone() else {
                    self.connections.view.anthropic = KeyView::Unconfirmed;
                    return removal;
                };
                self.connections.key = Some(key.clone());
                let checking = Fence::default();
                self.connections.checking = Some(checking.clone());
                let events = self.reads_tx.clone();
                self.connections.read = Some(tokio::spawn(async move {
                    let result = transport.catalog(&checking, &key).await;
                    events
                        .send(Event::Connection(ConnectionEvent::Checked {
                            generation,
                            result,
                        }))
                        .ok();
                }));
            }
            Ok(None) => {
                self.connections.view.anthropic = KeyView::Missing;
                self.connections.unlisted = Some(FallbackReason::SignedOut);
            }
            Err(KeyError::Rejected(reason)) => {
                self.connections.view.anthropic = KeyView::Rejected(reason);
                self.connections.unlisted = Some(FallbackReason::SignedOut);
            }
            Err(KeyError::Vault(_)) => self.connections.unavailable(),
            Err(KeyError::Changed) => {
                self.connections.view.anthropic = KeyView::Unconfirmed;
            }
        }
        removal
    }

    fn key_op(&mut self, op: ConnectionOp) -> Vec<ControlToShell> {
        if let ConnectionOp::ReconcileAnthropicKey { request } = op {
            return match self.connections.replacement.mode {
                KeyEntryMode::Legacy => self.recovery_check(request),
                KeyEntryMode::Verified => self.reconcile(request),
            };
        }
        let in_flight = self.connections.removing.is_some() && self.connections.loading;
        match op {
            ConnectionOp::CheckAnthropicKey => {}
            ConnectionOp::RemoveAnthropicKey { revision, request } => {
                if self
                    .connections
                    .removing
                    .is_some_and(|pending| pending != revision)
                {
                    return vec![ControlToShell::AnthropicKeyRemoved {
                        request,
                        result: Err(KeyRemovalFailure::Changed),
                    }];
                }
                self.connections.removing.get_or_insert(revision);
                self.connections.remove_request =
                    self.connections.stage_link.map(|epoch| (epoch, request));
            }
            _ => return Vec::new(),
        }
        if in_flight {
            return Vec::new();
        }
        let abandoned = self.recovery_reply(self.connections.generation, None);
        self.load_key(self.connections.removing.map_or(KeyOp::Load, KeyOp::Remove));
        let removal = if self.connections.loading {
            None
        } else {
            self.removal_reply(Err(KeyRemovalFailure::Unconfirmed))
        };
        std::iter::once(self.connections.frame())
            .chain(removal)
            .chain(abandoned)
            .collect()
    }

    pub(super) fn connection_event(&mut self, event: ConnectionEvent) -> Vec<ControlToShell> {
        let reply = match event {
            ConnectionEvent::StagePlan {
                epoch,
                request,
                result,
            } => {
                if self.connections.stage_link != Some(epoch)
                    || self.connections.stage_request != Some(request)
                {
                    return Vec::new();
                }
                self.connections.stage_request = None;
                if matches!(result, Ok((base, _)) if self.connections.removing == Some(base)) {
                    return vec![ControlToShell::AnthropicKeyStage {
                        request,
                        result: Err(KeyStageFailure::Unavailable),
                    }];
                }
                let result = result.map(|(_, plan)| plan);
                self.connections.stage_admission = result.as_ref().ok().map(|plan| plan.id);
                return vec![ControlToShell::AnthropicKeyStage { request, result }];
            }
            ConnectionEvent::StageDone {
                epoch,
                generation,
                plan,
                result,
            } => {
                return self.stage_done(epoch, generation, plan, result);
            }
            ConnectionEvent::Op(op) => return self.key_op(op),
            ConnectionEvent::LoadExpired(generation) => {
                if generation != self.connections.generation || self.connections.load_by.is_none() {
                    return Vec::new();
                }
                self.connections.load_failed();
                self.recovery_reply(generation, None)
            }
            ConnectionEvent::Loaded { generation, result } => {
                if generation != self.connections.generation || !self.connections.loading {
                    return Vec::new();
                }
                if self
                    .connections
                    .load_by
                    .take()
                    .is_some_and(|by| Instant::now() >= by)
                {
                    self.connections.load_failed();
                    self.recovery_reply(generation, None)
                } else {
                    let recovered = self.recovery_reply(generation, Self::local_read(&result));
                    self.key_loaded(generation, result).or(recovered)
                }
            }
            ConnectionEvent::Checked { generation, result } => {
                if generation != self.connections.generation || self.connections.read.is_none() {
                    return Vec::new();
                }
                self.connections.cancel();
                self.connections.fresh = false;
                self.connections.checked(result);
                self.connections.unsent = true;
                None
            }
            ConnectionEvent::Refused { tag, attempt } => {
                let Some(revision) = self
                    .connections
                    .verified
                    .as_ref()
                    .filter(|verified| verified.tag == tag)
                    .map(|verified| verified.revision)
                else {
                    return Vec::new();
                };
                // A Check waiting on its load had cleared the revision; the saved key is unchanged.
                self.connections.view.anthropic_revision = Some(revision);
                let abandoned = self.recovery_reply(self.connections.generation, None);
                self.connections.refuse(attempt);
                // A Check already waiting on its load or its catalog read can't bring the key back.
                self.connections.advance();
                self.connections.unlisted = Some(FallbackReason::KeyRefused);
                self.connections.loading = false;
                self.connections.view.anthropic = KeyView::Unconfirmed;
                self.connections.unsent = true;
                abandoned
            }
        };
        std::iter::once(self.connections.frame())
            .chain(reply)
            .collect()
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::{TYPED_KEY, verified_accounts, with_empty_catalog};

impl Brain {
    pub(super) fn key_engine(&mut self, request: &RunRequest) -> Option<Box<dyn Engine>> {
        let transport = self.account.connections.transport.clone()?;
        let (tag, motion, effort) = self.coordinator.key_motion(request)?;
        let authority = self.account.connections.verified.as_ref()?;
        if authority.tag != tag {
            return None;
        }
        // Every send, a job's rereading of the saved choice included, goes only to a model the
        // checked catalog offers now.
        let model = &request.request.choice.as_ref()?.model;
        self.account
            .connections
            .offered()
            .find(|offered| offered.info.slug == *model)?;
        let authority = Arc::clone(authority);
        let allowance = self.key_allowance.of(request.run)?;
        let account = self.account.reads_tx.clone();
        let key = request.key;
        // Unbounded: one event per refused post, which can't follow on a closed fence, and a send
        // to an account that has gone only returns an error.
        let transport = transport.telling(Arc::new(move |tag, origin| {
            account
                .send(Event::Connection(ConnectionEvent::Refused {
                    tag,
                    attempt: (origin != RejectionOrigin::Unproven).then_some((key, origin)),
                }))
                .ok();
        }));
        #[cfg(test)]
        let pictures = self.coordinator.pictures();
        let new_live = || {
            let live = Live::new(allowance);
            #[cfg(test)]
            let live = live.with_test_pictures(pictures);
            Arc::new(live)
        };
        let live = if let SendKey::Build(key) = request.key {
            if let Some((_, old)) = self.key_round.take_if(|(build, _)| build.run != key.run) {
                old.retire();
            }
            let (owned, live) = self.key_round.get_or_insert_with(|| (key, new_live()));
            *owned = key;
            Arc::clone(live)
        } else {
            new_live()
        };
        Some(Box::new(question::Question {
            transport,
            authority,
            live,
            tag,
            motion,
            effort,
        }))
    }

    pub(super) fn retire_key_run(&mut self, run: RunId) {
        if let Some((_, live)) = self.key_round.take_if(|(held, _)| held.run == run) {
            live.retire();
        }
    }

    pub(super) fn key_route_changed(
        &mut self,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let Some(input) = self.account.connections.route_input() else {
            return Ok(());
        };
        self.hold_fence(&input);
        let unread = self.account.connections.unread();
        self.coordinator
            .set_unread(ConnectionKind::AnthropicKey, unread);
        let effects = self
            .coordinator
            .handle(input)
            .expect("availability is never stale");
        self.apply(effects, link).map_err(|_| Full)
    }

    /// What a key change moved reaches the coordinator: a refused key first, so the run sending
    /// on it hears why before its route change ends it as unavailable, then the route.
    pub(super) fn key_changed(&mut self, mut link: Option<&mut Link<'_, '_>>) -> Result<(), Full> {
        if let Some(effects) = self
            .account
            .connections
            .take_refused()
            .and_then(|refused| self.handle(Input::KeyRefused(refused)))
        {
            self.apply(effects, link.as_deref_mut()).map_err(|_| Full)?;
        }
        self.key_route_changed(link)
    }

    /// The key's models, once each time they change.
    pub(super) fn key_models(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        match self.account.connections.models_unsent() {
            Some(models) => self.send_models(link, ConnectionKind::AnthropicKey, models),
            None => Ok(()),
        }
    }

    /// The key slot moved on. A save or read that settled changed the key for the whole brain:
    /// the coordinator and the connected shell hear it, whichever pair began it. The outcome
    /// itself goes only to that pair. A `ReadyToSubmit` arms the pair's receiver before its reply
    /// is queued, so the marker can never arrive first.
    pub(super) fn key_progress(
        &mut self,
        receipt: Option<(Attempt, Outcome)>,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let changed = receipt.as_ref().is_none_or(|(_, outcome)| {
            matches!(
                outcome,
                Outcome::Committed(_) | Outcome::Failed(_) | Outcome::Reconciled(_)
            )
        });
        let replacement = &mut self.account.connections.replacement;
        let reply = match (receipt, link.as_deref()) {
            (Some((id, outcome)), Some(link)) if id.epoch == self.epoch => {
                let outcome = match outcome {
                    Outcome::ReadyToSubmit => {
                        if let Some((intercept, receiver)) =
                            link.intercept.zip(replacement.receiver(id))
                        {
                            intercept.arm(receiver);
                            Outcome::ReadyToSubmit
                        } else {
                            replacement.cancel(id);
                            Outcome::Unverified
                        }
                    }
                    outcome => outcome,
                };
                Some(replacement::key_check_reply(id.request, outcome))
            }
            (Some((id, Outcome::ReadyToSubmit)), _) => {
                replacement.cancel(id);
                None
            }
            _ => None,
        };
        if changed {
            self.key_changed(link.as_deref_mut())?;
        }
        let Some(link) = link else {
            return Ok(());
        };
        if let Some(reply) = reply {
            link.control(&reply)?;
        }
        if changed {
            let frame = self.account.connections.frame();
            link.control(&self.composed(&frame))?;
            self.key_models(link)?;
        }
        Ok(())
    }

    pub(super) fn connection_op(
        &mut self,
        op: ConnectionOp,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        match op {
            ConnectionOp::ConnectClaudeCode
            | ConnectionOp::CancelClaudeSignIn
            | ConnectionOp::DisconnectClaudeCode
            | ConnectionOp::FindClaudeCode => self.claude_op(op, link),
            ConnectionOp::AnthropicKeyStaged { .. }
            | ConnectionOp::BeginAnthropicKeyStage { .. } => {
                let Some(link) = link else {
                    self.account.connections.stage_session(None);
                    return Ok(());
                };
                let frames = self.account.stage_op(self.epoch, op);
                self.key_route_changed(Some(link))?;
                frames
                    .iter()
                    .try_for_each(|frame| link.control(&self.composed(frame)))
            }
            ConnectionOp::BeginAnthropicKeyCheck { .. }
            | ConnectionOp::SubmitAnthropicKey { .. }
            | ConnectionOp::CommitAnthropicKey { .. }
            | ConnectionOp::CancelAnthropicKeyCheck { .. } => {
                // Offline, the attempt is already gone with its pair.
                let Some(link) = link else { return Ok(()) };
                let frames = self.account.key_check(self.epoch, op);
                // An accepted Commit cuts the old key: the coordinator hears it first.
                self.key_changed(Some(link))?;
                frames
                    .iter()
                    .try_for_each(|frame| link.control(&self.composed(frame)))?;
                self.key_models(link)
            }
            ConnectionOp::ReconcileAnthropicKey { .. } if link.is_none() => Ok(()),
            ConnectionOp::CheckAnthropicKey
            | ConnectionOp::RemoveAnthropicKey { .. }
            | ConnectionOp::ReconcileAnthropicKey { .. } => {
                self.account_input(Event::Connection(ConnectionEvent::Op(op)), link)
            }
        }
    }
}
