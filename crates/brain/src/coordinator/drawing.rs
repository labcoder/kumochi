//! V1 drawing effects share the coordinator's run fences, store FIFO and clear debt.

use kumochi_protocol::message::{
    ConnectionKind, DataToShell, Narration, RunId, SceneId, SegmentId, SegmentStart, StepRef,
    ThreadId,
};
use kumochi_scene::display::TextMetricsV1;
use kumochi_scene::record::Start;

use super::{BuildKey, Coordinator, Effect, Stale, StoreOp, speech};
use crate::context::{Geometry, NoCanvas, Screen};
use crate::dispatch::{self, Dispatch, LedgerKey, ToolError, ToolOutput};
use crate::drawing::{
    Drawing, Input, Loss, Output, ReaccountJob, Reaccounted, Reply, ScreenMarks, Write,
};

const MAX_RESULTS: usize = 64;

pub(super) struct StepReply {
    serial: u64,
    key: BuildKey,
    revision: u32,
    say: kumochi_scene::Text,
    call: Option<Box<str>>,
    segment: Option<SegmentId>,
}

impl Coordinator {
    pub(crate) fn configure_drawing(&mut self, tuning: crate::config::tuning::DrawingTuning) {
        self.drawing.tuning = tuning;
        self.retry_after = tuning.first_retry;
    }

    pub(super) fn drawing_call(
        &mut self,
        thread: ThreadId,
        key: &LedgerKey,
        draw: dispatch::DrawAction,
        effects: &mut Vec<Effect>,
    ) -> Dispatch {
        let ended = Dispatch::Answered(ToolOutput::Error(ToolError::Ended));
        let available = self.drawing_available();
        let current = self
            .current
            .live_mut()
            .expect("the resolved run is current");
        let allocating = matches!(
            draw,
            dispatch::DrawAction::Complete(_)
                | dispatch::DrawAction::Small(_)
                | dispatch::DrawAction::Start
        );
        if allocating
            && current.draw_calls.len()
                >= usize::try_from(self.tuning.calls).expect("the call budget fits usize")
        {
            if matches!(draw, dispatch::DrawAction::Start) {
                current
                    .ledger
                    .refuse(key, crate::engines::ToolName::Draw, ToolError::TooLarge);
                return Dispatch::Answered(ToolOutput::Error(ToolError::TooLarge));
            }
            self.drawn(key, ToolOutput::Error(ToolError::TooLarge), effects);
            return Dispatch::Committing;
        }
        if let dispatch::DrawAction::Complete(Ok(draw)) = &draw {
            current.ledger.bind_draw(key, draw.hash);
        }
        if !available {
            self.drawn(key, ToolOutput::Error(ToolError::NotHere), effects);
            return Dispatch::Committing;
        }
        let call = if allocating {
            let call = crate::engines::CallId::new(&format!("draw-{}", current.draw_calls.len()))
                .expect("a bounded host-generated ASCII id");
            current.draw_calls.push(super::provider_draw::DrawCall {
                call: call.clone(),
                key: key.clone(),
                build: current.build.as_ref().map(super::admission::Build::key),
                provider: None,
                clean: false,
            });
            call
        } else {
            let Some(call) = current
                .draw_calls
                .iter()
                .find(|call| call.key == *key)
                .map(|call| call.call.clone())
            else {
                return ended;
            };
            call
        };
        let input = match draw {
            dispatch::DrawAction::Complete(Ok(draw)) => crate::drawing::Input::CheckedCall {
                thread,
                run: key.run,
                call,
                records: draw.records,
            },
            dispatch::DrawAction::Complete(Err(error)) => crate::drawing::Input::Rejected {
                thread,
                run: key.run,
                call,
                error,
            },
            dispatch::DrawAction::Small(args) => {
                let Some(input) = current.small_input(call, args) else {
                    return ended;
                };
                input
            }
            dispatch::DrawAction::Start => return Dispatch::Committing,
            dispatch::DrawAction::Record { index, bytes } => crate::drawing::Input::Record {
                thread,
                run: key.run,
                call,
                index,
                bytes,
            },
            dispatch::DrawAction::Finish(error) => crate::drawing::Input::CallFinished {
                thread,
                run: key.run,
                call,
                error,
            },
        };
        let policy = self.pin_drawing_custody(key);
        if self.drawing_input_with(input, policy, effects).is_err() {
            self.drawn(key, ToolOutput::Error(ToolError::Ended), effects);
        }
        Dispatch::Committing
    }

    fn pin_drawing_custody(&mut self, key: &LedgerKey) -> crate::drawing::RedrawPolicy {
        use crate::drawing::RedrawPolicy;

        let live = self.current.live();
        let recipient = live.and_then(|run| run.picture_recipient.clone());
        let route = live.and_then(|run| run.route);
        if let Some(route) = route.filter(|route| route.kind == ConnectionKind::LocalChat) {
            self.drawing.local_author(key.run, route.tag);
        }
        self.drawing.author(key.run, recipient.as_ref());
        if let Some(canvas) = self.canvas() {
            self.drawing.canvas(key.run, canvas, recipient.as_ref());
        }
        let after_paint = route.is_some_and(|route| match key.route {
            dispatch::Route::Model | dispatch::Route::ModelRound(_) => {
                route.kind != ConnectionKind::LocalChat
            }
            dispatch::Route::Mcp(_) => route.kind == ConnectionKind::ClaudeCode,
        });
        if after_paint {
            RedrawPolicy::AfterPaint
        } else {
            RedrawPolicy::Legacy
        }
    }

    /// What a screen scene of the current run may be drawn on, asked as the request that sent
    /// its picture was; `None` while `draw` can't mark the screen.
    pub(super) fn canvas(&self) -> Option<Result<Geometry, NoCanvas>> {
        let current = self.current.live()?;
        let choice = current
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.choice.as_ref());
        let pictured = self.request_pictured(current.route, choice);
        (self.screen_marks != ScreenMarks::Off).then(|| Screen::canvas(current.screen(), pictured))
    }

    pub(crate) fn mark_image(&self, run: RunId) -> Option<crate::context::MarkImage> {
        let current = self.current.live().filter(|current| current.id == run)?;
        let Screen::Picture(image, ..) = current.screen()? else {
            return None;
        };
        Some(image.mark_image())
    }

    pub(crate) fn drawing_described(&mut self) {
        self.drawing_held.clear();
    }

    /// Whether a pending delete holds back a step `run` drew.
    pub(super) fn holds_step(&self, run: RunId) -> bool {
        self.drawing_held.iter().any(|(_, frame, _)| {
            matches!(frame, DataToShell::SceneStepCommit { run: source, .. } if *source == run)
        })
    }

    pub(super) fn data_end(&mut self, run: RunId, thread: ThreadId, effects: &mut Vec<Effect>) {
        if let Some((_, _, end)) = self.drawing_held.iter_mut().rfind(|(owner, frame, _)| {
            *owner == thread
                && matches!(frame, DataToShell::SceneStepCommit { run: source, .. } | DataToShell::SceneEnd { run: source, .. } if *source == run)
        }) {
            *end = Some(run);
        } else {
            effects.push(Effect::Data(DataToShell::RunEnd { run }));
        }
    }

    pub(super) fn stop_drawings(
        &mut self,
        run: RunId,
        cuts: kumochi_protocol::message::SceneCuts,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        if self.current_run() == Some(run) {
            let mut current = self.take(run)?;
            speech::revoke(&mut current, crate::voice::reply::Revoker::Shell, effects);
            self.end(
                current,
                crate::store::RunEnd::Interrupted(crate::store::Interruption::Stop),
                None,
                super::Notify::Shell,
                effects,
            );
        }
        self.drawing_input(Input::StopScenes { run, cuts }, effects)
    }

    /// Restores the valid visible v1 scenes and owes durable clears for the omitted scenes.
    pub fn restore_drawings(
        &mut self,
        recovery: Result<crate::store::DrawingRecovery, crate::store::StoreError>,
    ) -> Vec<Effect> {
        let tuning = self.drawing.tuning;
        let Ok(recovery) = recovery else {
            tracing::warn!("stored drawing recovery was unavailable");
            self.drawing = Drawing::unavailable();
            self.drawing.tuning = tuning;
            return Vec::new();
        };
        let (drawing, mut skipped) = Drawing::recover(recovery.scenes);
        self.drawing = drawing;
        self.drawing.tuning = tuning;
        skipped.extend(recovery.skipped);
        skipped.sort_unstable();
        skipped.dedup();
        self.failed_drawings(skipped)
    }

    pub(crate) fn failed_drawings(&mut self, scenes: Vec<SceneId>) -> Vec<Effect> {
        let mut effects = Vec::new();
        for scene in &scenes {
            tracing::warn!(row = scene.0, "skipped while recovering drawing scene");
        }
        self.drawing_clear(scenes.clone(), &mut effects);
        let scenes: Vec<_> = scenes
            .into_iter()
            .filter(|scene| !self.clearing.iter().any(|(owed, _)| owed == scene))
            .collect();
        if !scenes.is_empty() {
            let output = self.drawing.clears_pending(scenes.len());
            self.drawing_output(output, &mut effects);
            self.drawing_output(
                Output {
                    effects: vec![Effect::Store(StoreOp::ClearScenes { scenes })],
                    ..Output::default()
                },
                &mut effects,
            );
        }
        effects
    }

    pub(crate) fn drawing_available(&self) -> bool {
        self.drawing.available()
    }

    pub(crate) fn reaccount_drawings(
        &mut self,
        epoch: u64,
        metrics: Option<TextMetricsV1>,
    ) -> Option<ReaccountJob> {
        debug_assert!(self.settled(), "take the settled visible set");
        self.drawing.reaccount(epoch, metrics)
    }

    pub(crate) fn install_reaccounted(
        &mut self,
        epoch: u64,
        source: &ReaccountJob,
        result: Option<Reaccounted>,
    ) {
        if self.settled() {
            self.drawing.install_reaccounted(epoch, source, result);
        }
    }

    pub(crate) fn use_uncounted_measure(&mut self, metrics: Option<TextMetricsV1>) {
        debug_assert!(self.settled(), "the visible set must already be settled");
        self.drawing.use_uncounted_measure(metrics);
    }

    /// Lays drawing steps out through the runtime's preparation thread, as the shipped brain does.
    #[cfg(test)]
    pub(crate) fn defer_drawing_preparation(&mut self) {
        self.drawing.defer_preparation = true;
    }

    /// A frozen, validated v1 snapshot for the next connection's data FIFO.
    /// # Errors
    /// Rejects a visible set whose earlier writes have not settled.
    pub fn drawing_snapshot(
        &self,
    ) -> Result<crate::drawing::Snapshot, kumochi_protocol::message::SceneDataError> {
        if self.main_clearing()
            || !self.drawing.settled()
            || !self.clearing.is_empty()
            || !self.keeping.is_empty()
        {
            return Err(kumochi_protocol::message::SceneDataError::Descriptor);
        }
        Ok(self.drawing.snapshot())
    }

    pub(super) fn drawing_input(
        &mut self,
        input: Input,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        self.drawing_input_with(input, crate::drawing::RedrawPolicy::Legacy, effects)
    }

    fn drawing_input_with(
        &mut self,
        input: Input,
        policy: crate::drawing::RedrawPolicy,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        match &input {
            Input::Call { thread, run, .. }
            | Input::CheckedCall { thread, run, .. }
            | Input::SmallCall {
                thread,
                build: BuildKey { run, .. },
                ..
            }
            | Input::Rejected { thread, run, .. }
            | Input::Record { thread, run, .. }
            | Input::CallFinished { thread, run, .. } => {
                let current = self.current(*run)?;
                if current.thread != *thread || !current.started() || current.finishing {
                    return Err(Stale);
                }
            }
            Input::StepShown { run, .. }
            | Input::StepReady { run, .. }
            | Input::StepFailed { run, .. }
                if *run < self.session_start =>
            {
                return Err(Stale);
            }
            _ => {}
        }
        let failed = match &input {
            Input::StepFailed { run, scene, .. } => Some((*run, *scene)),
            _ => None,
        };
        let output = self.drawing.handle_with(input, policy)?;
        self.drawing_output(output, effects);
        if let Some((run, scene)) = failed {
            self.step_failed(run, scene, effects);
        }
        Ok(())
    }

    pub(super) fn drawing_output(&mut self, output: Output, effects: &mut Vec<Effect>) {
        self.apply_drawing_output(output, effects);
        self.revoke_pictures();
    }

    fn deleting_scene_owner(&self, message: &DataToShell) -> Option<ThreadId> {
        scene_id(message)
            .and_then(|scene| self.drawing.thread(scene))
            .filter(|thread| self.deleting_thread(*thread))
    }

    fn apply_drawing_output(&mut self, output: Output, effects: &mut Vec<Effect>) {
        self.dismiss_from_key_digest(&output.dismissed);
        for effect in output.effects {
            if let Effect::Data(message) = &effect
                && let Some(thread) = self.deleting_scene_owner(message)
            {
                if self.drawing_held.len() >= MAX_RESULTS {
                    effects.push(Effect::Broken("too many drawing frames await deletion"));
                } else if let Effect::Data(message) = effect {
                    self.drawing_held.push((thread, message, None));
                }
                continue;
            }
            if let Effect::RetireScenes { scenes, successor } = effect {
                let successor = successor.filter(|scene| {
                    !self
                        .drawing
                        .thread(*scene)
                        .is_some_and(|thread| self.deleting_thread(thread))
                });
                self.drawing_revoke(scenes, successor, effects);
                continue;
            }
            if let Effect::DrawingReplyText { key, text, end } = effect {
                self.release_reply_text(key, &text, end, effects);
                continue;
            }
            if let Effect::DrawingWork { key, work } = effect {
                self.release_work(key, work, effects);
                continue;
            }
            if let Effect::Store(StoreOp::ClearScenes { scenes }) = &effect {
                for scene in scenes {
                    if !self.clearing.iter().any(|(owed, _)| owed == scene) {
                        self.clearing.push((*scene, true));
                    }
                }
            }
            if let Effect::Store(StoreOp::Drawing { serial, write }) = &effect {
                self.reserve_step_reply(*serial, write, effects);
            }
            self.forward_drawing_effect(effect, effects);
        }
        for end in output.calls {
            // Codes and schema field paths only: the model's ids stay in its tool result.
            match &end.error {
                Some(crate::drawing::CallError::Step(error)) => {
                    tracing::warn!(code = %error.code, field = %error.path, "draw call refused");
                }
                Some(crate::drawing::CallError::Interrupted) | None => {}
                Some(error) => tracing::warn!(code = %error, "draw call stopped"),
            }
            let key = self
                .current
                .live()
                .filter(|run| run.id == end.run)
                .and_then(|run| run.draw_calls.iter().find(|call| call.call == end.call))
                .map(|call| call.key.clone());
            if let Some(key) = key {
                if matches!(end.error, Some(crate::drawing::CallError::Store)) {
                    self.call_failed(&key, effects)
                        .expect("the associated drawing run is current");
                    continue;
                }
                let result = self
                    .current
                    .live_mut()
                    .and_then(|run| run.draw_calls.iter_mut().find(|call| call.call == end.call))
                    .and_then(|call| call.ended(end));
                if let Some((key, output)) = result {
                    self.drawn(&key, output, effects);
                }
            }
        }
        let holding = self.drawing.holding();
        if holding != self.ready_armed {
            self.ready_armed = holding;
            effects.push(if holding {
                Effect::ArmReadyWait
            } else {
                Effect::CancelReadyWait
            });
        }
    }

    fn forward_drawing_effect(&mut self, mut effect: Effect, effects: &mut Vec<Effect>) {
        let plain_say = self.narration == Some(Narration::Plain);
        if let Effect::Data(DataToShell::SceneStepCommit {
            run,
            scene,
            index,
            step,
            speech,
        }) = &mut effect
            && let Some(staged) = self
                .drawing_reply
                .take_if(|reply| reply.key.run == *run && reply.revision == *index + 1)
            && let Some(segment) = staged.segment
            && let Some(current) = self.current_attempt(staged.key)
            && let Some(reply) = &mut current.reply
        {
            let start = match step.start {
                Start::Speech if !plain_say => SegmentStart::Speech,
                Start::Speech | Start::Now | Start::After { .. } => SegmentStart::Plain,
            };
            let step = StepRef {
                scene: *scene,
                index: *index,
            };
            let mut out = Vec::new();
            *speech = reply.publish_say(segment, step, start, staged.say.as_str(), &mut out);
            effects.push(effect);
            speech::carry(current, out, effects);
            return;
        }
        effects.push(effect);
    }

    fn reserve_step_reply(&mut self, serial: u64, write: &Write, effects: &mut Vec<Effect>) {
        let Write::Step {
            run,
            thread,
            revision,
            step,
            ..
        } = write
        else {
            return;
        };
        if self.deleting_thread(*thread) {
            return;
        }
        let Some(say) = step
            .say
            .as_ref()
            .filter(|say| !say.as_str().trim().is_empty())
        else {
            return;
        };
        let owner = self
            .drawing
            .writing_call(serial)
            .expect("the step owns the writer");
        let Some((key, call)) = self
            .current
            .live()
            .filter(|current| current.id == *run)
            .and_then(|current| current.draw_calls.iter().find(|call| &call.call == owner))
            .and_then(|call| {
                call.build.map(|build| {
                    (
                        build,
                        match call.key.route {
                            dispatch::Route::Model | dispatch::Route::ModelRound(_) => {
                                Some(call.key.call.clone())
                            }
                            dispatch::Route::Mcp(_) => None,
                        },
                    )
                })
            })
        else {
            return;
        };
        let Some(current) = self.current_attempt(key) else {
            return;
        };
        let segment = Self::reserve_say(current, say.as_str(), effects);
        self.drawing_reply = Some(StepReply {
            serial,
            key,
            revision: *revision,
            say: say.clone(),
            call,
            segment,
        });
    }

    pub(super) fn drawing_written(
        &mut self,
        serial: u64,
        reply: Result<Reply, ()>,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let step = matches!(reply, Ok(Reply::Step(_)));
        let output = self.drawing.handle(Input::Written { serial, reply })?;
        if step && let Some(staged) = self.drawing_reply.take_if(|held| held.serial == serial) {
            let live_commit = staged.segment.is_some()
                && output.effects.iter().any(|effect| {
                    matches!(effect, Effect::Data(frame @ DataToShell::SceneStepCommit {
                        run, index, ..
                    }) if *run == staged.key.run && *index + 1 == staged.revision
                        && self.deleting_scene_owner(frame).is_none())
                });
            if let Some(run) = self.current_attempt(staged.key) {
                let paragraph = &mut run.progress.paragraph;
                paragraph.close();
                let say = staged.say.as_str();
                let before = paragraph.before(say);
                let line = format!("{before}{say}");
                paragraph.close();
                // shortcut: a crash before the reply settles loses this line with the unflushed text.
                run.unstored.narrate(&line, staged.call.as_deref());
                let start = run.progress.delivered_bytes;
                Self::carry_reply_text(run, &line, effects);
                let paced = run.reply.as_mut().is_some_and(|reply| {
                    let paced = live_commit && !reply.revoked();
                    reply.unspoken_text(if paced { before.len() } else { line.len() });
                    paced
                });
                if paced {
                    self.drawing_reply = Some(staged);
                } else {
                    speech::unsegmented_hint(run, start, effects);
                }
            }
        }
        self.drawing_output(output, effects);
        drop(self.drawing_reply.take_if(|held| held.serial == serial));
        Ok(())
    }

    pub(super) fn current_attempt(&mut self, key: BuildKey) -> Option<&mut super::Run> {
        self.current(key.run).ok().filter(|run| {
            run.build
                .as_ref()
                .is_some_and(|build| build.key() == key && build.admitted())
        })
    }

    pub(super) fn drawing_closed(&mut self, run: RunId, loss: Loss, effects: &mut Vec<Effect>) {
        if let Ok(output) = self.drawing.handle(Input::RunClosed { run, loss }) {
            self.apply_drawing_output(output, effects);
        }
    }

    fn drawing_revoke(
        &mut self,
        scenes: Vec<SceneId>,
        successor: Option<SceneId>,
        effects: &mut Vec<Effect>,
    ) {
        self.drawing_held.retain_mut(|(_, frame, end)| {
            if scene_id(frame).is_some_and(|scene| scenes.contains(&scene)) {
                let Some(run) = end.take() else {
                    return false;
                };
                *frame = DataToShell::RunEnd { run };
            }
            true
        });
        let mut speech = Vec::new();
        if let Some(reply) = self.current.live_mut().and_then(|run| run.reply.as_mut()) {
            reply.scenes_removed(&scenes, &mut speech);
        }
        effects.push(Effect::RetireScenes { scenes, successor });
        if let Some(run) = self.current.live_mut() {
            speech::carry(run, speech, effects);
        }
        let mut at = 0;
        while at < self.drawing_held.len() {
            if let DataToShell::RunEnd { run } = self.drawing_held[at].1 {
                let (thread, _, _) = self.drawing_held.remove(at);
                self.data_end(run, thread, effects);
            } else {
                at += 1;
            }
        }
    }

    pub(super) fn drawing_deleted(&mut self, thread: ThreadId, effects: &mut Vec<Effect>) {
        self.drawing_held.retain(|(owner, _, end)| {
            if *owner != thread {
                return true;
            }
            if let Some(run) = end {
                effects.push(Effect::Data(DataToShell::RunEnd { run: *run }));
            }
            false
        });
        if let Ok(output) = self.drawing.handle(Input::ThreadDeleted { thread }) {
            self.drawing_output(output, effects);
        }
    }

    pub(super) fn drawing_not_deleted(&mut self, thread: ThreadId, effects: &mut Vec<Effect>) {
        let held = std::mem::take(&mut self.drawing_held);
        for (owner, frame, end) in held {
            if owner == thread {
                effects.push(Effect::Data(frame));
                if let Some(run) = end {
                    effects.push(Effect::Data(DataToShell::RunEnd { run }));
                }
            } else {
                self.drawing_held.push((owner, frame, end));
            }
        }
    }

    pub(super) fn drawing_clear(&mut self, scenes: Vec<SceneId>, effects: &mut Vec<Effect>) {
        if let Ok(output) = self.drawing.handle(Input::Clear { scenes }) {
            self.drawing_output(output, effects);
        }
    }

    /// The user or the shell clears the scenes `cleared` picks, which are still as they were.
    pub(super) fn clears_from_key_digest(&mut self, cleared: impl Fn(SceneId) -> bool) {
        let left = self.drawing.listable(cleared);
        self.dismiss_from_key_digest(&left);
    }

    /// Scenes left the screen from these states: a live run whose first round listed one so goes
    /// on without watching it.
    fn dismiss_from_key_digest(&mut self, left: &[crate::drawing::PrivateScene]) {
        if let Some(carried) = self
            .current
            .live_mut()
            .and_then(|run| run.key_digest.as_mut())
        {
            carried.dismissed(left);
        }
    }

    pub(super) fn drawing_settle(&mut self, effects: &mut Vec<Effect>) {
        let output = self.drawing.clears_pending(self.clearing.len());
        self.drawing_output(output, effects);
        let done = self
            .current
            .live()
            .filter(|run| run.finishing && !run.outstanding() && !self.drawing.pending_for(run.id))
            .map(|run| run.id);
        if let Some(run) = done {
            self.round_end(run, effects)
                .expect("the finishing run is current");
        }
        let runs: Vec<_> = self.ending.iter().map(|run| run.id).collect();
        for run in runs {
            self.settle(run, effects);
        }
    }

    pub(super) fn drawing_retry(&mut self, effects: &mut Vec<Effect>) {
        let retried = self.drawing.retry();
        self.drawing_output(
            Output {
                effects: retried,
                ..Output::default()
            },
            effects,
        );
    }
}

impl super::Run {
    fn small_input(&self, call: crate::engines::CallId, args: Vec<u8>) -> Option<Input> {
        let route = self
            .route
            .filter(|route| route.kind == ConnectionKind::LocalChat)?;
        let build = self.build.as_ref()?;
        let targets = build.drawings.small_targets_on(route.tag);
        Some(Input::SmallCall {
            thread: self.thread,
            build: build.key(),
            call,
            targets: targets.to_vec(),
            args,
        })
    }
}

fn scene_id(message: &kumochi_protocol::message::DataToShell) -> Option<SceneId> {
    use kumochi_protocol::message::DataToShell;
    match message {
        DataToShell::SceneBegin { scene, .. }
        | DataToShell::SceneStepCommit { scene, .. }
        | DataToShell::SceneCutApplied { scene, .. }
        | DataToShell::SceneEnd { scene, .. } => Some(*scene),
        _ => None,
    }
}
