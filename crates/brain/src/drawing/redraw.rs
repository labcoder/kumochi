//! A cloud overlay with spare room keeps its originals until its first actual paint.

use kumochi_protocol::message::{MAX_VISIBLE_SCENES, RunId, SceneId};
use kumochi_scene::record::Surface;

use super::{Author, CallError, Drawing, Output, Pend, StepWait, Target, Wait, Write};

const PAINT_WAIT_MS: u128 = 30_000;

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
    run: RunId,
    pub(super) successor: SceneId,
    originals: Vec<Original>,
    ticks: u16,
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
                .is_some_and(|at| self.calls[at].redraw == RedrawPolicy::Cloud)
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
    ) {
        if !originals.is_empty() {
            let tick = self.tuning.ready_wait.as_millis();
            let ticks = u16::try_from(PAINT_WAIT_MS.div_ceil(tick) + 1)
                .expect("the drawing readiness interval is bounded");
            self.redraw = Some(Redraw {
                run,
                successor,
                originals,
                ticks,
            });
        }
    }

    pub(super) fn redraw_shown(&mut self, scene: SceneId, index: u32, out: &mut Output) {
        let Some(redraw) = self
            .redraw
            .take_if(|redraw| redraw.successor == scene && index == 0)
        else {
            return;
        };
        if !redraw.originals.iter().all(|original| {
            self.live(original.id).is_some_and(|at| {
                let held = &self.scenes[at];
                held.author == original.author
                    && held.state.revision() == original.revision
                    && held.state.cut_revision() == original.cut
            })
        }) {
            self.end_calls_in(scene, &CallError::Interrupted, out);
            self.clear_scenes(&[scene], out);
            return;
        }
        let ids: Vec<_> = redraw
            .originals
            .into_iter()
            .map(|original| original.id)
            .collect();
        self.clear_scenes(&ids, out);
    }

    pub(super) fn cancel_redraw(&mut self, run: Option<RunId>, out: &mut Output) {
        let matches = |owner| run.is_none_or(|run| run == owner);
        if let Some(Wait::Step(step)) = self.pending.as_mut().map(|pending| &mut pending.wait)
            && !step.redraw.is_empty()
            && matches(step.run)
        {
            step.clear_requested = true;
        }
        if let Some(redraw) = self.redraw.take_if(|redraw| matches(redraw.run)) {
            self.end_calls_in(redraw.successor, &CallError::Interrupted, out);
            self.clear_scenes(&[redraw.successor], out);
        }
    }

    pub(super) fn redraw_wait(&mut self, out: &mut Output) {
        let Some(redraw) = &mut self.redraw else {
            return;
        };
        redraw.ticks -= 1;
        if redraw.ticks == 0 {
            let run = redraw.run;
            self.cancel_redraw(Some(run), out);
        }
    }

    pub(super) fn forget_redraw(&mut self, scenes: &[SceneId]) {
        self.redraw
            .take_if(|redraw| scenes.contains(&redraw.successor));
    }
}
