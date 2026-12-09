//! The pump's hold owner: shell-core's [`Owner`] over this shell's link, connection and runs, fed
//! the dock's key steps and the brain's hold events in the order the pump hears them. The dock's
//! keys took the talk Esc at recognition, so any refusal gives it back. Its gates' dispatcher runs
//! after the event that poked it, or at their deadline through the pump's wake. A failure shows
//! in the peek for its linger, its sentence as line one.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    ControlToBrain, GestureId, HoldStatus, LeaseGeneration, Phase, RunId, ThreadId,
};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::link::policy::{Offered, STOP_RETRY, Sent, SpeakerStops, Told};
use kumochi_shell_core::platform::microphone::{
    Finalization, Generation, MicError, MicOwner, Reserved, Running, StopReason,
};
use kumochi_shell_core::presence::wanted::{Ending, FAILED_LINGER, PeekEvent};
use kumochi_shell_core::runs::Applied;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::gates::{After, Gates, RECHECK};
use kumochi_shell_core::voice::level::VoiceLevel;
use kumochi_shell_core::voice::owner::{self, Ctx, Facts, Owner, Step, Steps};
use kumochi_shell_core::voice::release::{Live, Screen};
use kumochi_shell_core::voice::source::{Forward, SourceEvent};
use kumochi_shell_core::voice::{Collection, FailureReason, FailureStage, Stamp, State};

use super::{Act, HoldKey, Next, Owed, Page, Scenes, Shell, SurfaceEvent};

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
    /// The admitted hold's microphone until its running receipt is decided.
    mic: Option<Started>,
    /// Speaker stops for runs the brain took a stop of, offered in order; a hold's resume waits
    /// for them.
    pub(super) stops: SpeakerStops<Session>,
    /// When a busy speaker is offered its stop again.
    stop_retry: Option<Instant>,
    /// A test's microphone, started in place of the device's.
    #[cfg(test)]
    pub(super) start: Option<Start>,
}

/// Starts a test's microphone on the reserved start.
#[cfg(test)]
pub(super) type Start = Box<dyn FnOnce(Reserved, Arc<AtomicBool>) -> Result<MicOwner, MicError>>;

/// The admitted hold's started microphone, on the pump until its running receipt is decided.
struct Started {
    mic: MicOwner,
    token: Generation,
    stamp: Stamp,
    session: Session,
    level: VoiceLevel,
    /// The worker's running receipt waiting for its claim, and when it is checked again.
    running: Option<(Running, Instant)>,
}

/// What the root watches of a started microphone for the pump.
#[derive(Debug)]
pub(crate) struct Listen {
    pub(crate) watch: Generation,
    pub(crate) alive: Arc<AtomicBool>,
    pub(crate) stamp: Stamp,
    pub(crate) drain: Duration,
    pub(crate) running: async_channel::Receiver<Running>,
}

/// A microphone whose running receipt was decided: the root forwards its packets and awaits its
/// receipt.
pub(crate) struct Join {
    pub(crate) mic: MicOwner,
    pub(crate) token: Generation,
    pub(crate) route: Forward,
    pub(crate) session: Session,
}

impl fmt::Debug for Join {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Join")
            .field("mic", &self.mic)
            .finish_non_exhaustive()
    }
}

/// What the root tells the pump of a started microphone, in the order it heard it.
#[derive(Debug)]
pub(crate) enum MicEvent {
    /// The worker's running receipt, or none as it ended without one.
    Running(GestureId, Option<Running>),
    NearLimit(Generation, Arc<AtomicBool>, Stamp),
    /// It stopped preparing or collecting, and its drain passed.
    Unavailable(Generation),
    /// Its physical receipt came, before its packets finished going.
    Received(Generation),
    Receipt {
        gesture: GestureId,
        receipt: Result<Finalization, MicError>,
        count: u32,
        /// Its `VoiceHoldStopped`, when it was sent.
        stopped: Option<(Session, Sent)>,
    },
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
    /// What follows a stop sent the brain on `session`: one it took stops that run's speaker
    /// next; one refused on an open pair stops that run's queued playback now, before the pair
    /// ends.
    pub(super) fn sent(&mut self, session: Session, sent: Sent) {
        match sent {
            Sent::StopSpeaker(run) => self.stops.push(session, run, Told::Brain),
            Sent::Seal(Some(run)) => session.stop_playback(run),
            Sent::Seal(None) | Sent::Told | Sent::Refused => {}
        }
    }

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
                // shortcut: a key-down over queued speech gets no inhibit, so its hold is refused
                // rather than cutting the speech; share GPUI's barge-in cut (OSC-1495).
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
                pointer,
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
                self.hold.state.lost = None;
                let facts = Facts {
                    hold_to_talk: self.prefs.hold_to_talk_notice(),
                    view: self.prefs.view().is_some(),
                    show_pending: self.prefs.show_screen_pending(),
                };
                self.owner(|mut owner, cx| {
                    let pointer = pointer.map(|at| at.0);
                    owner.recognized(cx, facts, gesture, generation, stamp, qpc, pointer)
                })
            }
            HoldKey::End {
                gesture,
                cancelled,
                qpc,
                pointer,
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
                    let pointer = pointer.map(|at| at.0);
                    owner.released(
                        &mut cx, gesture, cancelled, stamp, qpc, pointer, &screen, live,
                    )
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
        // shortcut: no HoldWords or HoldStored reach this owner yet, so a lost brain's unstored
        // words aren't kept to go back; route them and restore (OSC-1504).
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
        self.drain_stops(now);
        self.hold_collect(now);
        let queue = self.hold.gates.pokes();
        let poked = std::iter::from_fn(|| queue.try_recv().ok()).count() > 0;
        if poked || self.hold.wake.is_some_and(|at| at <= now) {
            let stops = std::mem::take(&mut self.hold.stops);
            let after = self.owner(|owner, cx| owner.dispatch(&cx, &stops, now));
            self.hold.stops = stops;
            for step in after {
                self.after(step, now);
            }
        }
        let wake = if queue.is_empty() {
            self.hold.gates.deadline(now)
        } else {
            Some(now)
        };
        let recheck = self.hold.mic.as_ref().and_then(|started| started.running);
        let wake = wake.into_iter().chain(recheck.map(|(_, at)| at)).min();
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
            After::Start(reserved) => self.hold_start(reserved, now),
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

    /// Starts the admitted hold's microphone on the start its gate reserved, and asks the root to
    /// watch it.
    fn hold_start(&mut self, reserved: Reserved, now: Instant) {
        let Some(hold) = self.hold.state.pending.as_ref() else {
            return;
        };
        let (token, session, stamp) = (hold.token().clone(), hold.session().clone(), hold.stamp());
        let level = hold.level().clone();
        #[cfg(test)]
        let started = match self.hold.start.take() {
            Some(start) => start(reserved, session.alive()),
            None => MicOwner::start_reserved(reserved, session.alive()),
        };
        #[cfg(not(test))]
        let started = MicOwner::start_reserved(reserved, session.alive());
        let mic = match started {
            Ok(mic) => mic,
            Err(reason) => return self.hold_source(SourceEvent::Started(Err(reason)), now),
        };
        self.hold_source(SourceEvent::Started(Ok(())), now);
        self.owed.push(Owed::Next(Next::Listen(Box::new(Listen {
            watch: token.clone(),
            alive: session.alive(),
            stamp,
            drain: session.shell_tuning().drain(),
            running: mic.running.clone(),
        }))));
        self.hold.mic = Some(Started {
            mic,
            token,
            stamp,
            session,
            level,
            running: None,
        });
    }

    /// What the root heard of the started microphone.
    pub(super) fn hold_mic(&mut self, event: MicEvent, now: Instant) {
        match event {
            MicEvent::Running(gesture, running) => {
                let mine = |started: &mut Started| started.token.gesture() == gesture;
                let Some(mut started) = self.hold.mic.take_if(|started| mine(started)) else {
                    return;
                };
                match running {
                    Some(running) => {
                        started.running = Some((running, now));
                        self.hold.mic = Some(started);
                        self.hold_collect(now);
                    }
                    None => self.hold_join(started),
                }
            }
            MicEvent::NearLimit(watch, alive, stamp) => {
                let (watch, alive) = (&watch, &*alive);
                self.hold_source(
                    SourceEvent::NearLimit {
                        watch,
                        alive,
                        stamp,
                    },
                    now,
                );
            }
            MicEvent::Unavailable(watch) => self.hold_source(SourceEvent::Unavailable(&watch), now),
            MicEvent::Received(token) => self.hold.gates.received(&token),
            MicEvent::Receipt {
                gesture,
                receipt,
                count,
                stopped,
            } => {
                if let Some((session, sent)) = stopped {
                    self.follow_sent(session, sent);
                }
                let receipt = SourceEvent::Receipt {
                    gesture,
                    receipt,
                    count,
                };
                self.hold_source(receipt, now);
            }
        }
    }

    /// Checks a due running receipt against the hold's claim: Listening, then copies open under
    /// the same claim. A busy claim is checked again after `RECHECK`; a refused one stops the
    /// microphone.
    fn hold_collect(&mut self, now: Instant) {
        let due = |started: &mut Started| started.running.is_some_and(|(_, at)| at <= now);
        let Some(mut started) = self.hold.mic.take_if(|started| due(started)) else {
            return;
        };
        let Some((running, _)) = started.running else {
            return;
        };
        let (gates, link) = (self.hold.gates.clone(), self.link.clone());
        let (output, gesture, mic) = (link.output(), started.token.gesture(), &started.mic);
        let accept = || gates.claimed(gesture, |claim| output.accept(claim, mic, running));
        let stamp = started.stamp;
        let collected = self
            .owner(|mut owner, cx| owner.collecting(&cx, stamp, gesture, accept))
            .and_then(|notice| {
                if let Some(text) = notice {
                    let step = self.owner(|mut owner, _| owner.notice(text));
                    self.apply_hold([step], now);
                }
                gates.claimed(gesture, |claim| output.collect(claim, mic, running))
            });
        match Collection::after(collected) {
            Collection::Complete => self.hold_join(started),
            Collection::Retry => {
                started.running = Some((running, now + RECHECK));
                self.hold.mic = Some(started);
            }
            Collection::Cancel => {
                tracing::debug!(stage = ?FailureStage::CaptureStart, reason = ?FailureReason::RunningRejected, "held speech input refused");
                started.mic.stop(StopReason::Cancel);
                self.hold_source(SourceEvent::Refused(gesture), now);
                self.hold_join(started);
            }
        }
    }

    /// Hands the microphone to the root, which forwards its packets and awaits its receipt.
    fn hold_join(&mut self, started: Started) {
        let Started {
            mic,
            token,
            stamp,
            session,
            level,
            ..
        } = started;
        let route = Forward {
            link: self.link.clone(),
            session: session.clone(),
            alive: session.alive(),
            gate: self.link.microphone_gate(),
            gesture: token.gesture(),
            choice: stamp.choice,
            level,
        };
        let join = Join {
            mic,
            token,
            route,
            session,
        };
        self.owed.push(Owed::Next(Next::Join(Box::new(join))));
    }

    fn hold_source(&mut self, event: SourceEvent<'_>, now: Instant) {
        let steps = self.owner(|mut owner, mut cx| owner.source(&mut cx, now, event));
        self.apply_hold(steps, now);
    }

    /// Tells the brain a run's stop on `session` with no drawing owner, and the speaker follows.
    /// One refused on the open pair seals it. False when it wasn't told.
    pub(super) fn tell_stop(&mut self, session: Session, message: ControlToBrain) -> bool {
        let link = &self.link;
        let sent = Sent::send(
            message,
            |message| link.send_control(&session, message),
            || session.open(),
        );
        self.follow_sent(session, sent);
        sent.told()
    }

    /// Follows a control sent on `session`: one refused on its open pair seals the pair first,
    /// then ends it off the engine.
    fn follow_sent(&mut self, session: Session, sent: Sent) {
        self.hold.sent(session.clone(), sent);
        if matches!(sent, Sent::Seal(_)) {
            self.end_pair(session);
        }
    }

    /// Ends `session`'s pair off the engine, the current one through `end_session`.
    fn end_pair(&mut self, session: Session) {
        let current = self.session.as_ref();
        let act = if current.is_some_and(|current| current.generation() == session.generation()) {
            self.end_session()
        } else {
            Some(Act::End(self.link.clone(), session))
        };
        if let Some(act) = act {
            self.owed.push(Owed::Act(act));
        }
    }

    /// Offers the speaker stops to the output owner in order: a busy owner is offered its stop
    /// again after `STOP_RETRY` on the pump's wake, and one that never takes it ends its pair. A
    /// retirement waiting on them may go once they are taken.
    fn drain_stops(&mut self, now: Instant) {
        if self.hold.stops.is_empty() || self.hold.stop_retry.is_some_and(|at| now < at) {
            return;
        }
        if self.hold.stop_retry.take().is_some() {
            self.hold.stops.resume();
        }
        while let Some((session, run, told)) = self.hold.stops.front() {
            let output = self.link.output();
            let stopped = match told {
                Told::SpeakerOnly => output.stop_locally(session.generation(), run),
                Told::Brain => output.stop(session.generation(), run),
            };
            let link = &self.link;
            match self.hold.stops.offered(stopped, || link.audio_session()) {
                Offered::Next => continue,
                Offered::Retry { playback } => {
                    if let Some((session, run)) = playback {
                        session.stop_playback(run);
                    }
                }
                Offered::End(session) => {
                    let session = session.clone();
                    self.hold.stops.resume();
                    self.end_pair(session);
                    continue;
                }
            }
            let at = now + STOP_RETRY;
            self.hold.stop_retry = Some(at);
            self.owed.push(Owed::Next(Next::Wake(at)));
            return;
        }
        self.hold.poke();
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
                Step::Notice { text, .. } => {
                    if text == Text::HoldListening {
                        self.surface(SurfaceEvent::Peek(PeekEvent::TurnBegan), now);
                    }
                    self.hold_failed(text, now);
                }
                // A newer hold began: an older failure no longer leads the peek.
                Step::TurnBegan => self.hold.failed = None,
                // shortcut: a hold's turn ends `Failed` or `Dropped` only, so the peek never takes
                // the spoken linger after an answer; end it `Spoken` once it speaks (OSC-1503).
                Step::TurnEnded => {
                    let ending = self.hold.state.status.and_then(owner::ending);
                    let ended = PeekEvent::TurnEnded(ending.unwrap_or(Ending::Dropped));
                    self.surface(SurfaceEvent::Peek(ended), now);
                }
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
                    // Past the owner's refusals, its input may replace an older hold's tail.
                    let session = ticket.session.generation();
                    self.link.track_input_on(ticket.gesture, session);
                    let held = self.hold.escape == Some(ticket.gesture);
                    let steps = self
                        .owner(|mut owner, cx| owner.dismissed(&cx, ticket, true, now, || held));
                    self.apply_hold(steps, now);
                }
                // shortcut: queued output names no spoken run, so no fence is asked here: a hold
                // over queued speech gets no capture inhibit at key-down and is refused, as is any
                // fence asked. Fence the spoken run (OSC-1495).
                Step::Fence(ticket, _) => {
                    let steps = self.owner(|mut owner, cx| owner.fenced(&cx, ticket, false));
                    self.apply_hold(steps, now);
                }
                // shortcut: voice only, with no screen offer or inputs, so no line starts yet;
                // admit screen holds (OSC-953 PR 11).
                Step::Begin(ticket) => {
                    let steps =
                        self.owner(|mut owner, cx| owner.begin(cx, ticket, None, false, None));
                    self.apply_hold(steps, now);
                }
                Step::Admitted { dispatch: true } => self.hold.gates.poke(),
                Step::StartLine(gesture, origin) => {
                    if let Scenes::Drawn(drawings) = &mut self.scenes {
                        drawings.start_line(gesture, origin);
                    }
                }
                Step::StopLine => {
                    if let Scenes::Drawn(drawings) = &mut self.scenes {
                        drop(drawings.stop_line());
                    }
                }
                // shortcut: no marks or screen release here until screen holds land. tell_kumo
                // follows each event.
                Step::MarksDropped(_)
                | Step::MarksChanged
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
pub(super) mod tests;
