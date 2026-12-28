//! Admitting a round's context. Every round's request is built from the store after every op
//! sent to it before, and a build that rendered a thread with a delete pending or accepted since
//! it began is thrown away, so text read before a delete is never sent after it commits
//! (docs/development/engines.md, "Builds and deletes").

use std::collections::BTreeSet;

use kumochi_protocol::message::{
    ConnectionKind, Effort, ErrorKey, ModelSlug, RunId, ThreadId, UserError,
};

use super::inline::Inline;
use super::{Coordinator, Effect, SendKey, Served, Stale, StoreOp};
use crate::context::{Built, ConnectionTag, Origin, PictureRecipient, Route, RunSnapshot};
use crate::engines::anthropic::live::Motion;
use crate::engines::{CallId, DRAW, RunRequest, ToolName};
use crate::store::Failure;

/// One build attempt of one round of a run. A rebuild gets a new attempt, so a late result of
/// an older one is stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildKey {
    /// The run.
    pub run: RunId,
    /// The model round, from 1.
    pub round: u32,
    /// A serial across every build, never reused.
    pub attempt: u64,
}

/// A build for the page reader, after every op sent to the store before it.
/// Equality compares request data, not its execution-time cancellation capability.
#[derive(Clone, Debug)]
pub struct BuildContext {
    pub(crate) control: crate::recall::control::Control,
    /// The pipeline-assigned identity of the context being built.
    pub key: BuildKey,
    pub(crate) thread: ThreadId,
    pub(crate) origin: Origin,
    /// What the run read when it started. The runtime fills it in for the run's first build from
    /// the settings, and that build reads the thread's model choice into it.
    pub(crate) snapshot: Option<RunSnapshot>,
    /// The run's first build.
    pub(crate) first: bool,
    /// The tag each kind had when the run's turn arrived; the first build takes its choice's.
    pub(crate) arrived: super::Arrived,
    /// The thread's drawings on screen when the build began, headers and objects together.
    pub(crate) drawings: crate::drawing::Digest,
    pub(crate) picture_models: Vec<(Route, Vec<ModelSlug>)>,
    pub(crate) key_results: Vec<(CallId, crate::dispatch::ToolOutput)>,
    /// The run's stored rounds that held a refused compact drawing.
    pub(crate) refused_draws: u32,
    /// How many pictures the run carries, which a local model's context must hold beside the words.
    pub(crate) pictures: usize,
}

impl PartialEq for BuildContext {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.thread == other.thread
            && self.origin == other.origin
            && self.snapshot == other.snapshot
            && self.first == other.first
            && self.arrived == other.arrived
            && self.drawings == other.drawings
            && self.picture_models == other.picture_models
            && self.key_results == other.key_results
            && self.refused_draws == other.refused_draws
            && self.pictures == other.pictures
    }
}
impl Eq for BuildContext {}

/// A finished build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextBuilt {
    pub(crate) key: BuildKey,
    /// What the build ran with; `None` when it never reached the store.
    pub(crate) snapshot: Option<RunSnapshot>,
    pub(crate) result: Result<Built, Unbuilt>,
}

#[cfg(feature = "test-support")]
impl ContextBuilt {
    /// A clean result for `build` that rendered only its own thread, for tests in other crates.
    pub fn own_thread(build: &BuildContext) -> Self {
        Self {
            key: build.key,
            snapshot: None,
            result: Ok(Built {
                left_out: false,
                request: crate::context::ModelRequest {
                    choice: None,
                    instructions: String::new(),
                    input: Vec::new(),
                    tools: Vec::new(),
                },
                sources: vec![build.thread],
            }),
        }
    }
}

/// Why a build made no request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unbuilt {
    /// Over the request's bound. `room` is what the bound leaves for the thread's summary after
    /// the current turn, when the turn fits without it.
    TooLarge {
        /// Bytes left for a summary; `None` when the current turn alone doesn't fit.
        room: Option<usize>,
    },
    /// A local server's context size isn't known yet, so nothing was built to fit it.
    Unsized,
    /// The read failed, or the stored thread couldn't be built.
    Failed,
}

/// The current run's build.
#[derive(Debug)]
pub(super) struct Build {
    pub(super) control: crate::recall::control::CancelOnDrop,
    key: BuildKey,
    /// Threads whose delete was pending when the build began or was accepted since. Kept
    /// through the deletes' answers, so one answered before the result arrives still voids it.
    exposed: BTreeSet<ThreadId>,
    /// A voided build's rebuild waits until these deletes are answered.
    blocked: BTreeSet<ThreadId>,
    /// The request may be sent until a delete or a rebuild invalidates it.
    admitted: bool,
    /// Claude Code observed a provider failure while answering this build.
    pub(super) provider_failed: bool,
    /// The admitted request offered the draw tool, or the dev fixture answers (D13-H2).
    draw: Option<DrawOffer>,
    /// How many pictures the admitted request carries.
    pictures: usize,
    /// The admitted request replays a stored screen draw.
    pub(super) screen_replay: bool,
    pub(super) screen_digests: Vec<PictureRecipient>,
    /// The thread's drawings when the build began, which a protected digest must still match
    /// until its send writes.
    pub(super) drawings: crate::drawing::Digest,
    /// Exact live private scene revisions captured for each eligible recipient at build start.
    private_scenes: Vec<(PictureRecipient, Vec<crate::drawing::PrivateScene>)>,
    /// The dispatcher's tools the admitted request offered.
    offered: Vec<ToolName>,
    /// The admitted request's sources, checked again before each send.
    sources: Vec<ThreadId>,
    /// An inline compaction's progress; `None` for a normal build.
    pub(super) inline: Option<Inline>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawOffer {
    Full,
    Small,
}

impl DrawOffer {
    fn of(tool: &crate::context::ToolSchema) -> Self {
        if crate::context::window::is_small_draw(tool) {
            Self::Small
        } else {
            Self::Full
        }
    }
}

impl Build {
    pub(super) fn new(
        key: BuildKey,
        exposed: BTreeSet<ThreadId>,
        inline: Option<Inline>,
        control: crate::recall::control::Control,
    ) -> Self {
        Self {
            control: crate::recall::control::CancelOnDrop(control),
            key,
            exposed,
            blocked: BTreeSet::new(),
            admitted: false,
            provider_failed: false,
            draw: None,
            pictures: 0,
            screen_replay: false,
            screen_digests: Vec::new(),
            drawings: crate::drawing::Digest::default(),
            private_scenes: Vec::new(),
            offered: Vec::new(),
            sources: Vec::new(),
            inline,
        }
    }

    /// Admits the request that carries `sources`.
    pub(super) fn admit(&mut self, sources: Vec<ThreadId>) {
        self.admitted = true;
        self.sources = sources;
    }

    pub(super) fn admitted(&self) -> bool {
        self.admitted
    }

    pub(super) fn pictures(&self) -> usize {
        self.pictures
    }

    pub(super) fn offers_draw(&self) -> bool {
        self.draw.is_some()
    }

    pub(super) fn offers_small_draw(&self) -> bool {
        self.draw == Some(DrawOffer::Small)
    }

    pub(super) fn offered(&self) -> &[ToolName] {
        &self.offered
    }

    pub(super) fn key(&self) -> BuildKey {
        self.key
    }

    pub(super) fn sources(&self) -> &[ThreadId] {
        &self.sources
    }

    pub(super) fn work_voided(&self, carried: &[ThreadId]) -> bool {
        self.sources
            .iter()
            .chain(carried)
            .any(|source| self.exposed.contains(source))
    }

    pub(super) fn private_scenes_for(
        &self,
        recipient: &PictureRecipient,
    ) -> Option<&[crate::drawing::PrivateScene]> {
        self.private_scenes
            .iter()
            .find(|(owner, _)| owner == recipient)
            .map(|(_, scenes)| scenes.as_slice())
    }

    /// The `sources` a delete reached. Every pending delete is exposed, since exposure starts
    /// from the deletes pending when the build began and adds each one accepted after.
    pub(super) fn voided(&self, sources: &[ThreadId]) -> BTreeSet<ThreadId> {
        sources
            .iter()
            .copied()
            .filter(|source| self.exposed.contains(source))
            .collect()
    }
}

impl Coordinator {
    pub(crate) fn key_motion(
        &self,
        request: &RunRequest,
    ) -> Option<(ConnectionTag, Motion, Option<Effort>)> {
        let (route, motion, effort) = match request.key {
            SendKey::Build(key) => {
                let run = self.current.live()?;
                let build = run.build.as_ref()?;
                if run.id != request.run
                    || run.thread != request.thread
                    || build.key != key
                    || !build.admitted
                {
                    return None;
                }
                let motion = if build.inline.is_some() {
                    Motion::Standalone
                } else if key.round == 1 {
                    Motion::First
                } else {
                    Motion::Continue
                };
                (run.route?, motion, run.effective_effort)
            }
            SendKey::Job(key) => {
                let (route, effort) = self.key_job_route(key, request)?;
                (route, Motion::Standalone, effort)
            }
        };
        (route.kind == ConnectionKind::AnthropicKey && self.refusal(route).is_none())
            .then_some((route.tag, motion, effort))
    }

    /// The tag of the local route the current run's admitted build answers on, while that route
    /// is still ready under it; `None` for anything else, a job included, since a local run starts
    /// none.
    pub(crate) fn local_tag(&self, request: &RunRequest) -> Option<super::LocalArrival> {
        let SendKey::Build(key) = request.key else {
            return None;
        };
        let run = self.current.live()?;
        let build = run.build.as_ref()?;
        let route = run.route?;
        (run.id == request.run
            && run.thread == request.thread
            && build.key == key
            && build.admitted
            && route.kind == ConnectionKind::LocalChat
            && self.refusal(route).is_none())
        .then(|| run.arrived.local())
        .flatten()
    }

    /// Starts a new build attempt of the current run's `round`.
    pub(super) fn build(&mut self, run: RunId, round: u32, effects: &mut Vec<Effect>) {
        self.attempts += 1;
        let key = BuildKey {
            run,
            round,
            attempt: self.attempts,
        };
        let exposed = self.pending_deletes();
        let main = self.main_thread;
        self.revoke_mcp(run, effects);
        let Ok(current) = self.current(run) else {
            return;
        };
        let control = current.control.0.child();
        let (thread, snapshot, arrived) = (
            current.thread,
            current.effective_snapshot(),
            current.arrived.clone(),
        );
        // A local route sends no key results, so a build already bound to one gathers none for
        // the page reader to drop.
        let key_results = if current
            .route
            .is_some_and(|route| route.kind == ConnectionKind::LocalChat)
        {
            Vec::new()
        } else {
            current.tools.key_results.clone()
        };
        let refused_draws = current.refused_draws;
        let pictures = (current.screen()).map_or(0, crate::context::Screen::pictures);
        let (drawings, picture_models) = (self.drawing.digest(thread), self.picture_models());
        let mut build = Build::new(key, exposed, None, control.clone());
        build.screen_digests = drawings
            .recipients()
            .filter(|recipient| self.takes_screen_digest(recipient))
            .cloned()
            .collect();
        build.private_scenes = build
            .screen_digests
            .iter()
            .map(|recipient| {
                (
                    recipient.clone(),
                    self.drawing.private_scenes(thread, recipient),
                )
            })
            .collect();
        build.drawings = drawings.clone();
        self.current(run)
            .expect("the current run did not change")
            .build = Some(build);
        effects.push(Effect::Store(StoreOp::BuildContext(BuildContext {
            control,
            key,
            thread,
            origin: origin(thread, main),
            first: snapshot.is_none(),
            arrived,
            snapshot,
            drawings,
            picture_models,
            key_results,
            refused_draws,
            pictures,
        })));
    }

    /// Whether a build may carry the protected drawing digest for recipient: its picture could go
    /// to it now.
    pub(super) fn takes_screen_digest(&self, recipient: &PictureRecipient) -> bool {
        self.pictured(recipient.route, Some(&recipient.model))
    }

    /// A delete was accepted: the current build may have read its thread.
    pub(super) fn expose(&mut self, thread: ThreadId, effects: &mut Vec<Effect>) {
        self.expose_job(thread);
        let Some(run) = self.current.live_mut() else {
            return;
        };
        let mut retract_mood = run.sent.contains(&thread);
        if let Some(build) = &mut run.build {
            build.exposed.insert(thread);
            let carried = if run.key_granted {
                run.sent.as_slice()
            } else {
                &[]
            };
            if build.work_voided(carried) {
                run.withdraw_work();
                retract_mood = true;
            }
        }
        if retract_mood {
            super::reply_mood::withdraw(run, effects);
        }
    }

    /// A delete was answered: a build waiting on deletes starts again once none it waits on is
    /// pending.
    pub(super) fn unblock(&mut self, effects: &mut Vec<Effect>) {
        let pending = self.pending_deletes();
        let ready = self.current.live().and_then(|run| {
            let build = run.build.as_ref()?;
            let ready = !build.blocked.is_empty() && build.blocked.is_disjoint(&pending);
            ready.then_some(build.key)
        });
        if let Some(key) = ready {
            self.build(key.run, key.round, effects);
        }
    }

    /// A build finished. Only the current attempt counts. A request that rendered a thread
    /// exposed to a delete is dropped and built again, once the delete is answered when it's
    /// still pending; otherwise the engine starts with it.
    pub(super) fn context_built(
        &mut self,
        done: ContextBuilt,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let ContextBuilt {
            key,
            snapshot,
            result,
        } = done;
        let current = self.current(key.run)?;
        if !current.build.as_ref().is_some_and(|build| {
            build.key == key
                && !build.admitted
                && build.blocked.is_empty()
                && build.inline.is_none()
        }) {
            return Err(Stale);
        }
        if let Some(snapshot) = snapshot {
            current.snapshot.get_or_insert(snapshot);
        }
        let made = match result {
            Ok(made) => Ok(made),
            Err(Unbuilt::TooLarge { room: Some(room) }) => Err(room),
            Err(Unbuilt::TooLarge { room: None }) => {
                let local = current.snapshot.as_ref().is_some_and(|snapshot| {
                    let choice = snapshot.choice.as_ref();
                    choice.is_some_and(|choice| choice.connection == ConnectionKind::LocalChat)
                });
                // Only the first round's words never left; a later one ends an answer under way.
                let reason = match key.round {
                    1 => ErrorKey::LocalTooLong,
                    _ => ErrorKey::LocalIncomplete,
                };
                return if local {
                    self.fail_with(key.run, Failure::Engine, reason.into(), effects)
                } else {
                    self.fail(key.run, Failure::Budget, effects)
                };
            }
            Err(Unbuilt::Unsized) => return self.ask_size(key, effects),
            Err(Unbuilt::Failed) => return self.fail(key.run, Failure::Store, effects),
        };
        let choice = current
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.choice.clone());
        let (bound, arrived, pinned) = (
            current.route,
            current.arrived.clone(),
            current.effective_effort,
        );
        let route = match bound.map_or_else(|| self.route_for(&arrived, choice.as_ref()), Ok) {
            Ok(route) => route,
            Err(_) if self.waits_for_claude_code(key.run, choice.as_ref(), effects) => {
                return Ok(());
            }
            Err(reason) => return self.fail_with(key.run, Failure::Engine, reason, effects),
        };
        let refused = self
            .refusal(route)
            .or_else(|| self.withdrawn(self.current.live()?))
            .or_else(|| {
                let run = self.current.live()?;
                (!run.screen.as_ref()?.goes_to(route, choice.as_ref()))
                    .then(|| run.picture_unavailable())
            });
        if let Some(reason) = refused {
            return self.fail_with(key.run, Failure::Engine, reason, effects);
        }
        let effective = if bound.is_some() {
            pinned
        } else {
            match self.resolve_effort(route, choice.as_ref()) {
                Ok(effort) => effort,
                Err(reason) => return self.fail_with(key.run, Failure::Engine, reason, effects),
            }
        };
        let current = self.current(key.run)?;
        current.effective_effort = effective;
        current.route = Some(route);
        current.finding = None;
        if bound.is_none() && route.kind == ConnectionKind::LocalChat {
            current.loading = true;
            self.wait_for_local(key.run, effects);
        }
        // A local task is never summarized.
        if route.kind == ConnectionKind::LocalChat && made.is_err() {
            return self.fail(key.run, Failure::Budget, effects);
        }
        let made = match made {
            Ok(made) => made,
            Err(room) => return self.compact_inline(key, room, effects),
        };
        self.admit_built(key, made, effects)
    }

    /// Asks the local server the run arrived under whether its model runs on this computer and how
    /// large its context is, before anything is built to fit it. The run's deadline allows for a server
    /// busy with another answer.
    fn ask_size(&mut self, key: BuildKey, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        let current = self.current(key.run)?;
        let mut local = current.arrived.local().ok_or(Stale)?;
        local.screen = current
            .screen()
            .is_some_and(crate::context::Screen::is_picture);
        if !self.local_saved(&local) {
            let moved = super::availability::local_moved();
            return self.fail_with(key.run, Failure::Engine, moved, effects);
        }
        self.wait_for_local(key.run, effects);
        effects.push(Effect::SizeLocal { key, local });
        Ok(())
    }

    /// The local server answered [`Effect::SizeLocal`]: the run's request is built to fit, or to
    /// fit what a server that gives no size is taken to have.
    pub(super) fn local_sized(
        &mut self,
        key: BuildKey,
        served: Result<Served, UserError>,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let current = self.current(key.run)?;
        if current.build.as_ref().is_none_or(|build| build.key != key) {
            return Err(Stale);
        }
        match served {
            Ok(served) => {
                if !served.vision
                    && current
                        .screen()
                        .is_some_and(crate::context::Screen::is_picture)
                {
                    let local = current.arrived.local().ok_or(Stale)?;
                    if !self.local_saved(&local) {
                        return self.fail_with(
                            key.run,
                            Failure::Engine,
                            super::availability::local_moved(),
                            effects,
                        );
                    }
                    effects.push(Effect::LocalVisionLost);
                    let current = self.current(key.run)?;
                    if current.attached() {
                        let reason = current.picture_unavailable();
                        return self.fail_with(key.run, Failure::Engine, reason, effects);
                    }
                    current.picture_lost(effects);
                }
                let current = self.current(key.run)?;
                current.arrived.serve(served);
                self.build(key.run, key.round, effects);
                Ok(())
            }
            Err(reason) => self.fail_with(key.run, Failure::Engine, reason, effects),
        }
    }

    fn admit_built(
        &mut self,
        key: BuildKey,
        made: Built,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let pending = self.pending_deletes();
        let main = self.main_thread;
        let draw = made
            .request
            .tools
            .iter()
            .find(|tool| tool.name == DRAW)
            .map(DrawOffer::of)
            .or_else(|| self.trusted_draw().then_some(DrawOffer::Full));
        let current = self.current(key.run)?;
        let thread = current.thread;
        let mut request = made.request;
        if let (Some(choice), Some(effort)) = (&mut request.choice, current.effective_effort) {
            choice.effort = effort;
        }
        let route = current.route;
        let pictured = self.request_pictured(route, request.choice.as_ref());
        let current = self.current(key.run)?;
        let pictured = pictured && current.screen_lost.is_none();
        if !pictured && !self.picture_gone(key.run, effects) {
            return Ok(());
        }
        let current = self.current(key.run)?;
        // shortcut: the line about a screen or one image isn't counted in BOUND, so a request built
        // within its few hundred bytes is refused at send (failing safe); count it if that's ever hit.
        if current.screen.as_ref().is_some_and(|screen| {
            let attached = match screen.origin {
                super::PictureOrigin::Hold(_) => crate::context::Attached::Hold,
                super::PictureOrigin::Typed(_) | super::PictureOrigin::Attached(_) => {
                    crate::context::Attached::Typed
                }
            };
            request
                .add_screen(&screen.screen, pictured, attached)
                .is_err()
        }) {
            let reason = if !pictured && current.exposed() {
                current.picture_stopped()
            } else {
                current.picture_unavailable()
            };
            return self.fail_with(key.run, Failure::Engine, reason, effects);
        }
        let current = self.current(key.run)?;
        // A key run's later round goes on from the request already sent, so it ends rather than
        // send again a source that has gone since, such as a deleted task.
        if key.round > 1
            && current
                .route
                .is_some_and(|route| route.kind == ConnectionKind::AnthropicKey)
            && current
                .sent
                .iter()
                .any(|source| !made.sources.contains(source))
        {
            return self.fail(key.run, Failure::Engine, effects);
        }
        let count =
            (current.screen().filter(|_| pictured)).map_or(0, crate::context::Screen::pictures);
        let build = current.build.as_mut().expect("the build was just matched");
        build.draw = draw;
        build.pictures = count;
        build.screen_replay = request
            .input
            .iter()
            .any(|item| matches!(item, crate::context::InputItem::ScreenDraw(_)));
        build.offered = request
            .tools
            .iter()
            .filter_map(|tool| crate::dispatch::named(tool.name))
            .collect();
        let voided = build.voided(&made.sources);
        if !voided.is_empty() {
            self.rebuild(key, &voided, &pending, effects);
            return Ok(());
        }
        build.admit(made.sources.clone());
        if made.left_out && !current.cancelled_summary {
            effects.push(Effect::Store(StoreOp::NoteOlderLeftOut {
                thread,
                run: key.run,
            }));
        }
        if key.round == 1 {
            current.sent.clear();
        }
        current.sent.extend(made.sources);
        current.compacted = None;
        current.tell_screen_unless_image(effects);
        effects.push(Effect::StartEngine {
            request: RunRequest {
                key: SendKey::Build(key),
                run: key.run,
                thread,
                origin: origin(thread, main),
                request,
            },
        });
        Ok(())
    }

    /// Drops the current build, whose request a delete reached. Its rebuild waits for the
    /// answers of the deletes still pending among them, so its read sees them; with none, it
    /// starts now.
    pub(super) fn rebuild(
        &mut self,
        key: BuildKey,
        voided: &BTreeSet<ThreadId>,
        pending: &BTreeSet<ThreadId>,
        effects: &mut Vec<Effect>,
    ) {
        let Some(current) = self.current.live_mut() else {
            return;
        };
        let Some(build) = current.build.as_mut().filter(|build| build.key() == key) else {
            return;
        };
        current.progress.withdrawn_reply |= current.unstored.delivered_bytes() != 0;
        current.unstored = super::ReplyText::default();
        current.gate.withdrawn();
        build.admitted = false;
        build.control.0.cancel();
        build.blocked = voided & pending;
        let ready = build.blocked.is_empty();
        current.withdraw_work();
        super::reply_mood::withdraw(current, effects);
        while let Some(call) = self.drawing.withdraw_small(key) {
            if let Some(draw) = current.draw_calls.iter().find(|draw| draw.call == call) {
                current.ledger.withdraw_draw(&draw.key);
            }
        }
        self.revoke_mcp(key.run, effects);
        self.close_provider_round(key.run, effects);
        if let Ok(current) = self.current(key.run) {
            current.tools.drop_round();
            current.finishing = false;
        }
        if ready {
            self.build(key.run, key.round, effects);
        }
    }
}

/// A run's origin comes from its thread, never from anything a model produced.
pub(super) fn origin(thread: ThreadId, main: ThreadId) -> Origin {
    if thread == main {
        Origin::Kumo
    } else {
        Origin::Task(thread)
    }
}
