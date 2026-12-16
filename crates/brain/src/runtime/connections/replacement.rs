use super::{
    Accounts, AnthropicKey, Arc, CatalogModel, CheckError, Connections, Fence, KeyOp,
    KeyRecoveryRead, KeyView, Verified, Work, fmt,
};
use crate::connections::account::Worker;
use crate::connections::issuing::Permit;
use crate::connections::vault::replacement::{Base, CheckedKey, Failure, Saved, Target};
use crate::platform::credential::{CredentialStore, SecretBytes};
use kumochi_protocol::message::KeyRejection;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime) struct Attempt {
    pub(in crate::runtime) epoch: u64,
    pub(in crate::runtime) request: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::runtime) enum Outcome {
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
                reply
                    .send(Accounts::local_read(&worker.anthropic(KeyOp::Load)))
                    .ok();
            }
        }
    }
}

type Proof = (CheckedKey, Vec<CatalogModel>);
type Verification = Pin<Box<dyn Future<Output = Result<Proof, Outcome>> + Send>>;

enum Step {
    Checking(Verification),
    Checked(Proof),
}

struct Candidate {
    id: Attempt,
    by: Instant,
    old: Option<Fence>,
    fence: Fence,
    step: Step,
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
    Reading(Attempt, oneshot::Receiver<Option<KeyRecoveryRead>>),
    ReadInterrupted(Attempt),
}

#[derive(Default)]
pub(in crate::runtime) struct Replacement {
    epoch: Option<u64>,
    last: u64,
    slot: Option<Box<Slot>>,
}

#[derive(Default)]
struct Slot {
    superseded: Option<Attempt>,
    state: State,
}

impl Replacement {
    pub(in crate::runtime) fn session(&mut self, epoch: Option<u64>) {
        if self.epoch != epoch {
            if let Some(slot) = &mut self.slot {
                slot.interrupt();
                slot.superseded = None;
                if matches!(slot.state, State::ReadInterrupted(_)) {
                    slot.state = State::Unknown;
                }
            }
            self.epoch = epoch;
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

    pub(super) fn local_recovery(&self) -> bool {
        self.slot.is_some()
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
            State::Reading(id, _) => slot.state = State::ReadInterrupted(*id),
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
    pub(in crate::runtime) fn submit_key(
        &mut self,
        id: Attempt,
        started: Instant,
        target: Target,
        bytes: SecretBytes,
    ) -> Result<(), Outcome> {
        self.connections.replacement.claim(id)?;
        let by = started
            .checked_add(Duration::from_secs(30))
            .ok_or(Outcome::Unverified)?;
        let c = &self.connections;
        if started > Instant::now()
            || Instant::now() >= by
            || self.gate().fenced()
            || c.replacement
                .slot
                .as_ref()
                .is_some_and(|slot| !matches!(slot.state, State::Idle) || slot.superseded.is_some())
            || c.loading
            || c.read.is_some()
            || c.removing.is_some()
            || c.pasting()
            || c.adopting.is_some()
            || c.verified.as_ref().is_some_and(|v| !v.fence.open())
        {
            return Err(Outcome::Unverified);
        }
        let expected = match (c.view.anthropic, c.view.anthropic_revision) {
            (KeyView::Missing, None) => Target::Missing,
            (_, Some(revision)) => Target::Revision(revision),
            _ => return Err(Outcome::Unverified),
        };
        if target != expected {
            return Err(Outcome::Failed(Failure::Changed));
        }
        let transport = c.transport.clone().ok_or(Outcome::Unverified)?;
        let key = AnthropicKey::parse(bytes).map_err(Outcome::Rejected)?;
        let (reply, base) = oneshot::channel();
        if !self.send_key_work(Work::Replacement(Job::Preflight(target, reply))) {
            return Err(Outcome::Failed(Failure::Unavailable));
        }
        let fence = Fence::default();
        let check = fence.clone();
        let verification = Box::pin(async move {
            let base = base
                .await
                .map_err(|_| Outcome::Unverified)?
                .map_err(Outcome::Failed)?;
            CheckedKey::verify(base, key, &transport, &check, by)
                .await
                .map_err(|error| match error {
                    CheckError::Rejected(reason) => Outcome::Rejected(reason),
                    CheckError::Unconfirmed => Outcome::Unverified,
                })
        });
        let old = c.verified.as_ref().map(|v| v.fence.clone());
        self.connections
            .replacement
            .enter(State::Pending(Candidate {
                id,
                by,
                fence,
                old,
                step: Step::Checking(verification),
            }));
        Ok(())
    }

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
        let (reply, read) = oneshot::channel();
        if self.gate().fenced() || !self.send_key_work(Work::Replacement(Job::Read(reply))) {
            return Err(Outcome::Reconciled(None));
        }
        self.connections.replacement.enter(State::Reading(id, read));
        Ok(())
    }

    pub(in crate::runtime) async fn next_replacement(&mut self) -> Option<(Attempt, Outcome)> {
        let Some(slot) = &mut self.connections.replacement.slot else {
            return std::future::pending().await;
        };
        if let Some(id) = slot.superseded.take() {
            return Some((id, Outcome::Unverified));
        }
        match &mut slot.state {
            State::Idle | State::Unknown => std::future::pending().await,
            State::Pending(p) => {
                let id = p.id;
                let result = match &mut p.step {
                    Step::Checking(check) => {
                        let waiting = tokio::time::timeout_at(p.by, check);
                        match &p.old {
                            Some(old) => old.while_open(waiting).await.and_then(Result::ok),
                            None => waiting.await.ok(),
                        }
                        .unwrap_or(Err(Outcome::Unverified))
                    }
                    Step::Checked(_) => {
                        tokio::time::sleep_until(p.by).await;
                        Err(Outcome::Unverified)
                    }
                };
                let outcome = if !p.fence.open()
                    || p.old.as_ref().is_some_and(|old| !old.open())
                    || Instant::now() >= p.by
                {
                    Outcome::Unverified
                } else {
                    match result {
                        Ok(proof) => {
                            p.step = Step::Checked(proof);
                            return Some((id, Outcome::Checked));
                        }
                        Err(outcome) => outcome,
                    }
                };
                slot.interrupt();
                Some((id, outcome))
            }
            State::Saving(job) => {
                if let Some(reply) = &mut job.reply {
                    if let Ok(result) = reply.await {
                        return self.connections.settled(result);
                    }
                    job.reply = None;
                }
                self.worker_stopped().await;
                self.connections.settled(Err(Failure::Unknown))
            }
            State::ReadInterrupted(id) => {
                let id = *id;
                slot.state = State::Unknown;
                Some((id, Outcome::Reconciled(None)))
            }
            State::Reading(id, reply) => {
                let id = *id;
                let read = reply.await.ok().flatten();
                slot.state = if read.is_some() {
                    State::Idle
                } else {
                    State::Unknown
                };
                if let Some(read) = read {
                    self.connections.reconciled(read);
                }
                Some((id, Outcome::Reconciled(read)))
            }
        }
    }
}

impl Connections {
    fn settled(&mut self, result: Saved) -> Option<(Attempt, Outcome)> {
        let slot = self.replacement.slot.as_mut()?;
        let State::Saving(job) = std::mem::take(&mut slot.state) else {
            unreachable!()
        };
        let live = self.replacement.epoch == Some(job.id.epoch);
        if !live || matches!(result, Err(Failure::Unknown)) {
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
                    self.view.anthropic = KeyView::Unconfirmed;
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
    }
}
