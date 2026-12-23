//! A cloud overlay with spare room keeps its originals until its first actual paint.

use kumochi_protocol::message::{MAX_VISIBLE_SCENES, RunId, SceneId};
use kumochi_scene::{Record, record::Surface};

use super::{Author, CallError, Drawing, Job, Output, Pend, StepWait, Target, Wait, Write};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedrawPolicy {
    Legacy,
    Cloud,
}

pub(super) struct Original {
    id: SceneId,
    revision: u32,
    cut: u32,
    author: Author,
}

pub(super) struct Redraw {
    pub(super) run: RunId,
    pub(super) successor: SceneId,
    pub(super) notice_on_release: bool,
    originals: Vec<Original>,
}

impl Drawing {
    pub(super) fn preserve_redraw(&self, step: &mut StepWait, write: &mut Write) {
        let (
            Pend::New { admission, victims },
            Write::Step {
                target: Target::New(header),
                clear,
                ..
            },
            Some((layout, bytes)),
        ) = (&mut step.scene, write, &step.laid)
        else {
            return;
        };
        if self.redraw.is_some()
            || self.global.usage().scenes >= MAX_VISIBLE_SCENES
            || victims.is_empty()
            || header.begin.surface != Surface::Overlay
            || !layout.has_primitives()
            || !self
                .open_call(step.run, &step.call)
                .is_some_and(|at| self.calls[at].redraw == Some(RedrawPolicy::Cloud))
            || self.queue.iter().any(|job| {
                matches!(job, Job::Record { run, call, record, .. }
                    if *run == step.run && call == &step.call && matches!(**record, Record::Step(_)))
            })
        {
            return;
        }
        let originals: Option<Vec<_>> = victims
            .iter()
            .map(|id| {
                let held = &self.scenes[self.live(*id)?];
                (held.thread == step.thread
                    && held.state.header().surface == Surface::Overlay
                    // shortcut: preserve the queued narration retirement fence until it can
                    // settle independently of replacing the drawing.
                    && !held.state.has_unshown_speech_start()
                    && !held.author.is_local())
                .then(|| Original {
                    id: *id,
                    revision: held.state.revision(),
                    cut: held.state.cut_revision(),
                    author: held.author.clone(),
                })
            })
            .collect();
        let Some(originals) = originals else {
            return;
        };
        let charged = self.scenes.iter().filter(|held| !held.gone).try_fold(
            (layout.paint_work(), *bytes),
            |(work, bytes), held| {
                let paint = held.paint.as_ref()?;
                Some((work + paint.charge(), bytes + paint.resident_bytes()))
            },
        );
        if !charged.is_some_and(|(work, bytes)| {
            work.within_limits() && bytes <= super::prepare::MAX_RETAINED_BYTES
        }) || !admission.keep_victims(&self.global)
        {
            return;
        }
        step.redraw = originals;
        victims.clear();
        clear.clear();
    }

    pub(super) fn watch_redraw(
        &mut self,
        run: RunId,
        successor: SceneId,
        originals: Vec<Original>,
        notice_on_release: bool,
    ) {
        if !originals.is_empty() {
            self.redraw = Some(Redraw {
                run,
                successor,
                notice_on_release,
                originals,
            });
        }
    }

    pub(super) fn redraw_shown(&mut self, scene: SceneId, out: &mut Output) {
        let Some(redraw) = self.redraw.take_if(|redraw| redraw.successor == scene) else {
            return;
        };
        let ids: Vec<_> = redraw
            .originals
            .into_iter()
            .filter(|original| self.original_is_current(original))
            .map(|original| original.id)
            .collect();
        self.clear_scenes(&ids, out);
    }

    fn original_is_current(&self, original: &Original) -> bool {
        self.live(original.id).is_some_and(|at| {
            let held = &self.scenes[at];
            held.author == original.author
                && held.state.revision() == original.revision
                && held.state.cut_revision() == original.cut
        })
    }

    pub(super) fn make_room_for_write(
        &mut self,
        target: Option<SceneId>,
        out: &mut Output,
    ) -> bool {
        let Some(redraw) = &self.redraw else {
            return false;
        };
        let ids: Vec<_> = redraw
            .originals
            .iter()
            .filter(|original| Some(original.id) != target && self.original_is_current(original))
            .map(|original| original.id)
            .collect();
        if ids.is_empty() {
            return false;
        }
        if redraw.notice_on_release
            && let Some(at) = self.live(redraw.successor)
        {
            self.scenes[at].replaced = true;
        }
        self.redraw = None;
        self.clear_scenes(&ids, out);
        true
    }

    pub(super) fn cancel_redraw(&mut self, run: RunId, out: &mut Output) {
        if let Some(Wait::Step(step)) = self.pending.as_mut().map(|pending| &mut pending.wait)
            && !step.redraw.is_empty()
            && step.run == run
        {
            step.clear_requested = true;
        }
        if let Some(redraw) = self.redraw.take_if(|redraw| redraw.run == run) {
            self.end_calls_in(redraw.successor, &CallError::Interrupted, out);
            self.clear_scenes(&[redraw.successor], out);
        }
    }

    pub(super) fn disconnect_redraw(&mut self) {
        self.redraw = None;
        if let Some(Wait::Step(step)) = self.pending.as_mut().map(|pending| &mut pending.wait) {
            step.redraw.clear();
        }
    }

    pub(super) fn forget_redraw(&mut self, scenes: &[SceneId]) {
        self.redraw
            .take_if(|redraw| scenes.contains(&redraw.successor));
    }
}
