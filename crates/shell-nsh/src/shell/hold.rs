//! The pump's hold owner: shell-core's [`Owner`] over this shell's link, connection and runs, fed
//! the dock's key steps and the brain's hold events in the order the pump hears them. The dock's
//! keys took the talk Esc at recognition, so any refusal gives it back. Its gates' dispatcher runs
//! after the event that poked it, or at their deadline through the pump's wake. A failure shows
//! in the peek for its linger, its sentence as line one.

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{
    ControlToBrain, GestureId, HoldStatus, LeaseGeneration, Phase, RunId, ThreadId,
};
use kumochi_shell_core::link::policy::SpeakerStops;
use kumochi_shell_core::platform::microphone::MicError;
use kumochi_shell_core::presence::wanted::{Ending, FAILED_LINGER, PeekEvent};
use kumochi_shell_core::runs::Applied;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::gates::{After, Gates};
use kumochi_shell_core::voice::owner::{self, Ctx, Facts, Owner, Step, Steps};
use kumochi_shell_core::voice::release::{Live, Screen};
use kumochi_shell_core::voice::source::SourceEvent;
use kumochi_shell_core::voice::{Stamp, State};

use super::{HoldKey, Next, Owed, Page, Shell, SurfaceEvent};

/// The pending hold and its gates, decided in shell-core.
#[derive(Default)]
pub(super) struct HoldOwner {
    pub(super) state: State,
    gates: Gates,
    /// The gates' next deadline, as the pump was last asked to wake for it.
    wake: Option<Instant>,
    /// The hold whose keys hold the talk Esc.
    escape: Option<GestureId>,
    /// The last failure and when it was noticed: the peek's line one for its linger.
    failed: Option<(Instant, Text)>,
}

impl fmt::Debug for HoldOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HoldOwner")
            .field("pending", &self.state.pending.is_some())
            .field("failed", &self.failed.map(|(_, text)| text))
            .finish_non_exhaustive()
    }
}

impl HoldOwner {
    /// Wakes the gates' dispatcher after this event.
    pub(super) fn poke(&self) {
        self.gates.poke();
    }

    /// The failure the peek shows at `now`, and when it was noticed.
    pub(super) fn failed(&self, now: Instant) -> Option<(Instant, Text)> {
        self.failed.filter(|(at, _)| now < *at + FAILED_LINGER)
    }
}

/// A release's live rechecks, which only a screen hold asks; none is admitted here.
struct VoiceOnly;

impl Live for VoiceOnly {
    fn input_continuous(&self) -> bool {
        false
    }

    fn lease_live(&self, _lease: LeaseGeneration) -> bool {
        false
    }
}

impl Shell {
    /// Runs `call` on the owner, with the runs borrowed for it alone.
    fn owner<T>(&mut self, call: impl FnOnce(Owner<'_>, Ctx<'_>) -> T) -> T {
        let mut runs = self.chat.runs_mut();
        let owner = Owner {
            state: &mut self.hold.state,
            gates: &self.hold.gates,
        };
        let cx = Ctx {
            link: &self.link,
            session: self.session.as_ref(),
            runs: &mut runs,
        };
        call(owner, cx)
    }

    /// A step of the dock's held talk chord.
    pub(super) fn hold_key(&mut self, stamp: Stamp, key: HoldKey, now: Instant) {
        let stamp = Stamp {
            target: {
                let runs = self.chat.runs();
                (runs.thread(), runs.revision())
            },
            ..stamp
        };
        let steps = match key {
            HoldKey::Warm { gesture, qpc } => {
                let off = self.prefs.hold_to_talk_notice();
                self.hold.gates.follow(off.is_none());
                // shortcut: key-down's inhibit pauses the queued speaker's speech instead of
                // cutting it as GPUI's barge-in does; cut it with the fence (OSC-953 PR 9b).
                let gates = &self.hold.gates;
                gates.warm(self.link.output(), gesture, stamp.session, stamp.choice);
                self.owner(|mut owner, cx| owner.key_down(&cx, off, gesture, stamp, qpc));
                return;
            }
            HoldKey::Recognized {
                gesture,
                generation,
                qpc,
                checked,
            } => {
                if generation.is_ok() {
                    self.hold.escape = Some(gesture);
                }
                let refused = self.inert()
                    || matches!(self.page, Page::Welcome(_))
                    || checked.is_some_and(|lease| !self.shortcut_current(lease));
                // A refused gate arms nothing, so the dispatcher retires it and its inhibit.
                self.hold
                    .gates
                    .recognized(gesture, generation.is_ok() && !refused);
                if refused {
                    if let Ok(token) = &generation {
                        owner::unused(&self.hold.gates, &self.link, token, None);
                    }
                    self.release_talk();
                    return;
                }
                if generation.is_ok() {
                    self.link.track_input_on(gesture, stamp.session);
                }
                self.hold.state.lost = None;
                let facts = Facts {
                    hold_to_talk: self.prefs.hold_to_talk_notice(),
                    view: self.prefs.view().is_some(),
                    show_pending: self.prefs.show_screen_pending(),
                };
                self.owner(|mut owner, cx| {
                    owner.recognized(cx, facts, gesture, generation, stamp, qpc, None)
                })
            }
            HoldKey::End {
                gesture,
                cancelled,
                qpc,
            } => {
                // Its keys gave the Esc back as they went up.
                if self.hold.escape == Some(gesture) {
                    self.hold.escape = None;
                }
                // shortcut: no screen hold is admitted here yet, so a release is voice only and
                // never covers presence; admit screen holds (OSC-953 PR 11).
                let screen = Screen {
                    inputs: (false, None),
                    show: None,
                    offer: None,
                };
                let (steps, _voice_only) = self.owner(|mut owner, mut cx| {
                    let live = None::<&VoiceOnly>;
                    owner.released(&mut cx, gesture, cancelled, stamp, qpc, None, &screen, live)
                });
                steps
            }
            HoldKey::Disengaged => {
                self.hold.gates.disengaged();
                return;
            }
        };
        self.apply_hold(steps, now);
    }

    /// The brain's status for a hold.
    pub(super) fn hold_status(
        &mut self,
        generation: u64,
        gesture: GestureId,
        status: HoldStatus,
        now: Instant,
    ) {
        let speech = self.prefs.speech_input_status();
        let steps = self
            .owner(|mut owner, cx| owner.status(cx, generation, gesture, status, || speech, now));
        self.apply_hold(steps, now);
    }

    /// A run state the runs applied, followed into the hold.
    pub(super) fn hold_run(
        &mut self,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        applied: &Applied,
    ) {
        let steps = self.owner(|mut owner, mut cx| owner.run(&mut cx, run, thread, phase, applied));
        self.apply_hold(steps, Instant::now());
    }

    /// Any cancel: the pending hold ends, or a standing notice clears.
    pub(super) fn hold_cancel(&mut self) {
        let (steps, queued) = self.owner(|mut owner, mut cx| owner.cancel(&mut cx));
        self.apply_hold(steps, Instant::now());
        self.owner(|_, mut cx| owner::drain(&mut cx, queued.as_ref()));
    }

    /// The brain was lost: a pending hold says so.
    pub(super) fn hold_lost(&mut self) {
        // shortcut: no hold collects words here until its microphone opens, so none go back.
        let steps = self.owner(|mut owner, cx| owner.lose(&cx, |_| false));
        self.apply_hold(steps, Instant::now());
    }

    /// Quitting: hold-to-talk stops and a pending hold goes, with no step applied.
    pub(super) fn hold_quit(&mut self) {
        let _turn_ended = self.owner(|mut owner, mut cx| owner.quit(&mut cx, || {}));
        self.release_talk();
    }

    /// Steps the gates once something poked them or their deadline passed, and asks the pump to
    /// wake for the next.
    pub(super) fn hold_settle(&mut self, now: Instant) {
        let queue = self.hold.gates.pokes();
        let poked = std::iter::from_fn(|| queue.try_recv().ok()).count() > 0;
        if poked || self.hold.wake.is_some_and(|at| at <= now) {
            let stops = SpeakerStops::default();
            let after = self.owner(|owner, cx| owner.dispatch(&cx, &stops, now));
            for step in after {
                self.after(step, now);
            }
        }
        let wake = if queue.is_empty() {
            self.hold.gates.deadline(now)
        } else {
            Some(now)
        };
        if wake != self.hold.wake {
            self.hold.wake = wake;
            if let Some(at) = wake {
                self.owed.push(Owed::Next(Next::Wake(at)));
            }
        }
    }

    fn after(&mut self, step: After, now: Instant) {
        match step {
            After::End(gesture, text) => {
                if self.hold.state.owns(gesture) {
                    self.end_hold(text, now);
                }
            }
            // shortcut: no microphone opens here yet, so a start is refused and its
            // reservation retires as it drops; open it once this shell has a microphone source.
            After::Start(reserved) => {
                drop(reserved);
                let refused = SourceEvent::Started(Err(MicError::Unavailable));
                let steps = self.owner(|mut owner, mut cx| owner.source(&mut cx, now, refused));
                self.apply_hold(steps, now);
            }
            After::Retired(gesture) => {
                if self.hold.state.retired(gesture) {
                    self.owner(|mut owner, cx| owner.finish(&cx));
                }
            }
            // The link keeps the proof owed, and replays it on the next connection.
            After::Stopped(gesture, session) => {
                if !self.link.is_quitting()
                    && !self
                        .link
                        .send_control(&session, ControlToBrain::VoiceHoldStopped { gesture })
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|current| current.generation() == session.generation())
                {
                    self.link.end(&session);
                }
            }
            // A hold's own failure notice stays until the hold is gone.
            After::Unconfirmed => {
                if self.hold.state.pending.is_none()
                    && self.hold.state.status != Some(Text::HoldUnconfirmed)
                {
                    let step = self.owner(|mut owner, _| owner.notice(Text::HoldUnconfirmed));
                    self.apply_hold([step], now);
                }
            }
        }
    }

    fn end_hold(&mut self, text: Text, now: Instant) {
        let mut steps = Steps::default();
        self.owner(|mut owner, mut cx| owner.end(&mut cx, text, None, &mut steps));
        self.apply_hold(steps, now);
    }

    fn release_talk(&mut self) {
        if let Some(gesture) = self.hold.escape.take() {
            self.owed.push(Owed::Next(Next::TalkEscape(gesture)));
        }
    }

    /// A newly noticed failure: the peek opens for its linger with `text` as line one.
    fn hold_failed(&mut self, text: Text, now: Instant) {
        if owner::ending(text) == Some(Ending::Failed) {
            self.hold.failed = Some((now, text));
            self.surface(SurfaceEvent::Peek(PeekEvent::Failed(now)), now);
        }
    }

    /// Applies the owner's steps in order, answering each ticket.
    fn apply_hold(&mut self, steps: impl IntoIterator<Item = Step>, now: Instant) {
        for step in steps {
            match step {
                Step::Notice { text, .. } => self.hold_failed(text, now),
                Step::Refresh => {
                    if let Some(text) = self.hold.state.status {
                        self.hold_failed(text, now);
                    }
                }
                Step::EndSession(session) => self.link.end(&session),
                Step::Stopping(gesture) => {
                    if self.hold.state.live(gesture) {
                        let step = self.owner(|mut owner, _| owner.notice(Text::HoldStopping));
                        self.apply_hold([step], now);
                        self.owner(|mut owner, cx| owner.finish(&cx));
                    }
                }
                // shortcut: this shell's panels stay through a hold, as they did before it had an
                // owner; hide them first once its surfaces take a hold event.
                Step::Dismiss(ticket) => {
                    let held = self.hold.escape == Some(ticket.gesture);
                    let steps = self
                        .owner(|mut owner, cx| owner.dismissed(&cx, ticket, true, now, || held));
                    self.apply_hold(steps, now);
                }
                // shortcut: the spoken run's fence isn't wired here, so a hold recognized over the
                // queued speaker's speech fails; wire the fence (OSC-953 PR 9b).
                Step::Fence(ticket, _) => {
                    let steps = self.owner(|mut owner, cx| owner.fenced(&cx, ticket, false));
                    self.apply_hold(steps, now);
                }
                // shortcut: voice only, with no screen offer or inputs; admit screen holds
                // (OSC-953 PR 11).
                Step::Begin(ticket) => {
                    let steps =
                        self.owner(|mut owner, cx| owner.begin(cx, ticket, None, false, None));
                    self.apply_hold(steps, now);
                }
                Step::Admitted { dispatch: true } => self.hold.gates.poke(),
                // shortcut: no line, marks or screen release here until the line and screen holds
                // land, and the peek's turn begins at Listening, with the microphone. tell_kumo
                // follows each event.
                Step::StopLine
                | Step::MarksDropped(_)
                | Step::MarksChanged
                | Step::StartLine(..)
                | Step::TurnBegan
                | Step::TurnEnded
                | Step::Dock
                | Step::ShowAnswer
                | Step::Admitted { dispatch: false }
                | Step::Failed(_)
                | Step::Revoke(_)
                | Step::Leased(_)
                | Step::ReleaseFailed(..) => {}
            }
        }
        // The keys took the Esc before the owner heard of the hold, so it goes back once the
        // owner holds none for that gesture, whatever the step that let it go.
        if self.hold.escape.is_some() && self.hold.escape != self.hold.state.escape_owner() {
            self.release_talk();
        }
    }
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
