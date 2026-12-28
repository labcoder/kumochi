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

use super::pointer::PullInput;
use super::pull::Origin;
use super::{EscapeAsk, KeyEffect, Next, Owed, Request, Scenes, Shell};
use crate::platform::EscapeSource;
use crate::platform::erase::Page;
use crate::platform::settings_view::TextField;
use crate::ui::kumo::display_at;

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
/// File issue question, an open question, a playing voice sample, then the panel's own decision,
/// with the edit open in it, which a press that would dismiss the panel cancels instead.
#[derive(Clone, Copy)]
enum EscapeTaker {
    Hold,
    Expanded,
    Consent,
    Question,
    Sample,
    Panel(Option<Edit>),
}

/// Where a press of Esc came from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EscapeFrom {
    /// This field of General, which had the focus.
    Field(TextField),
    /// Anywhere else in the host.
    Host,
    /// Another app, where nobody is in an edit of Kumochi's.
    Outside,
}

/// The one edit a press of Esc can cancel.
#[derive(Clone, Copy)]
enum Edit {
    Settings(TextField),
    Key,
    Rename,
}

impl Shell {
    /// One Esc press from the typing panel (`Panel::Open`) or the pop-out, which Esc never closes
    /// (`Panel::Closed`). A pending hold, an open question or a playing voice sample takes it
    /// first. True when the press dismisses the panel.
    pub(super) fn escape(&mut self, panel: Panel, now: Instant) -> bool {
        self.escape_from(panel, EscapeFrom::Host, now)
    }

    /// [`Self::escape`] for a press from a part of the panel, or from another app.
    pub(super) fn escape_from(&mut self, panel: Panel, from: EscapeFrom, now: Instant) -> bool {
        let taker = self.escape_taker(panel, from);
        // The host says what's moving and what counts as a drawing; the edit open in it is the
        // layer a press that would dismiss reaches first.
        let decision = match (taker, self.escape_decision(panel, now)) {
            (EscapeTaker::Panel(Some(_)), Escape::Dismiss | Escape::Ignore) => Escape::CancelEdit,
            (_, decided) => decided,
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
                self.hold_escape(now);
                return false;
            }
            EscapeTaker::Expanded => {
                self.chat.close_expanded();
                return false;
            }
            EscapeTaker::Consent => {
                self.issue_cancel();
                return false;
            }
            EscapeTaker::Question => {
                self.close_question();
                return false;
            }
            EscapeTaker::Sample => {
                self.stop_sample();
                return false;
            }
            // A stored drawing asked for or shown takes the press, and nothing else does.
            EscapeTaker::Panel(_) if self.preview_up() => {
                self.hide_drawing(None);
                return false;
            }
            EscapeTaker::Panel(_) => self.typed_gave_way(now),
        }
        match decision {
            Escape::Stop => self.stop_escape(now),
            Escape::Clear => self.clear_drawings(),
            Escape::Dismiss => return true,
            Escape::CancelEdit => {
                if let EscapeTaker::Panel(Some(edit)) = taker {
                    self.cancel_edit(edit);
                }
            }
            Escape::CancelPull | Escape::Ignore => {}
        }
        false
    }

    fn cancel_edit(&mut self, edit: Edit) {
        match edit {
            Edit::Key => self.connections.retire_key(),
            Edit::Settings(TextField::Name(field)) => self.prefs.cancel(field),
            Edit::Settings(TextField::Help) => self.prefs.cancel_help(),
            Edit::Rename => {
                if let Some(thread) = self.chat.rename_cancelled() {
                    self.owed.push(Owed::Next(Next::Renamed(thread, None)));
                }
            }
        }
    }

    /// What a press of Esc from `panel` goes to.
    fn escape_taker(&self, panel: Panel, from: EscapeFrom) -> EscapeTaker {
        if self.hold_takes_escape() {
            EscapeTaker::Hold
        } else if self.chat.expanded_takes_escape() {
            EscapeTaker::Expanded
        } else if self.issue_consent_open() {
            EscapeTaker::Consent
        } else if self.asking() {
            EscapeTaker::Question
        } else if self.sample_view().active {
            EscapeTaker::Sample
        } else if let Some(field) = self.settings_edit(panel, from) {
            EscapeTaker::Panel(Some(Edit::Settings(field)))
        } else if from != EscapeFrom::Outside && self.connections.checking_from(panel) {
            EscapeTaker::Panel(Some(Edit::Key))
        } else if from != EscapeFrom::Outside && self.chat.renaming().is_some() {
            // The Tasks visit's open rename is a layer of its own: the press reaches it whatever
            // holds the focus, since the field lets a press blur it, but only while Tasks shows.
            EscapeTaker::Panel(Some(Edit::Rename))
        } else {
            EscapeTaker::Panel(None)
        }
    }

    /// The unsaved text a press from `panel` can cancel: that of the field the person is in, which a
    /// press in General names and Welcome's step has one of. Any other draft stays for them, and one
    /// already saving can't be cancelled.
    fn settings_edit(&self, panel: Panel, from: EscapeFrom) -> Option<TextField> {
        let field = match (panel, self.page, from) {
            (Panel::Onboarding, Page::Welcome(step), _) => TextField::Name(step.field()?),
            (_, _, EscapeFrom::Field(field)) => field,
            _ => return None,
        };
        let unsaved = match field {
            TextField::Name(name) => self.prefs.editing(name) && !self.prefs.field(name).saving,
            TextField::Help => self.prefs.help_editing() && !self.prefs.help_saving(),
        };
        unsaved.then_some(field)
    }

    /// The held plain Esc's press: the typing panel's own Esc when it was in front, else the
    /// pop-out's, which never dismisses. After a pending hold, a press on speech from outside
    /// Kumochi only stops that speech, and one on a pair that's gone does nothing. So does one from
    /// outside that is handled once nothing holds plain Esc any more: it was for what has ended.
    pub(super) fn key_escape(&mut self, owner: SpeechEscapeOwner, now: Instant) {
        if owner == SpeechEscapeOwner::Outside
            && !self.hold_takes_escape()
            && !self.escape_wanted(now)
        {
            return;
        }
        let press = SpeechPress::capture(self.speech.lease, now, owner)
            .filter(|_| !self.hold_takes_escape());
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
        let from = match owner {
            SpeechEscapeOwner::Outside => EscapeFrom::Outside,
            SpeechEscapeOwner::Panel => EscapeFrom::Host,
        };
        if let Some(panel) = self.panel().filter(|_| from == EscapeFrom::Host) {
            self.panel_escape(panel.opening.id(), from, now);
        } else {
            self.escape_from(Panel::Closed, from, now);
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
            SpeechStop::Run | SpeechStop::Voice if self.speech_pair(press).is_some() => {
                self.stop_moving();
            }
            SpeechStop::Run | SpeechStop::Voice => {}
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
        let told = match stop {
            SpeechStop::Speaker => {
                self.hold
                    .stop_speaker(session, press.run, Told::SpeakerOnly);
                return Stopped::Speaker;
            }
            SpeechStop::Run => self.fence_spoken(press.run, session, now),
            SpeechStop::Voice => self.quiet_spoken(press.run, session, now),
        };
        if told { Stopped::Run } else { Stopped::Refused }
    }

    /// The open pair `press`'s speech is on.
    fn speech_pair(&self, press: SpeechPress) -> Option<Session> {
        self.open_session()
            .filter(|pair| press.on(Some(pair.generation())))
    }

    /// [`Self::fence_spoken`], except that a fully written run loses only its voice.
    fn quiet_spoken(&mut self, run: RunId, session: Session, now: Instant) -> bool {
        if self.moving(now) != Some(run) {
            return true;
        }
        let quieted = self.chat.runs_mut().quiet_run(run);
        match quieted {
            Some(message) => self.tell_stop(session, message),
            None => self.fence_spoken(run, session, now),
        }
    }

    /// Fences `run` alone while it is the moving run, and tells its stop: a run already ended or
    /// replaced stops nothing. False when the brain's queue refused the stop, which ended the pair.
    fn fence_spoken(&mut self, run: RunId, session: Session, now: Instant) -> bool {
        if self.moving(now) != Some(run) {
            return true;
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

    /// Asks for plain Esc while a question let go waits for its answer, while a drawing is shown, as
    /// D1 holds it, or while Kumo speaks: what the presenter shows, or the runs' drawing while the
    /// typing panel is open.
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

    /// Whether a hold whose keys are up still waits for its answer. Until they come up, its own talk
    /// Esc ends it. Read from the hold each time, so no end of it can forget to give Esc back.
    pub(super) fn question_waits(&self) -> bool {
        (self.hold.state.pending.as_ref())
            .is_some_and(|hold| hold.terminal().is_none() && hold.released().is_some())
    }

    /// Whether a waiting question, a drawing or Kumo's speech wants plain Esc, held or not.
    fn escape_wanted(&self, now: Instant) -> bool {
        let voice = self.question_waits() || self.speaking(now).is_some();
        let Scenes::Drawn(drawings) = &self.scenes else {
            return voice;
        };
        voice
            || self.preview_up()
            || drawings.presenter().drawn()
            || (self.chat.runs().drawing() && self.panel().is_some())
    }

    /// Whether plain Esc is wanted and neither refused nor lost, so a press of it stops what
    /// wants it.
    pub(super) fn escape_held(&self, now: Instant) -> bool {
        self.escape_wanted(now) && !(self.plain_escape.refused || self.plain_escape.failed)
    }

    /// The peek's Esc control while the plain Esc a waiting question, speech or a drawing wants isn't
    /// held, because plain Esc failed or the system refused it: what a press of it does, `Stop` or
    /// `Clear`, as [`Self::escape`] decides it for the key, and the connection it is for.
    /// None while the press would go to something else first.
    pub(super) fn escape_control(&self, now: Instant) -> Option<(Escape, u64)> {
        if !(self.plain_escape.refused || self.plain_escape.failed) || !self.escape_wanted(now) {
            return None;
        }
        // A waiting question takes the press before anything else.
        if self.question_waits() {
            return Some((Escape::Stop, self.pair()));
        }
        // A stored drawing takes the press, and its row offers Cancel or Hide instead.
        if self.preview_up() {
            return None;
        }
        let EscapeTaker::Panel(_) = self.escape_taker(Panel::Closed, EscapeFrom::Host) else {
            return None;
        };
        Some((self.escape_decision(Panel::Closed, now), self.pair()))
            .filter(|(decision, _)| matches!(decision, Escape::Stop | Escape::Clear))
    }

    /// The peek's Esc control, or else the working task a hold's warning names: the warning says Esc
    /// cancels, so the control takes its place where Esc isn't held.
    pub(super) fn control_or_warning(
        &self,
        now: Instant,
    ) -> (Option<(Escape, u64)>, Option<String>) {
        let control = self.escape_control(now);
        let stops = (self.chat.hold_stops()).filter(|_| control.is_none());
        (control, stops)
    }

    /// The connection an Esc control shown now is for, 0 with none.
    pub(super) fn pair(&self) -> u64 {
        self.session.as_ref().map_or(0, Session::generation)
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
