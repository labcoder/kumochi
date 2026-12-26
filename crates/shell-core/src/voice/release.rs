//! The hold owner's release: a hold that shows the screen comes back as a [`Cover`] the host
//! answers by covering presence, then as a [`Watch`] it answers by starting the screen watch,
//! before the one `ScreenRelease` goes. Whatever stops it short leaves the hold voice only, and
//! its line says why (voice.md).

use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PointerPath, VisibleTrail};
use kumochi_protocol::message::{GestureId, LeaseGeneration};

use super::line::Sampler;
use super::owner::{Ctx, Owner, Step, Steps};
use super::{FailureReason, FailureStage, Offer, Release, Stamp, VoiceOnly};
use crate::link::Session;
use crate::presence::exclusion::machine::Error;
use crate::runs::{HoldInk, HoldRelease, ScreenTarget};
use crate::strings::Text;

/// What a release rechecks, read fresh from the host at each check.
pub trait Live {
    /// The release's input is still continuous, and the talk Esc trusted.
    fn input_continuous(&self) -> bool;
    fn lease_live(&self, lease: LeaseGeneration) -> bool;
}

/// What a release reads of the host's settings, sampled before the call.
pub struct Screen<'a> {
    /// What the target runs on for the screen.
    pub inputs: ScreenTarget<'a>,
    pub show: Option<bool>,
    /// The offer the host would publish now; it is published only if the release asks.
    pub offer: Option<Offer>,
}

/// A screen release waiting for the host to settle the line and cover presence. No `Debug`: it
/// carries where the pointer was.
#[must_use]
pub struct Cover {
    pub gesture: GestureId,
    pub session: Session,
    pointer: PhysicalPoint,
    qpc: u64,
}

impl Cover {
    pub const fn pointer(&self) -> PhysicalPoint {
        self.pointer
    }
}

/// A covered release waiting for the host to start the screen watch.
#[must_use]
pub struct Watch {
    pub gesture: GestureId,
    session: Session,
    release: HoldRelease,
}

impl Owner<'_> {
    /// The hold's keys came up. The host answers a returned [`Cover`], whose settle then says
    /// the hold stops ([`Step::Stopping`]); its words wait until then. With no cover, the steps
    /// say it.
    #[expect(
        clippy::too_many_arguments,
        reason = "a release's own facts, each read once"
    )]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the gesture reported a cancel"
    )]
    pub fn released<L: Live>(
        &mut self,
        cx: &mut Ctx<'_>,
        gesture: GestureId,
        cancelled: bool,
        stamp: Stamp,
        qpc: u64,
        pointer: Option<PhysicalPoint>,
        screen: &Screen<'_>,
        live: Option<&L>,
    ) -> (Steps, Option<Cover>) {
        let mut steps = Steps::default();
        match self.state.release(gesture, cancelled, qpc, stamp) {
            Release::Refused(reason) => {
                tracing::debug!(stage = ?FailureStage::Release, ?reason, "held speech input refused");
            }
            Release::Cancel => self.end(cx, Text::HoldCancelled, None, &mut steps),
            Release::Released { screen: shows } => {
                if let Some((session, same)) = shows {
                    let live = live.filter(|_| same);
                    match self.screen(cx, gesture, pointer, screen, live) {
                        Some(pointer) => {
                            self.state.screen_releasing(gesture, true);
                            let cover = Cover {
                                gesture,
                                session,
                                pointer,
                                qpc,
                            };
                            return (steps, Some(cover));
                        }
                        None => steps.push(Step::StopLine),
                    }
                }
                steps.push(Step::Stopping(gesture));
            }
        }
        (steps, None)
    }

    /// Asks once whether the release still shows the screen, before any cover.
    fn screen<L: Live>(
        &self,
        cx: &mut Ctx<'_>,
        gesture: GestureId,
        pointer: Option<PhysicalPoint>,
        screen: &Screen<'_>,
        live: Option<&L>,
    ) -> Option<PhysicalPoint> {
        if live.is_none_or(|live| self.refusal(cx, gesture, None, live).is_some()) {
            cx.runs.hold_screen_refused(gesture);
            return None;
        }
        if !cx.runs.releases_screen(gesture, screen.inputs) {
            return None;
        }
        let gates = self.gates;
        match self
            .state
            .screen_release(screen.show, || gates.publish(screen.offer), pointer)
        {
            Ok(pointer) => Some(pointer),
            Err(VoiceOnly::TurnedOff) => {
                cx.runs.hold_screen_turned_off();
                None
            }
            Err(VoiceOnly::Refused(reason)) => {
                tracing::debug!(stage = ?FailureStage::Release, ?reason, "screen release refused; voice only");
                cx.runs.hold_screen_refused(gesture);
                None
            }
        }
    }

    /// The host stopped the line, returning `sampler`, then covered presence with `cover`'s
    /// lease and the input counter `read`, which stamps the cover after it; `None` when it has
    /// no counter. A ticket whose hold isn't live any more only gives its lease back; a live one
    /// that goes no further settles its release.
    pub fn covered(
        &mut self,
        cx: &mut Ctx<'_>,
        ticket: Cover,
        sampler: Option<Sampler>,
        cover: Option<(Result<LeaseGeneration, Error>, impl FnOnce() -> i64)>,
        target: ScreenTarget<'_>,
    ) -> (Steps, Option<Watch>) {
        self.covered_with(cx, ticket, cover, target, |pointer| {
            let path = sampler
                .filter(|sampler| {
                    let size = sampler.display();
                    [0, 1]
                        .into_iter()
                        .all(|axis| u32::try_from(pointer.0[axis]).is_ok_and(|at| at < size[axis]))
                })
                .map_or_else(
                    || PointerPath(Vec::new()),
                    |sampler| sampler.finish(pointer),
                );
            Some(HoldInk::Opaque(path))
        })
    }

    /// Settles a `NativeShell` release from the frame that really presented its trail, or leaves it
    /// voice only. It cannot substitute an opaque path. `ink` comes with the display it names.
    pub fn covered_visible(
        &mut self,
        cx: &mut Ctx<'_>,
        ticket: Cover,
        ink: Option<(VisibleTrail, Option<DisplayId>)>,
        cover: Option<(Result<LeaseGeneration, Error>, impl FnOnce() -> i64)>,
        target: ScreenTarget<'_>,
    ) -> (Steps, Option<Watch>) {
        self.covered_with(cx, ticket, cover, target, |pointer| {
            ink.filter(|(ink, _)| ink.display.0.contains(pointer))
                .map(|(ink, display)| HoldInk::Visible(ink, display))
        })
    }

    fn covered_with(
        &mut self,
        cx: &mut Ctx<'_>,
        ticket: Cover,
        cover: Option<(Result<LeaseGeneration, Error>, impl FnOnce() -> i64)>,
        target: ScreenTarget<'_>,
        ink: impl FnOnce(PhysicalPoint) -> Option<HoldInk>,
    ) -> (Steps, Option<Watch>) {
        let mut steps = Steps::default();
        let Cover {
            gesture,
            session,
            pointer,
            qpc,
        } = ticket;
        if !self.state.live(gesture) {
            if let Some((Ok(lease), _)) = cover {
                steps.push(Step::Revoke(lease));
            }
            return (steps, None);
        }
        let Some((cover, read)) = cover else {
            tracing::debug!(stage = ?FailureStage::Release, reason = ?FailureReason::CaptureClockUnavailable, "screen release refused; voice only");
            cx.runs.hold_screen_refused(gesture);
            self.settled(gesture, &mut steps);
            return (steps, None);
        };
        let stamped = cover.and_then(|lease| {
            let stamp = u64::try_from(read()).ok().filter(|stamp| *stamp > 0);
            // The brain never saw this lease, so releasing it is no lapse.
            if stamp.is_none() {
                steps.push(Step::Revoke(lease));
            }
            stamp.map(|stamp| (lease, stamp)).ok_or(Error::Exhausted)
        });
        let (lease, excluded_qpc) = match stamped {
            Ok(stamped) => stamped,
            Err(reason) => {
                tracing::debug!(stage = ?FailureStage::Release, ?reason, "screen release refused; voice only");
                cx.runs.hold_screen_refused(gesture);
                self.settled(gesture, &mut steps);
                return (steps, None);
            }
        };
        let Some(ink) = ink(pointer) else {
            cx.runs.hold_screen_refused(gesture);
            steps.push(release_failed(gesture, lease, FailureReason::StaleReceipt));
            self.settled(gesture, &mut steps);
            return (steps, None);
        };
        let release = HoldRelease {
            pointer,
            ink,
            lease,
            t_qpc: qpc,
            excluded_qpc,
        };
        if !cx.runs.releases_screen(gesture, target) {
            steps.push(release_failed(
                gesture,
                lease,
                FailureReason::ScreenReleaseNotDue,
            ));
            self.settled(gesture, &mut steps);
            return (steps, None);
        }
        let watch = Watch {
            gesture,
            session,
            release,
        };
        (steps, Some(watch))
    }

    /// Whether `watch`'s release may still go, or the guard that refuses it; the host starts the
    /// screen watch only if it may.
    /// # Errors
    /// The first guard that refuses the release.
    pub fn holds(
        &self,
        cx: &Ctx<'_>,
        watch: &Watch,
        live: &impl Live,
    ) -> Result<(), FailureReason> {
        self.refusal(cx, watch.gesture, Some(watch.release.lease), live)
            .map_or(Ok(()), Err)
    }

    /// The host started the screen watch, or says why it didn't or why the watch lapsed. The
    /// watch starts before the message is written: the brain takes the picture only once it reads
    /// it, so the sources are listening before the picture exists. Either way the release settles.
    pub fn watched(
        &mut self,
        cx: &mut Ctx<'_>,
        watch: Watch,
        started: Result<(), FailureReason>,
        live: &impl Live,
        target: ScreenTarget<'_>,
    ) -> Steps {
        let mut steps = Steps::default();
        let permitted = started.and_then(|()| self.holds(cx, &watch, live));
        let lease = watch.release.lease;
        let message = cx.runs.screen_release(watch.gesture, target, watch.release);
        let original = self.state.pending.as_ref().and_then(super::Hold::offer);
        let offered = original.is_some() && self.gates.offer_now() == original;
        let sent = permitted
            .and_then(|()| guard(offered, FailureReason::ScreenOfferChanged))
            .and_then(|()| message.ok_or(FailureReason::ScreenReleaseNotDue))
            .and_then(|message| {
                let sent = cx.link.send_control(&watch.session, message);
                guard(sent, FailureReason::ScreenReleaseSend)
            });
        match sent {
            Ok(()) => steps.push(Step::Leased(lease)),
            Err(reason) => steps.push(release_failed(watch.gesture, lease, reason)),
        }
        self.settled(watch.gesture, &mut steps);
        steps
    }

    /// The screen release went out or was refused: the hold's words may go, and it stops.
    fn settled(&mut self, gesture: GestureId, steps: &mut Steps) {
        self.state.screen_releasing(gesture, false);
        steps.push(Step::Stopping(gesture));
    }

    fn refusal(
        &self,
        cx: &Ctx<'_>,
        gesture: GestureId,
        lease: Option<LeaseGeneration>,
        live: &impl Live,
    ) -> Option<FailureReason> {
        self.state.refusal(
            gesture,
            || live.input_continuous() && cx.link.input_is(gesture),
            || {
                (
                    (cx.runs.thread(), cx.runs.revision()),
                    cx.link.choice_revision(),
                    cx.session,
                )
            },
            || lease.is_none_or(|lease| live.lease_live(lease)),
        )
    }
}

#[expect(clippy::fn_params_excessive_bools, reason = "the guard's own reading")]
fn guard(holds: bool, reason: FailureReason) -> Result<(), FailureReason> {
    if holds { Ok(()) } else { Err(reason) }
}

fn release_failed(gesture: GestureId, lease: LeaseGeneration, reason: FailureReason) -> Step {
    tracing::warn!(stage = ?FailureStage::Release, ?reason, "held speech input failed");
    Step::ReleaseFailed(gesture, lease)
}

#[cfg(test)]
#[path = "release_tests.rs"]
mod tests;
