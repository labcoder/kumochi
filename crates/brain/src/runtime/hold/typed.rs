//! A typed turn that asks for the screen (OSC-1105): checked in the order a hold's release is,
//! with its thread's recipient read first. Dormant: nothing captures yet, so even an admitted
//! turn is refused, in order, with its capture answered.

use kumochi_protocol::message::{LeaseGeneration, ScreenHolds};

use super::NoScreen;
use super::screen::LATEST_START;
use crate::context::PictureRecipient;
use crate::coordinator::{Input, TypedKey, TypedSnapshot, TypedTurn};
use crate::runtime::{Brain, Effect, Full, Link, Origin};

/// Whether the brain admits typed screen turns at all.
// shortcut: dormant until the owner accepts typed screen (OSC-1105); C2 captures, E activates.
const TYPED_SCREEN: bool = false;

/// What one connection has seen of typed screen turns.
#[derive(Debug, Default)]
pub(super) struct Typed {
    /// The newest exclusion lease a hold's release or a typed send named.
    high: Option<u32>,
    /// The newest lapse above `high`: a lease that ended before any send named it.
    lapsed: Option<u32>,
    /// The highest turn the user stopped before the brain named its run.
    cancelled: Option<u32>,
    /// The one turn whose thread is being read; later turns wait behind it.
    pending: Option<(TypedKey, TypedTurn)>,
    /// Tests admit typed screen turns; production reads `TYPED_SCREEN`.
    #[cfg(test)]
    pub(super) on: bool,
    /// The last turn's verdict: the recipient it pinned, or why it was refused.
    #[cfg(test)]
    pub(super) last: Option<Result<PictureRecipient, NoScreen>>,
}

impl Typed {
    /// A new connection's: nothing seen, nothing pending.
    pub(super) fn opened(&mut self) {
        *self = Self {
            #[cfg(test)]
            on: self.on,
            ..Self::default()
        };
    }

    /// A hold's release named `lease`.
    pub(super) fn seen(&mut self, lease: LeaseGeneration) {
        self.high = self.high.max(Some(lease.0));
    }

    /// The shell's `lease` ended; one no send has named yet may never capture.
    pub(super) fn lapsed(&mut self, lease: LeaseGeneration) {
        if self.high < Some(lease.0) {
            self.lapsed = self.lapsed.max(Some(lease.0));
        }
    }

    /// The user stopped every turn up to `through` before the brain named its run.
    pub(super) fn cancelled(&mut self, through: u32) {
        self.cancelled = self.cancelled.max(Some(through));
    }

    /// Whether a turn waits for its read, so later turns wait behind it.
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    #[cfg(not(test))]
    #[expect(clippy::unused_self, reason = "tests switch it on")]
    fn on(&self) -> bool {
        TYPED_SCREEN
    }

    #[cfg(test)]
    fn on(&self) -> bool {
        TYPED_SCREEN || self.on
    }

    /// Takes `lease` once: a lease named before, or one that lapsed, never captures.
    fn fresh(&mut self, lease: LeaseGeneration) -> Result<(), NoScreen> {
        if self.high >= Some(lease.0) {
            return Err(NoScreen::Stale);
        }
        self.high = Some(lease.0);
        self.live_lease(lease)
    }

    fn live_lease(&self, lease: LeaseGeneration) -> Result<(), NoScreen> {
        if self.lapsed.is_some_and(|lapsed| lease.0 <= lapsed) {
            return Err(NoScreen::Lapsed);
        }
        Ok(())
    }

    fn live_turn(&self, turn: u32) -> Result<(), NoScreen> {
        if self.cancelled.is_some_and(|through| turn <= through) {
            return Err(NoScreen::Cancelled);
        }
        Ok(())
    }
}

impl Brain {
    /// Takes typed screen turn `typed` in its place: its checks, then its thread's read, behind
    /// which later turns wait. What the core then handles, if anything yet.
    pub(in crate::runtime) fn typed_turn(
        &mut self,
        typed: TypedTurn,
        link: &mut Link<'_, '_>,
    ) -> Result<Option<Input>, Full> {
        if let Err(refused) = self.typed_checks(&typed) {
            return Ok(Some(self.typed_refused(&typed, Err(refused))));
        }
        let key = TypedKey {
            epoch: self.epoch,
            turn: typed.turn,
        };
        let Some(op) =
            self.coordinator
                .prepare_typed(key, typed.thread, self.snapshot(Origin::Kumo))
        else {
            return Ok(Some(self.typed_refused(&typed, Err(NoScreen::NotRead))));
        };
        self.holds.typed.pending = Some((key, typed));
        self.apply(vec![Effect::Store(op)], Some(link))
            .map_err(|_| Full)?;
        Ok(None)
    }

    /// Takes typed turn `key`'s read: its checks again, then its recipient. What the core then
    /// handles: the turn's refusal, since nothing captures yet.
    pub(in crate::runtime) fn typed_prepared(
        &mut self,
        key: TypedKey,
        result: Result<TypedSnapshot, ()>,
    ) -> Option<Input> {
        let (_, typed) = self
            .holds
            .typed
            .pending
            .take_if(|(pending, _)| *pending == key)?;
        let verdict = result
            .map_err(|()| NoScreen::NotRead)
            .and_then(|snapshot| self.typed_recipient(&typed, &snapshot));
        Some(self.typed_refused(&typed, verdict))
    }

    /// The checks before the read: the switch, the words, the lease, a stop, and the offer.
    fn typed_checks(&mut self, typed: &TypedTurn) -> Result<(), NoScreen> {
        if !self.holds.typed.on() {
            return Err(NoScreen::Dormant);
        }
        if typed.text.trim().is_empty() {
            return Err(NoScreen::Blank);
        }
        self.holds.typed.fresh(typed.release.lease)?;
        self.holds.typed.live_turn(typed.turn)?;
        self.typed_offered(typed, None)
    }

    /// The offer the check was ticked under, still current, and the gate for `choice`, the read
    /// choice once there is one, else the default.
    fn typed_offered(
        &self,
        typed: &TypedTurn,
        choice: Option<&kumochi_protocol::message::ModelChoice>,
    ) -> Result<(), NoScreen> {
        if !self.offer_holds(Some(typed.release.notice)) {
            return Err(NoScreen::Unoffered);
        }
        let default = self.config.view().default_model.clone();
        match self.display_gate(choice.or(default.as_ref())) {
            ScreenHolds::On { .. } => Ok(()),
            ScreenHolds::Off(off) => Err(NoScreen::Gate(off)),
        }
    }

    /// After the read: a stop or lapse meanwhile, the offer and gate again, the read choice as
    /// the offer's own, its sign-in, then the stamps.
    fn typed_recipient(
        &self,
        typed: &TypedTurn,
        snapshot: &TypedSnapshot,
    ) -> Result<PictureRecipient, NoScreen> {
        self.holds.typed.live_turn(typed.turn)?;
        self.holds.typed.live_lease(typed.release.lease)?;
        let choice = snapshot.defaults.choice.as_ref();
        self.typed_offered(typed, choice)?;
        let offered = match &self.holds.screen_sent {
            Some((
                ScreenHolds::On {
                    connection, slug, ..
                },
                _,
            )) => choice
                .is_some_and(|choice| choice.connection == *connection && choice.model == *slug),
            _ => false,
        };
        if !offered {
            return Err(NoScreen::OtherModel);
        }
        let recipient = self
            .coordinator
            .typed_recipient(snapshot)
            .ok_or(NoScreen::NotRead)?;
        self.stamps(typed.release.t_qpc, typed.release.excluded_qpc)?;
        Ok(recipient)
    }

    /// Ends `typed`'s admission with `verdict`, and what the core handles for it: its in-order
    /// refusal, which answers its capture.
    // shortcut: an admitted turn is refused too until C2 captures its screen (OSC-1105).
    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "tests record the verdict")
    )]
    fn typed_refused(
        &mut self,
        typed: &TypedTurn,
        verdict: Result<PictureRecipient, NoScreen>,
    ) -> Input {
        tracing::info!(refused = ?verdict.as_ref().err(), "typed screen turn");
        #[cfg(test)]
        {
            self.holds.typed.last = Some(verdict);
        }
        #[cfg(not(test))]
        drop(verdict);
        Input::ScreenTurn {
            turn: typed.turn,
            thread: typed.thread,
        }
    }

    /// Whether a shell's stamps allow a capture now: `t_qpc` no older than `LATEST_START`, and
    /// `excluded` no earlier than it and not later than now.
    pub(super) fn stamps(&self, t_qpc: u64, excluded: u64) -> Result<(), NoScreen> {
        if (self.holds.stamp_age)(t_qpc).is_none_or(|age| age > LATEST_START) {
            return Err(NoScreen::TooLate);
        }
        if excluded < t_qpc {
            return Err(NoScreen::ExcludedEarly);
        }
        // A stamp later than now would hold the worker to its deadline for a frame it can't take.
        if (self.holds.stamp_age)(excluded).is_none() {
            return Err(NoScreen::ExcludedLate);
        }
        Ok(())
    }
}
