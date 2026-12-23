//! A run whose cloud model provably never got its message, or refused it before any answer, moves
//! to the model on this computer and goes on there (docs/development/runs.md, "Falling back").

use std::time::Duration;

use kumochi_protocol::message::{
    ConnectionKind, DataToShell, DeliveryProof, ErrorKey, FallbackReason, RunId,
};

use super::{Availability, Coordinator, Effect, LocalArrival, Run, Stale, StoreOp};
use crate::context::ConnectionTag;
use crate::store::{Failure, FellBack};

/// Where a run's one move to the model on this computer stands.
#[derive(Debug)]
pub(super) enum Move {
    /// The store is recording it. The run ends as it would have if that fails.
    Storing { failure: Failure, unsent: bool },
    /// It's recorded, or couldn't be: the run never moves again.
    Settled,
}

/// Why a cloud model that failed for `reason` is passed over, when `delivery` proves it has nothing
/// of an answer to give. `None` for a failure the person or Kumochi has to fix, or one that proves
/// nothing.
pub(super) fn why(reason: ErrorKey, delivery: DeliveryProof) -> Option<FallbackReason> {
    let refused = match delivery {
        DeliveryProof::NotSent => false,
        DeliveryProof::NotAccepted => true,
        DeliveryProof::PartialAnswer | DeliveryProof::Unproven => return None,
    };
    Some(match reason {
        ErrorKey::SignInNeeded
        | ErrorKey::ConnectionNeeded
        | ErrorKey::SessionEnded
        | ErrorKey::RenewalUnconfirmed
        | ErrorKey::CredentialsUnavailable
        | ErrorKey::AccountRefused
        | ErrorKey::ClaudeCodeSignedOut => FallbackReason::SignedOut,
        ErrorKey::UsageLimit => FallbackReason::PlanUsedUp,
        ErrorKey::PlanNotEnabled | ErrorKey::PlanUnavailable | ErrorKey::AccountMisconfigured => {
            FallbackReason::PlanUnavailable
        }
        ErrorKey::AnthropicKeyRejected => FallbackReason::KeyRefused,
        ErrorKey::AnthropicCredit => FallbackReason::OutOfCredit,
        ErrorKey::AnthropicRateLimited => FallbackReason::Outage,
        ErrorKey::AccountOffline
        | ErrorKey::AnthropicUnreachable
        | ErrorKey::TrustStoreUnavailable => {
            if refused {
                FallbackReason::Outage
            } else {
                FallbackReason::Unreachable
            }
        }
        ErrorKey::ClaudeCodeCleanupPending
        | ErrorKey::ClaudeCodeNotFound
        | ErrorKey::ClaudeCodeUnsupported
        | ErrorKey::ClaudeCodeFailed
        | ErrorKey::ClaudeCodeUnavailable => FallbackReason::NotWorking,
        _ => return None,
    })
}

impl Run {
    /// Ends the wait for the store: what the run would have failed as, and whether its cloud model
    /// was sent nothing.
    fn settle_move(&mut self) -> Result<(Failure, bool), Stale> {
        let Some(&Move::Storing { failure, unsent }) = self.fallback.as_ref() else {
            return Err(Stale);
        };
        self.fallback = Some(Move::Settled);
        Ok((failure, unsent))
    }
}

impl Coordinator {
    /// Why `kind`'s models were never listed, when that's known, so a run refused for a model that
    /// isn't listed can tell a list never read from a model that's gone. The runtime says so with
    /// each of `kind`'s reports.
    pub(crate) fn set_unread(&mut self, kind: ConnectionKind, reason: Option<ErrorKey>) {
        self.unread[kind] = reason;
    }

    /// The local server `run` may move to after its cloud model failed with `delivery`, and what
    /// the chat says of it: only in Kumo's chat, once, with nothing answered, and only to the
    /// server that was ready when the message arrived and still is.
    // shortcut: a held message, or one sent with the screen or an image, never moves; add them
    // with the line that says its picture wasn't used.
    fn fallback(
        &self,
        run: &Run,
        delivery: Option<DeliveryProof>,
    ) -> Option<(LocalArrival, FellBack)> {
        let silent = run.progress.text_bytes == 0 && run.steps == 0 && !run.tools.calling();
        if run.thread != self.main_thread
            || run.fallback.is_some()
            || run.hold.is_some()
            || run.screen.is_some()
            || !silent
        {
            return None;
        }
        let from = run
            .snapshot
            .as_ref()?
            .choice
            .as_ref()
            .map_or(ConnectionKind::ChatGpt, |choice| choice.connection);
        let reason = match run.error.as_ref()?.key() {
            ErrorKey::ModelUnavailable => self.unread[from]?,
            reason => reason,
        };
        let why = why(reason, delivery?)?;
        let local = run
            .arrived
            .local()
            .filter(|local| self.local_arrival.as_ref() == Some(local))?;
        let Availability::Ready(ready) = self.availability_of(ConnectionKind::LocalChat) else {
            return None;
        };
        let model = ready.models.first()?.display_name.clone();
        Some((local, FellBack { why, from, model }))
    }

    /// Moves the current run, about to end as `failure`, to the model on this computer when it may:
    /// its cloud attempt closes now, and it builds again once the store has the move. False, with
    /// nothing changed, when the run must end.
    pub(super) fn fall_back(
        &mut self,
        failure: Failure,
        delivery: Option<DeliveryProof>,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some((local, moved)) = self
            .current
            .live()
            .and_then(|run| self.fallback(run, delivery))
        else {
            return false;
        };
        let run = self.current.live_mut().expect("the run was just read");
        let (id, thread) = (run.id, run.thread);
        run.fallback = Some(Move::Storing {
            failure,
            unsent: delivery == Some(DeliveryProof::NotSent),
        });
        run.build = None;
        run.route = None;
        run.finding = None;
        self.revoke_mcp(id, effects);
        self.close_context_grants(id);
        tracing::info!(run = id.0, ?failure, why = ?moved.why, "the run moves to the local model");
        effects.push(Effect::CancelEngine { run: id });
        effects.push(Effect::Store(StoreOp::FallBack {
            thread,
            run: id,
            local,
            moved,
        }));
        true
    }

    /// The store couldn't record a move: the local server gets nothing, and the run ends as it
    /// would have.
    pub(super) fn not_moved(&mut self, run: RunId, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        let (failure, _) = self.current(run)?.settle_move()?;
        self.fail(run, failure, effects)
    }

    /// The store recorded a move: the run builds on the local server with a fresh deadline.
    pub(super) fn fell_back(&mut self, run: RunId, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        let current = self.current(run)?;
        let (_, unsent) = current.settle_move()?;
        let local = current.arrived.local().expect("a run moves to its arrival");
        let snapshot = current
            .snapshot
            .as_mut()
            .expect("a run moves after a build");
        snapshot.choice = Some(local.choice());
        snapshot.connection = ConnectionTag(local.tag);
        current.effective_effort = None;
        current.error = None;
        current.finish = None;
        current.sent_on = None;
        current.key_granted = false;
        current.key_digest = None;
        current.picture_recipient = None;
        if unsent {
            current.progress.first_grant = None;
            current.progress.answered = false;
        }
        effects.push(Effect::Data(DataToShell::EventsChanged {
            thread: current.thread,
        }));
        self.rearm(run, Duration::ZERO, effects);
        self.build(run, 1, effects);
        Ok(())
    }
}
