//! Esc's one decision, owned by the pump. The typing panel, the pop-out and Welcome are its
//! sources, and shell-core's order says what a press does: stop what moves, then clear a drawing,
//! then dismiss the panel. The stop and the clear reach the presenter before the brain is told.

use std::time::{Duration, Instant};

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_protocol::message::RunId;
use kumochi_shell_core::escape::{
    self, Activity, AfterClear, AfterPull, Escape, Panel, SpeechEscapeOwner, SpeechPress,
    SpeechRoute, SpeechStop,
};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::link::policy::Told;
use kumochi_shell_core::presence::wanted::{Event as SurfaceEvent, PeekEvent};
use kumochi_shell_core::presenter::owner::{self, Port};
use kumochi_shell_core::settings::Field;

use super::pointer::PullInput;
use super::pull::Origin;
use super::{EscapeAsk, KeyEffect, Next, Owed, Request, Scenes, Shell, TypingEvent};
use crate::platform::EscapeSource;
use crate::ui::kumo::display_at;

const NAMES: [Field; 2] = [Field::Assistant, Field::User];

/// The first wait before a busy speech read is asked again; it doubles up to three times.
const SPEECH_RETRY: Duration = Duration::from_millis(10);

/// Plain Esc for a shown drawing as the pump follows it, apart from the keys: a system can give it
/// without the permission the hold chord needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct EscapeRole {
    /// Whose registration it is.
    pub(super) source: EscapeSource,
    /// Not wired, or lost with the keys that held it: final.
    pub(super) failed: bool,
    /// What plain Esc was last asked.
    pub(super) ask: EscapeAsk,
    /// The system refused that ask's hold.
    pub(super) refused: bool,
}

/// The speech lease the pump last read: the pair that presents a run's audio, the run, and when
/// that evidence runs out.
#[derive(Debug, Default)]
pub(super) struct Speech {
    pub(super) lease: Option<(u64, RunId, Instant)>,
    /// Busy reads in a row, up to three: the next retry waits twice as long for each.
    busy: u32,
    /// The earliest pump wake owed and not yet reached: a lease's end, or a busy read's retry.
    woken: Option<Instant>,
}

/// What an input's stop of the speech it cut came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stopped {
    /// Its pair is no longer the open one.
    Stale,
    Speaker,
    Run,
    /// The brain's queue refused the stop, which ended the pair.
    Refused,
}

/// What a press of Esc goes to, in Esc's order: a pending hold, what is expanded over the chat, the
/// File issue question, an open question, a playing voice sample, then the panel's own decision.
enum EscapeTaker {
    Hold,
    Expanded,
    Consent,
    Question,
    Sample,
    Panel(Panel),
}

impl Shell {
    /// One Esc press from the typing panel (`Panel::Open`) or the pop-out, which Esc never closes
    /// (`Panel::Closed`). A pending hold, an open question or a playing voice sample takes it
    /// first. True when the press dismisses the panel.
    pub(super) fn escape(&mut self, panel: Panel, now: Instant) -> bool {
        matches!(self.escape_at(panel, now), (Escape::Dismiss, _))
    }

    /// [`Self::escape`]'s body, with the decision and the layer it was made for: an edit's cancel
    /// names the layer, so a lower one closes only when the press reached it.
    fn escape_at(&mut self, panel: Panel, now: Instant) -> (Escape, Panel) {
        let taker = self.escape_taker(panel);
        let (decision, reached) = match taker {
            EscapeTaker::Panel(reached) => {
                let decision = if reached == Panel::Rename {
                    // The host still says what's moving and what counts as a drawing; the
                    // rename open in it is the layer a press that would dismiss reaches first.
                    match self.escape_decision(panel, now) {
                        Escape::Dismiss | Escape::Ignore => Escape::CancelEdit,
                        decided => decided,
                    }
                } else {
                    self.escape_decision(reached, now)
                };
                (decision, reached)
            }
            _ => (Escape::Ignore, panel),
        };
        // Esc is a key like any other to screen marks: they go at every press, which was decided
        // with them up.
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        self.drive(|driver| driver.marks_changed());
        match taker {
            EscapeTaker::Hold => {
                self.hold_cancel();
                return (Escape::Ignore, reached);
            }
            EscapeTaker::Expanded => {
                self.chat.close_expanded();
                return (Escape::Ignore, reached);
            }
            EscapeTaker::Consent => {
                self.issue_cancel();
                return (Escape::Ignore, reached);
            }
            EscapeTaker::Question => {
                self.close_question();
                return (Escape::Ignore, reached);
            }
            EscapeTaker::Sample => {
                self.stop_sample();
                return (Escape::Ignore, reached);
            }
            // A stored drawing asked for or shown takes the press, and nothing else does.
            EscapeTaker::Panel(_) if self.preview_up() => {
                self.hide_drawing(None);
                return (Escape::Ignore, reached);
            }
            EscapeTaker::Panel(_) => self.typed_gave_way(now),
        }
        match decision {
            Escape::Stop => self.stop_escape(now),
            Escape::Clear => self.clear_drawings(),
            Escape::Dismiss => return (Escape::Dismiss, reached),
            Escape::CancelEdit => {
                if reached == Panel::Rename {
                    if let Some(thread) = self.chat.rename_cancelled() {
                        self.owed.push(Owed::Next(Next::Renamed(thread, None)));
                    }
                } else {
                    for field in NAMES {
                        self.prefs.cancel(field);
                    }
                    self.prefs.cancel_help();
                }
            }
            Escape::CancelPull | Escape::Ignore => {}
        }
        (decision, reached)
    }

    /// What a press of Esc from `panel` goes to.
    fn escape_taker(&self, panel: Panel) -> EscapeTaker {
        if self.hold.state.escape_owner().is_some() {
            EscapeTaker::Hold
        } else if self.chat.expanded_takes_escape() {
            EscapeTaker::Expanded
        } else if self.issue_consent_open() {
            EscapeTaker::Consent
        } else if self.asking() {
            EscapeTaker::Question
        } else if self.sample_view().active {
            EscapeTaker::Sample
        } else if NAMES
            .into_iter()
            .any(|field| self.prefs.editing(field) && !self.prefs.field(field).saving)
            || (self.prefs.help_editing() && !self.prefs.help_saving())
        {
            // An unsaved name in either Settings host is the host's edit, which Esc's order
            // cancels before it dismisses anything; one already saving can't be cancelled.
            EscapeTaker::Panel(Panel::SettingsEdit)
        } else if self.chat.renaming().is_some() {
            // The Tasks visit's open rename is a layer of its own: the press reaches it whatever
            // holds the focus, since the field lets a press blur it, but only while Tasks shows.
            EscapeTaker::Panel(Panel::Rename)
        } else {
            EscapeTaker::Panel(panel)
        }
    }

    /// The held plain Esc's press: the typing panel's own Esc when it was in front, else the
    /// pop-out's, which never dismisses. After a pending hold, a press on speech from outside
    /// Kumochi only stops that speech, and one on a pair that's gone does nothing.
    pub(super) fn key_escape(&mut self, owner: SpeechEscapeOwner, now: Instant) {
        let press = SpeechPress::capture(self.speech.lease, now, owner)
            .filter(|_| self.hold.state.escape_owner().is_none());
        if let Some(press) = press {
            match press.route(self.open_session().as_ref().map(Session::generation)) {
                SpeechRoute::Outside => {
                    self.stop_speech(press, now);
                    return;
                }
                SpeechRoute::Stale => return,
                SpeechRoute::Current => {}
            }
        }
        match self.panel().filter(|_| owner == SpeechEscapeOwner::Panel) {
            Some(panel) => {
                let placed = self.typed(TypingEvent::Escape(panel.opening.id()), now);
                debug_assert!(placed.is_none(), "an Escape never places the dock");
            }
            None => {
                self.escape(Panel::Closed, now);
            }
        }
    }

    /// Admits the press `stamp` on Kumo and asks its input surface to take the pointer. A capture
    /// that may still take a frame refuses it, as he refuses a capture.
    pub(super) fn grab_kumo(
        &mut self,
        stamp: u64,
        origin: Origin,
        at: [i32; 2],
        now: Instant,
    ) -> Option<Request> {
        let capturing =
            self.capture.stand() != super::Stand::Idle || self.capture.has_published_capture(now);
        if self.quitting_or_restarting() || capturing || !self.pulls.grab(stamp, origin, at, now) {
            return None;
        }
        self.owed
            .push(Owed::Next(Next::CapturePull(stamp, self.link.clone())));
        self.pull_hold_changed(now)
    }

    pub(super) fn pulled(&mut self, stamp: u64, input: PullInput, now: Instant) -> Option<Request> {
        if self.pulls.held() != Some(stamp) {
            return None;
        }
        if self.quitting_or_restarting() {
            self.quit_pull(now);
            return None;
        }
        if let PullInput::Move(at) = input
            && let Some((_, scale)) = display_at(PhysicalPoint(at))
        {
            self.pulls.over(scale, now);
        }
        self.pulls.step(input, now);
        if input == PullInput::Escaped {
            self.pull_escaped(now);
        }
        self.pull_hold_changed(now)
    }

    pub(super) fn quitting_or_restarting(&self) -> bool {
        self.quit || self.quitting.is_some() || self.link.is_quitting() || self.link.restarting()
    }

    /// Drop even a returning picture. A held placement must not replay on the way out.
    pub(super) fn quit_pull(&mut self, now: Instant) {
        let held = self.pulls.held().is_some();
        self.pulls.cancel();
        if held {
            self.placing.stop();
            let released = self.pull_hold_changed(now);
            debug_assert!(
                released.is_none(),
                "quitting must not replay a dock placement"
            );
        }
    }

    /// Keeps the peek open and the dock in place while Kumo is held off it.
    fn pull_hold_changed(&mut self, now: Instant) -> Option<Request> {
        let held = self.pulls.holds_dock();
        self.surface(SurfaceEvent::Peek(PeekEvent::PullHeld(held)), now);
        if held {
            self.placing.hold();
            None
        } else {
            self.placing.release_hold(&mut self.dock, now)
        }
    }

    /// Esc cancelled the pull, which held it on the UI thread. As every press it takes the screen
    /// marks, and then, as D1's `AfterPull`, stops only the answer whose marks it took.
    fn pull_escaped(&mut self, now: Instant) {
        let speech = SpeechPress::capture(self.speech.lease, now, SpeechEscapeOwner::Panel);
        let marked = match &self.scenes {
            Scenes::Drawn(drawings) => drawings.presenter().marks_shown(),
            Scenes::Refused(_) => None,
        };
        let press = escape::Press::new(speech, marked, &self.chat.runs());
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        self.drive(|driver| driver.marks_changed());
        match press.after_pull() {
            Some(AfterPull::Speech(speech)) => {
                self.stop_speech(speech, now);
            }
            Some(AfterPull::Run) => {
                self.stop_moving();
            }
            None => {}
        }
    }

    /// Plain Esc's press or the system's refusal of its hold, unless plain Esc failed.
    pub(super) fn plain_escaped(&mut self, effect: KeyEffect, now: Instant) {
        match effect {
            _ if self.plain_escape.failed => {}
            KeyEffect::Escape(owner) => self.key_escape(owner, now),
            KeyEffect::EscapeRefused(refused) => self.plain_escape.refused = refused,
            _ => {}
        }
    }

    /// Reads the speech lease by GPUI's rule: a busy owner keeps only a lease still live for this
    /// pair, and the pump wakes again after a doubling backoff, or else at the lease's end.
    pub(super) fn read_speech(&mut self, now: Instant) {
        let session = self.session.as_ref().map(Session::generation);
        let read = session.map(|session| {
            self.link
                .output()
                .speech(session)
                .map(|lease| lease.map(|(run, until)| (session, run, until)))
        });
        let speech = &mut self.speech;
        speech.lease = match read {
            Some(Ok(lease)) => lease,
            Some(Err(_)) => speech
                .lease
                .filter(|&(held, _, until)| Some(held) == session && until > now),
            None => None,
        };
        let wake = if let Some(Err(_)) = read {
            let at = now + SPEECH_RETRY * 2_u32.pow(speech.busy);
            speech.busy = (speech.busy + 1).min(3);
            Some(at)
        } else {
            speech.busy = 0;
            speech.lease.map(|(.., until)| until)
        };
        speech.woken = speech.woken.filter(|&owed| owed > now);
        // A wake already owed reads the lease again, so only an earlier one is owed beside it.
        if let Some(at) = wake
            && speech.woken.is_none_or(|owed| at < owed)
        {
            speech.woken = Some(at);
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
    }

    /// The run whose audio the native route presents at `now`, and when that evidence ends.
    pub(super) fn speaking(&self, now: Instant) -> Option<(RunId, Instant)> {
        self.speech
            .lease
            .filter(|&(.., until)| until > now)
            .map(|(_, run, until)| (run, until))
    }

    /// Esc's stop: stop speech on its own pair, or stop what moves if there was no speech press.
    fn stop_escape(&mut self, now: Instant) {
        let Some(press) = SpeechPress::capture(self.speech.lease, now, SpeechEscapeOwner::Panel)
        else {
            self.stop_moving();
            return;
        };
        let route = press.route(self.open_session().as_ref().map(Session::generation));
        if route == SpeechRoute::Current {
            self.stop_speech(press, now);
        }
    }

    /// The run Esc's stop would stop at `now`: the moving run, else the one whose drawing still
    /// moves.
    pub(super) fn moving(&self, now: Instant) -> Option<RunId> {
        let runs = self.chat.runs();
        match &self.scenes {
            Scenes::Drawn(drawings) => escape::moving_run(&runs, drawings.presenter(), now),
            Scenes::Refused(_) => runs.stoppable(),
        }
    }

    /// Stops `press`'s speech on its own pair as shell-core's press decides: a live run through
    /// the moving stop, whose speaker stop follows the brain's, and an ended run's tail at its
    /// speaker only, with nothing told the brain. Does nothing when that pair isn't open.
    fn stop_speech(&mut self, press: SpeechPress, now: Instant) {
        let stop = press.stop(&self.chat.runs(), self.moving(now));
        match stop {
            SpeechStop::Speaker => {
                self.stop_speech_as(press, stop, now);
            }
            SpeechStop::Run if self.speech_pair(press).is_some() => {
                self.stop_moving();
            }
            SpeechStop::Run => {}
        }
    }

    /// An input that cuts speech stops exactly `press.run` by `stop`: its tail at its speaker,
    /// or the run alone fenced while it still moves, its scenes or the brain told first and its
    /// speaker after the brain's. Nothing else that moves is stopped.
    pub(super) fn stop_speech_as(
        &mut self,
        press: SpeechPress,
        stop: SpeechStop,
        now: Instant,
    ) -> Stopped {
        let Some(session) = self.speech_pair(press) else {
            return Stopped::Stale;
        };
        match stop {
            SpeechStop::Speaker => {
                self.hold
                    .stop_speaker(session, press.run, Told::SpeakerOnly);
                Stopped::Speaker
            }
            SpeechStop::Run if self.fence_spoken(press.run, session, now) => Stopped::Run,
            SpeechStop::Run => Stopped::Refused,
        }
    }

    /// The open pair `press`'s speech is on.
    fn speech_pair(&self, press: SpeechPress) -> Option<Session> {
        self.open_session()
            .filter(|pair| press.on(Some(pair.generation())))
    }

    /// Fences `run` alone while it is the moving run, and tells its stop: a run already ended or
    /// replaced stops nothing, and a fully written one loses only its voice. False when the brain's
    /// queue refused the stop, which ended the pair.
    fn fence_spoken(&mut self, run: RunId, session: Session, now: Instant) -> bool {
        if self.moving(now) != Some(run) {
            return true;
        }
        let quieted = self.chat.runs_mut().quiet_run(run);
        if let Some(message) = quieted {
            return self.tell_stop(session, message);
        }
        let Some(message) = self.chat.runs_mut().fence_run(run) else {
            return true;
        };
        if self
            .drive(|driver| owner::stop_run(driver, message.clone()))
            .is_none()
        {
            return self.tell_stop(session, message);
        }
        self.open_session()
            .is_some_and(|open| open.generation() == session.generation())
    }

    /// Asks for plain Esc while a drawing is shown, as D1 holds it, or while Kumo speaks: what the
    /// presenter shows, or the runs' drawing while the typing panel is open.
    pub(super) fn escape_settle(&mut self) {
        let ask = if self.escape_wanted(Instant::now()) && !self.plain_escape.failed {
            EscapeAsk::Hold
        } else {
            EscapeAsk::Release
        };
        if ask != self.plain_escape.ask {
            self.plain_escape.ask = ask;
            self.owed.push(Owed::Next(Next::Escape(ask)));
        }
    }

    /// Whether a drawing or Kumo's speech wants plain Esc, held or not.
    fn escape_wanted(&self, now: Instant) -> bool {
        let speaking = self.speaking(now).is_some();
        let Scenes::Drawn(drawings) = &self.scenes else {
            return speaking;
        };
        speaking
            || self.preview_up()
            || drawings.presenter().drawn()
            || (self.chat.runs().drawing() && self.panel().is_some())
    }

    /// Whether plain Esc is wanted and neither refused nor lost, so a press of it stops what
    /// wants it.
    pub(super) fn escape_held(&self, now: Instant) -> bool {
        self.escape_wanted(now) && !(self.plain_escape.refused || self.plain_escape.failed)
    }

    /// The peek's Esc control while the plain Esc speech or a drawing wants isn't held, because
    /// plain Esc failed or the system refused it: what a press of it does, `Stop` or `Clear`, as
    /// [`Self::escape`] decides it for the key.
    /// None while the press would go to something else first.
    pub(super) fn escape_control(&self, now: Instant) -> Option<Escape> {
        // A stored drawing takes the press, and its row offers Cancel or Hide instead.
        if !(self.plain_escape.refused || self.plain_escape.failed)
            || !self.escape_wanted(now)
            || self.preview_up()
        {
            return None;
        }
        let EscapeTaker::Panel(panel) = self.escape_taker(Panel::Closed) else {
            return None;
        };
        Some(self.escape_decision(panel, now))
            .filter(|decision| matches!(decision, Escape::Stop | Escape::Clear))
    }

    /// What a press from `panel` does at `now`. Speech counts unless a focused panel other than
    /// the typing panel takes the press itself, as GPUI's `speaking` has it.
    pub(in crate::platform::shell) fn escape_decision(&self, panel: Panel, now: Instant) -> Escape {
        let speaking = matches!(panel, Panel::Open | Panel::Closed) && self.speaking(now).is_some();
        let runs = self.chat.runs();
        let Scenes::Drawn(drawings) = &self.scenes else {
            let activity = Activity {
                working: runs.working() && self.open_session().is_some(),
                speaking,
                ..Activity::default()
            };
            return escape::decide(activity, panel);
        };
        let presenter = drawings.presenter();
        let activity = Activity {
            working: runs.working() || presenter.live_work(now) || self.covering(),
            speaking,
            drawing: (runs.drawing() && panel == Panel::Open) || presenter.drawn(),
            ..Activity::default()
        };
        escape::local_decision(activity, panel, presenter)
    }

    /// Esc's clear of an idle drawing: a stored drawing shown again goes first; else the
    /// presenter's own clear when it holds the scenes, which tells the brain, else the runs'
    /// `ClearDrawing`.
    fn clear_drawings(&mut self) {
        let Scenes::Drawn(drawings) = &self.scenes else {
            return;
        };
        // A stored drawing shown again is never live, so Esc takes it down without a clear.
        if drawings.presenter().preview().is_some() {
            self.hide_drawing(None);
            return;
        }
        let cleared = escape::clear(&mut self.chat.runs_mut(), drawings.presenter());
        self.drive(|driver| {
            driver.grant(cleared.credit);
            match cleared.then {
                AfterClear::Presenter => {
                    let effects = driver.presenter().clear(Instant::now());
                    owner::scene_effects(driver, effects);
                }
                AfterClear::Tell(Some(message)) => driver.tell(message),
                AfterClear::Tell(None) => {}
            }
        });
    }
}
