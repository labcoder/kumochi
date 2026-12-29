use super::{
    Accounts, AnthropicKey, Arc, CatalogModel, CheckError, Connections, FallbackReason, Fence,
    KeyOp, KeyRecoveryRead, KeyView, Verified, Work, fmt,
};
use crate::connections::account::Worker;
use crate::connections::issuing::Permit;
use crate::connections::vault::replacement::{Base, CheckedKey, Failure, Saved, Target};
use crate::platform::credential::{CredentialStore, SecretBytes};
use kumochi_protocol::constants::VERIFIED_KEY_ENTRY;
use kumochi_protocol::key_submission::{Binding, Error as BodyError};
use kumochi_protocol::message::{
    ConnectionOp, ControlToShell, IssueSession, KeyCheckFailure, KeyCheckOutcome, KeyRejection,
};
use std::num::NonZeroU64;
use std::pin::Pin;
use tokio::sync::oneshot;
use tokio::time::Instant;

pub(in crate::runtime) mod delivery;
use delivery::Inbox;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub(in crate::runtime) epoch: u64,
    pub(in crate::runtime) request: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    ReadyToSubmit,
    Checked,
    Rejected(KeyRejection),
    Unverified,
    Committed(u64),
    Failed(Failure),
    Reconciled(Option<KeyRecoveryRead>),
}

pub(in crate::runtime) enum Job {
    Preflight(Target, oneshot::Sender<Result<Base, Failure>>),
    Commit(Box<CheckedKey>, Permit, oneshot::Sender<Saved>),
    Read(oneshot::Sender<Option<KeyRecoveryRead>>),
}

impl fmt::Debug for Job {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyReplacement(***)")
    }
}

impl Job {
    pub(in crate::runtime) fn run<S: CredentialStore>(self, worker: &mut Worker<S>) {
        match self {
            Self::Preflight(target, reply) => {
                if !reply.is_closed() {
                    reply.send(worker.preflight_key(target)).ok();
                }
            }
            Self::Commit(key, busy, reply) => {
                let result = worker.commit_key(*key);
                drop(busy);
                reply.send(result).ok();
            }
            Self::Read(reply) => {
                if !reply.is_closed() {
                    reply
                        .send(Accounts::local_read(&worker.anthropic(KeyOp::Load)))
                        .ok();
                }
            }
        }
    }
}

type Proof = (CheckedKey, Vec<CatalogModel>);
type Verification = Pin<Box<dyn Future<Output = Result<Proof, Outcome>> + Send>>;

enum Step {
    Preflight(oneshot::Receiver<Result<Base, Failure>>),
    Ready(Base, Inbox),
    Checking(Verification),
    Checked(Proof),
}

impl Step {
    async fn progress(&mut self) -> Result<(Self, Outcome), Outcome> {
        match self {
            Self::Preflight(reply) => {
                let base = reply
                    .await
                    .map_err(|_| Outcome::Unverified)?
                    .map_err(Outcome::Failed)?;
                Ok((Self::Ready(base, Inbox::default()), Outcome::ReadyToSubmit))
            }
            Self::Checking(check) => Ok((Self::Checked(check.await?), Outcome::Checked)),
            Self::Ready(..) | Self::Checked(_) => std::future::pending().await,
        }
    }
}

struct Candidate {
    id: Attempt,
    binding: Binding,
    by: Instant,
    old: Option<Fence>,
    fence: Fence,
    step: Step,
}

impl Candidate {
    fn live(&self) -> bool {
        self.fence.open() && self.old.as_ref().is_none_or(Fence::open) && Instant::now() < self.by
    }
}

struct Saving {
    id: Attempt,
    generation: u64,
    previous: Option<u64>,
    tag: NonZeroU64,
    models: Vec<CatalogModel>,
    reply: Option<oneshot::Receiver<Saved>>,
    _busy: Permit,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Pending(Candidate),
    Saving(Saving),
    Unknown,
    Reading(Attempt, Instant, oneshot::Receiver<Option<KeyRecoveryRead>>),
    ReadInterrupted(Attempt),
}

/// Whether a typed key is checked before it is saved, read once from the build
/// ([`VERIFIED_KEY_ENTRY`]) and held as a value so tests cover both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime) enum KeyEntryMode {
    /// Keys arrive by staged paste; nothing here runs.
    Legacy,
    /// Keys arrive in a pair's private frame and are checked before they are saved.
    Verified,
}

impl KeyEntryMode {
    fn from_build() -> Self {
        if VERIFIED_KEY_ENTRY {
            Self::Verified
        } else {
            Self::Legacy
        }
    }
}

pub(in crate::runtime) struct Replacement {
    pub(in crate::runtime) mode: KeyEntryMode,
    epoch: Option<u64>,
    last: u64,
    slot: Option<Box<Slot>>,
    /// A test drives the slot itself through `next_replacement`, so `next` leaves it alone.
    #[cfg(test)]
    pub(in crate::runtime) by_hand: bool,
}

impl Default for Replacement {
    fn default() -> Self {
        Self {
            mode: KeyEntryMode::from_build(),
            epoch: None,
            last: 0,
            slot: None,
            #[cfg(test)]
            by_hand: false,
        }
    }
}

#[derive(Default)]
struct Slot {
    pair: Option<(u64, IssueSession)>,
    superseded: Option<Attempt>,
    state: State,
}

impl Replacement {
    /// A pair starts. `keyed` is its wire session when its admission minted an opener: under
    /// `Verified` that binds the slot to it. Every other pair leaves the slot alone and refuses
    /// key checks. True when it bound.
    pub(in crate::runtime) fn open_pair(
        &mut self,
        epoch: u64,
        keyed: Option<IssueSession>,
    ) -> bool {
        self.mode == KeyEntryMode::Verified
            && keyed.is_some_and(|wire| self.bind(epoch, wire).is_ok())
    }

    /// Pair `epoch`'s wire session while the slot is bound to it; no other pair can check a key.
    fn bound(&self, epoch: u64) -> Option<IssueSession> {
        let (bound, wire) = self.slot.as_ref()?.pair?;
        (bound == epoch).then_some(wire)
    }

    /// Under `Verified`, the slot has an attempt, save, read or notice still to report. A legacy
    /// brain never polls the slot, so its key entry stays dormant.
    pub(in crate::runtime) fn waiting(&self) -> bool {
        #[cfg(test)]
        if self.by_hand {
            return false;
        }
        self.mode == KeyEntryMode::Verified
            && self.slot.as_ref().is_some_and(|slot| {
                slot.superseded.is_some() || !matches!(slot.state, State::Idle | State::Unknown)
            })
    }

    pub(in crate::runtime) fn bind(
        &mut self,
        epoch: u64,
        negotiated: IssueSession,
    ) -> Result<(), Outcome> {
        if self.epoch != Some(epoch) || epoch == 0 || negotiated.epoch == 0 {
            return Err(Outcome::Failed(Failure::Changed));
        }
        let slot = self.slot.get_or_insert_default();
        if let Some((prior, wire)) = slot.pair
            && (epoch <= prior
                || negotiated.incarnation != wire.incarnation
                || negotiated.epoch <= wire.epoch)
        {
            return Err(Outcome::Failed(Failure::Changed));
        }
        slot.pair = Some((epoch, negotiated));
        Ok(())
    }

    pub(in crate::runtime) fn session(&mut self, epoch: Option<u64>) {
        if self.epoch != epoch {
            if let Some(slot) = &mut self.slot {
                slot.interrupt();
                slot.superseded = None;
                if matches!(slot.state, State::ReadInterrupted(_)) {
                    slot.state = State::Unknown;
                }
            }
            self.epoch = epoch.filter(|&next| {
                self.slot
                    .as_ref()
                    .and_then(|slot| slot.pair)
                    .is_none_or(|(prior, _)| next > prior)
            });
            self.last = 0;
        }
    }

    fn claim(&mut self, id: Attempt) -> Result<(), Outcome> {
        if self.epoch != Some(id.epoch) || id.request <= self.last {
            return Err(Outcome::Failed(Failure::Changed));
        }
        self.last = id.request;
        Ok(())
    }

    pub(in crate::runtime) fn local_recovery(&self) -> bool {
        self.mode == KeyEntryMode::Verified
    }

    fn enter(&mut self, state: State) {
        self.slot.get_or_insert_default().state = state;
    }

    pub(in crate::runtime) fn supersede(&mut self) {
        let Some(slot) = &mut self.slot else { return };
        match &slot.state {
            State::Pending(candidate) => {
                slot.superseded = Some(candidate.id);
                slot.interrupt();
            }
            State::Reading(id, ..) => slot.state = State::ReadInterrupted(*id),
            _ => {}
        }
    }

    pub(super) fn interrupt(&mut self) {
        if let Some(slot) = &mut self.slot {
            slot.interrupt();
        }
    }

    pub(in crate::runtime) fn cancel(&mut self, id: Attempt) {
        if let Some(slot) = &mut self.slot
            && matches!(&slot.state, State::Pending(candidate) if candidate.id == id)
        {
            slot.interrupt();
        }
    }

    pub(in crate::runtime) fn stopped(&mut self) {
        if let Some(slot) = &mut self.slot
            && let State::Saving(job) = &mut slot.state
        {
            slot.state = match job.reply.as_mut().and_then(|reply| reply.try_recv().ok()) {
                Some(Ok(_) | Err(Failure::Changed | Failure::Unavailable)) => State::Idle,
                _ => State::Unknown,
            };
        }
    }
}

impl Slot {
    fn interrupt(&mut self) {
        match &self.state {
            State::Pending(candidate) => {
                candidate.fence.revoke();
                self.state = State::Idle;
            }
            State::Reading(..) => self.state = State::Unknown,
            _ => {}
        }
    }
}

impl Accounts {
    pub(in crate::runtime) fn begin_key(
        &mut self,
        id: Attempt,
        started: Instant,
        target: Target,
    ) -> Result<(), Outcome> {
        let replacement = &mut self.connections.replacement;
        let wire = replacement
            .bound(id.epoch)
            .ok_or(Outcome::Failed(Failure::Changed))?;
        replacement.claim(id)?;
        let by = started
            .checked_add(super::KEY_TIMEOUT)
            .ok_or(Outcome::Unverified)?;
        let c = &self.connections;
        let slot = c.replacement.slot.as_ref().ok_or(Outcome::Unverified)?;
        if started > Instant::now()
            || Instant::now() >= by
            || self.gate().fenced()
            || !matches!(slot.state, State::Idle | State::Unknown)
            || slot.superseded.is_some()
            || c.loading
            || c.read.is_some()
            || c.removing.is_some()
            || c.pasting()
            || c.adopting.is_some()
            || c.transport.is_none()
            || c.verified.as_ref().is_some_and(|v| !v.fence.open())
        {
            return Err(Outcome::Unverified);
        }
        let expected = match (&slot.state, c.view.anthropic, c.view.anthropic_revision) {
            (State::Idle, KeyView::Missing, None) => Target::Missing,
            (State::Idle, _, Some(revision)) => Target::Revision(revision),
            // Only a local read can say what is saved, so the answer asks for one.
            _ => return Err(Outcome::Failed(Failure::Unknown)),
        };
        if target != expected {
            return Err(Outcome::Failed(Failure::Changed));
        }
        let binding = Binding::new(wire, id.request, c.view.anthropic_revision)
            .map_err(|_| Outcome::Failed(Failure::Changed))?;
        let (reply, base) = oneshot::channel();
        if !self.send_key_work(Work::Replacement(Job::Preflight(target, reply))) {
            return Err(Outcome::Failed(Failure::Unavailable));
        }
        let old = c.verified.as_ref().map(|v| v.fence.clone());
        self.connections
            .replacement
            .enter(State::Pending(Candidate {
                id,
                binding,
                by,
                fence: Fence::default(),
                old,
                step: Step::Preflight(base),
            }));
        Ok(())
    }

    /// A body handed in directly, without a receiver's inbox; only fixtures reach this.
    #[cfg(test)]
    pub(super) fn deliver_key(&mut self, id: Attempt, body: SecretBytes) -> Result<(), Outcome> {
        self.deliver(id, body)
    }

    fn deliver(&mut self, id: Attempt, body: SecretBytes) -> Result<(), Outcome> {
        let c = &mut self.connections;
        let slot = c
            .replacement
            .slot
            .as_mut()
            .ok_or(Outcome::Failed(Failure::Changed))?;
        let State::Pending(p) = &slot.state else {
            return Err(Outcome::Failed(Failure::Changed));
        };
        if c.replacement.epoch != Some(id.epoch) || p.id != id || !matches!(p.step, Step::Ready(..))
        {
            return Err(Outcome::Failed(Failure::Changed));
        }
        if !p.live() {
            slot.interrupt();
            return Err(Outcome::Unverified);
        }
        let key = match p.binding.check(body.expose()) {
            Ok(key) => key,
            Err(BodyError::WrongBinding) => return Err(Outcome::Failed(Failure::Changed)),
            Err(BodyError::Invalid) => {
                slot.interrupt();
                return Err(Outcome::Unverified);
            }
            Err(BodyError::Rejected(reason)) => {
                slot.interrupt();
                return Err(Outcome::Rejected(reason));
            }
        };
        let State::Pending(mut p) = std::mem::take(&mut slot.state) else {
            unreachable!()
        };
        let Step::Ready(base, _) = p.step else {
            unreachable!()
        };
        let transport = c.transport.clone().ok_or(Outcome::Unverified)?;
        let key = AnthropicKey::from_submission(&key);
        drop(body);
        let check = p.fence.clone();
        let by = p.by;
        let verification = Box::pin(async move {
            CheckedKey::verify(base, key, &transport, &check, by)
                .await
                .map_err(|error| match error {
                    CheckError::Rejected(reason) => Outcome::Rejected(reason),
                    CheckError::Unconfirmed => Outcome::Unverified,
                })
        });
        p.step = Step::Checking(verification);
        slot.state = State::Pending(p);
        Ok(())
    }

    /// Saves the checked attempt `id`. `Failed(Changed)` means `id` isn't the checked attempt and
    /// nothing was taken; any other refusal ends the attempt.
    pub(in crate::runtime) fn commit_key(&mut self, id: Attempt) -> Result<(), Outcome> {
        let replacement = &mut self.connections.replacement;
        let slot = replacement
            .slot
            .as_mut()
            .ok_or(Outcome::Failed(Failure::Changed))?;
        if replacement.epoch != Some(id.epoch)
            || !matches!(&slot.state, State::Pending(p)
            if p.id == id && matches!(p.step, Step::Checked(_)))
        {
            return Err(Outcome::Failed(Failure::Changed));
        }
        let State::Pending(p) = std::mem::take(&mut slot.state) else {
            unreachable!()
        };
        let Candidate {
            step: Step::Checked((key, models)),
            old,
            by,
            fence,
            ..
        } = p
        else {
            unreachable!()
        };
        let tag = getrandom::u64()
            .ok()
            .and_then(NonZeroU64::new)
            .filter(|tag| {
                self.connections
                    .verified
                    .as_ref()
                    .is_none_or(|v| v.tag.0 != tag.get())
            })
            .ok_or(Outcome::Unverified)?;
        let permit = self.gate().permit().ok_or(Outcome::Unverified)?;
        let (reply, result) = oneshot::channel();
        let work = Work::Replacement(Job::Commit(Box::new(key), permit.share(), reply));
        let admit = || {
            fence
                .with(|| Instant::now() < by && self.send_key_work(work))
                .unwrap_or(false)
        };
        let accepted = match old {
            Some(old) => old.cut().close_if(admit),
            None => admit(),
        };
        fence.revoke();
        if !accepted {
            return Err(Outcome::Unverified);
        }
        let c = &mut self.connections;
        c.verified = None;
        c.fresh = false;
        let generation = c.advance();
        c.view.anthropic = KeyView::Checking;
        c.replacement.enter(State::Saving(Saving {
            id,
            generation,
            previous: c.view.anthropic_revision.take(),
            tag,
            models,
            reply: Some(result),
            _busy: permit,
        }));
        Ok(())
    }

    pub(in crate::runtime) fn reconcile_key(&mut self, id: Attempt) -> Result<(), Outcome> {
        self.connections.replacement.claim(id)?;
        let c = &mut self.connections;
        if c.replacement.slot.as_ref().is_some_and(|slot| {
            !matches!(slot.state, State::Idle | State::Unknown | State::Pending(_))
        }) || c.loading
            || c.read.is_some()
            || c.removing.is_some()
            || c.pasting()
            || c.adopting.is_some()
        {
            return Err(Outcome::Unverified);
        }
        c.replacement.supersede();
        c.replacement.enter(State::Unknown);
        let by = Instant::now() + super::KEY_TIMEOUT;
        let (reply, read) = oneshot::channel();
        if self.gate().fenced() || !self.send_key_work(Work::Replacement(Job::Read(reply))) {
            self.connections.unlisted = Some(FallbackReason::Unavailable);
            return Err(Outcome::Reconciled(None));
        }
        self.connections
            .replacement
            .enter(State::Reading(id, by, read));
        Ok(())
    }
}

impl Connections {
    /// The next outcome of the slot's attempt or save. `stopped` resolves once the credential
    /// worker is gone; it is awaited only for a save whose receipt was lost.
    pub(in crate::runtime) async fn next_replacement(
        &mut self,
        stopped: impl Future<Output = ()>,
    ) -> Option<(Attempt, Outcome)> {
        let Some(slot) = &mut self.replacement.slot else {
            return std::future::pending().await;
        };
        if let Some(id) = slot.superseded.take() {
            return Some((id, Outcome::Unverified));
        }
        match &mut slot.state {
            State::Idle | State::Unknown => std::future::pending().await,
            State::Pending(p) => {
                let id = p.id;
                let result = {
                    let waiting = tokio::time::timeout_at(p.by, p.step.progress());
                    match &p.old {
                        Some(old) => old.while_open(waiting).await.and_then(Result::ok),
                        None => waiting.await.ok(),
                    }
                    .unwrap_or(Err(Outcome::Unverified))
                };
                let outcome = if p.live() {
                    match result {
                        Ok((step, outcome)) => {
                            p.step = step;
                            return Some((id, outcome));
                        }
                        Err(outcome) => outcome,
                    }
                } else {
                    Outcome::Unverified
                };
                slot.interrupt();
                Some((id, outcome))
            }
            State::Saving(job) => {
                if let Some(reply) = &mut job.reply {
                    if let Ok(result) = reply.await {
                        return self.settled(result);
                    }
                    job.reply = None;
                }
                stopped.await;
                self.settled(Err(Failure::Unknown))
            }
            State::ReadInterrupted(id) => {
                let id = *id;
                slot.state = State::Unknown;
                Some((id, Outcome::Reconciled(None)))
            }
            State::Reading(id, by, reply) => {
                let id = *id;
                let read = match tokio::time::timeout_at(*by, reply).await {
                    Ok(Ok(read)) if Instant::now() < *by => read,
                    _ => None,
                };
                slot.state = if read.is_some() {
                    State::Idle
                } else {
                    State::Unknown
                };
                if let Some(read) = read {
                    self.reconciled(read);
                } else {
                    self.unlisted = Some(FallbackReason::Unavailable);
                }
                Some((id, Outcome::Reconciled(read)))
            }
        }
    }
}

impl Accounts {
    /// A key check's control from the shell on pair `epoch`, answered by these frames. Each
    /// request hears at most one terminal outcome: a step that can't apply to it is refused
    /// silently.
    pub(in crate::runtime) fn key_check(
        &mut self,
        epoch: u64,
        op: ConnectionOp,
    ) -> Vec<ControlToShell> {
        let replacement = &self.connections.replacement;
        let (mode, bound) = (replacement.mode, replacement.bound(epoch).is_some());
        let (request, result) = match op {
            // A legacy brain refuses a check and hears no other step, as before key entry.
            ConnectionOp::BeginAnthropicKeyCheck { request, .. }
                if mode == KeyEntryMode::Legacy =>
            {
                (request, Err(Outcome::Failed(Failure::Unavailable)))
            }
            _ if mode == KeyEntryMode::Legacy => return Vec::new(),
            ConnectionOp::BeginAnthropicKeyCheck { request, .. } if !bound => {
                return vec![ControlToShell::AnthropicKeyCheck {
                    request,
                    outcome: KeyCheckOutcome::PairUnsupported,
                }];
            }
            ConnectionOp::BeginAnthropicKeyCheck { request, target } => {
                let target = target.map_or(Target::Missing, Target::Revision);
                let id = Attempt { epoch, request };
                (request, self.begin_key(id, Instant::now(), target))
            }
            // A marker whose attempt has already ended (its deadline passed between the reader
            // and here) was answered when it ended.
            ConnectionOp::SubmitAnthropicKey { request }
                if self
                    .connections
                    .replacement
                    .ready(Attempt { epoch, request })
                    .is_none() =>
            {
                return Vec::new();
            }
            ConnectionOp::SubmitAnthropicKey { request } => {
                (request, self.consume_key(Attempt { epoch, request }))
            }
            ConnectionOp::CommitAnthropicKey { request } => {
                match self.commit_key(Attempt { epoch, request }) {
                    Ok(()) => return vec![self.connections.frame()],
                    // Not the checked attempt: its one outcome came, or comes, from its progress.
                    Err(Outcome::Failed(Failure::Changed)) => return Vec::new(),
                    refused => (request, refused),
                }
            }
            ConnectionOp::CancelAnthropicKeyCheck { request } => {
                self.connections
                    .replacement
                    .cancel(Attempt { epoch, request });
                return Vec::new();
            }
            _ => return Vec::new(),
        };
        result
            .err()
            .map(|outcome| key_check_reply(request, outcome))
            .into_iter()
            .collect()
    }
}

/// The shell's frame for one attempt's outcome.
pub(in crate::runtime) fn key_check_reply(request: u64, outcome: Outcome) -> ControlToShell {
    let outcome = match outcome {
        Outcome::ReadyToSubmit => KeyCheckOutcome::ReadyToSubmit,
        Outcome::Checked => KeyCheckOutcome::Checked,
        Outcome::Rejected(reason) => KeyCheckOutcome::Rejected(reason),
        Outcome::Unverified => KeyCheckOutcome::Unverified,
        Outcome::Committed(revision) => KeyCheckOutcome::Committed(revision),
        Outcome::Failed(failure) => KeyCheckOutcome::Failed(match failure {
            Failure::Changed => KeyCheckFailure::Changed,
            Failure::Unavailable => KeyCheckFailure::Unavailable,
            Failure::Unknown => KeyCheckFailure::Unknown,
        }),
        Outcome::Reconciled(read) => {
            return ControlToShell::AnthropicKeyReconciled { request, read };
        }
    };
    ControlToShell::AnthropicKeyCheck { request, outcome }
}

impl Connections {
    fn settled(&mut self, result: Saved) -> Option<(Attempt, Outcome)> {
        let slot = self.replacement.slot.as_mut()?;
        let State::Saving(job) = std::mem::take(&mut slot.state) else {
            unreachable!()
        };
        let live = self.replacement.epoch == Some(job.id.epoch);
        if matches!(result, Err(Failure::Unknown)) {
            slot.state = State::Unknown;
        }
        let current = self.generation == job.generation;
        let outcome = match result {
            Ok((revision, key)) => {
                if current {
                    self.verified = Some(Arc::new(Verified::tagged(revision, key, job.tag)));
                    self.models = job.models;
                    self.view.anthropic = KeyView::Ready;
                    self.view.anthropic_revision = Some(revision);
                    self.fresh = true;
                    self.unsent = true;
                }
                Outcome::Committed(revision)
            }
            Err(error) => {
                if current {
                    self.unavailable();
                    if error == Failure::Unavailable {
                        self.view.anthropic_revision = job.previous;
                    }
                }
                Outcome::Failed(error)
            }
        };
        live.then_some((job.id, outcome))
    }

    fn reconciled(&mut self, read: KeyRecoveryRead) {
        let (revision, view) = match read {
            KeyRecoveryRead::Missing => (None, KeyView::Missing),
            KeyRecoveryRead::Present {
                revision,
                rejection,
            } => (
                Some(revision),
                rejection.map_or(KeyView::Unconfirmed, KeyView::Rejected),
            ),
        };
        if view == KeyView::Unconfirmed
            && self
                .verified
                .as_ref()
                .is_some_and(|v| Some(v.revision) == revision)
        {
            return;
        }
        self.retire();
        self.advance();
        self.view.anthropic_revision = revision;
        self.view.anthropic = view;
        self.unlisted = Some(if view == KeyView::Unconfirmed {
            FallbackReason::Unavailable
        } else {
            FallbackReason::SignedOut
        });
    }
}
