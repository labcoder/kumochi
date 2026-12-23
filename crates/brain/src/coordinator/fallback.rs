//! A run whose cloud model provably never got its message, or refused it before any answer, moves
//! to the model on this computer and goes on there (docs/development/runs.md, "Falling back").

use std::time::Duration;

use kumochi_protocol::message::{
    ConnectionKind, DataToShell, DeliveryProof, ErrorKey, FallbackReason, RunId,
};

use super::{Availability, Coordinator, Effect, LocalArrival, Run, Stale, StoreOp};
use crate::connections::anthropic::error::Failure as Anthropic;
use crate::connections::model::error::Failure as Responses;
use crate::context::ConnectionTag;
use crate::engines::EngineFailure;
use crate::store::{Failure, FellBack};

/// Where a run's one move to the model on this computer stands.
#[derive(Debug)]
pub(super) enum Move {
    /// The store is recording it. The run ends as it would have if that fails.
    Storing(Failure),
    /// It's recorded, or couldn't be: the run never moves again.
    Settled,
}

/// What proves a run's cloud model has nothing of an answer to give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Proof {
    /// No request carried the turn.
    Unsent,
    /// None did, because no connection to the provider could be opened.
    Unreachable,
    /// The provider refused it whole, before any answer.
    Refused,
}

impl Proof {
    /// What `failure` proves, given what it proves about delivery.
    pub(super) fn of(delivery: Option<DeliveryProof>, failure: &EngineFailure) -> Option<Self> {
        match delivery? {
            DeliveryProof::NotSent => Some(match failure {
                EngineFailure::Stream(Responses::Unreachable)
                | EngineFailure::Anthropic(Anthropic::Unreachable) => Self::Unreachable,
                _ => Self::Unsent,
            }),
            DeliveryProof::NotAccepted => Some(Self::Refused),
            DeliveryProof::PartialAnswer | DeliveryProof::Unproven => None,
        }
    }
}

/// Why a cloud model that failed for `reason` is passed over, given `proof` that it has nothing of
/// an answer to give. `None` for a failure the person or Kumochi has to fix.
pub(super) fn why(reason: ErrorKey, proof: Proof) -> Option<FallbackReason> {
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
        ErrorKey::TrustStoreUnavailable => FallbackReason::Unreachable,
        // Each also names a failure before the message went, so only the proof says which it was.
        ErrorKey::AccountOffline
        | ErrorKey::AnthropicUnreachable
        | ErrorKey::AnthropicRateLimited => match proof {
            Proof::Unsent => FallbackReason::Unavailable,
            Proof::Unreachable => FallbackReason::Unreachable,
            Proof::Refused => FallbackReason::Outage,
        },
        ErrorKey::ClaudeCodeCleanupPending
        | ErrorKey::ClaudeCodeNotFound
        | ErrorKey::ClaudeCodeUnsupported
        | ErrorKey::ClaudeCodeFailed
        | ErrorKey::ClaudeCodeUnavailable => FallbackReason::NotWorking,
        _ => return None,
    })
}

impl Run {
    /// Ends the wait for the store: what the run would have failed as.
    fn settle_move(&mut self) -> Result<Failure, Stale> {
        let Some(&Move::Storing(failure)) = self.fallback.as_ref() else {
            return Err(Stale);
        };
        self.fallback = Some(Move::Settled);
        Ok(failure)
    }
}

impl Coordinator {
    /// Why `kind`'s models were never listed, once a read failed, so a run refused for a model that
    /// isn't listed can tell a list never read from a model that's gone. The runtime says so with
    /// each of `kind`'s reports.
    pub(crate) fn set_unread(&mut self, kind: ConnectionKind, reason: Option<FallbackReason>) {
        self.unread[kind] = reason;
    }

    /// The local server `run` may move to after its cloud model failed with `proof`, and what
    /// the chat says of it: only in Kumo's chat, once, with nothing answered, and only to the
    /// server that was ready when the message arrived and still is.
    // shortcut: a held message, or one sent with the screen or an image, never moves; add them
    // with the line that says its picture wasn't used.
    fn fallback(&self, run: &Run, proof: Option<Proof>) -> Option<(LocalArrival, FellBack)> {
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
        let why = match (run.error.as_ref()?.key(), proof?) {
            (ErrorKey::ModelUnavailable, Proof::Unsent) => self.unread[from]?,
            (reason, proof) => why(reason, proof)?,
        };
        let local = run.arrived.local().filter(|local| {
            let now = self.local_arrival.as_ref();
            now.is_some_and(|now| now.same_server(local))
        })?;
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
        proof: Option<Proof>,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some((local, moved)) = self
            .current
            .live()
            .and_then(|run| self.fallback(run, proof))
        else {
            return false;
        };
        let run = self.current.live_mut().expect("the run was just read");
        let (id, thread) = (run.id, run.thread);
        run.fallback = Some(Move::Storing(failure));
        if proof != Some(Proof::Refused) {
            run.progress.first_grant = None;
            run.progress.answered = false;
        }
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
        let failure = self.current(run)?.settle_move()?;
        self.fail(run, failure, effects)
    }

    /// The store recorded a move, so the chat's lines changed even if the run has ended since. One
    /// that hasn't builds on the local server with a fresh deadline.
    pub(super) fn fell_back(&mut self, run: RunId, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        // Only Kumo's chat holds a move.
        effects.push(Effect::Data(DataToShell::EventsChanged {
            thread: self.main_thread,
        }));
        let Ok(current) = self.current(run) else {
            return Ok(());
        };
        current.settle_move()?;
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
        self.rearm(run, Duration::ZERO, effects);
        self.build(run, 1, effects);
        Ok(())
    }
}
