//! A release's screen watch: from the covered capture to the watch that says the screen changed.

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{
    CaptureFor, ControlToBrain, GestureId, LeaseGeneration, RunOrigin,
};
use kumochi_shell_core::input::TalkHeld;
use kumochi_shell_core::link::Session;
use kumochi_shell_core::platform::screen_watch::Changed;
use kumochi_shell_core::presence::exclusion::machine::Error;
use kumochi_shell_core::voice::FailureReason;

use super::{Next, Owed, Scenes, Shell, hold};
use crate::drawing::{Bound, ReleaseTarget};
use crate::platform::capture::{Op as CaptureOp, Refusal, Reply, Route as Toward, Stand};
use crate::platform::erase::Page;

/// Whether the hold a capture is for was admitted as a screen hold, or a typed send's check
/// asked for the screen.
#[derive(Clone, Copy)]
pub(super) enum Admission {
    /// Only the tests ask for a capture no hold admitted.
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "every capture here is a screen hold's release")
    )]
    NoVoiceOwner,
    Screen(TalkHeld, Option<ReleaseTarget>),
    /// A typed send's: no talk key is down through it.
    Typed,
}

/// Where a capture's watch is, with the ticket of the hold's release it answers, if any: each
/// ticket lives in one phase, and the watch's one exit answers it.
pub(super) enum WatchPhase {
    Covering(TalkHeld, Option<hold::HoldCover>),
    Starting(Option<hold::HoldWatch>),
    Listening,
}

/// Kinds only: a ticket carries where the pointer went.
impl fmt::Debug for WatchPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (phase, ticket) = match self {
            Self::Covering(_, ticket) => ("Covering", ticket.is_some()),
            Self::Starting(ticket) => ("Starting", ticket.is_some()),
            Self::Listening => ("Listening", false),
        };
        f.debug_struct(phase).field("ticket", &ticket).finish()
    }
}

impl WatchPhase {
    /// The gesture whose release the phase's ticket answers.
    pub(super) fn gesture(&self) -> Option<GestureId> {
        match self {
            Self::Covering(_, ticket) => ticket.as_ref().map(hold::HoldCover::gesture),
            Self::Starting(ticket) => ticket.as_ref().map(hold::HoldWatch::gesture),
            Self::Listening => None,
        }
    }
}

#[derive(Debug)]
pub(super) struct ReleaseWatch {
    pub(super) lease: LeaseGeneration,
    pub(super) input: CaptureFor,
    pub(super) display: Changed,
    pub(super) unchanged: Unchanged,
    pub(super) phase: WatchPhase,
    pub(super) target: Option<ReleaseTarget>,
}

/// What says the screen hasn't changed since a release, chosen once per release.
#[derive(Debug)]
pub(super) enum Unchanged {
    /// shortcut: a refusing shell has no presenter, so its release watch starts and stops the
    /// sources on a bit of its own; this arm goes when drawings are on in every build (OSC-956).
    Own(Changed),
    /// The presenter owns the sources and the watch; the release watch only reads it.
    Presenter,
}

impl Unchanged {
    /// The release watch is over: a bit of the shell's own says so, and the presenter's watch
    /// outlives it.
    pub(super) fn lapse(&self) {
        if let Self::Own(changed) = self {
            changed.set();
        }
    }
}

#[derive(Debug)]
pub(crate) enum WatchAsk {
    Start {
        lease: LeaseGeneration,
        held: TalkHeld,
        changed: Changed,
    },
    Stop,
}

impl Shell {
    /// Begins the capture exclusion's lease for `input`, refused first unless it was `admitted`
    /// as a screen hold or a typed send, and asks the UI thread for its snapshots. The quit refuses it,
    /// and so does a typing panel only asked to open; a shown one is covered with the rest.
    pub(super) fn request_capture(
        &mut self,
        input: CaptureFor,
        admitted: Admission,
        now: Instant,
    ) -> Result<(), Refusal> {
        let (held, target) = match admitted {
            Admission::Screen(held, target) => (held, target),
            Admission::Typed => (TalkHeld::default(), None),
            Admission::NoVoiceOwner => return Err(Refusal::NoAdmission),
        };
        if self.quit || self.peek.is_none() {
            return Err(Refusal::Quitting);
        }
        // shortcut: the app window isn't one of the exclusion's slots yet, so nothing is captured
        // while it shows; cover it before screen holds are admitted.
        if self.page != Page::Hidden
            || self.tray.blocks_capture()
            || self.pulls.blocks_capture()
            || self.picking_image()
        {
            return Err(Refusal::Busy);
        }
        if self.panel_hiding()
            || self.window_hiding()
            || self.panel().is_some_and(|panel| !panel.shown)
            || self.popout().is_some_and(|window| !window.shown)
        {
            return Err(Refusal::TypingChanging);
        }
        if self.popout().is_some() {
            return Err(Refusal::WindowUnproved);
        }
        let Some(display) = self.display.as_ref().filter(|d| !d.is_set()) else {
            return Err(Refusal::NoWatch);
        };
        if self.watch_failed || !self.keys.heard() {
            return Err(Refusal::NoWatch);
        }
        let session = self
            .session
            .as_ref()
            .filter(|s| s.open())
            .map(Session::generation);
        let lease = self.capture.request(session, input, now)?;
        self.watch = Some(ReleaseWatch {
            lease,
            input,
            display: display.clone(),
            unchanged: match self.scenes {
                Scenes::Drawn(_) => Unchanged::Presenter,
                Scenes::Refused(_) => Unchanged::Own(Changed::default()),
            },
            phase: WatchPhase::Covering(held, None),
            target,
        });
        self.excluding(now);
        Ok(())
    }

    /// Whether `watch` still holds and its lease still protects capture, or the first reason
    /// it doesn't.
    pub(super) fn watch_current(
        &self,
        watch: &ReleaseWatch,
        now: Instant,
    ) -> Result<(), FailureReason> {
        self.watch_holds(watch)?;
        let live = self.session.as_ref().is_some_and(|s| {
            self.capture
                .live(s.generation(), watch.input, watch.lease, now)
        });
        if live {
            Ok(())
        } else {
            Err(FailureReason::ScreenLeaseLapsed)
        }
    }

    /// Whether nothing but the capture's own end can end `watch`, or the first thing that
    /// changed, failed or closed.
    fn watch_holds(&self, watch: &ReleaseWatch) -> Result<(), FailureReason> {
        let unchanged = match (&watch.unchanged, &self.scenes) {
            (Unchanged::Own(changed), _) => !changed.is_set(),
            // Before its release starts the watch there is nothing to read.
            _ if matches!(watch.phase, WatchPhase::Covering(..)) => true,
            (Unchanged::Presenter, Scenes::Drawn(drawings)) => {
                drawings.presenter().screen_unchanged()
            }
            (Unchanged::Presenter, Scenes::Refused(_)) => false,
        };
        let lapse = [
            (self.quit, FailureReason::ScreenQuit),
            (self.watch_failed, FailureReason::ScreenWatchNotStarted),
            (!self.keys.heard(), FailureReason::ScreenKeysLost),
            (watch.display.is_set(), FailureReason::ScreenDisplayChanged),
            (
                !unchanged
                    || watch.target.is_some_and(|target| {
                        !matches!(&self.scenes, Scenes::Drawn(drawings) if drawings.release_current(target))
                    }),
                FailureReason::ScreenWatchChanged,
            ),
            (
                !self.session.as_ref().is_some_and(Session::open),
                FailureReason::ScreenSessionClosed,
            ),
        ];
        lapse
            .into_iter()
            .find_map(|(lapsed, reason)| lapsed.then_some(reason))
            .map_or(Ok(()), Err)
    }

    #[cfg(test)]
    pub(super) fn ready_to_release(&self, lease: LeaseGeneration, now: Instant) -> bool {
        self.watch.as_ref().is_some_and(|watch| {
            watch.lease == lease
                && matches!(watch.phase, WatchPhase::Listening)
                && self.watch_current(watch, now).is_ok()
        })
    }

    /// Moves the watch on: a cover waits while it is acquired, and a granted one stamps its
    /// release and starts the screen watch. Its one exit, once the watch isn't current or its
    /// hold's gesture is over, answers the phase's ticket, stops a started watch and revokes.
    fn advance_watch(&mut self, now: Instant) {
        let Some(mut watch) = self.watch.take() else {
            return;
        };
        let live = (watch.phase.gesture()).is_none_or(|gesture| self.hold.state.live(gesture));
        if live
            && self.watch_holds(&watch).is_ok()
            && matches!(watch.phase, WatchPhase::Covering(..))
            && self.capture.stand() == Stand::Acquiring
        {
            self.watch = Some(watch);
            return;
        }
        let current = if live {
            self.watch_current(&watch, now)
        } else {
            Err(FailureReason::ScreenHoldEnded)
        };
        if current.is_ok() {
            if let WatchPhase::Covering(held, ticket) = watch.phase {
                let ticket = if let Some(ticket) = ticket {
                    let Some(covered) = self.hold_covered(ticket, Ok(watch.lease), now) else {
                        self.fade_picture(watch.input, now);
                        return self.capture.revoke();
                    };
                    Some(covered)
                } else {
                    None
                };
                if let CaptureFor::Turn(turn) = watch.input
                    && !self.typed_covered(turn)
                {
                    return self.capture.revoke();
                }
                match &watch.unchanged {
                    Unchanged::Own(changed) => {
                        let start = WatchAsk::Start {
                            lease: watch.lease,
                            held,
                            changed: changed.clone(),
                        };
                        self.owed.push(Owed::Next(Next::Watch(start)));
                    }
                    Unchanged::Presenter => {
                        let origin = match watch.input {
                            CaptureFor::Gesture(_) => {
                                (ticket.as_ref()).map(|ticket| RunOrigin::Hold {
                                    gesture: ticket.gesture(),
                                })
                            }
                            CaptureFor::Turn(turn) => Some(RunOrigin::Typed { turn }),
                        };
                        let after = self.chat.runs().newest_run();
                        self.drive(|driver| {
                            driver.marks_display();
                            driver.marks_released(origin, watch.lease, after, held, now);
                        });
                    }
                }
                watch.phase = WatchPhase::Starting(ticket);
            }
            self.watch = Some(watch);
            return;
        }
        let started = !matches!(watch.phase, WatchPhase::Covering(..));
        self.fade_picture(watch.input, now);
        match watch.phase {
            WatchPhase::Covering(_, Some(ticket)) => {
                self.hold_covered(ticket, Err(Error::Busy), now);
                // Only an ended hold leaves the wait; its cover goes back though still acquiring.
                if self.capture.stand() == Stand::Acquiring {
                    self.capture.revoke();
                }
            }
            WatchPhase::Starting(Some(ticket)) => self.hold_watched(ticket, current, now),
            _ => {}
        }
        if let CaptureFor::Turn(turn) = watch.input {
            self.typed_uncovered(turn);
        }
        match &watch.unchanged {
            Unchanged::Own(changed) if started => {
                changed.set();
                self.owed.push(Owed::Next(Next::Watch(WatchAsk::Stop)));
            }
            // The presenter's watch outlives the capture, for the marks. A change its sources saw, a
            // failed release, capture or picture, lost keys (`MarksDropped`) and a quit (the presenter's
            // shutdown) each end it.
            Unchanged::Own(_) | Unchanged::Presenter => {}
        }
        if self.capture.stand() == Stand::Granted {
            self.capture.revoke();
        }
    }

    /// Hands the root the capture exclusion's window asks and its next wake, answers the drawing
    /// slot's in place, and tells the brain, once, of a published lease that stopped protecting
    /// capture before its capture ended.
    pub(super) fn excluding(&mut self, now: Instant) {
        let lapse = self.exclusion_turn(now);
        self.advance_tray(now);
        self.tell_lapse(lapse);
    }

    /// The exclusion's end of every pump turn, after the drawing's settle: what the host owes the
    /// drawing slot, the watch a grant or revoke moves, then the asks, the drawing slot's answered
    /// in place, then the lease the host is counted under and the wake. Says which published lease
    /// lapsed, once.
    pub(super) fn exclusion_turn(&mut self, now: Instant) -> Option<(u64, LeaseGeneration)> {
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            let mut unheld = None;
            for bound in drawings.take_bound() {
                match bound {
                    Bound::Bind(host, lease) => {
                        if !self.capture.bound(host, lease) {
                            unheld = Some((host, lease));
                        }
                    }
                    Bound::Revoke(lease) => self.capture.revoked(lease),
                    Bound::Gone(host) => self.capture.host_gone(host, now),
                    Bound::Answered(ask, reply) => self.capture.drawing_answered(ask, reply, now),
                }
            }
            // Its lease ended between its open and this turn's end, so no slot is left to hold it.
            if let Some((host, lease)) = unheld {
                drawings.uncover(host, lease);
            }
        }
        self.advance_watch(now);
        self.route_asks(now);
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.set_lease(self.capture.lease(now), now);
        }
        let lapse = self.capture.lapsed(now);
        if let Some(at) = self.capture.wake() {
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
        lapse
    }

    pub(super) fn tell_lapse(&mut self, lapse: Option<(u64, LeaseGeneration)>) {
        let Some((generation, lease)) = lapse else {
            return;
        };
        let Some(session) = self
            .session
            .as_ref()
            .filter(|s| s.generation() == generation)
        else {
            return;
        };
        if self
            .link
            .send_control(session, ControlToBrain::ExclusionLapsed { lease })
        {
            return;
        }
        // As a scene's refusal: a lapse the brain can't hear ends its connection.
        if let Some(end) = self.end_session() {
            self.owed.push(Owed::Act(end));
        }
    }

    /// Hands the root the window asks and answers the drawing slot's in place, until none is left:
    /// an answer here can ask again, as a refused cover's revoke asks its restores.
    fn route_asks(&mut self, now: Instant) {
        while let Some(route) = self.capture.next(now) {
            let (ask, host, lease) = match route {
                Toward::Window(ask, held) => {
                    self.owed.push(Owed::Next(Next::Exclusion(ask, held)));
                    continue;
                }
                Toward::Drawing(ask, host, lease) => (ask, host, lease),
            };
            let drawings = match &mut self.scenes {
                Scenes::Drawn(drawings) => Some(drawings),
                Scenes::Refused(_) => None,
            };
            let reply = match (ask.op, drawings, host) {
                (CaptureOp::Snapshot, drawings, _) => {
                    Reply::Read(drawings.and_then(|drawings| drawings.unproved()))
                }
                (_, Some(drawings), Some(host)) => {
                    if drawings.cover(ask, host, lease) {
                        continue;
                    }
                    Reply::Failed
                }
                _ => Reply::Failed,
            };
            self.capture.drawing_answered(ask, reply, now);
        }
    }
}
