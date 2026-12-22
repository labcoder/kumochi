//! A stored drawing shown again from history. It borrows the drawing host only while no live work
//! owns it: no scene, recovery, admission, held frame, frozen picture or job, a cancelled one
//! winding down included. It is replayed off the UI thread by recovery's own job, installed as its
//! final still in a free frame slot, and charged to the same residency and paint limits. It is
//! never a mirrored scene: nothing about it reaches the brain, and the first live work ends it.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use kumochi_protocol::message::SceneId;
use kumochi_scene::{
    Frame, SceneView,
    deferred::Deferred,
    geom::Rect,
    layout::{LayoutState, SceneRecovery},
    limits::MAX_RESIDENT_BYTES,
    record::Surface,
    theme::Theme,
};

use super::{
    Effect, LAYOUT_VERSION, Presenter, RecoveryJob, paint::Frames, placement, recovery::Phase,
    screen::on_screen,
};
use crate::threads::StoredDrawing;

/// Why a stored drawing isn't shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewRefused {
    /// Live work owns the drawing host, or no connection is up.
    Busy,
    /// It can't be laid out here: another layout version, not an overlay, too large, or its
    /// replay failed.
    Unshowable,
}

pub(super) struct Preview {
    pub(super) request: u32,
    pub(super) scene: SceneId,
    /// The palette its still is replayed and painted in, from the request.
    pub(super) theme: Arc<Theme>,
    /// The replay out, until its answer.
    job: Option<(u64, Arc<AtomicBool>)>,
    pub(super) shown: Option<Shown>,
}

pub(super) struct Shown {
    pub(super) view: SceneView,
    rest: LayoutState,
}

/// Moves a shown still onto the host's new stage and re-places its frame there, as a live scene's
/// view is moved.
pub(super) fn restage_preview(preview: Option<&mut Preview>, stage: Rect, frames: &mut Frames) {
    let Some(preview) = preview else {
        return;
    };
    let Some(shown) = preview.shown.as_mut() else {
        return;
    };
    shown.view.set_stage(stage);
    frames.reposition(preview.scene, &shown.view, &preview.theme, None);
}

impl Presenter {
    /// Replays `stored` and shows its final still once no live work owns the host. Replaces any
    /// earlier preview.
    /// # Errors
    /// [`PreviewRefused`] when live work owns the host or the drawing can't be shown here.
    pub fn show_preview(&mut self, stored: StoredDrawing) -> Result<Vec<Effect>, PreviewRefused> {
        self.end_preview();
        let header = &stored.source.header;
        if header.layout_version != LAYOUT_VERSION
            || header.begin.surface != Surface::Overlay
            || on_screen(header)
        {
            return Err(PreviewRefused::Unshowable);
        }
        if !self.idle() {
            return Err(PreviewRefused::Busy);
        }
        let id = self.job_id();
        let cancel = Arc::new(AtomicBool::new(false));
        self.preview = Some(Preview {
            request: stored.request,
            scene: stored.key.scene,
            theme: Arc::clone(&self.theme),
            job: Some((id, Arc::clone(&cancel))),
            shown: None,
        });
        let sources = stored.source.map(|source| vec![source]);
        Ok(vec![Effect::Recover(RecoveryJob::new(
            id,
            sources,
            self.surface,
            Arc::clone(&self.theme),
            cancel,
            Arc::clone(&self.slots),
        ))])
    }

    /// Whether `id` is the preview's replay.
    pub(super) fn previews(&self, id: u64) -> bool {
        self.preview
            .as_ref()
            .and_then(|preview| preview.job.as_ref())
            .is_some_and(|(job, _)| *job == id)
    }

    /// The request whose drawing is being prepared or shown.
    #[must_use]
    pub fn preview(&self) -> Option<u32> {
        self.preview.as_ref().map(|preview| preview.request)
    }

    /// Whether the preview's still is installed.
    #[must_use]
    pub fn preview_shown(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|preview| preview.shown.is_some())
    }

    /// Whether a shown overlay has painted the preview's still.
    #[must_use]
    pub fn preview_painted(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|preview| self.frames.borrow().painted(preview.scene).is_some())
    }

    /// Ends the preview: its replay is asked to stop, and its frame and view go to the dropper.
    pub fn end_preview(&mut self) {
        let Some(preview) = self.preview.take() else {
            return;
        };
        if let Some((_, cancel)) = &preview.job {
            cancel.store(true, Ordering::Relaxed);
        }
        let frame = self.frames.borrow_mut().take(preview.scene);
        if let Some(shown) = preview.shown {
            let bytes = shown.rest.resident_bytes() + shown.view.resident_bytes();
            drop(Deferred::new((shown, frame), bytes));
        }
    }

    /// Nothing live owns the host: a live connection with no scene, recovery, admission, held
    /// frame, frozen picture or job alive.
    fn idle(&mut self) -> bool {
        self.generation.is_some()
            && matches!(self.phase, Phase::Live)
            && self.scenes.is_empty()
            && self.lane.is_none()
            && self.held.is_empty()
            && self.frames.borrow().retirement.is_none()
            && self.workers() == 0
            && self.dropper_running()
    }

    /// The preview's replay answered: whether it was the preview's. Its still installs only if the
    /// host is still idle and it fits the limits a live scene would.
    pub(super) fn preview_recovered(
        &mut self,
        id: u64,
        scenes: Deferred<Vec<(SceneId, SceneRecovery, usize)>>,
    ) -> bool {
        let Some(preview) = self
            .preview
            .as_mut()
            .filter(|preview| preview.job.as_ref().is_some_and(|(job, _)| *job == id))
        else {
            return false;
        };
        preview.job = None;
        let scene = preview.scene;
        let bytes = scenes.attribution();
        let mut scenes = scenes;
        let result = scenes.pop().map(|(_, result, _)| result);
        drop(scenes);
        let Some(Ok((state, rest))) = result else {
            self.preview = None;
            return true;
        };
        let view = placement::resting_view(
            &rest,
            state.activated(),
            self.drawing_stage,
            state.header(),
            self.display,
        );
        drop(Deferred::new(state, bytes));
        let frame = Frame::new();
        let cache = self.stage.stage(&view);
        let charged = self
            .returned
            .load(Ordering::Relaxed)
            .saturating_add(self.stage.fixed_bytes())
            .saturating_add(rest.resident_bytes())
            .saturating_add(view.resident_bytes())
            .saturating_add(Frames::reservation(&frame))
            .saturating_add(cache.bytes());
        if charged > MAX_RESIDENT_BYTES || !rest.paint_work().within_limits() || !self.idle() {
            let bytes = rest.resident_bytes() + view.resident_bytes();
            drop(Deferred::new((rest, view, frame, cache), bytes));
            self.preview = None;
            return true;
        }
        self.frames.borrow_mut().adopt(scene, frame, cache);
        if let Some(preview) = self.preview.as_mut() {
            preview.shown = Some(Shown { view, rest });
        }
        true
    }
}

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;
