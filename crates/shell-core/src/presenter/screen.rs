//! Screen scenes in the mirror. Their marks point at the screen as it was when a hold was
//! released, so one is shown only while the watch has seen nothing change since, and every one
//! goes as soon as something may have. The rules are the watch's (`watch.rs`); this file feeds
//! it and does the clearing.

use std::time::Instant;

use kumochi_protocol::message::{ControlToBrain, DataToShell, RunId, SceneHeader, SceneId};
use kumochi_scene::{
    Begin,
    record::{ScreenDisplay, Surface},
    screen,
    text::Finite,
};

use super::{Broken, Cut, Effect, Held, Out, Presenter, RunDisposition, watch::Watch};
use crate::input::TalkHeld;
use crate::platform::screen_watch::{Changed, Sources};

/// Whether `header` begins a screen scene.
pub(super) fn on_screen(header: &SceneHeader) -> bool {
    header.begin.surface == Surface::Screen
}

/// Whether an overlay covering `overlay` covers the display `begin`'s picture was taken of, so
/// the scene's view can be placed on it. `SceneView::set_screen` places it by the same rule.
fn placeable(begin: &Begin, overlay: Option<ScreenDisplay>) -> bool {
    begin
        .display
        .zip(begin.size)
        .zip(overlay)
        .is_some_and(|((display, size), overlay)| {
            screen::placement(display, size.map(Finite::get), overlay).is_some()
        })
}

/// The line for a shown screen scene that goes by a road with no word of its own: a successor
/// takes its place, the user clears it, the brain removes it, it fails or the session is lost.
pub(super) fn left() {
    tracing::info!(reason = "left", "screen marks cleared");
}

impl Presenter {
    /// Installs the platform's sources, once, before the first release. Without them no watch
    /// can run, so no screen scene is ever shown.
    pub fn watch_sources(&mut self, sources: Box<dyn Sources>) {
        debug_assert!(!self.listening, "sources are installed before a watch runs");
        self.sources = Some(sources);
    }

    /// Whether the platform's sources are installed. Without them no watch can run, so a
    /// release has nothing to start and nothing to keep.
    pub fn watches_screen(&self) -> bool {
        self.sources.is_some()
    }

    /// Whether the last release still has an unchanged screen for capture. A click invalidates
    /// capture even when committed marks keep the watch listening. Reads without consuming any
    /// pending events.
    pub fn screen_unchanged(&self) -> bool {
        !self.changed.is_set() && self.watch.capture_unchanged()
    }

    /// The keys of a hold came up at `now`, and its `ScreenRelease` is about to be written;
    /// `after` is the newest run named so far, and `held` the talk keys still down. The
    /// caller reports the release here first, so the sources listen before the brain can take
    /// the hold's picture, which it does only after it reads that message. A `ScreenRelease`
    /// that isn't sent after all is reported with [`Presenter::screen_dropped`].
    ///
    /// Any screen scene still up goes and the watch starts: the sources start again, on a bit
    /// of this watch's own, so nothing left of the watch before can set it. The hold's
    /// recognition has already stopped them, through [`Presenter::screen_changed`]; any still
    /// listening are stopped here first. If they can't start the watch has seen a change:
    /// nothing could say the screen stayed as it was.
    /// # Errors
    /// [`Broken`] when a frame held behind a cleared scene's admission can't be mirrored.
    pub fn screen_released(
        &mut self,
        after: RunId,
        held: TalkHeld,
        now: Instant,
    ) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        self.clear_screens("release", now, &mut out)?;
        self.watch.released(after, now);
        self.changed = Changed::default();
        let changed = self.changed.clone();
        let listening = std::mem::take(&mut self.listening);
        self.listening = self.sources.as_mut().is_some_and(|sources| {
            if listening {
                sources.stop();
            }
            sources.start(changed, held).is_ok()
        });
        if !self.listening {
            self.watch.changed();
        }
        Ok(out.finish())
    }

    /// The released hold's run was named, at `now`. Until it is, the watch ends 30 seconds
    /// after the release, and a name that comes later than that names nothing.
    pub fn screen_run(&mut self, run: RunId, now: Instant) {
        self.watch.named(run, now);
        self.hush();
    }

    /// The released hold's screenshot wasn't sent, or the hold ended with no run.
    pub fn screen_dropped(&mut self) {
        self.watch.dropped();
        self.hush();
    }

    /// A run ended: its terminal `RunState` and its `RunEnd` are both in. A watch still
    /// expecting that run's scene ends, and a shown scene of that run goes 60 seconds from
    /// `now`. True if the owner should settle now rather than waiting for that limit.
    pub fn run_ended(&mut self, run: RunId, now: Instant) -> bool {
        self.watch.ended(run, now);
        self.hush();
        self.watch.shown_run() == Some(run)
            && self.watch.deadline().is_some()
            && self.dismissed_screen().is_some()
    }

    /// A source woke the UI after setting the bit. The wake itself says nothing: it only has
    /// the bit read, so one that arrives after a newer release finds the bit clear and changes
    /// nothing.
    /// # Errors
    /// [`Broken`] when a frame held behind a cleared scene's admission can't be mirrored.
    pub fn source_woke(&mut self, now: Instant) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        self.heed(now, &mut out)?;
        Ok(out.finish())
    }

    /// The shell itself knows the screen is about to change: the next hold was recognized.
    /// Never a source's wake, which is [`Presenter::source_woke`].
    /// # Errors
    /// [`Broken`] when a frame held behind a cleared scene's admission can't be mirrored.
    pub fn screen_changed(&mut self, now: Instant) -> Result<Vec<Effect>, Broken> {
        self.changed.set();
        self.source_woke(now)
    }

    /// The display the overlay covers, in physical pixels, or none while it isn't known. Every
    /// screen scene's view is placed on it again. One that can't be, because its picture is of
    /// another display or of this one before it changed, counts as a changed screen.
    /// # Errors
    /// [`Broken`] when a frame held behind a cleared scene's admission can't be mirrored.
    pub fn set_display(
        &mut self,
        display: Option<ScreenDisplay>,
        now: Instant,
    ) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        if self.display == display {
            return Ok(Vec::new());
        }
        self.display = display;
        let mut placed = true;
        {
            let mut frames = self.frames.borrow_mut();
            for (id, scene) in self.scenes.iter_mut().filter(|(_, scene)| scene.screen) {
                placed &= scene.view.set_screen(scene.state.view().header(), display);
                frames.reposition(
                    *id,
                    &scene.view,
                    &scene.theme,
                    self.watch.dismissed_marks(*id),
                );
            }
        }
        if !placed {
            self.unplaced(now, &mut out)?;
        }
        Ok(out.finish())
    }

    /// The setting went off: every screen scene goes, and one that arrives later isn't shown.
    /// # Errors
    /// [`Broken`] when a frame held behind a cleared scene's admission can't be mirrored.
    pub fn screen_off(&mut self, now: Instant) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        self.clear_screens("off", now, &mut out)?;
        self.watch = Watch::default();
        self.hush();
        Ok(out.finish())
    }

    /// The run whose marks were skipped because the screen changed first, until the next
    /// release.
    pub fn marks_skipped(&self) -> Option<RunId> {
        self.watch.skipped()
    }

    /// The run whose screen marks are up.
    pub fn marks_shown(&self) -> Option<RunId> {
        self.watch.shown_run()
    }

    /// The run and exact scene owned by the visible screen marks.
    pub fn marks_owner(&self) -> Option<(RunId, SceneId)> {
        self.watch.shown_run().zip(self.watch.shown())
    }

    /// The bit and the limits, before a frame is activated or sampled and before a job's
    /// answer is used, so neither shows marks that a change or a limit has already taken. One
    /// read while no sources listen.
    pub(super) fn check_marks(&mut self, now: Instant, out: &mut Out) -> Result<(), Broken> {
        if self.listening {
            self.heed(now, out)?;
            self.expire_marks(now, out)?;
            self.retire_exhausted_marks(now, out)?;
        }
        Ok(())
    }

    pub(super) fn retire_exhausted_marks(
        &mut self,
        now: Instant,
        out: &mut Out,
    ) -> Result<(), Broken> {
        let Some(id) = self.watch.deadline().and_then(|_| self.dismissed_screen()) else {
            return Ok(());
        };
        if self.held.is_empty()
            && self.lane.as_ref().is_none_or(|lane| lane.scene != id)
            && self.scenes.get(&id).is_some_and(|scene| {
                scene.cut == super::Cut::Open
                    && !scene.skipping
                    && scene.running.is_none()
                    && scene.queue.is_empty()
                    && scene.ready.is_empty()
                    && scene.pending_consumption.is_none()
                    && scene.activation.acknowledged()
            })
            && self
                .frames
                .borrow()
                .slots
                .iter()
                .flatten()
                .any(|(scene, slot)| *scene == id && slot.frame.items().is_empty())
        {
            self.clear_scenes(vec![id], now, out)?;
        }
        Ok(())
    }

    pub(super) fn dismissed_screen(&self) -> Option<SceneId> {
        let id = self.watch.shown()?;
        let dismissed = self.watch.dismissed_marks(id)?;
        self.scenes
            .get(&id)?
            .view
            .paint_sources()
            .all(|(handle, primitives)| {
                primitives.is_empty() || dismissed.binary_search(&handle).is_ok()
            })
            .then_some(id)
    }

    /// Consumes the `NativeShell` click bit into `self.watch` and hushes stopped sources.
    /// True when a shown screen scene must be cleared.
    pub(super) fn take_watch_click(&mut self) -> bool {
        if self.changed.take_click() {
            let clear = self.watch.clicked();
            self.hush();
            clear
        } else {
            false
        }
    }

    /// Applies the change, foreground and click bits, if any is set. Another app coming to the
    /// front changes the screen as any change does; only the clear's word says which it was.
    pub(super) fn heed(&mut self, now: Instant, out: &mut Out) -> Result<(), Broken> {
        let mut clear = false;
        let foreground = self.changed.take_foreground();
        if self.changed.take() || foreground {
            clear |= self.watch.changed();
            self.hush();
        }
        clear |= self.take_watch_click();
        if clear {
            let reason = if foreground { "foreground" } else { "changed" };
            self.clear_screens(reason, now, out)?;
        }
        Ok(())
    }

    /// The watch's two limits as of `now`. The watchdog checks them, and so does every data
    /// frame before it is judged, so a first mark that arrives at a limit finds it applied.
    pub(super) fn expire_marks(&mut self, now: Instant, out: &mut Out) -> Result<(), Broken> {
        if self.watch.expired(now) {
            self.clear_screens("limit", now, out)?;
        }
        self.hush();
        Ok(())
    }

    /// A screen scene can't be placed on the overlay's display, which counts as a changed
    /// screen: shown marks go, under the word `display`, and expected ones will be skipped.
    fn unplaced(&mut self, now: Instant, out: &mut Out) -> Result<(), Broken> {
        if self.watch.changed() {
            self.clear_screens("display", now, out)?;
        }
        self.hush();
        Ok(())
    }

    /// Stops the sources once the watch has no more use for them.
    pub(super) fn hush(&mut self) {
        if self.listening && !self.watch.listening() {
            self.listening = false;
            if let Some(sources) = &mut self.sources {
                sources.stop();
            }
        }
    }

    /// Judges a screen scene's first mark after registration, in the pipe's order, so a
    /// change counts even while the scene's frames wait to be applied. A skipped scene goes
    /// whole: it never installs a step or paints, a begin still held never installs, and the
    /// brain hears `SceneSkipped`. A scene whose view can't be placed is skipped as well, and
    /// the marks that were up are cleared under the word `display`.
    pub(super) fn judge(
        &mut self,
        run: RunId,
        scene: SceneId,
        disposition: RunDisposition,
        out: &mut Out,
    ) {
        // The scene's header, if it is a screen scene: mirrored, or begun by a frame still held.
        let begin = match self.scenes.get(&scene) {
            Some(mirrored) => mirrored.screen.then(|| mirrored.state.view().header()),
            None => self.held.iter().find_map(|(frame, _, _)| match &**frame {
                DataToShell::SceneBegin {
                    scene: begun,
                    header,
                } if *begun == scene && on_screen(header) => Some(&header.begin),
                _ => None,
            }),
        };
        let Some(begin) = begin else {
            return;
        };
        let placed = placeable(begin, self.display);
        let cut = self.scenes.get(&scene).map_or(Cut::Open, |state| state.cut);
        if self.cleared.contains(&scene)
            || self.watch.shows(scene)
            || cut == Cut::Outstanding
            || self.stopped_begins.contains(&Some(scene))
        {
            return;
        }
        if disposition == RunDisposition::Stopped || self.fenced.is_some_and(|fence| run <= fence) {
            if cut == Cut::Open {
                self.retire(scene, out);
                self.forget_skipped(scene, out);
            }
            return;
        }
        // Consume any NativeShell click that arrived after the turn's precheck before first-mark
        // acceptance can transition `Expecting` to `Showing`. Ordinary `CHANGED_BIT` stays on the
        // existing wake/precheck path so wheel and GPUI semantics are unchanged. Do not clear
        // screens before `scene` settles so an unaccepted `scene` emits `SceneSkipped` rather than
        // `ClearScene`, and `drain()` is not re-entered.
        let invalidated = self.listening && self.take_watch_click();
        // A scene that can't be placed counts as a changed screen. The marks that were up go
        // only once its own skip is settled: cleared first, it would be remembered as cleared
        // and the brain would hear no `SceneSkipped` for it.
        let unplaced = !placed && self.watch.changed();
        let displaced = self.watch.shown().is_some();
        if self.watch.marked(scene, run) {
            if displaced {
                left();
            }
            for other in self.scenes_on(Surface::Screen, |state| matches!(state, Held::Judged(_))) {
                if other != scene {
                    self.retire(other, out);
                    self.forget(other, out);
                }
            }
        } else {
            if placed {
                tracing::info!("screen marks skipped");
            } else {
                tracing::info!(reason = "display", "screen marks skipped");
            }
            self.retire(scene, out);
            self.forget_skipped(scene, out);
        }
        if invalidated || unplaced {
            let reason = if invalidated { "changed" } else { "display" };
            let screens = self.scenes_on(Surface::Screen, |_| true);
            if !screens.is_empty() {
                tracing::info!(reason, "screen marks cleared");
                self.forget_scenes(screens, out);
            }
            self.hush();
        }
    }

    /// Another app was seen in front at `at`: the overlays on screen by then go, never the run,
    /// screen marks or an overlay still to show, which shows over the new app. One whose receipt
    /// comes later goes with [`Presenter::clear_left_over`].
    /// # Errors
    /// [`Broken`] when a frame held behind a cleared scene's admission can't be mirrored.
    pub fn app_switched(&mut self, at: Instant, now: Instant) -> Result<Vec<Effect>, Broken> {
        self.switched = Some(at);
        if self.overlays() {
            self.clear_frozen_overlays();
        }
        self.clear_left_over(now)
    }

    /// Clears the live overlays that were on screen when the last switch was seen.
    /// # Errors
    /// [`Broken`] when a frame held behind a cleared scene's admission can't be mirrored.
    pub fn clear_left_over(&mut self, now: Instant) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        let left = self
            .live_overlays()
            .filter(|&id| self.left_over(id))
            .collect();
        self.clear_scenes(left, now, &mut out)?;
        Ok(out.finish())
    }

    /// Whether a live overlay that was on screen at the last switch still stands.
    pub fn leaves_over(&self) -> bool {
        self.live_overlays().any(|id| self.left_over(id))
    }

    pub(super) fn left_over(&self, scene: SceneId) -> bool {
        self.frames
            .borrow()
            .first_seen(scene)
            .zip(self.switched)
            .is_some_and(|(seen, switched)| seen <= switched)
    }

    /// Only a shown overlay or one still retained by the stage wants the hook.
    pub fn overlays(&self) -> bool {
        let frames = self.frames.borrow();
        frames.retains_overlay()
            || frames.shown
                && self
                    .live_overlays()
                    .any(|id| frames.first_seen(id).is_some())
    }

    /// Whether the stage still retains a replaced overlay.
    pub(super) fn retains_overlay(&self) -> bool {
        self.frames.borrow().retains_overlay()
    }

    fn live_overlays(&self) -> impl Iterator<Item = SceneId> {
        self.scenes
            .iter()
            .filter(|(_, scene)| scene.state.view().header().surface == Surface::Overlay)
            .map(|(id, _)| *id)
    }

    /// Clears every screen scene as the shell's own clear, and lets the frames held behind one
    /// go on.
    pub(super) fn clear_screens(
        &mut self,
        reason: &'static str,
        now: Instant,
        out: &mut Out,
    ) -> Result<(), Broken> {
        let screens = self.scenes_on(Surface::Screen, |_| true);
        if !screens.is_empty() {
            tracing::info!(reason, "screen marks cleared");
        }
        self.clear_scenes(screens, now, out)
    }

    /// Clears `scenes` as the shell's own clear, and lets the frames held behind one go on.
    fn clear_scenes(
        &mut self,
        scenes: Vec<SceneId>,
        now: Instant,
        out: &mut Out,
    ) -> Result<(), Broken> {
        if scenes.is_empty() {
            return Ok(());
        }
        self.forget_scenes(scenes, out);
        self.drain(now, out)
    }

    fn forget_scenes(&mut self, scenes: Vec<SceneId>, out: &mut Out) {
        for scene in scenes {
            // A scene goes under its caller's reason, not as one that left by another road.
            self.watch.gone(scene);
            self.retire(scene, out);
            self.forget(scene, out);
        }
    }

    /// Drops a whole scene, its own admission with it: the admission is cancelled, its
    /// credit goes back once, and its late answer finds no lane and drops.
    fn retire(&mut self, scene: SceneId, out: &mut Out) {
        self.cancel_admission(Some(scene), out);
        self.release(scene);
    }

    /// A screen scene skipped whole. The brain hears that the screen may have changed: not a
    /// failure the model could retry, and not a clear.
    fn forget_skipped(&mut self, scene: SceneId, out: &mut Out) {
        if !self.cleared.contains(&scene) {
            self.remember(scene);
            out.effects
                .push(Effect::Control(ControlToBrain::SceneSkipped { scene }));
        }
    }

    /// Every uncleared scene on this surface: mirrored, or begun by a frame still held that
    /// `include` takes.
    fn scenes_on(&self, surface: Surface, include: impl Fn(Held) -> bool) -> Vec<SceneId> {
        let held = self
            .held
            .iter()
            .take_while(|(_, _, state)| include(*state))
            .filter_map(|(frame, _, _)| match &**frame {
                DataToShell::SceneBegin { scene, header }
                    if header.begin.surface == surface && !self.cleared.contains(scene) =>
                {
                    Some(*scene)
                }
                _ => None,
            });
        self.scenes
            .iter()
            .filter(|(_, scene)| scene.state.view().header().surface == surface)
            .map(|(scene, _)| *scene)
            .chain(held)
            .collect()
    }
}
