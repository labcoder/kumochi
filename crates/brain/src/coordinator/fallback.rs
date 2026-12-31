//! A run whose cloud model provably never got its message, or refused it before any answer, moves
//! to the model on this computer and goes on there (docs/development/runs.md, "Falling back").

use std::sync::atomic::Ordering;
use std::time::Duration;

use kumochi_protocol::message::{
    ConnectionKind, ControlToShell, DataToShell, DeliveryProof, ErrorKey, FallbackReason,
    ModelName, RunId, ScreenClass, ThreadId,
};

use super::availability::Arrived;
use super::{
    Availability, Coordinator, Effect, HoldSnapshot, LocalArrival, PictureOrigin, Run, Stale,
    StoreOp,
};
use crate::connections::anthropic::error::Failure as Anthropic;
use crate::connections::model::error::Failure as Responses;
use crate::context::{ConnectionTag, Route, Screen};
use crate::engines::EngineFailure;
use crate::store::{Failure, FellBack, UnsentScreen};

/// Where a run's one move to the model on this computer stands.
#[derive(Debug)]
pub(super) enum Move {
    /// The store is recording it, to `model`. The run ends as `failure` if that fails.
    Storing { failure: Failure, model: ModelName },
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
        ErrorKey::AnthropicBilling => FallbackReason::AnthropicBilling,
        ErrorKey::AnthropicPermission => FallbackReason::AnthropicPermission,
        ErrorKey::AnthropicSpendLimit => FallbackReason::AnthropicSpendLimit,
        ErrorKey::TrustStoreUnavailable => FallbackReason::Unreachable,
        // Each also names a failure before the message went, so only the proof says which it was.
        ErrorKey::AccountOffline
        | ErrorKey::ChatGptPlanOffline
        | ErrorKey::AnthropicBusy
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
        | ErrorKey::ClaudeCodeFolder
        | ErrorKey::ClaudeCodeAuth
        | ErrorKey::ClaudeCodeAccess
        | ErrorKey::ClaudeCodeBilling
        | ErrorKey::ClaudeCodeRateLimited
        | ErrorKey::ClaudeCodeInvalid
        | ErrorKey::ClaudeCodeOverloaded
        | ErrorKey::ClaudeCodeUnavailable => FallbackReason::NotWorking,
        _ => return None,
    })
}

impl Run {
    /// Ends the wait for the store: what the run would have failed as, and the model it moved to.
    fn settle_move(&mut self) -> Result<(Failure, ModelName), Stale> {
        match self.fallback.replace(Move::Settled) {
            Some(Move::Storing { failure, model }) => Ok((failure, model)),
            other => {
                self.fallback = other;
                Err(Stale)
            }
        }
    }

    /// Whether its picture, if it has one, lets it move: a hold's screenshot was attached by itself,
    /// so its words go on alone, while one the person chose to send, or took back, ends its run.
    fn picture_moves(&self) -> bool {
        self.screen.as_ref().is_none_or(|screen| {
            matches!(screen.origin, PictureOrigin::Hold(_))
                && !matches!(screen.screen, Screen::Withdrawn)
        })
    }

    /// Answers on `local` from here on, on its words alone. A screenshot no send could have written
    /// is recorded as unsent, whether the send that wrote nothing said so before now or none was
    /// ever granted. One that may have gone keeps its record until its send settles, and only the
    /// run's copy goes.
    fn move_to(&mut self, local: &LocalArrival, effects: &mut Vec<Effect>) {
        let (choice, connection) = (local.choice(), ConnectionTag(local.tag));
        let snapshot = self.snapshot.as_mut().expect("a run moves after a build");
        snapshot.choice = Some(choice.clone());
        snapshot.connection = connection;
        if let Some(hold) = &mut self.hold {
            hold.defaults = snapshot.clone();
        }
        if self.carried().is_some() {
            effects.push(Effect::Store(StoreOp::RepairScreen {
                run: self.id,
                correction: UnsentScreen::Unsent,
            }));
        }
        if let Some(screen) = &mut self.screen {
            if screen.screen.is_picture() {
                screen.screen = Screen::PictureNotIncluded(ScreenClass::ModelCantSee);
                screen.told = true;
            }
            screen.route = Route {
                kind: ConnectionKind::LocalChat,
                tag: connection,
            };
            screen.model = Some(choice.model);
        }
        self.screen_lost = None;
    }
}

impl Coordinator {
    /// Why `kind`'s models were never listed, once a read failed, so a run refused for a model that
    /// isn't listed can tell a list never read from a model that's gone. The runtime says so with
    /// each of `kind`'s reports.
    pub(crate) fn set_unread(&mut self, kind: ConnectionKind, reason: Option<FallbackReason>) {
        self.unread[kind] = reason;
    }

    /// The local server a message that arrived under `arrived` may move to: the one ready then, if
    /// it still is.
    fn local_ready(&self, arrived: &Arrived) -> Option<LocalArrival> {
        arrived.local().filter(|local| {
            arrived.get(ConnectionKind::LocalChat).is_some()
                && self.local_saved(local)
                && matches!(
                    self.availability_of(ConnectionKind::LocalChat),
                    Availability::Ready(_)
                )
        })
    }

    /// [`why`] for a model on `kind`, where one that isn't listed counts only when `kind`'s models
    /// never were.
    fn passed_over(
        &self,
        kind: ConnectionKind,
        reason: ErrorKey,
        proof: Proof,
    ) -> Option<FallbackReason> {
        match (reason, proof) {
            (ErrorKey::ModelUnavailable, Proof::Unsent) => self.unread[kind],
            (reason, proof) => why(reason, proof),
        }
    }

    /// The name of the model the local server has ready.
    fn local_name(&self) -> Option<ModelName> {
        let Availability::Ready(ready) = self.availability_of(ConnectionKind::LocalChat) else {
            return None;
        };
        Some(ready.models.first()?.display_name.clone())
    }

    /// Whether `hold` is answered on this computer because its cloud model is known to be out, its
    /// kind being `now`: it's admitted, and its message moves at its first build.
    pub(super) fn hold_moves(&self, hold: &HoldSnapshot, now: &Availability) -> bool {
        let reason = match now {
            Availability::Unavailable(reason) => reason.key(),
            Availability::Ready(ready) if !ready.lists(hold.defaults.choice.as_ref()) => {
                ErrorKey::ModelUnavailable
            }
            Availability::Ready(_) | Availability::Finding => return false,
        };
        self.passed_over(hold.kind(), reason, Proof::Unsent)
            .is_some()
            && self.local_ready(&hold.arrived).is_some()
    }

    /// The local server `run` may move to after its cloud model failed with `proof`, and what
    /// the chat says of it: only once, with nothing answered, and only to the server that was ready
    /// when the message arrived and still is. A hold that was cancelled, whatever cancelled it, never
    /// goes on: a model going out doesn't cancel one that may move.
    fn fallback(&self, run: &Run, proof: Option<Proof>) -> Option<(LocalArrival, FellBack)> {
        let silent = run.progress.text_bytes == 0 && run.steps == 0 && !run.tools.calling();
        if run.fallback.is_some()
            || (run.hold.as_ref()).is_some_and(|hold| hold.cancel.load(Ordering::SeqCst))
            || !run.picture_moves()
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
        let why = self.passed_over(from, run.error.as_ref()?.key(), proof?)?;
        let local = self.local_ready(&run.arrived)?;
        let model = self.local_name()?;
        let moved = FellBack {
            why,
            from,
            model,
            // A turn that had no picture already says why under its own words.
            without_screen: run.screen().is_some_and(Screen::is_picture),
        };
        Some((local, moved))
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
        run.fallback = Some(Move::Storing {
            failure,
            model: moved.model.clone(),
        });
        if proof != Some(Proof::Refused) {
            run.progress.first_grant = None;
            run.progress.answered = false;
        }
        run.build = None;
        run.route = None;
        run.finding = None;
        run.move_to(&local, effects);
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

    /// The store recorded a move, so the chat's lines changed even if the run has ended since. One
    /// that hasn't builds on the local server with a fresh deadline.
    pub(super) fn fell_back(
        &mut self,
        thread: ThreadId,
        run: RunId,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        effects.push(Effect::Data(DataToShell::EventsChanged { thread }));
        let Ok(current) = self.current(run) else {
            return Ok(());
        };
        let (_, model) = current.settle_move()?;
        effects.push(Effect::Control(ControlToShell::MovedToLocal { run, model }));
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
