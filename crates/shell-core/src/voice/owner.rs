//! The hold owner's admission and status: link writes in today's order, and what only the host
//! can do back as steps, a recognition waiting on it as a [`Ticket`] (voice.md).

use std::time::Instant;

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_protocol::message::{
    AudioSession, Content, ControlToBrain, GestureId, HoldFailure, HoldStatus, LeaseGeneration,
    Phase, RunId, ThreadId, WorkingTask,
};

use super::gates::Gates;
use super::{
    Cancel, Discard, FailureReason, FailureStage, Offer, Recognition, Recovery, Refused, Revoked,
    RunStep, Stamp, State, StatusStep, Unsent, discard,
};
use crate::custody::Enqueued;
use crate::link::{InputCancel, LinkHandle, Session};
use crate::platform::microphone::{Generation, MicError, Mode};
use crate::presence::teardown::{
    cancel_tracked_input, enqueue_hold_cancel, enqueue_hold_cancel_of,
};
use crate::presence::wanted::Ending;
use crate::runs::{Applied, Runs, ScreenNotice, ScreenTarget, Unkept};
use crate::speaker::Frontier;
use crate::strings::Text;

/// The most steps one call returns: a replaced hold's end and the next refusal or ticket.
pub const STEPS: usize = 8;

/// What the host does after a call, in order.
pub enum Step {
    /// The state took `text`; the talk Esc may go when `release`.
    Notice { release: bool, text: Text },
    /// A held-back recognition changed the notice: the dock and conversation refresh.
    Refresh,
    /// An ended hold's line stops.
    StopLine,
    /// An ended hold's screen watch drops it.
    MarksDropped(GestureId),
    /// A new hold's keys are down: the answer before it loses its marks.
    MarksChanged,
    /// The screen hold the brain was told of starts its line at the pointer.
    StartLine(GestureId, PhysicalPoint),
    /// A hold began: the chat's notice and the last error clear.
    TurnBegan,
    /// The hold left: exactly one per hold that began, naming the run that took it over, if one
    /// did. That run's answer is not its speech, which may still come.
    TurnEnded(Option<RunId>),
    /// The dock refreshes.
    Dock,
    /// The hold's run is thinking: its answer shows.
    ShowAnswer,
    /// The connection ends, after the steps before it.
    EndSession(Session),
    /// Hide the panels, then call [`Owner::dismissed`].
    Dismiss(Ticket),
    /// Fence the spoken run, then call [`Owner::fenced`].
    Fence(Ticket, RunId),
    /// Read the screen offer and inputs, then call [`Owner::begin`].
    Begin(Ticket),
    /// The brain admitted the hold; the gates' dispatcher runs now when `dispatch`.
    Admitted { dispatch: bool },
    /// The brain failed the hold for this reason; its end follows.
    Failed(HoldFailure),
    /// A released hold still live says it stops, and finishes.
    Stopping(GestureId),
    /// Presence is uncovered from this capture lease, if it still holds it.
    Revoke(LeaseGeneration),
    /// The brain was told of this capture lease.
    Leased(LeaseGeneration),
    /// The screen release failed: its line says so, its watch drops it and presence is
    /// uncovered from its lease.
    ReleaseFailed(GestureId, LeaseGeneration),
    /// An ended hold's cancel on the pair `u64`, and what its enqueue did.
    Cancelled(GestureId, u64, Enqueued),
}

/// One call's steps, with no allocation.
#[derive(Default)]
#[must_use]
pub struct Steps {
    steps: [Option<Step>; STEPS],
    len: usize,
}

impl Steps {
    pub(super) fn push(&mut self, step: Step) {
        let Some(slot) = self.steps.get_mut(self.len) else {
            debug_assert!(false, "hold owner step cap");
            tracing::error!("hold owner step cap exceeded");
            return;
        };
        *slot = Some(step);
        self.len += 1;
    }
}

impl IntoIterator for Steps {
    type Item = Step;
    type IntoIter = std::iter::Flatten<std::array::IntoIter<Option<Step>, STEPS>>;

    fn into_iter(self) -> Self::IntoIter {
        self.steps.into_iter().flatten()
    }
}

/// A recognition waiting on the host. No `Debug`: it carries where the pointer was. Staleness
/// is caught by the admission checks (the stamp, the input, the mode, the runs' high-water
/// mark), not by the ticket, which is enough only while the host answers synchronously.
#[must_use]
pub struct Ticket {
    pub gesture: GestureId,
    token: Generation,
    stamp: Stamp,
    qpc: u64,
    pointer: Option<PhysicalPoint>,
    pub session: Session,
    audio: AudioSession,
    spoken: Option<(u64, RunId)>,
    refused: Option<Refused>,
    /// The task this hold stops once its words are sent, as the host's warning named it.
    working: Option<WorkingTask>,
}

/// The link, session and runs a call reads and writes, borrowed from the host.
pub struct Ctx<'a> {
    pub link: &'a LinkHandle,
    pub session: Option<&'a Session>,
    pub runs: &'a mut Runs,
}

impl Ctx<'_> {
    /// Whether the target, choice and open connection are still the ones `stamp` saw.
    pub fn current(&self, stamp: Stamp) -> bool {
        let target = (self.runs.thread(), self.runs.revision());
        stamp.current(target, self.link.choice_revision(), self.session)
    }
}

/// Settings a recognition reads, sampled before the call.
#[derive(Clone, Copy)]
pub struct Facts {
    pub hold_to_talk: Option<Text>,
    pub view: bool,
    pub show_pending: bool,
    /// The host warns, in the peek, about the task a hold would stop.
    pub warns: bool,
}

/// The hold owner over the host's state and gates.
pub struct Owner<'a> {
    pub state: &'a mut State,
    pub gates: &'a Gates,
}

impl Owner<'_> {
    /// Key-down, refused while hold-to-talk is `off` or a stop is owed: tells the brain.
    pub fn key_down(
        &mut self,
        cx: &Ctx<'_>,
        off: Option<Text>,
        gesture: GestureId,
        stamp: Stamp,
        qpc: u64,
    ) {
        if let Some(reason) = off.or_else(|| cx.link.voice_stop_pending().then_some(Text::TurnBusy))
        {
            tracing::debug!(stage = ?FailureStage::Admission, ?reason, "held speech input refused");
            return;
        }
        let Some(session) = cx.session.filter(|s| s.generation() == stamp.session) else {
            tracing::debug!(stage = ?FailureStage::Admission, reason = ?FailureReason::NoSession, "held speech input refused");
            return;
        };
        let run = cx.link.output().spoken(stamp.session);
        self.gates
            .capture(gesture, run.map(|run| (stamp.session, run)));
        if !cx.link.send_control(
            session,
            ControlToBrain::KeyDown {
                gesture,
                t_qpc: qpc,
            },
        ) {
            tracing::debug!(stage = ?FailureStage::Admission, reason = ?FailureReason::WarmSend, "held speech input refused");
        }
    }

    /// A recognized hold, through every refusal before the panels go.
    #[expect(
        clippy::too_many_arguments,
        reason = "a recognition's own facts, each read once"
    )]
    pub fn recognized(
        &mut self,
        mut cx: Ctx<'_>,
        facts: Facts,
        gesture: GestureId,
        generation: Result<Generation, MicError>,
        stamp: Stamp,
        qpc: u64,
        pointer: Option<PhysicalPoint>,
    ) -> Steps {
        let mut steps = Steps::default();
        let Ok(token) = generation else {
            if let Err(reason) = generation {
                tracing::warn!(stage = ?FailureStage::Admission, ?reason, "held speech input refused");
            }
            let notice = self.state.unarmed_notice();
            steps.push(self.notice(notice));
            return steps;
        };
        // A gesture holding no inhibit gets no hold, and leaves a pending one alone.
        let Ok(spoken) = self.gates.recognize(cx.link.output(), gesture, &token) else {
            tracing::debug!(stage = ?FailureStage::Admission, reason = ?FailureReason::NoInhibit, "held speech input refused");
            if matches!(discard(&token, None), Discard::Cancel) {
                cx.link.microphone_gate().cancel(gesture);
            }
            cx.link.clear_input(gesture);
            if let Some(notice) = self.state.no_inhibit(|| facts.hold_to_talk) {
                steps.push(self.notice(notice));
            }
            return steps;
        };
        let working = cx.runs.hold_warning().filter(|_| facts.warns);
        if let Some(notice) = cx
            .runs
            .task_replacement_notice()
            .filter(|_| working.is_none())
        {
            unused(self.gates, cx.link, &token, None);
            cx.link.clear_input(gesture);
            steps.push(self.notice(notice));
            return steps;
        }
        let audio = cx.link.audio_session();
        if let Some(notice) = State::held_back(
            audio,
            || cx.link.admits_voice(stamp.session) && facts.view && !facts.show_pending,
            || facts.hold_to_talk,
            || cx.link.voice_stop_pending(),
        ) {
            tracing::debug!(stage = ?FailureStage::Admission, reason = ?notice, "held speech input refused");
            unused(self.gates, cx.link, &token, cx.session);
            cx.link.clear_input(gesture);
            self.state.admission_refused(notice);
            steps.push(Step::Refresh);
            return steps;
        }
        if let Some(notice) = self.state.replace_hold() {
            self.end(&mut cx, notice, None, &mut steps);
        }
        let Some(session) = cx.session.cloned() else {
            tracing::debug!(stage = ?FailureStage::Admission, reason = ?FailureReason::NoSession, "held speech input refused");
            unused(self.gates, cx.link, &token, None);
            cx.link.clear_input(gesture);
            steps.push(self.notice(Text::HoldFailed));
            return steps;
        };
        steps.push(Step::Dismiss(Ticket {
            gesture,
            token,
            stamp,
            qpc,
            pointer,
            session,
            audio,
            spoken,
            refused: None,
            working,
        }));
        steps
    }

    /// The panels went, or not; admission takes the talk Esc last, through `escape`.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the host's panels went"
    )]
    pub fn dismissed(
        &mut self,
        cx: &Ctx<'_>,
        mut ticket: Ticket,
        dismissed: bool,
        now: Instant,
        escape: impl FnOnce() -> bool,
    ) -> Steps {
        let mut steps = Steps::default();
        let gesture = ticket.gesture;
        if !dismissed {
            tracing::warn!(stage = ?FailureStage::Admission, reason = ?FailureReason::DismissPanels, "held speech input failed");
            unused(self.gates, cx.link, &ticket.token, Some(&ticket.session));
            cx.link.clear_input(gesture);
            steps.push(self.notice(Text::HoldFailed));
            return steps;
        }
        let admission = self.state.admission(
            || cx.current(ticket.stamp),
            || cx.link.input_is(gesture),
            || ticket.token.mode(&ticket.session.alive(), now) == Ok(Mode::Preparing),
            escape,
        );
        ticket.refused = admission.refused;
        // A refused brain stop ends the connection before any microphone can open.
        match ticket.spoken.filter(|(at, _)| *at == ticket.stamp.session) {
            Some((_, run)) if admission.fence => steps.push(Step::Fence(ticket, run)),
            _ => self.refused_or_begin(cx, ticket, &mut steps),
        }
        steps
    }

    /// The spoken run's fence was sent, or refused.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the host's fence went"
    )]
    pub fn fenced(&mut self, cx: &Ctx<'_>, ticket: Ticket, fenced: bool) -> Steps {
        let mut steps = Steps::default();
        if fenced {
            self.refused_or_begin(cx, ticket, &mut steps);
        } else {
            tracing::warn!(stage = ?FailureStage::Admission, reason = ?FailureReason::FenceSend, "held speech input failed");
            unused(self.gates, cx.link, &ticket.token, None);
            cx.link.clear_input(ticket.gesture);
            steps.push(self.notice(Text::HoldFailed));
        }
        steps
    }

    fn refused_or_begin(&mut self, cx: &Ctx<'_>, ticket: Ticket, steps: &mut Steps) {
        let Some(reason) = ticket.refused else {
            steps.push(Step::Begin(ticket));
            return;
        };
        tracing::debug!(stage = ?FailureStage::Admission, ?reason, "held speech input refused");
        for step in self.refuse(cx, &ticket) {
            steps.push(step);
        }
    }

    /// The host refused `ticket` at its last check: the brain is told nothing.
    pub fn refuse(&mut self, cx: &Ctx<'_>, ticket: &Ticket) -> Steps {
        let mut steps = Steps::default();
        unused(self.gates, cx.link, &ticket.token, Some(&ticket.session));
        cx.link.clear_input(ticket.gesture);
        steps.push(self.notice(Text::HoldFailed));
        steps
    }

    /// After every refusal, tells the brain with the screen target read for [`Step::Begin`].
    pub fn begin(
        &mut self,
        mut cx: Ctx<'_>,
        ticket: Ticket,
        offer: Option<Offer>,
        target: ScreenTarget<'_>,
    ) -> Steps {
        let mut steps = Steps::default();
        let Ticket {
            gesture,
            token,
            stamp,
            qpc,
            pointer,
            session,
            audio,
            working,
            ..
        } = ticket;
        let revision = offer.map(|o| o.revision);
        let request = match working {
            Some(working) => cx
                .runs
                .begin_warned_screen_hold(gesture, qpc, target, revision, working),
            None => cx.runs.begin_screen_hold(gesture, qpc, target, revision),
        };
        let recognition = Recognition::new(&session, &request);
        cx.link.watch_revoke(gesture, stamp.session);
        let sent = match request {
            Err(reason) => {
                tracing::warn!(stage = ?FailureStage::Admission, ?reason, "held speech input failed");
                false
            }
            Ok(_) if !drain(&mut cx, None::<&InputCancel>) => {
                tracing::warn!(stage = ?FailureStage::Admission, reason = ?FailureReason::CancelDrain, "held speech input failed");
                false
            }
            Ok(request) => {
                let sent = cx.link.send_control(&session, request);
                if !sent {
                    tracing::warn!(stage = ?FailureStage::Admission, reason = ?FailureReason::RecognitionSend, "held speech input failed");
                }
                sent
            }
        };
        if sent {
            let shows = recognition.screen;
            steps.push(Step::MarksChanged);
            // The line starts only once the brain was told this hold shows the screen, and
            // only from where the pointer was read: without that the picture goes alone.
            if shows && let Some(origin) = pointer {
                steps.push(Step::StartLine(gesture, origin));
            }
            let unretired = audio == AudioSession::QueuedRequired
                && cx.link.output().queued_speaking(session.generation());
            self.state
                .begin(token, stamp, session, shows, offer, unretired);
            steps.push(Step::TurnBegan);
            steps.push(self.notice(Text::HoldPreparing));
        } else {
            let tell = match recognition.unsent {
                Unsent::DiscardRun => {
                    cx.runs.discard_unpublished_hold(gesture);
                    None
                }
                Unsent::StopOn(session) => Some(session),
            };
            unused(self.gates, cx.link, &token, tell);
            cx.link.clear_input(gesture);
            steps.push(self.notice(recognition.notice));
        }
        steps
    }

    /// The brain's status for a hold; `speech` is read only for a model that wasn't loaded.
    pub fn status(
        &mut self,
        mut cx: Ctx<'_>,
        generation: u64,
        gesture: GestureId,
        status: HoldStatus,
        speech: impl FnOnce() -> Text,
        now: Instant,
    ) -> Steps {
        let mut steps = Steps::default();
        match self.state.status(generation, gesture, status, speech) {
            StatusStep::Refused(reason) => {
                tracing::debug!(stage = ?FailureStage::Brain, ?reason, "held speech input refused");
            }
            StatusStep::Ignored => {}
            // The waiter is installed, then checked at once.
            StatusStep::Admit => {
                let dispatch = self.gates.admit(gesture, now);
                steps.push(Step::Admitted { dispatch });
            }
            StatusStep::Notice(text) => steps.push(self.notice(text)),
            StatusStep::End(text) => self.end(&mut cx, text, None, &mut steps),
            StatusStep::Failed(reason, text) => {
                tracing::warn!(stage = ?FailureStage::Brain, ?reason, "held speech input failed");
                steps.push(Step::Failed(reason));
                // Its words may be recognized already, or still on their way on the data pipe.
                let refused = self.state.recovery.take();
                self.end(&mut cx, text, None, &mut steps);
                self.state.recovery = refused.map(|slot| Recovery {
                    unkept: Some(Unkept {
                        thread: slot.target.0,
                        reason: None,
                    }),
                    ..slot
                });
            }
        }
        steps
    }

    /// Ends the pending hold with `text`; `covered` is a cancel a press already sent for it.
    pub fn end(
        &mut self,
        cx: &mut Ctx<'_>,
        text: Text,
        covered: Option<&InputCancel>,
        steps: &mut Steps,
    ) {
        steps.push(Step::StopLine);
        let ended = self.state.end(text);
        // A press that revoked this hold's input for dispatch sends its cancel; the runs' is skipped.
        let deferred = ended
            .gesture
            .zip(cx.session)
            .and_then(|(gesture, session)| {
                cx.link.deferred_input_cancel(gesture, session.generation())
            });
        if let Some(gesture) = ended.gesture {
            steps.push(Step::MarksDropped(gesture));
            cx.link.microphone_gate().cancel(gesture);
            cx.link.clear_input(gesture);
        }
        if let Some((token, session)) = &ended.unused {
            unused(self.gates, cx.link, token, Some(session));
        }
        match ended.gesture {
            Some(gesture) => cx.runs.cancel_hold_of(gesture),
            None => cx.runs.cancel_hold(),
        }
        let enqueued = enqueue(cx, ended.gesture, covered.into_iter().chain(&deferred));
        if let Some((gesture, session)) = ended.gesture.zip(cx.session) {
            let pair = session.generation();
            // A press's own cancel for this hold went on its pair, not deferred: the brain was told.
            let target = |cancel: &InputCancel| cancel.target() == (gesture, pair);
            let sent = covered.is_some_and(target) && !deferred.as_ref().is_some_and(target);
            let enqueued = match enqueued {
                Enqueued::Covered if sent => Enqueued::Accepted,
                enqueued => enqueued,
            };
            steps.push(Step::Cancelled(gesture, pair, enqueued));
        }
        steps.push(self.notice(ended.notice));
        if ended.gesture.is_some() && self.state.pending.is_none() {
            steps.push(Step::TurnEnded(None));
        }
    }

    /// Any cancel: the pending hold ends, or a standing notice clears. The host drains the
    /// returned cancel after the steps, so a refresh's page requests go first.
    pub fn cancel(&mut self, cx: &mut Ctx<'_>) -> (Steps, Option<InputCancel>) {
        let mut steps = Steps::default();
        let (action, queued) = self.state.cancel(|| cancel_tracked_input(cx.link));
        match action {
            Cancel::End => self.end(cx, Text::HoldCancelled, queued.as_ref(), &mut steps),
            Cancel::Refresh => steps.push(Step::Refresh),
            Cancel::Idle => {}
        }
        (steps, queued)
    }

    /// Ends the pending hold if `gesture` is it, and says whether it did.
    pub fn cancel_gesture(
        &mut self,
        cx: &mut Ctx<'_>,
        gesture: GestureId,
        steps: &mut Steps,
    ) -> bool {
        let pending = self.state.owns(gesture);
        if pending {
            self.end(cx, Text::HoldCancelled, None, steps);
        }
        pending
    }

    /// A native Esc press revoked `gesture`'s input: marks go, and its pending hold ends. The
    /// host settles the press once the steps are applied.
    pub fn revoked(&mut self, cx: &mut Ctx<'_>, gesture: GestureId) -> Option<(Revoked, Steps)> {
        let revoked = self.state.revoked(gesture)?;
        let mut steps = Steps::default();
        steps.push(Step::MarksChanged);
        self.cancel_gesture(cx, gesture, &mut steps);
        Some((revoked, steps))
    }

    /// Quitting: hold-to-talk stops, and a pending hold goes without a word to the brain.
    pub fn quit(&mut self, cx: &mut Ctx<'_>, drop_views: impl FnOnce()) -> Steps {
        let mut steps = Steps::default();
        self.gates.follow(false);
        let pending = self.state.pending.is_some();
        if let Some(hold) = self.state.quit(drop_views) {
            unused(self.gates, cx.link, hold.token(), None);
        }
        cx.runs.cancel_hold();
        let _cancel = cx.runs.take_hold_cancel();
        if pending {
            steps.push(Step::TurnEnded(None));
        }
        steps
    }

    /// The brain was lost: unstored words go back through `restore` on the hold's own target.
    pub fn lose(&mut self, cx: &Ctx<'_>, restore: impl FnOnce(Content) -> bool) -> Steps {
        let mut steps = Steps::default();
        cx.runs.discard_unconfirmed_voice_recovery(self.state);
        let target = (cx.runs.thread(), cx.runs.revision());
        if self
            .state
            .lose(|gesture| cx.link.was_revoked(gesture), target, restore)
        {
            steps.push(Step::Refresh);
        }
        steps
    }

    /// The hold the brain refused or whose turn it never kept, once its words are here too, for them
    /// to go home. Its Esc and a privacy request that may cover them drop them, as at a loss.
    pub fn unkept(&mut self, cx: &Ctx<'_>) -> Option<Recovery> {
        self.state.recovery.as_ref()?.unkept?;
        cx.runs.discard_unconfirmed_voice_recovery(self.state);
        (self.state.recovery)
            .take_if(|slot| slot.words.is_some())
            .filter(|slot| !cx.link.was_revoked(slot.gesture))
    }

    /// A run state followed into the hold: it fails it, shows its answer or takes it over.
    pub fn run(
        &mut self,
        cx: &mut Ctx<'_>,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        applied: &Applied,
    ) -> Steps {
        let mut steps = Steps::default();
        match self.state.run_state(run, thread, phase, applied) {
            RunStep::None => {}
            RunStep::Refused { gesture, session } => {
                let deferred = cx.link.deferred_input_cancel(gesture, session);
                self.end(cx, Text::HoldFailed, deferred.as_ref(), &mut steps);
            }
            RunStep::BeforeStop => {
                tracing::warn!(stage = ?FailureStage::Run, reason = ?FailureReason::RunBeforeStop, "held speech input failed");
                self.end(cx, Text::HoldFailed, None, &mut steps);
                if let Some(session) = cx.session {
                    steps.push(Step::EndSession(session.clone()));
                }
            }
            RunStep::Thinking => {
                steps.push(self.notice(Text::HoldThinking));
                steps.push(Step::ShowAnswer);
            }
            RunStep::Answered(gesture) => {
                cx.link.microphone_gate().cancel(gesture);
                cx.link.clear_input(gesture);
                steps.push(Step::Dock);
                steps.push(Step::TurnEnded(Some(run)));
            }
        }
        steps
    }

    /// The screen notice may have changed: `offer` is published, and a hold showing the screen
    /// under a notice that isn't `On` stops its line, the gesture's one ask.
    pub fn screen_changed(
        &mut self,
        cx: &mut Ctx<'_>,
        offer: Option<Offer>,
        target: ScreenTarget<'_>,
    ) -> Steps {
        let mut steps = Steps::default();
        self.gates.publish(offer);
        if matches!(cx.runs.screen_notice(target), ScreenNotice::On(_)) {
            return steps;
        }
        if let Some(gesture) = self.state.take_screen() {
            steps.push(Step::StopLine);
            cx.runs.releases_screen(gesture, target);
        }
        steps
    }

    /// The pending hold's notice is `text` now; every change ends here, so the chord follows.
    pub fn notice(&mut self, text: Text) -> Step {
        tracing::debug!(stage = ?FailureStage::Notice, reason = ?text, "held speech input notice");
        Step::Notice {
            release: !self.state.notice(text),
            text,
        }
    }
}

/// How a hold whose notice is `text` ends its turn: a refusal or failure the user must read is
/// `Failed`, and progress, a cancel or hold-to-talk turned off is `Dropped`. `None` for a text
/// that is no hold notice.
pub fn ending(text: Text) -> Option<Ending> {
    match text {
        Text::TurnBusy
        | Text::HoldUnavailable
        | Text::HoldMicrophoneUnavailable
        | Text::HoldUnconfirmed
        | Text::HoldFailed
        | Text::HoldNoConnection
        | Text::HoldEmpty
        | Text::HoldLost
        | Text::HoldLostRestored
        | Text::HoldLostPictured
        | Text::HoldLostRestoredPictured
        | Text::VoiceInputUnsupported
        | Text::VoiceStatusUnknown
        | Text::VoiceNotInstalled
        | Text::VoiceUnloaded
        | Text::VoiceVerifying
        | Text::VoiceDownloading
        | Text::VoiceRestartRequired
        | Text::VoiceInstalledFailed
        | Text::VoiceNotInstalledFailed => Some(Ending::Failed),
        Text::HoldPreparing
        | Text::HoldListening
        | Text::HoldNearLimit
        | Text::HoldStopping
        | Text::HoldTranscribing
        | Text::HoldThinking
        | Text::HoldCancelled
        | Text::HoldDisabled
        | Text::VoiceLoading
        | Text::VoiceReady => Some(Ending::Dropped),
        _ => None,
    }
}

/// How the peek's turn ends after a run took the hold over, or `None` while it waits on that
/// run's speech. `level` is the run's playback on the open pair (`None` once the pair or its
/// output went), `speaks` what the brain said of the reply's speech before its first text or
/// drawing step (`Shown::speaks`), and `ended` the run's terminal phase, as it comes.
pub fn answered_ending(
    level: Option<Frontier>,
    speaks: Option<bool>,
    ended: Option<Phase>,
) -> Option<Ending> {
    let Some(level) = level else {
        return Some(Ending::Dropped);
    };
    match ended {
        Some(Phase::Done) if level.heard => Some(Ending::Spoken),
        Some(_) => Some(Ending::Dropped),
        None if speaks == Some(false) || (level.silent && !level.heard) => Some(Ending::Dropped),
        None => None,
    }
}

/// Discards an unstarted generation, or a gate holding it does, and tells `session` it stopped.
pub fn unused(gates: &Gates, link: &LinkHandle, token: &Generation, session: Option<&Session>) {
    if gates.unused(token, session) {
        return;
    }
    let gesture = token.gesture();
    match discard(token, session) {
        Discard::Nothing => {}
        Discard::Cancel => link.microphone_gate().cancel(gesture),
        Discard::Stop(session) => {
            if !link.send_control(session, ControlToBrain::VoiceHoldStopped { gesture }) {
                tracing::warn!(stage = ?FailureStage::Release, reason = ?FailureReason::StopSend, "held speech input failed");
                link.end(session);
            }
        }
    }
}

/// Sends the runs' owed hold cancel unless `covered` did; a refused one ends the session.
pub fn drain<'a>(cx: &mut Ctx<'_>, covered: impl IntoIterator<Item = &'a InputCancel>) -> bool {
    enqueue(cx, None, covered) != Enqueued::Failed
}

/// [`drain`], saying what became of the cancel: `gesture`'s alone when it names one.
pub fn enqueue<'a>(
    cx: &mut Ctx<'_>,
    gesture: Option<GestureId>,
    covered: impl IntoIterator<Item = &'a InputCancel>,
) -> Enqueued {
    let enqueued = match gesture {
        Some(gesture) => enqueue_hold_cancel_of(cx.link, cx.session, cx.runs, gesture, covered),
        None => enqueue_hold_cancel(cx.link, cx.session, cx.runs, covered),
    };
    if enqueued == Enqueued::Failed
        && let Some(session) = cx.session
    {
        tracing::warn!(stage = ?FailureStage::Release, reason = ?FailureReason::CancelDrain, "held speech input failed");
        cx.link.end(session);
    }
    enqueued
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod tests;
