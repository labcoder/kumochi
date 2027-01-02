//! A typed turn that asks for the screen (OSC-1105): checked in the order a hold's release is,
//! with its thread's recipient read first, then captured as a hold's screen is and handed to its
//! run for the recipient it pinned. With `TYPED_SCREEN` off, every one is refused in order.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kumochi_protocol::constants::TYPED_SCREEN;
use kumochi_protocol::geometry::PointerPath;
use kumochi_protocol::message::{ControlToShell, LeaseGeneration};

use super::NoScreen;
use super::screen::{Aim, Outcome, ScreenEvent, capturing, retire, work};
use crate::context::{PictureRecipient, Screen};
use crate::coordinator::{CaptureKey, Input, TypedKey, TypedPicture, TypedSnapshot, TypedTurn};
use crate::runtime::{Brain, Effect, Full, Link, Origin};
use crate::screen::{CaptureDeadline, Closed, Generation, MAX_TTL, Refusal, ScreenContext};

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
    /// The one turn whose screen is being captured; later turns wait behind it too.
    capture: Option<Capture>,
    /// A test's own switch, in place of `TYPED_SCREEN`.
    #[cfg(test)]
    pub(super) on: Option<bool>,
    /// The last turn's verdict: the recipient it pinned, or why it was refused.
    #[cfg(test)]
    pub(super) last: Option<Result<PictureRecipient, NoScreen>>,
}

/// A typed turn's capture, from its read until its seal or its close.
#[derive(Debug)]
pub(super) struct Capture {
    key: TypedKey,
    typed: TypedTurn,
    snapshot: TypedSnapshot,
    recipient: PictureRecipient,
    /// The worker that holds its frame, once one answered.
    generation: Option<Generation>,
    stop: Arc<AtomicBool>,
    /// The shell's exclusion lease was answered when the worker held the frame.
    answered: bool,
    /// Why a closer ended it before its seal; its turn's refusal is then due.
    closed: Option<NoScreen>,
}

impl Capture {
    pub(super) fn recipient(&self) -> &PictureRecipient {
        &self.recipient
    }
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

    /// The shell's `lease` ended; one no send has named yet, or the one a turn's read waits on,
    /// may never capture.
    pub(super) fn lapsed(&mut self, lease: LeaseGeneration) {
        let reading = self
            .pending
            .as_ref()
            .is_some_and(|(_, typed)| typed.release.lease == lease);
        if reading || self.high < Some(lease.0) {
            self.lapsed = self.lapsed.max(Some(lease.0));
        }
    }

    /// The user stopped every turn up to `through` before the brain named its run.
    pub(super) fn cancelled(&mut self, through: u32) {
        self.cancelled = self.cancelled.max(Some(through));
    }

    /// Whether a turn waits for its read or its capture, so later turns wait behind it.
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some() || self.capture.is_some()
    }

    /// Whether a typed capture may hold the worker's one frame.
    pub(super) fn capturing(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(|capture| capture.closed.is_none())
    }

    /// Whether a closed capture's refusal is due.
    pub(super) fn due(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(|capture| capture.closed.is_some())
    }

    #[cfg(not(test))]
    #[expect(clippy::unused_self, reason = "a test has its own switch")]
    pub(super) fn on(&self) -> bool {
        TYPED_SCREEN
    }

    #[cfg(test)]
    pub(super) fn on(&self) -> bool {
        self.on.unwrap_or(TYPED_SCREEN)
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

impl super::Holds {
    /// Closes the typed capture under way that `ends` picks, as `why`: its task stops, its frame
    /// is retired, and its turn's refusal is due.
    pub(super) fn close_typed(&mut self, why: NoScreen, ends: impl FnOnce(&Capture) -> bool) {
        let Some(capture) = self
            .typed
            .capture
            .as_mut()
            .filter(|capture| capture.closed.is_none() && ends(capture))
        else {
            return;
        };
        capture.stop.store(true, Ordering::SeqCst);
        capture.closed = Some(why);
        tracing::info!(closed = ?why, "typed screen capture closed");
        retire(
            self.screen.as_ref(),
            CaptureKey::Typed(capture.key),
            capture.generation,
        );
    }

    /// Ends the typed capture under way with its connection, which is owed no refusal.
    pub(super) fn typed_lost(&mut self) {
        self.close_typed(NoScreen::NotStarted, |_| true);
        self.typed.capture = None;
    }

    /// Closes a typed capture whose own lease lapsed before its frame, or whose turn the user
    /// stopped.
    pub(super) fn typed_control(&mut self, lapsed: Option<LeaseGeneration>, through: Option<u32>) {
        if let Some(lease) = lapsed {
            self.typed.lapsed(lease);
            self.close_typed(NoScreen::Lapsed, |capture| {
                capture.generation.is_none() && capture.typed.release.lease == lease
            });
        }
        if let Some(through) = through {
            self.typed.cancelled(through);
            self.close_typed(NoScreen::Cancelled, |capture| capture.key.turn <= through);
        }
    }

    /// Starts typed turn `typed`'s capture of the display under its pointer, by `deadline`,
    /// unless a hold's capture may hold the worker's one frame or there's no worker.
    fn capture_typed(
        &mut self,
        typed: TypedTurn,
        (snapshot, recipient): (TypedSnapshot, PictureRecipient),
        deadline: CaptureDeadline,
        detail: crate::screen::MarkDetail,
    ) -> Result<(), (TypedTurn, NoScreen)> {
        if self
            .pending
            .as_ref()
            .is_some_and(|hold| capturing(&hold.screen))
        {
            return Err((typed, NoScreen::Busy));
        }
        let Some(client) = &self.screen else {
            return Err((typed, NoScreen::NotStarted));
        };
        let key = snapshot.key;
        let stop = Arc::<AtomicBool>::default();
        let aim = Aim {
            point: typed.release.pointer.0,
            display: typed.release.display,
            excluded: typed.release.excluded_qpc,
            ink: PointerPath(Vec::new()).into(),
            detail,
        };
        drop(tokio::spawn(work(
            Arc::clone(client),
            CaptureKey::Typed(key),
            aim,
            deadline,
            self.screen_time_left,
            Arc::clone(&stop),
            self.screen_events.clone(),
        )));
        self.typed.capture = Some(Capture {
            key,
            typed,
            snapshot,
            recipient,
            generation: None,
            stop,
            answered: false,
            closed: None,
        });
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

    /// Takes typed turn `key`'s read: its checks again, its recipient, then the stamps, and
    /// starts its capture. What the core then handles: the turn's refusal, if it got no capture.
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
        // Read before the stamps, so the ticket can only end sooner than the check allows.
        let deadline = CaptureDeadline::after(MAX_TTL);
        let read = result.map_err(|()| NoScreen::NotRead).and_then(|snapshot| {
            let recipient = self.typed_recipient(&typed, &snapshot)?;
            self.stamps(typed.release.t_qpc, typed.release.excluded_qpc)?;
            Ok((snapshot, recipient))
        });
        let refused = match read {
            Ok(read) => {
                #[cfg(test)]
                {
                    self.holds.typed.last = Some(Ok(read.1.clone()));
                }
                match self
                    .holds
                    .capture_typed(typed, read, deadline, self.mark_detail())
                {
                    Ok(()) => return None,
                    Err(refused) => refused,
                }
            }
            Err(refused) => (typed, refused),
        };
        Some(self.typed_refused(&refused.0, Err(refused.1)))
    }

    /// Takes a typed capture's answer, or a closer's end of it: what the core then handles, if
    /// anything yet. The lease is answered once the worker holds the frame; a turn refused before
    /// that has its refusal answer it.
    pub(in crate::runtime) fn typed_event(
        &mut self,
        event: Option<ScreenEvent>,
        link: &mut Link<'_, '_>,
    ) -> Result<Option<Input>, Full> {
        let Some(ScreenEvent {
            key,
            generation,
            deadline,
            outcome,
        }) = event
        else {
            let Some(capture) = self.holds.typed.capture.take() else {
                return Ok(None);
            };
            let why = capture.closed.unwrap_or(NoScreen::NotStarted);
            return Ok(Some(self.capture_refused(&capture, why)));
        };
        if matches!(outcome, Outcome::Unsupported) {
            // Only ever cleared, so nothing later in the session offers the screen again.
            self.holds.display_capture = false;
            self.screen_holds_changed(link)?;
        }
        let live = deadline.is_live(self.holds.screen_time_left);
        let Some(capture) =
            self.holds.typed.capture.as_mut().filter(|capture| {
                CaptureKey::Typed(capture.key) == key && capture.closed.is_none()
            })
        else {
            if matches!(outcome, Outcome::Held) {
                retire(self.holds.screen.as_ref(), key, generation);
            }
            return Ok(None);
        };
        let why = match outcome {
            Outcome::Held if capture.generation.is_none() && live => {
                capture.generation = generation;
                capture.answered = true;
                link.control(&ControlToShell::CaptureDone {
                    capture_for: key.capture_for(),
                })?;
                return Ok(None);
            }
            Outcome::Held if capture.generation.is_none() => {
                retire(self.holds.screen.as_ref(), key, generation);
                NoScreen::Uncaptured
            }
            Outcome::Held | Outcome::Retired => return Ok(None),
            _ if capture.generation != generation => return Ok(None),
            Outcome::Sealed(context) if live => {
                let capture = self.holds.typed.capture.take().expect("the live capture");
                return Ok(Some(self.typed_handover(capture, context)));
            }
            Outcome::Sealed(_) | Outcome::Closed(Closed::Refused(Refusal::Expired)) => {
                if generation.is_some() {
                    retire(self.holds.screen.as_ref(), key, generation);
                }
                NoScreen::Uncaptured
            }
            Outcome::Closed(Closed::Refused(Refusal::DisplayChanged)) => NoScreen::DisplayChanged,
            Outcome::Closed(Closed::Refused(Refusal::Mirrored)) => NoScreen::Mirrored,
            Outcome::Closed(Closed::Refused(Refusal::NotPermitted)) => NoScreen::NotPermitted,
            Outcome::Closed(_) | Outcome::Unsupported => NoScreen::Uncaptured,
        };
        let capture = self.holds.typed.capture.take().expect("the live capture");
        Ok(Some(self.capture_refused(&capture, why)))
    }

    /// A captured turn's refusal: one whose held frame answered its lease owes no other answer.
    fn capture_refused(&mut self, capture: &Capture, why: NoScreen) -> Input {
        let refused = self.typed_refused(&capture.typed, Err(why));
        if capture.answered {
            Input::TypedRefused {
                turn: capture.typed.turn,
                thread: capture.typed.thread,
                reason: why.reason(),
            }
        } else {
            refused
        }
    }

    /// Hands a sealed picture to its turn, for the recipient its read pinned, after the checks
    /// again: a stop or lapse meanwhile, the offer and gate, and its sign-in. A refused picture is
    /// dropped, which zeroes it.
    fn typed_handover(&mut self, capture: Capture, context: ScreenContext) -> Input {
        let Capture {
            typed,
            snapshot,
            recipient,
            ..
        } = capture;
        match self.typed_recipient(&typed, &snapshot) {
            Ok(_) => {
                let (ink, geometry) = (context.ink(), context.geometry());
                Input::TypedPicture(Box::new(TypedPicture {
                    snapshot,
                    text: typed.text,
                    screen: Screen::Picture(context.into_jpeg(), ink, geometry),
                    recipient,
                    picked: crate::coordinator::Picked::Screen,
                    sent_on: typed.sent_on,
                }))
            }
            verdict => {
                drop(context);
                self.typed_refused(&typed, verdict.and(Err(NoScreen::OtherModel)));
                // Its seal followed the held frame, which answered the lease.
                Input::TypedRefused {
                    turn: typed.turn,
                    thread: typed.thread,
                    reason: None,
                }
            }
        }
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
    /// choice once there is one, else the model that offer named.
    fn typed_offered(
        &self,
        typed: &TypedTurn,
        choice: Option<&kumochi_protocol::message::ModelChoice>,
    ) -> Result<(), NoScreen> {
        let named = self
            .offer_standing(Some(typed.release.notice))
            .and_then(|sent| sent.for_typed().ok())
            .ok_or(NoScreen::Unoffered)?;
        let read = choice.map(|choice| (choice.connection, &choice.model));
        let gate = self.display_gate(read.or(Some((named.connection, named.slug))));
        match gate.for_typed() {
            Ok(_) => Ok(()),
            Err(off) => Err(NoScreen::Gate(off)),
        }
    }

    /// After the read and again at hand-over: Delete everything fenced meanwhile, which a read
    /// that is out doesn't hold back; a stop or lapse meanwhile, the offer and gate again,
    /// the read choice as the offer's own and the one its words were sent on to, and its sign-in.
    fn typed_recipient(
        &self,
        typed: &TypedTurn,
        snapshot: &TypedSnapshot,
    ) -> Result<PictureRecipient, NoScreen> {
        if self.coordinator.erasing().is_some() {
            return Err(NoScreen::Erasing);
        }
        self.holds.typed.live_turn(typed.turn)?;
        self.holds.typed.live_lease(typed.release.lease)?;
        let choice = snapshot.defaults.choice.as_ref();
        self.typed_offered(typed, choice)?;
        let offered = self.holds.screen_sent.as_ref().is_some_and(|(sent, _)| {
            sent.for_typed().is_ok_and(|offer| {
                choice.is_some_and(|choice| {
                    choice.connection == offer.connection && choice.model == *offer.slug
                })
            })
        });
        let sent_on = typed.sent_on.as_ref().is_none_or(|to| {
            choice
                .is_some_and(|choice| choice.connection == to.connection && choice.model == to.slug)
        });
        if !offered || !sent_on {
            return Err(NoScreen::OtherModel);
        }
        self.coordinator
            .typed_recipient(snapshot)
            .ok_or(NoScreen::NotRead)
    }

    /// Ends `typed`'s admission with `verdict`, and what the core handles for it: its in-order
    /// refusal, which answers its capture.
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
        let reason = verdict.as_ref().err().and_then(|why| why.reason());
        #[cfg(test)]
        {
            self.holds.typed.last = Some(verdict);
        }
        #[cfg(not(test))]
        drop(verdict);
        Input::ScreenTurn {
            turn: typed.turn,
            thread: typed.thread,
            reason,
        }
    }
}
