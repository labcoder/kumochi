use std::convert::Infallible;
use std::time::Instant;

use kumochi_protocol::message::{
    ControlToBrain, DataToShell, MAX_VISIBLE_SCENES, MaxFrameRate, RunId, SceneDescriptorV1,
};
use kumochi_scene::deferred::Deferred;
use kumochi_scene::display::TextMeasure;
use kumochi_scene::text::Bounded;
use kumochi_shell_core::link::policy::{self, Sent};
use kumochi_shell_core::link::{LinkHandle, NarrationWake, Session};
use kumochi_shell_core::presence::frame_rate::FrameLoop;
use kumochi_shell_core::presence::kumo::Motion;
use kumochi_shell_core::presenter::owner::{self, Port, WakeKind};
use kumochi_shell_core::presenter::{Completion, Presenter, PreviewRefused, Sample};
use kumochi_shell_core::runs::{Applied, Registration};
use kumochi_shell_core::settings::Settings;
use kumochi_shell_core::threads::StoredDrawing;

use super::cover::HostDriver;
use super::{Drawings, Watchdog};
use crate::platform::shell::{Act, NarrationRetry};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SavedDrawingNotice {
    #[default]
    Unseen,
    Showing,
    Dismissed,
}

/// shell-core's `owner::Port` over this shell: the link, its session and settings, and the drawing
/// state.
pub(crate) struct Driver<'a> {
    pub(crate) link: &'a LinkHandle,
    pub(crate) session: &'a mut Option<Session>,
    pub(crate) prefs: &'a Settings,
    pub(crate) drawings: &'a mut Drawings,
    pub(crate) saved_drawing_notice: &'a mut SavedDrawingNotice,
}

impl Drawings {
    /// What the stops sent since the last take came to, in order.
    pub(crate) fn take_told(&mut self) -> std::vec::Drain<'_, (Session, Sent)> {
        self.told.drain(..)
    }
}

impl Driver<'_> {
    /// The reducer holds a new session: the presenter starts on it, no answer to a frame of the
    /// last one reaches it, and the host follows what is left to draw.
    pub(crate) fn connected(&mut self) {
        self.drawings.painter.reconnect();
        if let Some(session) = self.session.as_ref() {
            self.drawings.presenter.connected(session.generation());
            // The presenter drops the last pair's narration there, so each pair attaches its own.
            session.attach_narration(&mut self.drawings.presenter);
        }
        // Recovered drawings start on a cleared screen, so none keeps the last session's stage.
        self.drawings.placed = None;
        self.drawings.change_pose();
        owner::draw_changed(self);
    }

    /// How much the system lets drawings move, at start and on each change. What a reduced motion
    /// finished is drawn now.
    pub(crate) fn motion(&mut self, motion: Motion) {
        self.drawings.presenter.set_motion(motion);
        owner::draw_changed(self);
    }

    /// A task was deleted: a drawing kept for its replacement goes, since none will come.
    pub(crate) fn thread_deleted(&mut self) {
        self.drawings.presenter.discard_replacement();
        owner::draw_changed(self);
    }

    pub(crate) fn registered(&mut self, generation: u64, run: RunId, applied: &Applied) {
        if let Some(effects) = policy::registered(
            &mut self.drawings.presenter,
            self.session.as_ref(),
            generation,
            run,
            applied,
        ) {
            owner::scene_effects(self, effects);
            self.marks_judged();
        }
    }

    /// The connection's `ScenesV1`; a legacy `Scenes` passes an empty list.
    pub(crate) fn described(
        &mut self,
        generation: u64,
        scenes: &Bounded<SceneDescriptorV1, MAX_VISIBLE_SCENES>,
    ) {
        let effects = self
            .drawings
            .presenter
            .described(generation, scenes, Instant::now());
        owner::scene_effects(self, effects);
    }

    /// One scene frame, stale ones included, so the presenter drops them: it earns what the
    /// presenter credits. `disposition` is the runs' for its run (`scene_disposition`), so a
    /// stopped run's later commit is admitted and dropped.
    /// A frame of the current session places the drawings first, so a new one takes the best stage.
    pub(crate) fn scene(
        &mut self,
        generation: u64,
        frame: Deferred<DataToShell>,
        bytes: u32,
        disposition: impl Into<Registration>,
    ) {
        if self.generation() == Some(generation) {
            self.place();
            if let DataToShell::SceneStepCommit { run, .. } = *frame {
                self.marks_step(run);
            }
        }
        let effects = self.drawings.presenter.data_with_disposition(
            generation,
            frame,
            bytes,
            disposition,
            Instant::now(),
        );
        owner::scene_effects(self, effects);
        self.marks_judged();
    }

    /// Any other data frame: its bytes, on its own connection only.
    pub(crate) fn data(&mut self, generation: u64, bytes: u32) {
        if let Some(session) = self
            .session
            .as_ref()
            .filter(|session| session.generation() == generation && bytes > 0)
        {
            session.grant(bytes);
        }
    }

    /// The link left the connection: its session and drawings go at once, with a cut.
    pub(crate) fn ended(&mut self) {
        owner::forget_scene_connection(self);
        // The watch went with the session, so no hold is watched.
        self.drawings.watched = None;
        owner::draw_changed(self);
    }

    /// A worker's preparation is done.
    pub(crate) fn prepared(&mut self, done: Completion) {
        let Ok(()) = owner::completed(self, done);
    }

    /// The open pair's narration has news for the presenter; another pair's wake does nothing.
    pub(crate) fn narration_ready(&mut self, wake: NarrationWake) {
        let session = self.session.as_ref();
        if session.is_some_and(|session| session.accepts_narration(wake)) {
            owner::scene_effects(self, Ok(Vec::new()));
        }
    }

    /// The wait for a busy narration is over: only the pair that asked for it resumes.
    pub(crate) fn narration_retried(&mut self, waiting: &Session) {
        let session = self.session.as_ref();
        if session.is_some_and(|session| session.resumes_narration(waiting)) {
            owner::scene_effects(self, Ok(Vec::new()));
        }
    }

    /// Replays a stored drawing from history, shown once nothing live owns the host.
    pub(crate) fn show_preview(&mut self, stored: StoredDrawing) -> Result<(), PreviewRefused> {
        let effects = self.drawings.presenter.show_preview(stored)?;
        owner::scene_effects(self, Ok(effects));
        Ok(())
    }

    /// The stored drawing's request, while it is being replayed or shown.
    pub(crate) fn preview(&self) -> Option<u32> {
        self.drawings.presenter.preview()
    }

    /// Whether the stored drawing's still is installed.
    pub(crate) fn preview_shown(&self) -> bool {
        self.drawings.presenter.preview_shown()
    }

    /// Whether the stored drawing was on screen at the last app switch.
    pub(crate) fn preview_left_over(&self) -> bool {
        self.drawings.presenter.preview_left_over()
    }

    /// Whether a live drawing that was on screen at the last app switch still stands.
    pub(crate) fn leaves_over(&self) -> bool {
        self.drawings.presenter.leaves_over()
    }

    /// Takes the stored drawing down.
    pub(crate) fn end_preview(&mut self) {
        self.drawings.presenter.end_preview();
        owner::draw_changed(self);
    }

    fn end(&mut self, session: Session) {
        self.drawings
            .acts
            .push(Act::End(self.link.clone(), session));
    }
}

impl Port for Driver<'_> {
    fn recovery_rejected(&mut self) {
        if *self.saved_drawing_notice == SavedDrawingNotice::Unseen {
            *self.saved_drawing_notice = SavedDrawingNotice::Showing;
        }
    }

    type Error = Infallible;

    fn presenter(&mut self) -> &mut Presenter {
        &mut self.drawings.presenter
    }

    fn frames(&mut self) -> &mut FrameLoop {
        &mut self.drawings.frames
    }

    fn max_frame_rate(&mut self) -> MaxFrameRate {
        self.prefs.view().map_or_default(|view| view.max_frame_rate)
    }

    fn generation(&self) -> Option<u64> {
        self.session.as_ref().map(Session::generation)
    }

    fn counted(&self) -> bool {
        self.drawings.host.counted()
    }

    fn armed(&self) -> Option<Instant> {
        self.drawings.watchdog.map(|watchdog| watchdog.deadline)
    }

    fn quitting(&self) -> bool {
        self.drawings.quitting || self.link.is_quitting()
    }

    fn send_control(&mut self, control: ControlToBrain) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| self.link.send_control(session, control))
    }

    /// A control the brain must read; one refused on an open session seals it here and ends it
    /// once, off the engine thread. The pump's speaker follows what the stop came to.
    fn send_stop(&mut self, message: ControlToBrain) -> bool {
        let Some(session) = self.session.clone() else {
            return false;
        };
        let sent = Sent::send(
            message,
            |message| self.link.send_control(&session, message),
            || session.open(),
        );
        if let Sent::Seal(_) = sent {
            session.close();
            self.end(session.clone());
        }
        self.drawings.told.push((session, sent));
        sent.told()
    }

    /// A stop whose local effect already happened: one refused on an open session seals it, as
    /// `send_stop` does, since the brain kept what the shell dropped.
    fn tell(&mut self, message: ControlToBrain) {
        if !self.send_stop(message) {
            tracing::warn!("no connection took the stop");
        }
    }

    fn grant(&mut self, bytes: u32) {
        if let Some(session) = self.session.as_ref().filter(|_| bytes > 0) {
            session.grant(bytes);
        }
    }

    fn work(&mut self, run: impl FnOnce(&mut dyn TextMeasure) -> Completion + Send + 'static) {
        (self.drawings.spawn)(Box::new(run));
    }

    fn place(&mut self) {
        self.restage();
    }

    fn publish_plain_escape(&mut self) {}

    /// A closed pair isn't refused again: its end is already on its way.
    fn narration_refused(&mut self, now: Instant) -> bool {
        self.session.as_ref().is_some_and(|session| {
            session.open()
                && !session.update_narration(self.link, &mut self.drawings.presenter, now)
        })
    }

    fn retry_narration(&mut self) {
        if let Some(session) = self.session.as_ref()
            && let Some(retry) = session.retry_narration()
        {
            self.drawings.acts.push(Act::RetryNarration(
                session.clone(),
                NarrationRetry(Box::new(retry)),
            ));
        }
    }

    fn follow_drawn(&mut self) {}

    /// Records the sample for the pump's next settle, which syncs the host and paints it: never
    /// inside an owner sequence. A drawing no host can show is refused there.
    fn sync(&mut self, sample: Sample) -> Result<(), Infallible> {
        if sample.changed {
            self.drawings.resampled();
        }
        self.drawings.sample = Some(sample);
        Ok(())
    }

    fn repaint_line(&mut self) -> bool {
        false
    }

    /// One tick at the stage's next refresh; false once the painter is closed.
    fn arm_frame(&mut self) -> bool {
        self.drawings.painter.want_tick();
        !self.drawings.painter.closed()
    }

    fn activity_changed(&mut self, _now: Instant) -> bool {
        false
    }

    fn end_connection(&mut self) {
        if let Some(session) = self.session.clone() {
            // Sealed here, so its other holders see it closed before the blocking pool ends it.
            session.close();
            self.end(session);
        }
    }

    fn forget_connection(&mut self) {
        *self.session = None;
    }

    fn runs_changed(&mut self) -> Result<(), Infallible> {
        Ok(())
    }

    fn runs_changed_at(&mut self, _now: Instant) -> Result<(), Infallible> {
        Ok(())
    }

    fn arm(&mut self, deadline: Option<Instant>) {
        self.arm_watchdog(deadline.map(|at| (at, WakeKind::Ordinary)));
    }

    fn arm_watchdog(&mut self, wake: Option<(Instant, WakeKind)>) {
        let generation = self.generation();
        self.drawings.watchdog = wake.map(|(deadline, kind)| Watchdog {
            deadline,
            generation,
            kind,
        });
    }

    fn cut(&mut self) {
        self.drawings.cut = true;
        self.drawings.change_pose();
    }

    /// The host the painter names past a deadline is retired, or a late retire named once; the
    /// owner then refuses its drawings.
    fn host_overdue(&mut self, now: Instant) -> bool {
        let drawings = &mut *self.drawings;
        let Some(late) = drawings.painter.overdue(now) else {
            return false;
        };
        let terms = drawings.terms(now);
        let frames = drawings.presenter.frames();
        let port = &mut HostDriver(&mut drawings.painter, &mut drawings.bound);
        drawings.host.overdue(port, &frames, late, terms)
    }
}
