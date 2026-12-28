//! The pump's hold owner: shell-core's [`Owner`] over this shell's link, connection and runs, fed
//! the dock's key steps and the brain's hold events in the order the pump hears them. The dock's
//! keys took the talk Esc at recognition, so any refusal gives it back. Its gates' dispatcher runs
//! after the event that poked it, or at their deadline through the pump's wake. A failure shows
//! in the peek for its linger, its sentence as line one.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::task::Poll;
use std::time::{Duration, Instant};

use kumochi_protocol::geometry::monitor::Monitor;
use kumochi_protocol::geometry::{DisplayId, VisibleTrail};
use kumochi_protocol::message::{
    CaptureFor, ControlToBrain, DataToShell, GestureId, HoldStatus, LeaseGeneration, Phase, RunId,
    RunOrigin,
};
use kumochi_shell_core::custody::{Custody, Enqueued, Follow, Reader, Retirement};
use kumochi_shell_core::input::TalkHeld;
use kumochi_shell_core::link::Session;
use kumochi_shell_core::link::policy::{
    self, Offered, RunStop, STOP_RETRY, Sent, SpeakerStops, Told,
};
use kumochi_shell_core::platform::microphone::{
    Finalization, Generation, MicError, MicOwner, Reserved, Running, StopReason,
};
use kumochi_shell_core::platform::screen_watch::Changed;
use kumochi_shell_core::presence::exclusion::machine::Error;
use kumochi_shell_core::presence::wanted::{Ending, FAILED_LINGER, PeekEvent};
use kumochi_shell_core::presenter::owner::{Port, scene_effects};
use kumochi_shell_core::runs::{Applied, RunTail, Runs, ScreenNotice, ScreenTarget};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::barge::Barge;
use kumochi_shell_core::voice::gates::{After, CutView, Gates, RECHECK};
use kumochi_shell_core::voice::level::VoiceLevel;
use kumochi_shell_core::voice::owner::{self, Ctx, Facts, Owner, Step, Steps, Ticket};
use kumochi_shell_core::voice::release::{Cover, Live, Screen, Watch};
use kumochi_shell_core::voice::source::{Forward, SourceEvent};
use kumochi_shell_core::voice::{
    Collection, FailureReason, FailureStage, Offer, Source, Stamp, State,
};

use crate::drawing::{Freeze, ReleaseTarget};

use super::chat::boxed::{self, DrainSend};
use super::reply::Answered;
use super::{
    Act, Admission, Capture, HoldEnd, HoldKey, KeysRole, Next, Owed, Page, Scenes, Shell,
    SurfaceEvent, WatchPhase,
};

/// The pending hold and its gates, decided in shell-core.
#[derive(Default)]
pub(super) struct HoldOwner {
    pub(super) state: State,
    gates: Gates,
    picture: Option<WaitingPicture>,
    /// The monitors as the last screen hold started.
    listing: Option<Listing>,
    unnamed: Option<Unnamed>,
    /// The gates' next deadline, as the pump was last asked to wake for it.
    wake: Option<Instant>,
    /// The hold whose keys hold the talk Esc.
    escape: Option<GestureId>,
    cancelled_before_keys: Option<GestureId>,
    /// The last failure and when it was noticed: the peek's line one for its linger.
    pub(super) failed: Option<(Instant, Text)>,
    /// The last hold a screen reader heard why its screen was left out.
    pub(super) reasoned: Option<GestureId>,
    /// The run that took the last hold over: its speech or its words hold the peek's turn.
    pub(super) answered: Option<Answered>,
    /// Chat, Tasks, Settings or the window showed since the last hold began, so its reply stays off
    /// the peek.
    pub(super) covered: bool,
    /// The admitted hold's microphone until its running receipt is decided.
    mic: Option<Started>,
    /// Speaker stops for runs the brain took a stop of, offered in order; a hold's resume waits
    /// for them.
    stops: SpeakerStops<Session>,
    /// When a busy speaker is offered its stop again.
    stop_retry: Option<Instant>,
    /// Covered stops for the live run, sample, retiring hold and speech ahead of its input's name.
    quieted: Vec<(u64, RunId)>,
    /// The drain of speech a hold cut, and the wake it last owed the pump.
    barge: Barge<DrainSend>,
    barge_woken: Option<Instant>,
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
    /// An owner whose gates publish their cut reads to `cuts`, which the dock's keys hold.
    pub(super) fn sharing(cuts: CutView) -> Self {
        Self {
            gates: Gates::sharing(cuts),
            ..Self::default()
        }
    }

    /// What follows a stop sent the brain on `session`: one it took stops that run's speaker
    /// next; one refused on an open pair stops that run's queued playback now, before the pair
    /// ends.
    pub(super) fn sent(&mut self, session: Session, sent: Sent) {
        match sent {
            Sent::StopSpeaker(run) => self.stop_speaker(session, run, Told::Brain),
            Sent::Seal(Some(run)) => {
                let target = (session.generation(), run);
                if self.adoption() == Some(target) && !self.quieted.contains(&target) {
                    self.quieted.push(target);
                }
                session.stop_playback(run);
            }
            Sent::Seal(None) | Sent::Told | Sent::Refused => {}
        }
    }

    fn adoption(&self) -> Option<(u64, RunId)> {
        let hold = self.state.pending.as_ref()?;
        Some((hold.session().generation(), hold.run()?.run))
    }

    pub(super) fn stop_speaker(&mut self, session: Session, run: RunId, told: Told) {
        let target = (session.generation(), run);
        if self.quieted.contains(&target) {
            return;
        }
        if self.adoption() == Some(target) || told == Told::SpeakerOnly {
            self.quieted.push(target);
        }
        self.stops.push(session, run, told);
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

/// A screen release's rechecks, read fresh from this shell at each.
struct NshLive<'a> {
    capture: &'a Capture,
    keys: &'a KeysRole,
    /// The keys the hold was released under; none when they read it discontinuous.
    stamp: Option<u64>,
    session: Option<&'a Session>,
    gesture: GestureId,
    now: Instant,
}

impl Live for NshLive<'_> {
    // shortcut: the talk Esc's trust is read once, as the keys come up; a release already covering
    // or starting never sees it lost later, since only rebuilt keys move the stamp. GPUI reads it
    // fresh; tell the pump when the keys stop trusting Esc.
    fn input_continuous(&self) -> bool {
        self.keys.heard() && self.stamp == Some(self.keys.stamp)
    }

    fn lease_live(&self, lease: LeaseGeneration) -> bool {
        let input = CaptureFor::Gesture(self.gesture);
        let session = self.session.map(Session::generation);
        session.is_some_and(|session| self.capture.live(session, input, lease, self.now))
    }
}

/// A hold's release waiting for presence to be covered: its ticket, its presented trail with the
/// display it names, and the keys it was released under.
pub(super) struct HoldCover {
    cover: Cover,
    ink: Option<(VisibleTrail, Option<DisplayId>)>,
    keys: Option<u64>,
}

/// A hold's covered release waiting for the screen watch to start.
pub(super) struct HoldWatch {
    watch: Watch,
    keys: Option<u64>,
}

struct WaitingPicture {
    cover: Cover,
    /// The display the keys saw the pointer on as they came up.
    display: Option<DisplayId>,
    held: TalkHeld,
    keys: Option<u64>,
    target: ReleaseTarget,
    deadline: Instant,
}

/// How long a release waits for its monitors before it goes without a name.
const LIST_WAIT: Duration = Duration::from_millis(250);

/// The monitors a hold's release takes its name from, listed off the engine thread from the hold's
/// start. The pointer read as the keys come up is placed on them, and the screen worker refuses
/// unless the same monitor is still there.
struct Listing {
    gesture: GestureId,
    /// Set once the layout they were listed in changes.
    layout: Option<Changed>,
    /// Ready with none when they couldn't be read.
    monitors: Poll<Option<Vec<Monitor>>>,
}

impl Listing {
    fn moved(&self) -> bool {
        self.layout.as_ref().is_none_or(Changed::is_set)
    }
}

/// A hold's release whose picture waits for its monitors.
struct Unnamed {
    cover: Cover,
    held: TalkHeld,
    keys: Option<u64>,
    picture: (ReleaseTarget, VisibleTrail),
    deadline: Instant,
}

impl HoldOwner {
    /// Takes the monitors listed for `gesture`, unless its release stopped waiting for them.
    pub(super) fn listed(&mut self, gesture: GestureId, monitors: Option<Vec<Monitor>>) {
        if let Some(listing) = self.listing_of(gesture)
            && listing.monitors.is_pending()
        {
            listing.monitors = Poll::Ready(monitors);
        }
    }

    fn listing_of(&mut self, gesture: GestureId) -> Option<&mut Listing> {
        (self.listing.as_mut()).filter(|listing| listing.gesture == gesture)
    }
}

impl HoldCover {
    pub(super) fn gesture(&self) -> GestureId {
        self.cover.gesture
    }
}

impl HoldWatch {
    pub(super) fn gesture(&self) -> GestureId {
        self.watch.gesture
    }
}

impl Shell {
    /// Drops whatever waits on the drain without ending it, as a lost path would.
    #[cfg(test)]
    pub(crate) fn forget_drain_for_tests(&mut self) {
        self.hold.barge = Barge::default();
    }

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

    /// Runs `call` on the owner with a screen release's rechecks for `gesture` under the keys
    /// `stamp`, and what the target runs on for the screen.
    fn owner_live<T>(
        &mut self,
        gesture: GestureId,
        stamp: Option<u64>,
        now: Instant,
        call: impl FnOnce(Owner<'_>, Ctx<'_>, &NshLive<'_>, ScreenTarget<'_>) -> T,
    ) -> T {
        let target = self
            .chat
            .screen_runs()
            .map_or(ScreenTarget::Unsettled, |runs| {
                runs.screen_target(&self.prefs)
            });
        let live = NshLive {
            capture: &self.capture,
            keys: &self.keys,
            stamp,
            session: self.session.as_ref(),
            gesture,
            now,
        };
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
        call(owner, cx, &live, target)
    }

    /// The offer a first input may be seen under now: the brain's `On` for exactly the selected
    /// model, by route and slug, while the show-screen choice is on and the chat's committed
    /// answer says the target runs on it, and only while this shell can cover, watch and stamp a
    /// release: drawings, a display, the watch and keys, and the input counter.
    pub(super) fn current_offer(&self) -> Option<Offer> {
        self.offer_noticed(Runs::screen_notice)
            .filter(|_| self.prefs.show_screen_choice() == Some(true))
    }

    /// [`Self::current_offer`] for a typed message that asks for the screen, whatever the
    /// show-screen choice: that switch is for holds.
    pub(super) fn typed_offer(&self) -> Option<Offer> {
        self.offer_noticed(Runs::typed_screen_notice)
    }

    /// Whether this shell can ever show a hold the screen: it draws, and can stamp a release.
    pub(super) fn screen_hold_wired(&self) -> bool {
        matches!(self.scenes, Scenes::Drawn(_)) && self.counter.is_some()
    }

    /// [`Self::screen_hold_wired`], with nothing it needs lost for the rest of the run.
    fn screen_hold_lasts(&self) -> bool {
        self.screen_hold_wired() && !self.watch_failed && self.keys.heard()
    }

    fn offer_noticed(
        &self,
        notice: for<'a> fn(&'a Runs, ScreenTarget<'a>) -> ScreenNotice<'a>,
    ) -> Option<Offer> {
        let ready = self.screen_hold_lasts() && self.display.is_some();
        let session = self
            .session
            .as_ref()
            .filter(|session| ready && session.open())?;
        let runs = self.chat.screen_runs()?;
        let revision = runs.screen_holds()?.for_typed().ok()?.revision;
        let notice = notice(&runs, runs.screen_target(&self.prefs));
        matches!(notice, ScreenNotice::On(_)).then(|| Offer {
            session: session.generation(),
            choice: self.link.choice_revision(),
            target: (runs.thread(), runs.revision()),
            revision,
            epoch: 0,
        })
    }

    /// A step of the dock's held talk chord.
    #[expect(clippy::too_many_lines, reason = "one arm per hold key step")]
    pub(super) fn hold_key(&mut self, stamp: Stamp, key: HoldKey, now: Instant) {
        let stamp = Stamp {
            target: {
                let runs = self.chat.runs();
                (runs.thread(), runs.revision())
            },
            ..stamp
        };
        let steps = match key {
            HoldKey::Warm {
                gesture,
                qpc,
                offer,
            } => {
                let off = self.prefs.hold_to_talk_notice(self.voice_models);
                self.hold.gates.follow(off.is_none());
                let gates = &self.hold.gates;
                gates.warm_with(
                    self.link.output(),
                    gesture,
                    stamp.session,
                    stamp.choice,
                    offer,
                );
                self.owner(|mut owner, cx| owner.key_down(&cx, off, gesture, stamp, qpc));
                return self.chord_down();
            }
            HoldKey::OverSpeech => return self.chord_down(),
            HoldKey::Recognized {
                gesture,
                generation,
                released_at,
                qpc,
                checked,
                pointer,
                cut,
            } => {
                if generation.is_ok() {
                    self.hold.escape = Some(gesture);
                }
                let stopped = self.link_stopped();
                let refused = self.inert()
                    || matches!(self.page, Page::Welcome(_))
                    || stopped
                    || self.link.hold_stopped(gesture)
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
                    if stopped {
                        self.show_stopped(now);
                    }
                    return;
                }
                if generation.is_ok()
                    && let Scenes::Drawn(drawings) = &mut self.scenes
                {
                    drawings.line_end = Some((gesture, released_at));
                }
                let generation = match (cut, generation) {
                    (Some(cut), Ok(token)) => {
                        let at = (qpc, pointer.map(|at| at.0));
                        return self.hold_cut(gesture, token, cut, stamp, at, now);
                    }
                    (_, generation) => generation,
                };
                let facts = Facts {
                    hold_to_talk: self.prefs.hold_to_talk_notice(self.voice_models),
                    view: self.prefs.view().is_some(),
                    show_pending: self.prefs.show_screen_pending(),
                    warns: true,
                };
                self.owner(|mut owner, cx| {
                    let pointer = pointer.map(|at| at.0);
                    owner.recognized(cx, facts, gesture, generation, stamp, qpc, pointer)
                })
            }
            HoldKey::End {
                gesture,
                reason,
                released_at,
                qpc,
                pointer,
                display,
                held,
                continuous,
            } => {
                // Its keys gave the Esc back as they went up.
                if self.hold.escape == Some(gesture) {
                    self.hold.escape = None;
                }
                let waiting = self.hold.barge.gesture() == Some(gesture);
                let joined = self.hold.cancelled_before_keys == Some(gesture);
                if joined {
                    self.hold.cancelled_before_keys = None;
                }
                if reason == HoldEnd::LostRelease
                    && (waiting || joined || self.hold.state.live(gesture))
                {
                    self.show_hold_notice(Text::HoldCancelled, now);
                }
                // Keys up or Esc end a hold waiting on speech it cut, and only that one.
                if waiting {
                    let steps = self.hold.barge.drop_hold(&self.hold.gates, Some(gesture));
                    return self.apply_barge(steps, now);
                }
                if reason == HoldEnd::Released && !self.name_hold_app(gesture) {
                    return self.end_hold(Text::HoldFailed, now);
                }
                let (show, offer, keys) = (
                    self.prefs.show_screen_choice(),
                    self.current_offer(),
                    continuous.then_some(self.keys.stamp),
                );
                let (steps, cover) =
                    self.owner_live(gesture, keys, now, |mut owner, mut cx, live, inputs| {
                        let screen = Screen {
                            inputs,
                            show,
                            offer,
                        };
                        let pointer = pointer.map(|at| at.0);
                        owner.released(
                            &mut cx,
                            gesture,
                            reason != HoldEnd::Released,
                            stamp,
                            qpc,
                            pointer,
                            &screen,
                            Some(live),
                        )
                    });
                if let Some(cover) = cover {
                    self.hold_cover(cover, display, held, keys, released_at, now);
                }
                steps
            }
            HoldKey::Disengaged => {
                self.hold.gates.disengaged();
                return;
            }
        };
        self.apply_hold(steps, now);
    }

    /// The root hears of the chord's key-down, unless this shell refuses the chord's hold and typing
    /// panel, and so opens no peek from it.
    fn chord_down(&mut self) {
        if !self.inert() && !matches!(self.page, Page::Welcome(_)) && !self.link_stopped() {
            self.owed.push(Owed::Next(Next::ChordDown));
        }
    }

    /// Tells the brain the app a released hold's new task is linked to, before the `KeyUp` that
    /// sends its words. False when there is one and it couldn't go, so the words mustn't either.
    fn name_hold_app(&self, gesture: GestureId) -> bool {
        let pending = self.hold.state.pending.as_ref();
        let Some(hold) = pending.filter(|hold| hold.token().gesture() == gesture) else {
            return true;
        };
        let app = self.chat.hold_app(gesture);
        app.is_none_or(|app| {
            let named = ControlToBrain::HoldApp { gesture, app };
            self.link.send_control(hold.session(), named)
        })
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
        self.chat.hold_status(gesture, generation, status);
        let steps = self
            .owner(|mut owner, cx| owner.status(cx, generation, gesture, status, || speech, now));
        self.apply_hold(steps, now);
    }

    /// A run state the runs applied, followed into the hold.
    pub(super) fn hold_run(
        &mut self,
        generation: u64,
        tail: RunTail,
        phase: Phase,
        origin: Option<RunOrigin>,
        applied: &mut Applied,
    ) {
        let (run, thread) = (tail.run, tail.thread);
        if let Some(RunOrigin::Hold { gesture }) = origin {
            self.chat.adopted(gesture, generation, tail);
        }
        let steps = self.owner(|mut owner, mut cx| owner.run(&mut cx, run, thread, phase, applied));
        let now = Instant::now();
        self.apply_hold(steps, now);
        self.answer_settle(Some((run, phase)), now);
        // A cancelled input can be named while an unrelated scene is waiting behind it.
        let session = (self.session.clone()).filter(|s| s.generation() == generation);
        if let Some((stop, session)) = applied.stop.take().zip(session) {
            match RunStop::owed(origin, stop) {
                RunStop::Exact { run, revealed } => self.stop_named(session, run, revealed, now),
                RunStop::Ordinary(stop) => {
                    self.tell_stop(session, stop);
                }
            }
        }
    }

    /// Stops `run`, already fenced, by name on `session`: on a drawing shell its own scenes are
    /// cut, or its `Stop` goes in their place; never another run's. Its speaker is offered one stop.
    pub(super) fn stop_named(
        &mut self,
        session: Session,
        run: RunId,
        revealed: Vec<u32>,
        now: Instant,
    ) {
        if matches!(self.scenes, Scenes::Drawn(_)) {
            self.drive(|driver| {
                let effects = policy::named_run_stop(driver.presenter(), run, revealed, now);
                scene_effects(driver, effects);
            });
        } else {
            self.tell_stop(session, ControlToBrain::Stop { run, revealed });
        }
    }

    /// Finishes the hold a selection retired: revokes only its input, ends it in the voice owner,
    /// and drains exactly its cancel. A cancel that can't be queued ends the pair.
    pub(super) fn retire_selected_hold(&mut self, gesture: GestureId) {
        let _revoked = self.link.revoke_input_of(gesture);
        let mut steps = Steps::default();
        self.owner(|mut owner, mut cx| {
            if !owner.cancel_gesture(&mut cx, gesture, &mut steps) {
                let deferred = (cx.session).and_then(|session| {
                    cx.link.deferred_input_cancel(gesture, session.generation())
                });
                owner::drain(&mut cx, deferred.as_ref());
            }
        });
        self.apply_hold(steps, Instant::now());
    }

    /// A press of Esc is a hold's: one pending, or one waiting on the speech it cut.
    pub(super) fn hold_takes_escape(&self) -> bool {
        self.hold.state.escape_owner().is_some() || self.hold.barge.gesture().is_some()
    }

    /// Esc ends the hold that takes it. The owner hasn't heard of one that only waits, so that one
    /// ends as its keys' own Esc ends it, and its notice stays.
    pub(super) fn hold_escape(&mut self, now: Instant) {
        if self.hold.state.escape_owner().is_some() {
            return self.hold_cancel();
        }
        let steps = self.hold.barge.drop_hold(&self.hold.gates, None);
        self.apply_barge(steps, now);
    }

    /// Any cancel: the pending hold ends, or a standing notice clears.
    pub(super) fn hold_cancel(&mut self) {
        let dropped = self.hold.barge.drop_hold(&self.hold.gates, None);
        self.apply_barge(dropped, Instant::now());
        let (steps, queued) = self.owner(|mut owner, mut cx| owner.cancel(&mut cx));
        self.apply_hold(steps, Instant::now());
        self.owner(|_, mut cx| owner::drain(&mut cx, queued.as_ref()));
    }

    /// The brain was lost: a pending hold says so. Custody brings home the words of every hold it
    /// never stored; the peek says so of the ones the box will show.
    pub(super) fn hold_lost(&mut self) {
        self.hold.gates.present(None);
        let dropped = self.hold.barge.drop_hold(&self.hold.gates, None);
        self.apply_barge(dropped, Instant::now());
        // The voice owner has no words here, so of a pending hold it says they are lost.
        let steps = self.owner(|mut owner, cx| owner.lose(&cx, |_| false));
        let now = Instant::now();
        self.apply_hold(steps, now);
        if let Some(pictured) = self.chat.custody(Custody::spoken_lost) {
            self.hold_failed(boxed::spoken_says(pictured), now);
        }
    }

    /// The peek says what became of a hold's words the brain never kept, once they are in the box.
    pub(super) fn spoken_told(&mut self, now: Instant) {
        if let Some(says) = self.chat.take_spoken() {
            self.hold_failed(says, now);
        }
    }

    /// A hold's words are custody's until the brain says it stored the turn.
    pub(super) fn hold_data(&mut self, generation: u64, message: &DataToShell) {
        match message {
            DataToShell::HoldWords { gesture, words } => {
                (self.chat).hold_words(*gesture, generation, words.clone());
            }
            DataToShell::HoldStored { gesture } => {
                self.hold.state.stored(generation, *gesture);
                (self.chat).custody(|custody| custody.stored(*gesture, generation));
            }
            _ => {}
        }
    }

    /// A pair connected: the keys read its presentation for speech a hold may cut.
    pub(super) fn hold_connected(&mut self, session: &Session) {
        self.hold.gates.present(Some(session.presentation()));
        self.hold_cancel();
    }

    /// Quitting: hold-to-talk stops and a pending hold goes, with no step applied.
    pub(super) fn hold_quit(&mut self) {
        self.barge_quit();
        self.hold.answered = None;
        let _turn_ended = self.owner(|mut owner, mut cx| owner.quit(&mut cx, || {}));
        self.release_talk();
    }

    /// Steps the gates once something poked them or their deadline passed, and asks the pump to
    /// wake for the next.
    pub(super) fn hold_settle(&mut self, now: Instant) {
        self.answer_settle(None, now);
        self.drain_stops(now);
        self.hold_resume(now);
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
        // shortcut: a drain is read again every 25 ms (`barge::RECHECK`) and at its deadline,
        // since the quiet receipt, `RunEnd` and the narration handoff don't all reach the pump as
        // events; wake it from those once they do.
        if let Some(at) = self.hold.barge.wake(now)
            && (self.hold.barge_woken)
                .filter(|owed| *owed > now)
                .is_none_or(|owed| at < owed)
        {
            self.hold.barge_woken = Some(at);
            self.owed.push(Owed::Next(Next::Wake(at)));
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
        let reserved = reserved.on(self.saved_microphone());
        #[cfg(test)]
        let started = match self.hold.start.take() {
            Some(start) => start(reserved, session.alive()),
            None => MicOwner::start_reserved(reserved, session.alive()),
        };
        #[cfg(not(test))]
        let started = MicOwner::start_reserved(reserved, session.alive());
        self.microphone_opened();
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
                if let Some(running) = running {
                    started.running = Some((running, now));
                    self.hold.mic = Some(started);
                    self.hold_collect(now);
                } else {
                    self.microphone_opened();
                    self.hold_join(started);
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
                if receipt == Ok(Finalization::Discarded(MicError::Cancelled))
                    && self.hold.state.live(gesture)
                {
                    self.hold.cancelled_before_keys = Some(gesture);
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

    /// Carries out the hold custody retired: the voice owner ends it if it still holds it, which
    /// enqueues its one cancel (`Step::Cancelled`); otherwise the cancel goes from here.
    pub(super) fn carry_out(&mut self, now: Instant) {
        if let Some(retired) = self.chat.take_retired(None) {
            self.retire_hold(retired, now);
        }
        if !self.hold.quieted.is_empty() {
            let pair = self.session.as_ref().map(Session::generation);
            let adopted = self.hold.adoption();
            let runs = self.chat.runs();
            let named = runs.newest_run().max(self.sample.last_run());
            let sample = self.sample.active_run();
            let live = runs.stoppable();
            self.hold.quieted.retain(|&(generation, run)| {
                Some(generation) == pair
                    && (run > named
                        || live == Some(run)
                        || sample == Some(run)
                        || adopted == Some((generation, run)))
            });
        }
    }

    fn retire_hold(&mut self, retired: Retirement, now: Instant) {
        let Some(gesture) = retired.gesture() else {
            return;
        };
        if self.hold.state.owns(gesture) {
            self.chat.retire(retired);
            self.end_hold(Text::HoldCancelled, now);
        } else {
            let enqueued = match retired.cancel() {
                Some(_) => self.owner(|_, mut cx| {
                    cx.link.revoke_input_of(gesture);
                    cx.runs.cancel_hold_of(gesture);
                    owner::enqueue(&mut cx, Some(gesture), None)
                }),
                None => Enqueued::Covered,
            };
            self.publish(retired, enqueued);
        }
        // An owner that ended it without a cancel owed none: nothing is left to publish.
        let _unpublished = self.chat.take_retired(None);
    }

    /// The voice owner ended `gesture`'s hold on `pair`, its cancel `enqueued`: custody's
    /// retirement of it, the one taken or this end, is published and followed.
    fn hold_cancelled(&mut self, gesture: GestureId, pair: u64, enqueued: Enqueued) {
        let retired = match self.chat.take_retired(Some(gesture)) {
            Some(retired) => retired,
            None => self.chat.custody(|custody| custody.end(gesture, pair)),
        };
        self.publish(retired, enqueued);
    }

    /// Follows a retirement's published cancel: an adopted run's speaker goes quiet, or a failed
    /// cancel seals its pair.
    fn publish(&mut self, retired: Retirement, enqueued: Enqueued) {
        let cancel = retired.cancel();
        let follow = self
            .chat
            .custody(|custody| custody.published(retired, enqueued));
        let session = (self.session.clone())
            .filter(|s| cancel.is_some_and(|(_, pair)| pair == s.generation()));
        // A seal needs nothing more: a failed enqueue already ended its pair (`owner::enqueue`).
        if let (Follow::Quiet(tail), Some(session)) = (follow, session) {
            self.hold.stop_speaker(session, tail.run, Told::Brain);
            // Offered in this turn: the event's own drain may already have run.
            self.drain_stops(Instant::now());
        }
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

    pub(super) fn stop_line(&mut self) {
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.stop_line();
        }
    }

    /// The screen notice may have changed, once per applied link batch: the offer is published,
    /// and a hold showing the screen under a notice that isn't `On` stops its line.
    pub(super) fn hold_screen_changed(&mut self) {
        let offer = self.current_offer();
        self.publish_screen(offer);
    }

    /// Resolves the request target only when something that can move it changed, observes it,
    /// and takes back a published offer that no longer holds before a release can advance.
    pub(super) fn screen_moved(&mut self) {
        if self.screen_stamp() == self.screen_seen {
            return;
        }
        self.screen_sync();
    }

    fn screen_stamp(&self) -> (u64, u64, bool) {
        let epoch = self.chat.runs().screen_epoch();
        let choice = self.link.choice_revision();
        (epoch, choice, self.screen_hold_shows())
    }

    /// [`Self::screen_hold_lasts`] in a build that hears, and Screen Recording's row didn't read
    /// off. Only what is said waits on it: a typed message's screenshot needs no speech input, and
    /// the hold itself still asks, so its line can name the permission.
    pub(super) fn screen_hold_shows(&self) -> bool {
        self.screen_hold_lasts() && self.voice_models.speech_input && !self.recording_off()
    }

    /// [`Self::screen_moved`] for a change outside `Runs`, such as a default or catalog update.
    /// It also counts as a move inside `Runs`, so an ask owed while the target couldn't be named
    /// is tried again instead of waiting for a timer it doesn't have.
    pub(super) fn screen_recheck(&mut self) {
        self.chat.runs_mut().screen_recheck();
        self.screen_sync();
    }

    fn screen_sync(&mut self) {
        self.screen_seen = self.screen_stamp();
        self.screen_publish = true;
        let target = self.chat.screen_request_target(&self.prefs);
        self.chat.runs_mut().observe_screen_target(target);
        let runs = self.chat.screen_runs();
        let target = runs
            .filter(|_| self.screen_hold_shows())
            .map_or(ScreenTarget::Unsettled, |runs| {
                runs.screen_target(&self.prefs)
            });
        (self.chat).default_sees(target, self.prefs.default_model_name());
        let current = self.current_offer();
        let same = |a: Option<Offer>, b: Option<Offer>| {
            a.map(|offer| Offer { epoch: 0, ..offer }) == b.map(|offer| Offer { epoch: 0, ..offer })
        };
        let published = self.hold.gates.offer_now();
        if published.is_some() && !same(current, published) {
            self.publish_screen(None);
        }
    }

    /// Publishes what the settled state supports after posting the view for that event.
    pub(super) fn screen_settled(&mut self) {
        if std::mem::take(&mut self.screen_publish) {
            self.hold_screen_changed();
        }
    }

    /// Publishes `offer` for the current hold target, and stops a hold's line under a notice
    /// that isn't `On`.
    fn publish_screen(&mut self, offer: Option<Offer>) {
        let target = self
            .chat
            .screen_runs()
            .map_or(ScreenTarget::Unsettled, |runs| {
                runs.screen_target(&self.prefs)
            });
        let mut runs = self.chat.runs_mut();
        let mut owner = Owner {
            state: &mut self.hold.state,
            gates: &self.hold.gates,
        };
        let mut cx = Ctx {
            link: &self.link,
            session: self.session.as_ref(),
            runs: &mut runs,
        };
        let steps = owner.screen_changed(&mut cx, offer, target);
        drop(runs);
        self.apply_hold(steps, Instant::now());
    }

    fn hold_cover(
        &mut self,
        cover: Cover,
        display: Option<DisplayId>,
        held: TalkHeld,
        keys: Option<u64>,
        released_at: Instant,
        now: Instant,
    ) {
        let pointer = cover.pointer();
        let freeze = match &mut self.scenes {
            Scenes::Drawn(drawings) => {
                drawings.freeze_line(cover.gesture, pointer, released_at, now)
            }
            Scenes::Refused(_) => Freeze::Refused,
        };
        match freeze {
            Freeze::Waiting(target, deadline) => {
                self.hold.picture = Some(WaitingPicture {
                    cover,
                    display,
                    held,
                    keys,
                    target,
                    deadline,
                });
            }
            Freeze::Empty(target) => {
                self.stop_line();
                self.cover_picture(
                    cover,
                    display,
                    held,
                    keys,
                    Some((target, target.empty())),
                    now,
                );
            }
            Freeze::Refused => {
                self.stop_line();
                self.cover_picture(cover, display, held, keys, None, now);
            }
        }
    }

    pub(super) fn picture_due(&self) -> Option<Instant> {
        let picture = self.hold.picture.as_ref().map(|waiting| waiting.deadline);
        let unnamed = self.hold.unnamed.as_ref().map(|waiting| waiting.deadline);
        picture.into_iter().chain(unnamed).min()
    }

    pub(super) fn frozen_picture_pending(&self) -> bool {
        self.hold
            .picture
            .as_ref()
            .is_some_and(|waiting| waiting.target.has_frozen_ink())
    }

    pub(super) fn settle_picture(&mut self, now: Instant) {
        self.settle_unnamed(now);
        let Some(waiting) = self.hold.picture.take() else {
            return;
        };
        let gesture = waiting.cover.gesture;
        let ink = match &mut self.scenes {
            Scenes::Drawn(drawings)
                if now < waiting.deadline
                    && !self.quit
                    && self.keys.heard()
                    && waiting.keys == Some(self.keys.stamp)
                    && self.hold.state.live(gesture)
                    && self
                        .display
                        .as_ref()
                        .is_some_and(|display| !display.is_set()) =>
            {
                match drawings.release_ink(gesture, waiting.target) {
                    Ok(None) => {
                        self.hold.picture = Some(waiting);
                        return;
                    }
                    Ok(Some(ink)) => Some((waiting.target, ink)),
                    Err(()) => None,
                }
            }
            _ => None,
        };
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.finish_secondary(gesture);
        }
        self.cover_picture(
            waiting.cover,
            waiting.display,
            waiting.held,
            waiting.keys,
            ink,
            now,
        );
    }

    /// A release that waited for its monitors goes on once they are listed, its hold has ended or
    /// its wait is over.
    fn settle_unnamed(&mut self, now: Instant) {
        let Some(waiting) = self.hold.unnamed.take() else {
            return;
        };
        let gesture = waiting.cover.gesture;
        let live = !self.quit
            && self.keys.heard()
            && waiting.keys == Some(self.keys.stamp)
            && self.hold.state.live(gesture);
        let picture = match self.hold.listing_of(gesture).filter(|_| live) {
            Some(listing) => {
                if listing.monitors.is_pending() && !listing.moved() {
                    if now < waiting.deadline {
                        self.hold.unnamed = Some(waiting);
                        return;
                    }
                    listing.monitors = Poll::Ready(None);
                }
                Some(waiting.picture)
            }
            None => None,
        };
        self.cover_picture(
            waiting.cover,
            None,
            waiting.held,
            waiting.keys,
            picture,
            now,
        );
    }

    /// Asks for the cover a release's `picture` needs, once the monitor under its pointer has its
    /// name. A layout that changed since the hold started leaves the picture out: the point and the
    /// monitors would be of two layouts. Monitors that couldn't be read leave the name out.
    fn cover_picture(
        &mut self,
        cover: Cover,
        display: Option<DisplayId>,
        held: TalkHeld,
        keys: Option<u64>,
        picture: Option<(ReleaseTarget, VisibleTrail)>,
        now: Instant,
    ) {
        let (display, picture) = match (self.hold.listing_of(cover.gesture), picture) {
            (Some(listing), Some(_)) if listing.moved() => (None, None),
            (Some(listing), Some(picture)) => match &listing.monitors {
                Poll::Pending => {
                    self.hold.unnamed = Some(Unnamed {
                        cover,
                        held,
                        keys,
                        picture,
                        deadline: now + LIST_WAIT,
                    });
                    return;
                }
                Poll::Ready(Some(monitors)) => {
                    let on = |monitor: &&Monitor| monitor.bounds.contains(cover.pointer());
                    match monitors.iter().find(on) {
                        Some(monitor) => (monitor.name, Some(picture)),
                        None => (None, None),
                    }
                }
                Poll::Ready(None) => (display, Some(picture)),
            },
            (_, picture) => (display, picture),
        };
        let input = CaptureFor::Gesture(cover.gesture);
        let target = picture.as_ref().map(|(target, _)| *target);
        let ink = picture.map(|(_, ink)| (ink, display));
        let ticket = HoldCover { cover, ink, keys };
        let asked = target.is_some()
            && self
                .request_capture(input, Admission::Screen(held, target), now)
                .is_ok();
        // Its watch may have left the wait as it was asked; the ticket is answered either way.
        let waiting = (self.watch.as_mut())
            .filter(|watch| asked && matches!(watch.phase, WatchPhase::Covering(_, None)));
        if let Some(watch) = waiting {
            watch.phase = WatchPhase::Covering(held, Some(ticket));
        } else {
            self.fade_picture(input, now);
            self.hold_covered(ticket, Err(Error::Busy), now);
        }
    }

    pub(super) fn fade_picture(&mut self, input: CaptureFor, now: Instant) {
        if let (CaptureFor::Gesture(gesture), Scenes::Drawn(drawings)) = (input, &mut self.scenes) {
            drawings.resume_fade(gesture, now);
        }
    }

    /// Covered presence, or failed to: the release is stamped with the input counter read now,
    /// after the last exclude, and a watch comes back only while the release still holds.
    pub(super) fn hold_covered(
        &mut self,
        ticket: HoldCover,
        cover: Result<LeaseGeneration, Error>,
        now: Instant,
    ) -> Option<HoldWatch> {
        let HoldCover {
            cover: ticket,
            ink,
            keys,
        } = ticket;
        let gesture = ticket.gesture;
        let read = self.counter.map(|read| (cover, read));
        let (steps, watch) = self.owner_live(gesture, keys, now, |mut owner, mut cx, _, inputs| {
            owner.covered_visible(&mut cx, ticket, ink, read, inputs)
        });
        self.apply_hold(steps, now);
        let watch = watch?;
        let holds = self.owner_live(gesture, keys, now, |owner, cx, live, _| {
            owner.holds(&cx, &watch, live)
        });
        match holds {
            Ok(()) => Some(HoldWatch { watch, keys }),
            Err(reason) => {
                self.hold_watched(HoldWatch { watch, keys }, Err(reason), now);
                None
            }
        }
    }

    /// The screen watch started, or the reason it didn't or lapsed: the release goes, or is
    /// refused, and settles.
    pub(super) fn hold_watched(
        &mut self,
        ticket: HoldWatch,
        started: Result<(), FailureReason>,
        now: Instant,
    ) {
        let HoldWatch { watch, keys } = ticket;
        let steps = self.owner_live(
            watch.gesture,
            keys,
            now,
            |mut owner, mut cx, live, target| owner.watched(&mut cx, watch, started, live, target),
        );
        self.apply_hold(steps, now);
    }

    /// Custody hears a `KeyUp` the voice owner sent, whichever of its steps sent it.
    fn hold_released(&mut self) {
        let sent =
            (self.hold.state.pending.as_ref()).filter(|hold| matches!(hold.source(), Source::Sent));
        if let Some(hold) = sent {
            let (gesture, pair) = (hold.token().gesture(), hold.session().generation());
            self.chat.custody(|custody| custody.released(gesture, pair));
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
            self.show_hold_notice(text, now);
        }
    }

    fn show_hold_notice(&mut self, text: Text, now: Instant) {
        self.hold.failed = Some((now, text));
        self.surface(SurfaceEvent::Peek(PeekEvent::Failed(now)), now);
    }

    /// Custody admits the recognized hold, or the owner refuses it, before it begins.
    fn hold_begin(&mut self, ticket: Ticket, now: Instant) {
        let (gesture, pair) = (ticket.gesture, ticket.session.generation());
        // A hold the box's move retired goes first, so its cancel isn't owed here.
        self.chat.follow_box();
        self.carry_out(now);
        let admitted = self.chat.custody(|custody| custody.hold(gesture, pair));
        let replaced = match admitted {
            Ok(replaced) => replaced,
            Err(refused) => {
                tracing::debug!(stage = ?FailureStage::Admission, ?refused, "held speech input refused");
                let steps = self.owner(|mut owner, cx| owner.refuse(&cx, &ticket));
                self.apply_hold(steps, now);
                return;
            }
        };
        self.chat.retire(replaced);
        self.carry_out(now);
        let current = self.hold.gates.publish(self.current_offer());
        let offer =
            (self.hold.gates.offer_of(ticket.gesture)).filter(|seen| Some(*seen) == current);
        let (gesture, keys) = (ticket.gesture, Some(self.keys.stamp));
        let steps = self.owner_live(gesture, keys, now, |mut owner, cx, _, inputs| {
            owner.begin(cx, ticket, offer, inputs)
        });
        // Told the brain, or not: custody's hold opens, or ends unpublished.
        let opened = self.hold.state.owns(gesture);
        let to = Reader::of(&self.chat.runs(), &self.prefs);
        let pictured = (self.hold.state.recovery.as_ref()).is_some_and(|slot| slot.picture);
        self.chat.custody(|custody| {
            if opened {
                custody.opened(gesture, pair);
                custody.listens(gesture, pair, to, pictured);
            } else {
                drop(custody.end(gesture, pair));
            }
        });
        if opened && let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.begin_line(gesture);
            if pictured && drawings.lists_monitors {
                self.hold.listing = Some(Listing {
                    gesture,
                    layout: self.display.clone(),
                    monitors: Poll::Pending,
                });
                self.owed.push(Owed::Next(Next::Monitors(gesture)));
            }
        }
        self.apply_hold(steps, now);
    }

    /// Applies the owner's steps in order, answering each ticket.
    pub(super) fn apply_hold(&mut self, steps: impl IntoIterator<Item = Step>, now: Instant) {
        for step in steps {
            match step {
                Step::Notice { text, .. } => {
                    if text == Text::HoldListening {
                        self.surface(SurfaceEvent::Peek(PeekEvent::TurnBegan), now);
                    }
                    self.hold_failed(text, now);
                }
                // A newer hold began: an older failure no longer leads the peek, nor does an
                // older answer's speech end its turn.
                Step::TurnBegan => {
                    self.hold.cancelled_before_keys = None;
                    self.hold.failed = None;
                    self.hold.answered = None;
                    self.hold.covered = self.peek.as_ref().is_some_and(|peek| peek.shows().0);
                    self.wake_stage();
                }
                Step::TurnEnded(answered) => {
                    // The run that took the hold over keeps its turn until `answer_settle` ends it.
                    if !answered.is_some_and(|run| self.hold_answered(run)) {
                        let ending = self.hold.state.status.and_then(owner::ending);
                        let ended = PeekEvent::TurnEnded(ending.unwrap_or(Ending::Dropped));
                        self.surface(SurfaceEvent::Peek(ended), now);
                    }
                }
                // The loss shows once, at the refresh it asked for; a later one shows the status.
                Step::Refresh => {
                    if let Some(text) = self.hold.state.lost.take().or(self.hold.state.status) {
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
                // A hold shows the screen only under the offer its key-down saw, still current.
                Step::Begin(ticket) => self.hold_begin(ticket, now),
                Step::Cancelled(gesture, pair, enqueued) => {
                    self.hold_cancelled(gesture, pair, enqueued);
                }
                Step::Admitted { dispatch: true } => self.hold.gates.poke(),
                Step::StartLine(gesture, origin) => {
                    if let Scenes::Drawn(drawings) = &mut self.scenes {
                        drawings.start_line(gesture, origin, now);
                    }
                }
                Step::StopLine => self.stop_line(),
                // The brain never saw this lease, or its release didn't go: it goes back now, and no
                // later one does.
                Step::Revoke(lease) => self.capture.revoked(lease),
                Step::ReleaseFailed(gesture, lease) => {
                    self.drive(|driver| driver.marks_dropped(gesture));
                    self.capture.revoked(lease);
                }
                Step::Leased(lease) => {
                    let session = self.session.as_ref().map(Session::generation);
                    if let (Some(session), Some(watch)) = (session, &self.watch) {
                        self.capture.publish(lease, session, watch.input);
                    }
                }
                Step::MarksDropped(gesture) => {
                    self.drive(|driver| driver.marks_dropped(gesture));
                }
                Step::MarksChanged => {
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method's path fixes the driver's lifetime before the borrow names it"
                    )]
                    self.drive(|driver| driver.marks_changed());
                }
                // tell_kumo follows each event.
                Step::Dock
                | Step::ShowAnswer
                | Step::Admitted { dispatch: false }
                | Step::Failed(_) => {}
            }
        }
        self.hold_released();
        // The keys took the Esc before the owner heard of the hold, so it goes back once the
        // owner holds none for that gesture, whatever the step that let it go.
        // A hold waiting on speech it cut keeps it: the owner hears of that hold once it goes on.
        if self.hold.escape.is_some()
            && self.hold.escape != self.hold.state.escape_owner()
            && self.hold.escape != self.hold.barge.gesture()
        {
            self.release_talk();
        }
    }
}

#[path = "barge.rs"]
pub(in crate::platform::shell) mod barge;

#[cfg(test)]
#[path = "hold_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "screen_tests.rs"]
mod screen_tests;
