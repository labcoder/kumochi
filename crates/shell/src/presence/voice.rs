use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};
use kumochi_protocol::message::{
    CaptureFor, GestureId, HoldStatus, LeaseGeneration, ModelName, Phase, RunId, ThreadId,
};

use gpui_kit::Window;
pub(super) use kumochi_shell_core::voice::Stamp;
use kumochi_shell_core::voice::owner::{self, Ctx, Facts, Owner, Step, Steps};
use kumochi_shell_core::voice::release::{Cover, Live, Screen};
use kumochi_shell_core::voice::{FailureReason, FailureStage, ReceiptStep, Revoked, State};

use super::gesture::ReleaseInput;
use super::ink::Sampler;
use super::overlay_visibility::Visibility;
use super::{Context, Presence, Session};
#[cfg(test)]
use crate::input::TalkHeld;
use crate::input::hold::Intent;
use crate::input::path::PathRecorder;
use crate::platform::microphone::Generation;
use crate::runs::ScreenNotice;
use crate::strings::Text;

pub(super) use barge_in::Cut;
pub(super) use inhibit::{Gates, HoldBack, Offer};

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
use crate::platform::microphone::{Finalization, MicOwner, Mode};
#[cfg(test)]
use kumochi_protocol::message::ControlToBrain;
#[cfg(test)]
use kumochi_protocol::message::DataToBrain;
#[cfg(test)]
use kumochi_protocol::message::{HoldFailure, MAX_TRANSCRIPT_BYTES};
#[cfg(test)]
use kumochi_shell_core::voice::Hold;
#[cfg(test)]
use kumochi_shell_core::voice::Recovery;
#[cfg(test)]
use kumochi_shell_core::voice::Source;

#[cfg(test)]
#[path = "voice_source_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "screen_marks_tests.rs"]
mod marks_tests;

#[cfg(all(test, windows, debug_assertions))]
#[path = "barge_in_tests.rs"]
mod barge_in_tests;

/// The hold owner over a presence's voice, and the link, session and runs it borrows.
macro_rules! owner {
    ($this:ident) => {
        (
            Owner {
                state: &mut $this.voice.state,
                gates: &$this.voice.gates,
            },
            Ctx {
                link: &$this.link,
                session: $this.session.as_ref(),
                runs: &mut $this.runs,
            },
        )
    };
}

/// A release's live rechecks over the host's fields, borrowed apart from [`owner!`]'s.
macro_rules! live {
    ($this:ident, $input:expr) => {
        ReleaseLive {
            input: $input,
            native: &$this.native,
            exclusion: &$this.exclusion,
        }
    };
}

struct ReleaseLive<'a> {
    input: &'a ReleaseInput,
    native: &'a crate::platform::PresenceNative,
    exclusion: &'a super::exclusion::Exclusion<super::exclusion::Receipt>,
}

impl Live for ReleaseLive<'_> {
    fn input_continuous(&self) -> bool {
        self.input.continuous() && self.native.escape_trusted()
    }

    fn lease_live(&self, lease: LeaseGeneration) -> bool {
        self.exclusion.live(lease)
    }
}

mod barge_in;
mod inhibit;
mod source;

#[derive(Default)]
pub(super) struct Voice {
    pub(super) target: Rc<Cell<(Option<ThreadId>, u64)>>,
    /// Set while the onboarding window shows; the native fence drops holds while it's set.
    pub(super) paused: Rc<Cell<bool>>,
    /// The pending hold, its notice, kept words and last ended hold, decided in the core.
    pub(super) state: State,
    /// The hold the screen watch was last told was released (`marks.rs`).
    pub(super) watched: Option<super::marks::Watched>,
    /// Each gesture's hold on the capture inhibit, and the run its recognition fences.
    pub(super) gates: Gates,
    /// The hold or question waiting on the speech it stopped.
    pub(super) barge: Option<barge_in::Waiting>,
    /// The dispatcher's wake at the gates' next deadline.
    wake: Option<gpui_kit::Task<()>>,
    #[cfg(test)]
    pub(super) start: Option<Start>,
    /// Runs as Listening is published, before the source's copies open.
    #[cfg(test)]
    pub(super) publish: Option<Box<dyn FnMut()>>,
}

#[cfg(test)]
type Start = Box<
    dyn FnOnce(
        crate::platform::microphone::Reserved,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<MicOwner, crate::platform::microphone::MicError>,
>;

impl Presence {
    pub(super) fn voice_working(&self) -> bool {
        self.voice_escape_owner().is_some()
    }

    pub(super) fn voice_escape_owner(&self) -> Option<GestureId> {
        self.voice
            .state
            .escape_owner()
            .or_else(|| self.cut_gesture())
    }

    pub(super) fn voice_run(
        &mut self,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        applied: &crate::runs::Applied,
        cx: &mut Context<'_, Self>,
    ) {
        let (mut owner, mut ctx) = owner!(self);
        let steps = owner.run(&mut ctx, run, thread, phase, applied);
        self.apply_voice(steps, cx);
    }

    fn voice_current(&self, stamp: Stamp) -> bool {
        let target = (self.runs.thread(), self.runs.revision());
        stamp.current(target, self.link.choice_revision(), self.session.as_ref())
    }

    pub(super) fn voice_notice(&mut self, text: Text, cx: &mut Context<'_, Self>) {
        let (mut owner, _) = owner!(self);
        let step = owner.notice(text);
        self.apply_voice([step], cx);
    }

    fn unused_voice(&self, token: &Generation, session: Option<&Session>) {
        owner::unused(&self.voice.gates, &self.link, token, session);
    }

    /// Mirrors whether hold-to-talk can take a hold for the native callback.
    pub(super) fn follow_voice_input(&self, cx: &gpui_kit::App) {
        self.voice
            .gates
            .follow(self.settings.read(cx).hold_to_talk_notice().is_none());
    }

    fn end_voice(&mut self, text: Text, cx: &mut Context<'_, Self>) {
        let (mut steps, (mut owner, mut ctx)) = (Steps::default(), owner!(self));
        owner.end(&mut ctx, text, None, &mut steps);
        self.apply_voice(steps, cx);
    }

    pub(super) fn cancel_voice(&mut self, cx: &mut Context<'_, Self>) {
        self.drop_cut_hold(None, cx);
        let (mut owner, mut ctx) = owner!(self);
        let (steps, queued) = owner.cancel(&mut ctx);
        self.apply_voice(steps, cx);
        owner::drain(&mut owner!(self).1, queued.as_ref());
    }

    /// Applies no step: the app is going.
    pub(super) fn stop_voice_for_quit(&mut self) {
        self.voice.paused.set(true);
        let (watched, ink) = (&mut self.voice.watched, &self.ink);
        let (mut owner, mut ctx) = owner!(self);
        let _turn_ended = owner.quit(&mut ctx, || {
            *watched = None;
            drop(ink.borrow_mut().take());
        });
        self.talk_escape.release();
    }

    /// Ends the pending hold if `gesture` is it, and says whether it did.
    pub(super) fn cancel_voice_gesture(
        &mut self,
        gesture: GestureId,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let (mut steps, (mut owner, mut ctx)) = (Steps::default(), owner!(self));
        let pending = owner.cancel_gesture(&mut ctx, gesture, &mut steps);
        self.apply_voice(steps, cx);
        pending
    }

    /// The press that revoked `gesture`'s input, and its steps.
    pub(super) fn revoked_voice(&mut self, gesture: GestureId) -> Option<(Revoked, Steps)> {
        let (mut owner, mut ctx) = owner!(self);
        owner.revoked(&mut ctx, gesture)
    }

    /// The standing notice's two inputs: whether the target thread runs on its own model, and
    /// the default model's name. The dock's icon and every question a hold asks about the
    /// screen read these, so the icon never names a model the picture won't reach.
    fn screen_inputs<'a>(&self, cx: &'a gpui_kit::App) -> (bool, Option<&'a ModelName>) {
        let settings = self.settings.read(cx);
        // shortcut: a row not read on this connection shows as on the default model (OSC-763); a hold on it is only a candidate the brain proves before capture.
        let own = self
            .runs
            .thread()
            .and_then(|thread| self.threads.read(cx).fresh_row(thread))
            .and_then(|row| row.choice.as_ref());
        (settings.own_model(own), settings.default_model_name())
    }

    /// Publishes [`Presence::current_offer`] and returns it.
    pub(super) fn publish_offer(&self, cx: &gpui_kit::App) -> Option<inhibit::Offer> {
        self.voice.gates.publish(self.current_offer(cx))
    }

    /// The offer a first input may be seen under now, read only: the brain's `On` for exactly
    /// the default model while the show-screen choice is on, for a target that is new or not read
    /// on this connection as pinned elsewhere. An unread row leaves a candidate only: the brain
    /// proves its recipient before any capture.
    pub(super) fn current_offer(&self, cx: &gpui_kit::App) -> Option<inhibit::Offer> {
        let session = self.session.as_ref().filter(|session| session.open())?;
        let Some(kumochi_protocol::message::ScreenHolds::On {
            connection,
            slug,
            revision,
            ..
        }) = self.runs.screen_holds()
        else {
            return None;
        };
        let settings = self.settings.read(cx);
        let default = settings.default_model_choice()?;
        let thread = self.runs.thread();
        let target = matches!(self.runs.target(), crate::runs::Target::New)
            || thread
                .and_then(|thread| self.threads.read(cx).fresh_row(thread))
                .is_none_or(|row| {
                    row.choice
                        .as_ref()
                        .is_none_or(|pin| pin.connection == *connection && pin.model == *slug)
                });
        (target
            && settings.show_screen_choice() == Some(true)
            && default.connection == *connection
            && default.model == *slug
            && matches!(self.screen_notice(cx), ScreenNotice::On(_)))
        .then(|| inhibit::Offer {
            session: session.generation(),
            choice: self.link.choice_revision(),
            target: (thread, self.runs.revision()),
            revision: *revision,
            epoch: 0,
        })
    }

    /// What a hold on the current target does with the screen.
    pub(super) fn screen_notice<'a>(&'a self, cx: &'a gpui_kit::App) -> ScreenNotice<'a> {
        let (own_model, default) = self.screen_inputs(cx);
        self.runs.screen_notice(own_model, default)
    }

    /// Follows the notice while a hold that shows the screen has its keys down. A notice that
    /// stops being `On` ends the line at once, and that refusal is the gesture's one ask: the
    /// hold's line says why, and its release sends nothing even if the notice comes back.
    pub(super) fn screen_changed(&mut self, cx: &mut Context<'_, Self>) {
        let offer = self.current_offer(cx);
        let inputs = self.screen_inputs(cx);
        let (mut owner, mut ctx) = owner!(self);
        let steps = owner.screen_changed(&mut ctx, offer, inputs);
        self.apply_voice(steps, cx);
    }

    /// The primary display in physical pixels, which is the one the overlay covers and so the
    /// one a hold's line is drawn on, with its scale.
    pub(super) fn line_display(
        &mut self,
        cx: &mut Context<'_, Self>,
    ) -> Option<(PhysicalRect, f32)> {
        // The overlay sits on the primary display, so its scale is that display's; the dock may
        // be on another one, and stands in while no overlay window is open.
        let window = self
            .overlay
            .window()
            .map_or(self.dock_window, |overlay| overlay.window);
        let scale = window
            .update(cx, |_, window, _| window.scale_factor())
            .ok()?;
        let size = super::overlay::primary(scale, cx)?.map(i32::unsigned_abs);
        Some((
            PhysicalRect {
                origin: [0, 0],
                size,
            },
            scale,
        ))
    }

    /// Starts a screen hold's line from where the pointer was at recognition: the recorder, and
    /// the frames that sample into it.
    fn start_line(
        &mut self,
        gesture: GestureId,
        origin: PhysicalPoint,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((display, scale)) = self.line_display(cx) else {
            return;
        };
        let recorder = PathRecorder::new(origin, scale, display);
        *self.ink.borrow_mut() = Some(Sampler::new(gesture, recorder));
        self.want_line_frame(gesture, None, cx);
    }

    /// Asks for the next frame of `gesture`'s line. Once the overlay shows, its own frames
    /// carry the line, so the pointer a frame reads is in that frame's paint. Until then the
    /// dock's do, because Windows paints no hidden window. `current` is the window whose
    /// frame is running: GPUI holds it, so a handle can't reach it.
    // shortcut: a dock that fails closed (presence.md) gets no frames, so a hold's line never starts while it is hidden; move these frames with the drawing's when that failure must keep drawing.
    fn want_line_frame(
        &mut self,
        gesture: GestureId,
        current: Option<&mut Window>,
        cx: &mut Context<'_, Self>,
    ) {
        let target = if let Visibility::Shown(overlay) = &self.overlay {
            overlay.window
        } else {
            self.dock_window
        };
        let owner = cx.weak_entity();
        let arm = move |window: &mut Window| {
            window.on_next_frame(move |window, cx| {
                let stepped = owner.update(cx, |this, cx| this.line_frame(gesture, window, cx));
                if stepped.is_err() {
                    tracing::debug!("the presence closed before a hold's next frame");
                }
            });
        };
        let armed = match current {
            Some(window) if window.window_handle() == target => {
                arm(window);
                Ok(())
            }
            _ => target.update(cx, |_, window, _| arm(window)),
        };
        if let Err(error) = armed {
            tracing::warn!(%error, "can't follow the pointer; the hold's line stays as it is");
        }
    }

    /// One frame of `gesture`'s line. The line belongs to the pending hold while its keys are
    /// down: a frame that finds that hold over clears what is left of its line, and one that
    /// finds another hold's line, or none, only ends.
    fn line_frame(&mut self, gesture: GestureId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let ours = move |this: &Self| {
            this.ink
                .borrow()
                .as_ref()
                .is_some_and(|ink| ink.gesture() == gesture)
        };
        if !ours(self) {
            return;
        }
        let held = self.voice.state.pending.as_ref().is_some_and(|hold| {
            hold.token().gesture() == gesture
                && hold.released().is_none()
                && hold.terminal().is_none()
        });
        if !held {
            Self::after_frame(cx, move |this, cx| {
                if ours(this) {
                    this.stop_line(cx);
                }
            });
            return;
        }
        // The read takes no lock and doesn't block; a failed one is skipped.
        let point = crate::platform::cursor_position().ok().map(PhysicalPoint);
        let now = cx.background_executor().now();
        let changed = point.is_some_and(|point| {
            self.ink
                .borrow_mut()
                .as_mut()
                .is_some_and(|ink| ink.sample(point, now))
        });
        if changed && matches!(self.overlay, Visibility::Shown(_)) {
            // A notify: this frame paints the line where the pointer is now.
            self.line_changed(cx);
        } else if changed {
            Self::after_frame(cx, Self::line_changed);
        }
        self.want_line_frame(gesture, Some(window), cx);
    }

    /// Runs `step` once the running update is over. Showing and hiding the overlay reach
    /// windows by their handles, and GPUI holds the window whose frame is running.
    pub(super) fn after_frame(
        cx: &mut Context<'_, Self>,
        step: impl FnOnce(&mut Self, &mut Context<'_, Self>) + 'static,
    ) {
        let owner = cx.weak_entity();
        cx.defer(move |cx| {
            if owner.update(cx, step).is_err() {
                tracing::debug!("the presence closed before a hold's frame ended");
            }
        });
    }

    /// Ends a screen hold's sampling and takes its line off the overlay.
    fn stop_line(&mut self, cx: &mut Context<'_, Self>) -> Option<Sampler> {
        let sampler = self.ink.borrow_mut().take()?;
        self.line_changed(cx);
        Some(sampler)
    }

    /// Answers a release's [`Cover`] within this update: stops the line, covers every presence
    /// surface, then starts the screen watch only while the release still holds.
    fn cover(&mut self, cover: Cover, input: &ReleaseInput, cx: &mut Context<'_, Self>) {
        let sampler = self.stop_line(cx);
        let counter = crate::platform::INPUT_COUNTER;
        #[cfg(not(test))]
        let read = counter;
        #[cfg(test)]
        let fixture = self.counter_fixture.clone();
        #[cfg(test)]
        let read = fixture
            .as_deref()
            .or(counter.as_ref().map(|read| -> &dyn Fn() -> i64 { read }));
        let covered = read.map(|read| {
            let input = CaptureFor::Gesture(cover.gesture);
            (self.acquire_exclusion(&cover.session, input, cx), read)
        });
        let inputs = self.screen_inputs(cx);
        let (owner, mut ctx) = owner!(self);
        let (steps, watch) = owner.covered(&mut ctx, cover, sampler, covered, inputs);
        self.apply_voice(steps, cx);
        let Some(watch) = watch else {
            return;
        };
        if self.presenter.watches_screen() {
            self.show_display(cx);
        }
        let live = live!(self, input);
        let (owner, ctx) = owner!(self);
        let holds = owner.holds(&ctx, &watch, &live);
        if holds {
            self.marks_released(watch.gesture, input.held(), cx);
        }
        let live = live!(self, input);
        let (owner, mut ctx) = owner!(self);
        let steps = owner.watched(&mut ctx, watch, holds, &live);
        self.apply_voice(steps, cx);
    }

    fn screen_release_failed(
        &mut self,
        gesture: GestureId,
        lease: LeaseGeneration,
        cx: &mut Context<'_, Self>,
    ) {
        self.runs.hold_screen_refused(gesture);
        self.marks_dropped(gesture, cx);
        self.revoke_exclusion_generation(lease, cx);
    }

    /// Follows the current hold's line in the status panel, and says once in the conversation
    /// when the default model starts or stops taking a hold's picture. A link event batch that
    /// changes neither costs two comparisons and no allocation.
    pub(super) fn refresh_screen(&self, cx: &mut Context<'_, Self>) {
        let notice = self.screen_notice(cx);
        let sees = match notice {
            ScreenNotice::On(model) => Some((Text::ScreenNoteCan, model)),
            ScreenNotice::ModelCantSee(model) => Some((Text::ScreenNoteCant, model)),
            _ => None,
        }
        .filter(|(sees, _)| self.chat.read(cx).sees != Some(*sees))
        .map(|(sees, model)| (sees, model.clone()));
        let shown = self.runs.hold_screen_text().or_else(|| self.marks_line());
        let line = (self.panel.read(cx).screen_line != shown).then_some(shown);
        if let Some((sees, model)) = sees {
            let thread = self.runs.thread();
            self.chat.update(cx, |chat, cx| {
                if chat.screen_sees(thread, sees, &model) {
                    cx.notify();
                }
            });
        }
        if let Some(screen_line) = line {
            self.panel.update(cx, |panel, cx| {
                panel.screen_line = screen_line;
                cx.notify();
            });
        }
    }

    /// `pointer` is the position at recognition or release, and `input` is release authority.
    pub(super) fn voice_delivery(
        &mut self,
        intent: Intent,
        stamp: Stamp,
        qpc: u64,
        pointer: Option<PhysicalPoint>,
        input: Option<&ReleaseInput>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.link.is_quitting() {
            if let Intent::Recognized {
                generation: Ok(token),
                ..
            } = intent
            {
                self.unused_voice(&token, None);
            }
            return;
        }
        match intent {
            Intent::Warm(gesture) => {
                let off = self.settings.read(cx).hold_to_talk_notice();
                let (mut owner, ctx) = owner!(self);
                owner.key_down(&ctx, off, gesture, stamp, qpc);
            }
            Intent::Recognized {
                gesture,
                generation,
            } => {
                // A new attempt says how it went, accepted or refused.
                self.voice.state.lost = None;
                self.recognize_voice(gesture, generation, stamp, qpc, pointer, cx);
            }
            Intent::End { gesture, cancelled } => {
                // Keys up before the speech it cut was quiet: that hold never starts.
                if self.drop_cut_hold(Some(gesture), cx) {
                    return;
                }
                let screen = Screen {
                    inputs: self.screen_inputs(cx),
                    show: self.settings.read(cx).show_screen_choice(),
                    offer: self.current_offer(cx),
                };
                let live = input.map(|input| live!(self, input));
                let (mut owner, mut ctx) = owner!(self);
                let (steps, cover) = owner.released(
                    &mut ctx,
                    gesture,
                    cancelled,
                    stamp,
                    qpc,
                    pointer,
                    &screen,
                    live.as_ref(),
                );
                if let Some(cover) = cover {
                    let input = input.expect("a release covers only with its input's live checks");
                    self.cover(cover, input, cx);
                }
                self.apply_voice(steps, cx);
            }
            Intent::Unavailable => {
                self.voice.state.lost = None;
                tracing::warn!(stage = ?FailureStage::Input, reason = ?FailureReason::GestureUnavailable, "held speech input failed");
                self.voice_notice(Text::HoldFailed, cx);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn voice_intent(
        &mut self,
        intent: Intent,
        stamp: Stamp,
        qpc: u64,
        pointer: Option<PhysicalPoint>,
        held: TalkHeld,
        cx: &mut Context<'_, Self>,
    ) {
        self.voice_delivery(
            intent,
            stamp,
            qpc,
            pointer,
            Some(&ReleaseInput::fixture(held)),
            cx,
        );
    }

    fn recognize_voice(
        &mut self,
        gesture: GestureId,
        generation: Result<Generation, crate::platform::microphone::MicError>,
        stamp: Stamp,
        qpc: u64,
        pointer: Option<PhysicalPoint>,
        cx: &mut Context<'_, Self>,
    ) {
        let settings = self.settings.read(cx);
        let facts = Facts {
            hold_to_talk: settings.hold_to_talk_notice(),
            view: settings.view().is_some(),
            show_pending: settings.show_screen_pending(),
        };
        let (mut owner, ctx) = owner!(self);
        let steps = owner.recognized(ctx, facts, gesture, generation, stamp, qpc, pointer);
        self.apply_voice(steps, cx);
    }

    /// Applies the hold owner's steps in order, answering each ticket.
    pub(super) fn apply_voice(
        &mut self,
        steps: impl IntoIterator<Item = Step>,
        cx: &mut Context<'_, Self>,
    ) {
        for step in steps {
            match step {
                // The chord follows the hold's keys; a hold waiting on the speech it cut keeps it.
                Step::Notice { release } => {
                    if release && self.cut_gesture().is_none() {
                        self.talk_escape.release();
                    }
                    self.refresh_dock(cx);
                    if self
                        .runs_changed(cx)
                        .and_then(|()| self.pointer_changed(cx))
                        .is_err()
                    {
                        tracing::error!("can't update voice input status");
                    }
                }
                Step::Refresh => {
                    self.refresh_dock(cx);
                    self.refresh_conversation(cx);
                }
                Step::StopLine => {
                    self.stop_line(cx);
                }
                Step::MarksDropped(gesture) => self.marks_dropped(gesture, cx),
                // The keys of a new hold are down: marks of the answer before it go now.
                Step::MarksChanged => self.marks_changed(cx),
                Step::StartLine(gesture, origin) => self.start_line(gesture, origin, cx),
                Step::TurnBegan => {
                    self.chat_notice.clear();
                    self.error = None;
                    self.refusal = None;
                }
                // The dock's Kumo follows the notice, not the turn.
                Step::TurnEnded => {}
                Step::Dock => self.refresh_dock(cx),
                Step::ShowAnswer => {
                    if self.show_voice_answer(cx).is_err() {
                        tracing::error!("can't show the voice answer");
                    }
                }
                Step::EndSession(session) => self.link.end(&session),
                Step::Stopping(gesture) => {
                    if self.voice.state.live(gesture) {
                        self.voice_notice(Text::HoldStopping, cx);
                        self.finish_voice();
                    }
                }
                Step::Revoke(lease) => self.revoke_exclusion_generation(lease, cx),
                Step::Leased(lease) => self.screen_lease = Some(lease),
                Step::ReleaseFailed(gesture, lease) => {
                    self.screen_release_failed(gesture, lease, cx);
                }
                Step::Dismiss(ticket) => {
                    let dismissed = self
                        .dismiss_settings(cx)
                        .and_then(|()| self.dismiss_threads(cx))
                        .and_then(|()| self.dismiss_text(cx))
                        .is_ok();
                    let (talk_escape, native) = (&mut self.talk_escape, &self.native);
                    let (mut owner, ctx) = owner!(self);
                    let escape = || {
                        talk_escape
                            .acquire(|| native.register_talk_escape())
                            .is_ok()
                    };
                    let steps = owner.dismissed(&ctx, ticket, dismissed, Instant::now(), escape);
                    self.apply_voice(steps, cx);
                }
                Step::Fence(ticket, run) => {
                    let fenced = self.fence_spoken(run, &ticket.session, cx);
                    let (mut owner, ctx) = owner!(self);
                    let steps = owner.fenced(&ctx, ticket, fenced);
                    self.apply_voice(steps, cx);
                }
                // Only the offer the first input saw, while it is still published.
                Step::Begin(ticket) => {
                    let offer = self
                        .voice
                        .gates
                        .offer_of(ticket.gesture)
                        .filter(|seen| Some(*seen) == self.publish_offer(cx));
                    let (own_model, default) = self.screen_inputs(cx);
                    let (mut owner, ctx) = owner!(self);
                    let steps = owner.begin(ctx, ticket, offer, own_model, default);
                    self.apply_voice(steps, cx);
                }
                Step::Admitted { dispatch } => {
                    #[cfg(any(test, feature = "gate-recorder"))]
                    super::diagnostics::record(cx, format_args!("hold admitted"));
                    if dispatch {
                        self.dispatch(cx);
                    }
                }
                #[cfg_attr(
                    not(any(test, feature = "gate-recorder")),
                    expect(unused_variables, reason = "only a gate run notes the failure")
                )]
                Step::Failed(reason) => {
                    #[cfg(any(test, feature = "gate-recorder"))]
                    crate::platform::rearm_note(failed_line(reason));
                }
            }
        }
    }

    fn finish_voice(&mut self) {
        let link = &self.link;
        let Some(hold) = self
            .voice
            .state
            .finish(|session, message| link.send_control(session, message))
        else {
            return;
        };
        if link.audio_session() == kumochi_protocol::message::AudioSession::Legacy
            || link.input_is(hold.token().gesture())
        {
            tracing::warn!(stage = ?FailureStage::Release, reason = ?FailureReason::ReleaseSend, "held speech input failed");
            link.end(hold.session());
        }
    }

    /// The brain was lost with a hold's turn unstored: its words go back into an empty composer
    /// on the hold's own target, without showing it, and the notice says what happened.
    pub(super) fn recover_hold(&mut self, cx: &mut Context<'_, Self>) {
        let text = &self.text;
        let restore = |words| {
            text.as_ref().is_some_and(|text| {
                text.window
                    .update(cx, |_, window, cx| {
                        text.view
                            .update(cx, |view, cx| view.restore(words, window, cx))
                    })
                    .unwrap_or_else(|_| {
                        tracing::warn!("can't restore the held words");
                        false
                    })
            })
        };
        let (mut owner, ctx) = owner!(self);
        let steps = owner.lose(&ctx, restore);
        self.apply_voice(steps, cx);
    }

    pub(super) fn voice_status(
        &mut self,
        generation: u64,
        gesture: GestureId,
        status: HoldStatus,
        cx: &mut Context<'_, Self>,
    ) {
        let now = cx.background_executor().now();
        let settings = self.settings.read(cx);
        let speech = || settings.speech_input_status();
        let (mut owner, ctx) = owner!(self);
        let steps = owner.status(ctx, generation, gesture, status, speech, now);
        self.apply_voice(steps, cx);
    }
}

/// A gate run's line for a hold the brain failed; it names only the failure's kind.
#[cfg(any(test, feature = "gate-recorder"))]
fn failed_line(reason: kumochi_protocol::message::HoldFailure) -> &'static str {
    use kumochi_protocol::message::HoldFailure;
    match reason {
        HoldFailure::NotLoaded => "voice failed reason=not-loaded",
        HoldFailure::Busy => "voice failed reason=busy",
        HoldFailure::Unavailable => "voice failed reason=unavailable",
        HoldFailure::InvalidAudio => "voice failed reason=invalid-audio",
        HoldFailure::TooLong => "voice failed reason=too-long",
        HoldFailure::TimedOut => "voice failed reason=timed-out",
        HoldFailure::ChoiceChanged => "voice failed reason=choice-changed",
        HoldFailure::DecodeFailed => "voice failed reason=decode-failed",
        HoldFailure::NoConnection => "voice failed reason=no-connection",
    }
}
