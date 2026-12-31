use std::fmt;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kumochi_protocol::key_submission::{Binding, Error, FRAME_LEN, draft_region};
use kumochi_protocol::message::{
    ConnectionOp as Op, ControlToBrain, KeyCheckFailure, KeyCheckOutcome as Outcome, KeyRejection,
    KeyView,
};
use zeroize::Zeroizing;

use super::{Connections, Provider, SavedKey};
use crate::key_paste::PasteFailure;
use crate::link::{LinkHandle, Session};
use crate::platform::key_sealer::KeySealer;

const TIMEOUT: Duration = Duration::from_secs(30);

pub struct Lent(Box<Zeroizing<[u8; FRAME_LEN]>>, Weak<()>);

impl AsMut<[u8]> for Lent {
    fn as_mut(&mut self) -> &mut [u8] {
        draft_region(&mut self.0)
    }
}

impl Lent {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0[..]
    }
}

impl fmt::Debug for Lent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Lent(***)")
    }
}

pub enum Taken {
    Draft(Lent, usize),
    TooLong(Lent),
    Refused(Lent),
    Lost,
}

impl fmt::Debug for Taken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Taken(***)")
    }
}

/// The key as the person typed it into the row's field, until Submit moves it into a loan.
#[derive(Default)]
pub struct Draft(Zeroizing<String>);

impl Draft {
    /// Keeps `text` in place of what it held, which is wiped.
    pub fn set(&mut self, text: &str) {
        // A fresh buffer of the exact size: growing one would free the old bytes unwiped.
        self.0 = Zeroizing::new(text.to_owned());
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Moves the key into `frame` as it is, untrimmed, and holds nothing afterwards.
    pub fn take_into(&mut self, mut frame: Lent) -> Taken {
        let key = std::mem::take(&mut self.0);
        match frame.as_mut().get_mut(..key.len()) {
            Some(region) => {
                region.copy_from_slice(key.as_bytes());
                Taken::Draft(frame, key.len())
            }
            None => Taken::TooLong(frame),
        }
    }
}

impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Draft(***)")
    }
}

#[derive(Clone, Debug)]
pub struct Ticket {
    attempt: Weak<()>,
    origin: Weak<()>,
}

impl Ticket {
    pub fn live(&self) -> bool {
        self.attempt.strong_count() != 0 && self.origin.strong_count() != 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EntryView {
    pub enabled: bool,
    pub available: bool,
    pub cancellable: bool,
    pub failure: Option<PasteFailure>,
    pub deadline: Option<Instant>,
    pub outcome: Option<(u64, Outcome)>,
}

enum Phase {
    Taking,
    Preparing(Lent),
    Checking,
    Saving(Option<u64>),
    Awaiting(u64),
}

struct Check {
    phase: Phase,
    request: u64,
    by: Instant,
    target: Option<u64>,
    session: Session,
    link: LinkHandle,
    origin: Weak<()>,
    permit: Arc<()>,
}

impl Check {
    fn saving(&self) -> bool {
        matches!(self.phase, Phase::Saving(_) | Phase::Awaiting(_))
    }

    fn current(&self, now: Instant) -> bool {
        now < self.by && self.origin.strong_count() != 0 && self.link.key_open(&self.session)
    }

    fn send(&self, op: Op) -> bool {
        self.link
            .send_control(&self.session, ControlToBrain::Connection(op))
    }

    fn cancel(&self) {
        if matches!(self.phase, Phase::Preparing(_) | Phase::Checking) {
            let _queued = self.send(Op::CancelAnthropicKeyCheck {
                request: self.request,
            });
        }
    }

    fn begin(&mut self, taken: Taken, now: Instant) -> Result<(), Outcome> {
        let (mut frame, len) = match taken {
            Taken::Draft(frame, len) => (frame, len),
            Taken::TooLong(_) => return Err(Outcome::Rejected(KeyRejection::Format)),
            Taken::Refused(_) | Taken::Lost => return Err(Outcome::Unverified),
        };
        if !frame.1.ptr_eq(&Arc::downgrade(&self.permit)) {
            return Err(Outcome::Unverified);
        }
        Binding::new(self.session.issue_session(), self.request, self.target)
            .and_then(|binding| binding.pack_draft(&mut frame.0, len))
            .map_err(|err| match err {
                Error::Rejected(why) => Outcome::Rejected(why),
                _ => Outcome::Unverified,
            })?;
        let sealer = self.session.key_sealer().ok_or(Outcome::Unverified)?;
        let body = &mut frame.0[kumochi_protocol::frame::HEADER_LEN..];
        if sealer
            .seal(body.try_into().expect("the packed body"))
            .is_err()
        {
            self.link.end(&self.session);
            return Err(Outcome::Unverified);
        }
        self.by = now + TIMEOUT;
        if !self.send(Op::BeginAnthropicKeyCheck {
            request: self.request,
            target: self.target,
        }) {
            return Err(Outcome::Unverified);
        }
        self.phase = Phase::Preparing(frame);
        Ok(())
    }
}

pub(super) struct KeyEntry {
    pub(super) enabled: bool,
    pub(super) check_offline: bool,
    admitted: Option<u64>,
    check: Option<Box<Check>>,
    outcome: Option<(u64, Outcome)>,
    interrupted: Option<u64>,
    recovery: Option<(u64, Option<u64>)>,
    reconnect: bool,
}

impl Default for KeyEntry {
    fn default() -> Self {
        Self {
            enabled: KeySealer::ENABLED,
            check_offline: false,
            admitted: None,
            check: None,
            outcome: None,
            interrupted: None,
            recovery: None,
            reconnect: false,
        }
    }
}

impl Connections {
    pub(super) fn admit_key_entry(&mut self, session: &Session) {
        if self.entry.enabled && session.key_sealer().is_some() && session.open() {
            self.entry.admitted = Some(session.generation());
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn admit_key_entry_for_test(&mut self) {
        self.entry.enabled = true;
        self.entry.admitted = self.session;
    }

    pub fn key_entry(&self) -> EntryView {
        let entry = &self.entry;
        let recovering = entry
            .recovery
            .filter(|_| entry.reconnect || self.key.reconciling());
        EntryView {
            enabled: entry.enabled,
            available: entry.enabled && self.session.is_some() && entry.admitted == self.session,
            cancellable: entry.check.as_ref().is_some_and(|c| !c.saving()),
            failure: entry
                .check_offline
                .then_some(PasteFailure::Offline)
                .or(self.key.failure()),
            deadline: entry.check.as_ref().map(|c| c.by),
            outcome: recovering
                .map(|(request, _)| (request, Outcome::Failed(KeyCheckFailure::Unknown)))
                .or(entry.outcome),
        }
    }

    pub fn lend_key(
        &mut self,
        link: &LinkHandle,
        session: &Session,
        origin: Weak<()>,
        now: Instant,
    ) -> Option<(Ticket, Lent)> {
        if !self.open
            || !self.key_entry().available
            || self.entry.check.is_some()
            || session.key_sealer().is_none()
            || self.session != Some(session.generation())
            || !link.key_open(session)
            || !self.key.can_paste()
            || origin.strong_count() == 0
        {
            return None;
        }
        let target = match self.saved_key() {
            SavedKey::At(n) => Some(n),
            SavedKey::Missing => None,
            SavedKey::Unknown => return None,
        };
        let request = self.key.next_request()?;
        self.key.clear_offline();
        let entry = &mut self.entry;
        entry.check_offline = false;
        entry.interrupted = None;
        let permit = Arc::new(());
        let ticket = Ticket {
            attempt: Arc::downgrade(&permit),
            origin: Weak::clone(&origin),
        };
        entry.outcome = None;
        entry.check = Some(Box::new(Check {
            phase: Phase::Taking,
            request,
            by: now + TIMEOUT,
            target,
            session: session.clone(),
            link: link.clone(),
            origin,
            permit,
        }));
        let loan = Lent(
            Box::new(Zeroizing::new([0; FRAME_LEN])),
            Weak::clone(&ticket.attempt),
        );
        Some((ticket, loan))
    }

    pub fn key_returned(&mut self, ticket: &Ticket, result: Taken, now: Instant) {
        let Some(c) = self
            .entry
            .check
            .as_mut()
            .filter(|c| c.owns(ticket) && matches!(c.phase, Phase::Taking))
        else {
            return;
        };
        if !c.current(now) {
            self.expire_entry(now);
        } else if let Err(outcome) = c.begin(result, now) {
            self.entry.outcome = Some((c.request, outcome));
            self.entry.check = None;
        }
    }

    pub fn cancel_key(&mut self, ticket: &Ticket) {
        if self.entry.check.as_ref().is_some_and(|c| c.owns(ticket)) {
            self.retire_key();
        }
    }

    pub fn interrupt_key(&mut self, ticket: &Ticket) {
        if let Some(c) = self
            .entry
            .check
            .as_ref()
            .filter(|c| c.owns(ticket) && !c.saving())
        {
            self.entry.interrupted = Some(c.request);
            self.retire_entry_check();
        }
    }

    pub(super) fn resume_key_notice(&mut self) {
        if let Some(request) = self.entry.interrupted.take() {
            self.entry.outcome = Some((request, Outcome::Unverified));
        }
    }

    pub fn retire_key(&mut self) {
        self.entry.interrupted = None;
        self.retire_entry_check();
    }

    pub(super) fn retire_entry_check(&mut self) {
        self.entry.check_offline = false;
        if let Some(c) = self.entry.check.take_if(|c| !c.saving()) {
            c.cancel();
        }
        if !self.entry_saving()
            && !matches!(self.entry.outcome, Some((_, Outcome::PairUnsupported)))
        {
            self.entry.outcome = None;
        }
    }

    pub(super) fn entry_saving(&self) -> bool {
        self.entry.check.as_deref().is_some_and(Check::saving)
    }

    fn entry_settled(&mut self) {
        self.entry.check = None;
        self.entry.outcome = None;
    }

    pub(super) fn entry_disconnected(&mut self) {
        self.entry.check_offline = false;
        self.entry.admitted = None;
        if !matches!(
            self.entry.outcome,
            Some((
                _,
                Outcome::Rejected(_) | Outcome::Unverified | Outcome::Failed(_)
            ))
        ) {
            self.entry.outcome = None;
        }
        if let Some(c) = self.entry.check.take() {
            if c.saving() {
                self.recover_entry(&c);
            } else if c.origin.strong_count() != 0 {
                self.entry.outcome = Some((c.request, Outcome::Unverified));
            }
        }
        self.entry.reconnect = self.entry_retry();
    }

    pub(super) fn entry_retry(&self) -> bool {
        self.entry.enabled && self.key.failure() == Some(PasteFailure::Unconfirmed)
    }

    fn recover_entry(&mut self, check: &Check) {
        self.key.unknown_save();
        self.entry.recovery = check.saving().then_some((check.request, check.target));
        self.entry.outcome = (!check.saving()).then_some((check.request, Outcome::Unverified));
    }

    pub(super) fn entry_recovered(&mut self) {
        if !self.entry_retry()
            && let Some((request, target)) = self.entry.recovery.take()
        {
            let newer = matches!(self.saved_key(), SavedKey::At(n) if Some(n) > target);
            self.entry.outcome = (!newer).then_some((request, Outcome::Unverified));
        }
    }

    pub(super) fn entry_snapshot(
        &mut self,
        revision: Option<u64>,
        previous: Option<KeyView>,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        self.entry.check_offline = false;
        let settled = previous == Some(KeyView::Checking) && self.key.view() != previous;
        if (std::mem::take(&mut self.entry.reconnect) || settled && self.entry.recovery.is_some())
            && self.entry_retry()
        {
            self.key.check(|op| send(ControlToBrain::Connection(op)));
        }
        if let Some(c) = self.entry.check.as_mut() {
            match &mut c.phase {
                Phase::Saving(seen) => *seen = (*seen).max(revision),
                Phase::Awaiting(n) if revision >= Some(*n) => self.entry_settled(),
                Phase::Taking | Phase::Preparing(_) | Phase::Checking if revision != c.target => {
                    self.retire_key();
                }
                _ => {}
            }
        }
    }

    pub(super) fn expire_entry(&mut self, now: Instant) -> bool {
        let Some(c) = &self.entry.check else {
            return false;
        };
        if now < c.by && (c.saving() || c.current(now)) {
            return false;
        }
        if c.saving() {
            self.unclear();
        } else {
            let refusal =
                (c.origin.strong_count() != 0).then_some((c.request, Outcome::Unverified));
            self.retire_key();
            self.entry.outcome = refusal;
        }
        true
    }

    fn unclear(&mut self) {
        let Some(c) = self.entry.check.take() else {
            return;
        };
        self.recover_entry(&c);
        self.key.check(|op| c.send(op));
        self.invalidate(Provider::ClaudeKey);
    }

    pub(super) fn key_reply(&mut self, request: u64, outcome: Outcome, now: Instant) {
        let Some(c) = self.entry.check.as_mut().filter(|c| c.request == request) else {
            return;
        };
        if !c.saving() && !c.current(now) {
            self.expire_entry(now);
            return;
        }
        let mut result = outcome;
        match (&c.phase, outcome) {
            (Phase::Preparing(_), Outcome::ReadyToSubmit) => {
                let Phase::Preparing(frame) = std::mem::replace(&mut c.phase, Phase::Checking)
                else {
                    unreachable!()
                };
                if !c.link.queue_key(&c.session, request, c.by, frame) {
                    c.cancel();
                    result = Outcome::Unverified;
                }
            }
            (Phase::Checking, Outcome::Checked) => {
                if c.send(Op::CommitAnthropicKey { request }) {
                    c.phase = Phase::Saving(None);
                } else {
                    c.cancel();
                    result = Outcome::Unverified;
                }
            }
            (Phase::Saving(seen), Outcome::Committed(n)) => {
                if *seen >= Some(n) {
                    self.entry_settled();
                    return;
                }
                c.phase = Phase::Awaiting(n);
            }
            (Phase::Taking | Phase::Awaiting(_), _)
            | (_, Outcome::ReadyToSubmit | Outcome::Checked | Outcome::Committed(_)) => return,
            (Phase::Preparing(_) | Phase::Saving(_), Outcome::Failed(KeyCheckFailure::Unknown)) => {
                self.unclear();
                return;
            }
            (_, Outcome::PairUnsupported) => self.entry.admitted = None,
            _ => {}
        }
        self.entry.outcome = Some((request, result));
        if !matches!(
            result,
            Outcome::ReadyToSubmit | Outcome::Checked | Outcome::Committed(_)
        ) {
            self.entry.check = None;
        }
    }
}

impl Check {
    fn owns(&self, ticket: &Ticket) -> bool {
        ticket.attempt.ptr_eq(&Arc::downgrade(&self.permit))
    }
}

#[cfg(test)]
mod tests;
