//! A hold's screen part: its task, the events that bring the task's answers back, and the
//! release a capturing part owes the worker when it closes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kumochi_protocol::geometry::{DisplayId, PhysicalPoint};
use kumochi_protocol::message::{
    CaptureFailure, CaptureFor, ConnectionKind, ControlToBrain, ControlToShell, LeaseGeneration,
    ModelSlug, NoticeRevision, ScreenHolds,
};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::{Kind, NoScreen};
use crate::context::{Screen, ScreenClass};
use crate::coordinator::{CaptureKey, HoldKey};
use crate::runtime::screen_gate::{Consent, picture_gate};
use crate::runtime::{Full, Link};
use crate::screen::{
    CaptureDeadline, Closed, Generation, HoldClient, MAX_TTL, MarkDetail, Refusal, ReleaseInk,
    ScreenContext,
};

/// How long the shell's exclusion lease keeps Kumochi's windows out of a capture.
// shortcut: a copy of shell-core's `exclusion::machine::LIFETIME`; move both to the protocol when
// either changes.
const EXCLUSION_LEASE: Duration = Duration::from_secs(3);

/// The oldest a recognition can be when its screen part starts: the worker's ticket ends no later
/// than the deadline it carries, `MAX_TTL` from the start, so within the lease, which was taken no
/// earlier than the recognition.
pub(super) const LATEST_START: Duration = EXCLUSION_LEASE.saturating_sub(MAX_TTL);

/// `None` is a voice hold, until its own model turns out not to see. A screen hold starts at `Armed`
/// and then `Capturing` from its release; its run takes what it ends with, and every other closer
/// leaves `Closed` or `Discarded`.
pub(super) enum ScreenPart {
    None,
    /// A screen hold before its release: nothing captured, no lease and no ticket.
    Armed,
    /// A screen hold's capture from its release. `generation` is the worker that captured, once
    /// one answered. `stop` tells the hold's task that the part closed. `until` is its ticket's
    /// deadline, which also bounds how long the hold's words wait for its picture.
    Capturing {
        generation: Option<Generation>,
        stop: Arc<AtomicBool>,
        until: Instant,
    },
    Ready(ScreenContext),
    Closed(ScreenClass),
    /// A ready image dropped, and so zeroed, because its hold ended without a run, or any part the
    /// user's switch closed: its run gets no image and no line.
    Discarded,
}

impl std::fmt::Debug for ScreenPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Armed => f.write_str("Armed"),
            Self::Capturing { generation, .. } => f
                .debug_struct("Capturing")
                .field("generation", generation)
                .finish_non_exhaustive(),
            Self::Ready(_) => f.write_str("Ready"),
            Self::Closed(class) => f.debug_tuple("Closed").field(class).finish(),
            Self::Discarded => f.write_str("Discarded"),
        }
    }
}

/// One answer from the capture `key`'s task, from the worker `generation` once one captured.
pub(in crate::runtime) struct ScreenEvent {
    pub(super) key: CaptureKey,
    pub(super) generation: Option<Generation>,
    pub(super) deadline: CaptureDeadline,
    pub(super) outcome: Outcome,
}

/// What the task got: the worker holds the frame, the image, or why there's none.
pub(super) enum Outcome {
    Held,
    Sealed(ScreenContext),
    /// The worker's answer, or the loss, that ended the task.
    Closed(Closed),
    /// The worker's release or confirmed exit after a pre-`Held` cancellation.
    Retired,
    /// The worker's system can't capture the display; the part closes `NotReady` and the brain
    /// remembers it until it restarts, across shell reconnects.
    Unsupported,
}

pub(super) enum ScreenAcceptance {
    None,
    Held,
    Sealed,
    Closed,
}

impl std::fmt::Debug for ScreenEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let outcome = match &self.outcome {
            Outcome::Held => "Held",
            Outcome::Sealed(_) => "Sealed",
            Outcome::Closed(_) => "Closed",
            Outcome::Retired => "Retired",
            Outcome::Unsupported => "Unsupported",
        };
        f.debug_struct("ScreenEvent")
            .field("key", &self.key)
            .field("generation", &self.generation)
            .field("outcome", &outcome)
            .finish_non_exhaustive()
    }
}

/// What a hold's task captures: the display under `point`, which the shell named `display`, drawn after `excluded`, with `ink`
/// to paint.
pub(super) struct Aim {
    pub(super) point: PhysicalPoint,
    pub(super) display: Option<DisplayId>,
    pub(super) excluded: u64,
    pub(super) ink: ReleaseInk,
    pub(super) detail: MarkDetail,
}

pub(super) struct Publication {
    key: HoldKey,
    lease: LeaseGeneration,
    deadline: CaptureDeadline,
    end: PublicationEnd,
}

#[derive(Clone, Copy)]
pub(super) enum PublicationEnd {
    Raw,
    Seal,
    CancelledBeforeRaw,
    CancelledAfterRaw,
}

impl Publication {
    pub(super) fn new(
        key: HoldKey,
        lease: LeaseGeneration,
        deadline: CaptureDeadline,
        end: PublicationEnd,
    ) -> Self {
        Self {
            key,
            lease,
            deadline,
            end,
        }
    }

    fn failure(&self) -> ControlToShell {
        ControlToShell::CaptureFailed {
            capture_for: CaptureFor::Gesture(self.key.gesture),
            reason: CaptureFailure::Unavailable,
        }
    }
}

impl super::Holds {
    pub(super) fn publication_deadline(&self) -> Option<Instant> {
        self.publication.as_ref().map(|publication| {
            if matches!(publication.end, PublicationEnd::CancelledAfterRaw) {
                Instant::now()
            } else {
                publication.deadline.until + EXCLUSION_LEASE - MAX_TTL
            }
        })
    }

    pub(super) fn publication_due(&mut self) -> Option<ControlToShell> {
        self.publication_deadline()
            .filter(|deadline| Instant::now() >= *deadline)?;
        let publication = self.publication.take()?;
        if self
            .pending
            .as_ref()
            .is_some_and(|hold| hold.key == publication.key)
        {
            self.retire_waiting();
        }
        Some(publication.failure())
    }

    /// Starts the pending hold `key`'s screen part on `aim` from `Armed`. A hold that isn't
    /// pending, isn't armed, has no worker client, or on a platform that can't capture a display
    /// gets none.
    pub(super) fn start(
        &mut self,
        key: HoldKey,
        aim: Aim,
        lease: LeaseGeneration,
        deadline: CaptureDeadline,
    ) -> bool {
        if self.publication.is_some() || self.typed.capturing() {
            return false;
        }
        let (Some(client), Some(hold)) = (&self.screen, &mut self.pending) else {
            return false;
        };
        if hold.key != key || !self.display_capture || !matches!(hold.screen, ScreenPart::Armed) {
            return false;
        }
        let stop = Arc::<AtomicBool>::default();
        let end = match &aim.ink {
            ReleaseInk::Visible(ink) if !ink.path.points().is_empty() => PublicationEnd::Seal,
            _ => PublicationEnd::Raw,
        };
        self.publication = Some(Publication::new(key, lease, deadline, end));
        hold.screen = ScreenPart::Capturing {
            generation: None,
            stop: Arc::clone(&stop),
            until: deadline.until,
        };
        drop(tokio::spawn(work(
            Arc::clone(client),
            CaptureKey::Hold(key),
            aim,
            deadline,
            self.screen_time_left,
            stop,
            self.screen_events.clone(),
        )));
        true
    }

    /// Arms the pending hold `key`'s screen part under offer `notice`; false when it isn't
    /// pending or has a part.
    pub(super) fn arm_screen(
        &mut self,
        key: HoldKey,
        recipient: (ConnectionKind, ModelSlug),
        notice: Option<NoticeRevision>,
    ) -> bool {
        let Some(hold) = self.pending.as_mut().filter(|hold| hold.key == key) else {
            return false;
        };
        if !matches!(hold.screen, ScreenPart::None) {
            return false;
        }
        hold.screen = ScreenPart::Armed;
        hold.screen_recipient = Some(recipient);
        hold.armed_notice = notice;
        true
    }

    /// Closes the pending hold `key`'s armed part as `part`, after a release that started
    /// nothing; any other part is left as it is.
    pub(super) fn close_armed(&mut self, key: HoldKey, part: ScreenPart) {
        if let Some(hold) = self.pending.as_mut().filter(|hold| hold.key == key)
            && matches!(hold.screen, ScreenPart::Armed)
        {
            tracing::info!(closed = ?part, "hold screen part closed");
            hold.screen = part;
        }
    }

    /// Takes a task's answer into the capturing part it belongs to and drops any other: a dropped
    /// image zeroes, and a dropped `Held` retires its frame.
    pub(super) fn screen_event(&mut self, event: ScreenEvent) -> ScreenAcceptance {
        let ScreenEvent {
            key,
            generation,
            deadline,
            outcome,
        } = event;
        let waiting = self
            .pending
            .as_mut()
            .filter(|hold| CaptureKey::Hold(hold.key) == key);
        let Some(hold) = waiting.filter(|hold| capturing(&hold.screen)) else {
            if matches!(outcome, Outcome::Held) {
                retire(self.screen.as_ref(), key, generation);
            }
            return ScreenAcceptance::None;
        };
        let ScreenPart::Capturing {
            generation: holder,
            stop,
            ..
        } = &mut hold.screen
        else {
            return ScreenAcceptance::None;
        };
        let expired = Closed::Refused(Refusal::Expired);
        match outcome {
            Outcome::Held
                if holder.is_none()
                    && generation.is_some()
                    && deadline.is_live(self.screen_time_left) =>
            {
                *holder = generation;
                return ScreenAcceptance::Held;
            }
            Outcome::Held if holder.is_none() => {
                stop.store(true, Ordering::SeqCst);
                hold.screen = ScreenPart::Closed(class(expired));
                retire(self.screen.as_ref(), key, generation);
                return ScreenAcceptance::Closed;
            }
            Outcome::Held | Outcome::Retired => return ScreenAcceptance::None,
            _ if *holder != generation => return ScreenAcceptance::None,
            Outcome::Sealed(context) if deadline.is_live(self.screen_time_left) => {
                tracing::info!("hold screen part sealed");
                hold.screen = ScreenPart::Ready(context);
                return ScreenAcceptance::Sealed;
            }
            Outcome::Closed(Closed::Lost(_)) if generation.is_none() => self.retire_waiting(),
            Outcome::Sealed(_) | Outcome::Closed(Closed::Refused(Refusal::Expired)) => {
                tracing::info!(closed = ?expired, "hold screen part closed");
                hold.screen = ScreenPart::Closed(class(expired));
                if generation.is_some() {
                    retire(self.screen.as_ref(), key, generation);
                }
            }
            Outcome::Closed(closed) => {
                tracing::info!(?closed, "hold screen part closed");
                hold.screen = ScreenPart::Closed(class(closed));
            }
            Outcome::Unsupported => {
                let closed = Closed::Refused(Refusal::Unsupported);
                tracing::info!(?closed, "hold screen part closed");
                hold.screen = ScreenPart::Closed(ScreenClass::NotReady);
            }
        }
        ScreenAcceptance::Closed
    }

    pub(super) fn screen_answer(
        &mut self,
        event: ScreenEvent,
    ) -> (ScreenAcceptance, Option<ControlToShell>) {
        let key = event.key;
        let capture_ended = match event.outcome {
            Outcome::Held => event.generation.is_some(),
            Outcome::Closed(Closed::Lost(_)) | Outcome::Sealed(_) => false,
            Outcome::Closed(_) | Outcome::Unsupported => event.generation.is_none(),
            Outcome::Retired => true,
        };
        let refused = Closed::Refused(Refusal::NotPermitted);
        let refused = matches!(&event.outcome, Outcome::Closed(closed) if *closed == refused);
        let accepted = self.screen_event(event);
        let terminal = self
            .publication
            .take_if(|publication| {
                if CaptureKey::Hold(publication.key) != key {
                    return false;
                }
                match publication.end {
                    PublicationEnd::Raw => {
                        matches!(accepted, ScreenAcceptance::Held | ScreenAcceptance::Closed)
                    }
                    PublicationEnd::Seal => matches!(
                        accepted,
                        ScreenAcceptance::Sealed | ScreenAcceptance::Closed
                    ),
                    PublicationEnd::CancelledBeforeRaw => capture_ended,
                    PublicationEnd::CancelledAfterRaw => true,
                }
            })
            .map(|publication| match (publication.end, &accepted) {
                (PublicationEnd::Raw, ScreenAcceptance::Held)
                | (PublicationEnd::Seal, ScreenAcceptance::Sealed) => ControlToShell::CaptureDone {
                    capture_for: key.capture_for(),
                },
                // The system's refusal is the capture's own end, told whether or not a run follows.
                (_, ScreenAcceptance::Closed) if refused => ControlToShell::CaptureFailed {
                    capture_for: key.capture_for(),
                    reason: CaptureFailure::NotPermitted,
                },
                _ => publication.failure(),
            });
        (accepted, terminal)
    }

    /// Closes the pending hold's screen part for a hold that ends without a run.
    pub(super) fn close_screen(&mut self) {
        self.retire_waiting();
        if let Some(hold) = &mut self.pending
            && matches!(hold.screen, ScreenPart::Ready(_))
        {
            tracing::info!(closed = "hold ended", "hold screen part closed");
            hold.screen = ScreenPart::Discarded;
        }
    }

    /// Closes the pending hold's screen part as `class`, or with no line when there's none,
    /// whatever it reached: a waiting frame is retired, and an image dropped and zeroed.
    pub(super) fn close_screen_as(&mut self, class: Option<ScreenClass>) {
        self.retire_waiting();
        if let Some(hold) = &mut self.pending
            && !matches!(hold.screen, ScreenPart::None)
        {
            if matches!(hold.screen, ScreenPart::Ready(_)) {
                tracing::info!(closed = ?class, "hold screen part closed");
            }
            hold.screen = class.map_or(ScreenPart::Discarded, ScreenPart::Closed);
        }
    }

    /// The pending hold's own model can't be sent images: its turn says so, even when the shell knew
    /// and sent a voice hold. From here it follows the show-screen setting as a screen hold does.
    pub(super) fn model_cant_see(&mut self) {
        self.close_screen_as(Some(ScreenClass::ModelCantSee));
        if let Some(hold) = &mut self.pending {
            hold.kind = Kind::Screen;
            hold.screen = ScreenPart::Closed(ScreenClass::ModelCantSee);
        }
    }

    pub(super) fn lease_lapsed(&mut self, lapsed: LeaseGeneration) -> bool {
        let Some(publication) = self.publication.as_ref().filter(|p| p.lease == lapsed) else {
            return false;
        };
        if self
            .pending
            .as_ref()
            .is_some_and(|hold| hold.key == publication.key)
        {
            self.retire_waiting();
        }
        true
    }

    /// What the pending hold's screen part hands its run. A part still capturing closes first, and
    /// an armed one is `NotReady`.
    pub(super) fn submit_screen(&mut self) -> Option<Screen> {
        self.retire_waiting();
        let hold = self.pending.as_mut()?;
        let choice = hold
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.defaults.choice.as_ref());
        if matches!(hold.screen, ScreenPart::Ready(_)) && !hold.matches_screen_recipient(choice) {
            tracing::info!(closed = ?ScreenClass::NotReady, "hold screen part closed");
            hold.screen = ScreenPart::Closed(ScreenClass::NotReady);
        }
        match std::mem::replace(&mut hold.screen, ScreenPart::None) {
            ScreenPart::Ready(context) => {
                let (ink, geometry) = (context.ink(), context.geometry());
                Some(Screen::Picture(context.into_jpeg(), ink, geometry))
            }
            ScreenPart::Closed(class) => Some(Screen::PictureNotIncluded(class)),
            ScreenPart::Armed => Some(Screen::PictureNotIncluded(ScreenClass::NotReady)),
            ScreenPart::None | ScreenPart::Capturing { .. } | ScreenPart::Discarded => None,
        }
    }

    /// A capturing part may hold a frame in the worker, so it closes as `NotReady`, its task is
    /// stopped, and the worker is told to release it.
    fn retire_waiting(&mut self) {
        let Some(hold) = &mut self.pending else {
            return;
        };
        let ScreenPart::Capturing {
            generation, stop, ..
        } = &hold.screen
        else {
            return;
        };
        stop.store(true, Ordering::SeqCst);
        let generation = *generation;
        tracing::info!(closed = "still waiting", "hold screen part closed");
        hold.screen = ScreenPart::Closed(ScreenClass::NotReady);
        let key = CaptureKey::Hold(hold.key);
        let report = self
            .publication
            .as_mut()
            .filter(|p| p.key == hold.key)
            .and_then(|p| {
                if generation.is_some() {
                    p.end = PublicationEnd::CancelledAfterRaw;
                    None
                } else {
                    p.end = PublicationEnd::CancelledBeforeRaw;
                    Some((self.screen_events.clone(), p.deadline))
                }
            });
        retire_frame(self.screen.as_ref(), key, generation, report);
    }
}

impl crate::runtime::Brain {
    pub(super) fn mark_detail(&self) -> MarkDetail {
        if self.config.drawing_tuning().mark_text.is_zero() {
            MarkDetail::Skip
        } else {
            MarkDetail::Pack
        }
    }

    /// Arms the admitted screen hold `key` for the model its offer named, while that offer still
    /// holds, since the shell's state may lag. It captures nothing until its release. One whose
    /// offer is gone never captures, and its turn says why unless the user turned sharing off.
    pub(super) fn hold_arm(
        &mut self,
        key: HoldKey,
        notice: Option<NoticeRevision>,
    ) -> Result<(), NoScreen> {
        let Some((connection, slug)) = self.offer_named(notice) else {
            if self.show_screen_enabled()
                && let Some(hold) = self.holds.pending.as_mut().filter(|hold| hold.key == key)
            {
                hold.screen = NoScreen::Unoffered.part();
            }
            return Err(NoScreen::Unoffered);
        };
        let recipient = (connection, slug.clone());
        if !self.holds.arm_screen(key, recipient, notice) {
            return Err(NoScreen::NotStarted);
        }
        Ok(())
    }

    /// Takes the shell's `ScreenRelease` for the gesture of `key`. A release for a hold whose
    /// capture may still run is dropped unanswered: the answer would end that capture's lease, so
    /// the release's own lease is left to lapse. Any other that starts nothing is answered
    /// `CaptureFailed`, which ends its lease, and closes an armed part.
    pub(super) fn screen_release(
        &mut self,
        key: HoldKey,
        message: &ControlToBrain,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        let detail = self.mark_detail();
        let (lease, t_qpc, notice, aim) = match message {
            ControlToBrain::ScreenRelease {
                lease,
                t_qpc,
                excluded_qpc,
                pointer,
                path,
                notice,
                ..
            } => (
                *lease,
                *t_qpc,
                *notice,
                Aim {
                    point: pointer.0,
                    display: None,
                    excluded: *excluded_qpc,
                    ink: path.clone().into(),
                    detail,
                },
            ),
            ControlToBrain::ScreenReleaseVisible {
                lease,
                t_qpc,
                excluded_qpc,
                pointer,
                display,
                ink,
                notice,
                ..
            } => (
                *lease,
                *t_qpc,
                *notice,
                Aim {
                    point: pointer.0,
                    display: *display,
                    excluded: *excluded_qpc,
                    ink: ReleaseInk::Visible(ink.as_ref().clone()),
                    detail,
                },
            ),
            _ => return Ok(()),
        };
        self.holds.typed.seen(lease);
        if self
            .holds
            .publication
            .as_ref()
            .is_some_and(|p| p.key == key)
            || self.holds.pending.as_ref().is_some_and(|hold| {
                hold.key == key && matches!(hold.screen, ScreenPart::Capturing { .. })
            })
        {
            tracing::info!("hold screen release dropped");
            return Ok(());
        }
        let started = if aim.ink.valid_for(aim.point) {
            self.hold_release(key, (lease, t_qpc), aim, notice)
        } else {
            Err(NoScreen::InvalidPath)
        };
        tracing::info!(?started, "hold screen released");
        let Err(refused) = started else {
            return Ok(());
        };
        self.holds.close_armed(key, refused.part());
        link.control(&ControlToShell::CaptureFailed {
            capture_for: CaptureFor::Gesture(key.gesture),
            reason: CaptureFailure::Unavailable,
        })
    }

    /// Starts the armed screen hold `key`'s capture of what `aim` names: the gate again,
    /// then the release stamp's age, then the exclusion stamp,
    /// which can't be earlier than the release or later than now. The ticket's deadline bounds
    /// the seal too, which the worker runs to its end with nothing else answered meanwhile: an
    /// overrun closes the part `NotReady`, and its retire waits behind the seal.
    fn hold_release(
        &mut self,
        key: HoldKey,
        (lease, t_qpc): (LeaseGeneration, u64),
        aim: Aim,
        notice: Option<NoticeRevision>,
    ) -> Result<(), NoScreen> {
        let Some(hold) = self.holds.pending.as_ref().filter(|hold| {
            hold.key == key
                && !hold.cancel.load(Ordering::SeqCst)
                && matches!(hold.screen, ScreenPart::Armed)
        }) else {
            return Err(NoScreen::NotArmed);
        };
        if notice != hold.armed_notice || notice != self.holds.notice {
            return Err(NoScreen::Unoffered);
        }
        if let Err(off) = self.offered().0.for_hold() {
            return Err(NoScreen::Gate(off));
        }
        let armed = hold
            .screen_recipient
            .as_ref()
            .map(|(connection, slug)| (*connection, slug));
        if self.offer_named(notice) != armed {
            return Err(NoScreen::Unoffered);
        }
        // A recipient not read yet may be another model's: nothing starts until it is.
        if hold.snapshot.as_ref().is_none_or(|snapshot| {
            !hold.matches_screen_recipient(snapshot.defaults.choice.as_ref())
        }) {
            return Err(NoScreen::NotArmed);
        }
        if self.coordinator.erasing().is_some() {
            return Err(NoScreen::Erasing);
        }
        // Read before the age, so the ticket can only end sooner than the check allows.
        let deadline = CaptureDeadline::after(MAX_TTL);
        self.stamps(t_qpc, aim.excluded)?;
        if !self.holds.start(key, aim, lease, deadline) {
            return Err(NoScreen::NotStarted);
        }
        Ok(())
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

    /// Whether a screen hold for `recipient`, or a typed message that asks, may show the model the
    /// screen now, or why not.
    pub(super) fn display_gate(
        &self,
        recipient: Option<(ConnectionKind, &ModelSlug)>,
    ) -> ScreenHolds {
        let typed = self.holds.typed.on() && self.show_screen_settled_off();
        let consent = Consent::new(self.show_screen_enabled(), typed);
        picture_gate(
            &self.coordinator,
            recipient,
            self.holds.can_capture_display(),
            consent,
        )
    }
}

/// Whether `part` has a capture under way, whose answers it takes.
pub(super) fn capturing(part: &ScreenPart) -> bool {
    matches!(part, ScreenPart::Capturing { .. })
}

/// The hold's screen work by its deadline: capture, then seal. Each answer goes
/// back as an event, and a frame the task can't hand on is retired with the worker that holds it.
pub(super) async fn work(
    client: Arc<HoldClient>,
    key: CaptureKey,
    aim: Aim,
    deadline: CaptureDeadline,
    left_until: fn(u64) -> Option<Duration>,
    stop: Arc<AtomicBool>,
    events: mpsc::Sender<ScreenEvent>,
) {
    let report = |generation, outcome| {
        events.send(ScreenEvent {
            key,
            generation,
            deadline,
            outcome,
        })
    };
    let Aim {
        point,
        display,
        excluded,
        ink,
        detail,
    } = aim;
    let captured = client
        .display(key.into(), point, display, excluded, ink, deadline)
        .await;
    let held = match captured {
        Ok(held) => held,
        Err(closed) => {
            if report(None, ending(closed)).await.is_err() {
                tracing::debug!("a held screen answer came after its brain");
            }
            return;
        }
    };
    let generation = Some(held.generation);
    if report(generation, Outcome::Held).await.is_err() || stop.load(Ordering::SeqCst) {
        release(&client, key, generation).await;
        return;
    }
    let expired = Closed::Refused(Refusal::Expired);
    let outcome = if deadline.is_live(left_until) {
        match client.seal(held, deadline.until, detail).await {
            Ok(context) => Outcome::Sealed(context),
            Err(closed) => {
                if closed != expired {
                    release(&client, key, generation).await;
                }
                ending(closed)
            }
        }
    } else {
        Outcome::Closed(expired)
    };
    let needs_release = matches!(outcome, Outcome::Closed(closed) if closed == expired);
    if report(generation, outcome).await.is_err() {
        tracing::debug!("a held screen answer came after its brain");
        if needs_release {
            release(&client, key, generation).await;
        }
    }
}

/// Tells the worker to release `key`'s frame in the background; `holder` is the worker that
/// captured it, when one answered.
pub(super) fn retire(
    client: Option<&Arc<HoldClient>>,
    key: CaptureKey,
    holder: Option<Generation>,
) {
    retire_frame(client, key, holder, None);
}

fn retire_frame(
    client: Option<&Arc<HoldClient>>,
    key: CaptureKey,
    holder: Option<Generation>,
    report: Option<(mpsc::Sender<ScreenEvent>, CaptureDeadline)>,
) {
    // No runtime means the brain is shutting down, and its job ends the worker.
    let (Some(client), Ok(runtime)) = (client, tokio::runtime::Handle::try_current()) else {
        return;
    };
    let client = Arc::clone(client);
    drop(runtime.spawn(async move {
        if release(&client, key, holder).await
            && let Some((events, deadline)) = report
            && events
                .send(ScreenEvent {
                    key,
                    generation: holder,
                    deadline,
                    outcome: Outcome::Retired,
                })
                .await
                .is_err()
        {
            tracing::debug!("a screen retirement answer came after its brain");
        }
    }));
}

async fn release(client: &HoldClient, key: CaptureKey, holder: Option<Generation>) -> bool {
    if client
        .retire(key.into(), holder, Instant::now() + MAX_TTL)
        .await
        .is_err()
    {
        tracing::debug!("a held screen frame's release wasn't shown");
        return false;
    }
    true
}

/// How an answer that isn't the one asked for ends the part. A system that can't capture is told
/// apart, so the brain can stop offering screen holds.
pub(super) fn ending(closed: Closed) -> Outcome {
    if closed == Closed::Refused(Refusal::Unsupported) {
        Outcome::Unsupported
    } else {
        Outcome::Closed(closed)
    }
}

/// The class of the answer that ends a part. Every refusal is named, so a new one doesn't
/// compile until it has a class.
pub(super) fn class(closed: Closed) -> ScreenClass {
    let refusal = match closed {
        Closed::Busy | Closed::Fault(_) | Closed::Lost(_) => return ScreenClass::NotReady,
        Closed::Refused(refusal) => refusal,
    };
    match refusal {
        Refusal::Expired | Refusal::Unsupported | Refusal::Layout => ScreenClass::NotReady,
        Refusal::NotPermitted => ScreenClass::NotPermitted,
        Refusal::Reused => {
            debug_assert!(false, "a hold's ticket or walk was spent twice");
            ScreenClass::NotReady
        }
        Refusal::NoWindow => ScreenClass::NothingThere,
        Refusal::Mirrored => ScreenClass::Mirrored,
        Refusal::Minimized
        | Refusal::Cloaked
        | Refusal::Elevated
        | Refusal::Protected
        | Refusal::Excluded => ScreenClass::CantShare,
        Refusal::Unmasked | Refusal::Ambiguous => ScreenClass::Unreadable,
        // A frame wider or taller than its side cap is refused as `Invalid`.
        Refusal::TooLarge | Refusal::Invalid => ScreenClass::TooLarge,
        Refusal::WindowChanged | Refusal::DisplayChanged | Refusal::Stale => ScreenClass::Changed,
    }
}
