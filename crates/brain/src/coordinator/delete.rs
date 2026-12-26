//! Deleting threads in the core loop. A delete ends the thread's current run and goes to the
//! store; until it's answered, and after a hide or removal until every submit the shell sent
//! before it has been read, a turn naming the thread is refused before it gets a run. The answer
//! retires the thread's runs and scenes, so nothing of them reaches the store or the shell again.

use std::collections::BTreeSet;

use kumochi_protocol::message::{
    CaptureFailure, CaptureFor, ClearChatOutcome, Content, ControlToShell, DataToShell, Deleted,
    EventId, MAX_PENDING_DELETES, RepeatHow, RunId, RunOrigin, SceneId, ScreenRecipient, ThreadId,
    WorkingTask,
};

use super::{Audience, Coordinator, Effect, Ending, Input, MainChatStored, Notify, Stale, StoreOp};
use crate::store::{Failure, Interruption, RunEnd};

/// Deletes in flight before another is refused: those that outlived earlier connections, whose
/// shells may have restarted and forgotten them, and the current shell's.
const MAX_DELETING: usize = 2 * MAX_PENDING_DELETES;

/// A delete sent to the store and not answered yet.
#[derive(Debug)]
pub(super) struct Deleting {
    thread: ThreadId,
    /// How many submits this connection's shell sent before the delete; `None` until a
    /// connection after the one that sent it names it again.
    watermark: Option<u32>,
    /// The newest run the shell was told about in this thread when the delete started: an
    /// answer never fences below it, even after its ending is released.
    named: Option<RunId>,
    /// A lease still carries the thread, so its op isn't sent yet.
    held: bool,
}

/// The clear receipt's identity on its originating connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearMainKey {
    pub(crate) epoch: u64,
    pub(crate) request: u32,
}

/// A Delete everything's identity on the connection that asked, with what it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EraseKey {
    pub(crate) epoch: u64,
    pub(crate) request: u32,
    pub(crate) models: crate::erase::Models,
}

#[derive(Debug)]
pub(super) struct ClearingMain {
    key: ClearMainKey,
    watermark: Option<u32>,
}

impl Coordinator {
    pub(super) fn deleting_thread(&self, thread: ThreadId) -> bool {
        (thread == self.main_thread && self.main_clearing())
            || self.deleting.iter().any(|entry| entry.thread == thread)
    }

    /// A thread being deleted or cleared, or any while an erase is fenced, shows no history.
    pub(super) fn refuses_history(&self, thread: ThreadId) -> bool {
        self.erasing.is_some() || self.deleting_thread(thread)
    }

    pub(crate) fn main_clearing(&self) -> bool {
        self.clearing_main.is_some()
    }

    /// Threads whose delete waits for a lease to settle.
    pub(super) fn held_deletes(&self) -> Vec<ThreadId> {
        self.deleting
            .iter()
            .filter(|entry| entry.held)
            .map(|entry| entry.thread)
            .collect()
    }

    /// Sends each held delete no lease carries any more, once, in the order they were accepted.
    pub(super) fn release_deletes(
        &mut self,
        leased: &BTreeSet<ThreadId>,
        effects: &mut Vec<Effect>,
    ) {
        for entry in &mut self.deleting {
            if entry.held && !leased.contains(&entry.thread) {
                entry.held = false;
                effects.push(Effect::Store(StoreOp::Delete {
                    thread: entry.thread,
                }));
            }
        }
    }

    /// Threads with a delete accepted and not answered yet.
    pub(super) fn pending_deletes(&self) -> BTreeSet<ThreadId> {
        self.deleting
            .iter()
            .map(|entry| entry.thread)
            .chain(self.main_clearing().then_some(self.main_thread))
            .collect()
    }

    /// A task delete or a main chat clear is waiting on the store.
    pub fn deletes_pending(&self) -> bool {
        !self.deleting.is_empty() || self.main_clearing()
    }

    /// A delete on this connection was refused, for capacity or behind a send that failed
    /// closed. Its answer may never reach a shell that's quitting, so the quit counts it as a
    /// delete that didn't happen.
    pub fn refused_delete(&self) -> bool {
        self.refused_delete
    }

    /// A new connection: the old one's counts and fences mean nothing to it.
    pub(super) fn begin_deletes(&mut self) {
        for entry in &mut self.deleting {
            entry.watermark = None;
        }
        if let Some(clear) = &mut self.clearing_main {
            clear.watermark = None;
        }
        self.fenced.clear();
        self.crossed.clear();
        self.turns_read = 0;
        self.refused_delete = false;
    }

    /// A typed turn, counted before it's classified: one naming a thread being deleted, or one
    /// the shell sent before deleting it, a blank one, or one with the wrong replacement
    /// authority is refused before it gets a run. The text comes with who may answer it.
    pub(super) fn typed(
        &mut self,
        turn: u32,
        thread: Option<ThreadId>,
        working: Option<WorkingTask>,
        (text, audience): (Content, Audience),
        effects: &mut Vec<Effect>,
    ) {
        if !self.count(effects) {
            return;
        }
        if self.admits_typed(turn, thread, working) && !text.trim().is_empty() {
            let words = super::Words::Typed(text);
            self.turn(turn, thread, (words, audience), effects);
        } else {
            let refused = ControlToShell::TurnRefused {
                turn,
                thread,
                reason: None,
            };
            effects.push(Effect::Control(refused));
        }
    }

    /// A typed turn that asked for the screen or carried an image, counted, then refused for
    /// `reason`, with `owed`, the answer its capture still owes: none once the worker's held frame
    /// answered it, so the shell's exclusion lease ends once.
    pub(super) fn screen_turn(
        &mut self,
        turn: u32,
        thread: Option<ThreadId>,
        owed: Option<CaptureFailure>,
        reason: Option<kumochi_protocol::message::ErrorKey>,
        effects: &mut Vec<Effect>,
    ) {
        if !self.count(effects) {
            return;
        }
        // Classified only so the delete fences this turn passed retire; it's refused either way.
        self.admits(thread);
        effects.push(Effect::Control(ControlToShell::TurnRefused {
            turn,
            thread,
            reason: reason.map(Into::into),
        }));
        if let Some(reason) = owed {
            effects.push(Effect::Control(ControlToShell::CaptureFailed {
                capture_for: CaptureFor::Turn(turn),
                reason,
            }));
        }
    }

    /// A typed screen turn with its sealed picture, counted and classified as a typed turn is, then
    /// started with the picture frozen to its recipient. One whose thread is being deleted, whose
    /// read is inconsistent, or whose recipient's sign-in isn't the one its read took is refused,
    /// which drops and zeroes the picture.
    pub(super) fn typed_picture(
        &mut self,
        picture: super::TypedPicture,
        effects: &mut Vec<Effect>,
    ) {
        let super::TypedPicture {
            snapshot,
            text,
            screen,
            recipient,
            picked,
            sent_on,
        } = picture;
        let (turn, thread) = (snapshot.key.turn, snapshot.thread);
        if !self.count(effects) {
            return;
        }
        if !self.admits_typed(turn, thread, None)
            || text.trim().is_empty()
            || thread.is_some() != snapshot.generation.is_some()
            || !self.answers_on(&snapshot.arrived, &snapshot.defaults)
        {
            let reason = (picked == super::Picked::File)
                .then(|| kumochi_protocol::message::ErrorKey::ImageUnavailable.into());
            effects.push(Effect::Control(ControlToShell::TurnRefused {
                turn,
                thread,
                reason,
            }));
            return;
        }
        // Words sent with a picture for the model on this computer are its own too.
        let audience =
            if recipient.route.kind == kumochi_protocol::message::ConnectionKind::LocalChat {
                Audience::Local
            } else {
                sent_on.map_or(Audience::Any, Audience::SentOn)
            };
        let screen = super::hold::RunScreen::picked(snapshot.key, picked, screen, recipient);
        let start = super::Start {
            hold: None,
            screen: Some(screen),
            typed: Some((snapshot.arrived, snapshot.generation)),
            choice: snapshot.defaults.choice,
            audience,
        };
        self.start_turn(
            RunOrigin::Typed { turn },
            thread,
            super::Words::Typed(text),
            start,
            effects,
        );
    }

    /// A stored message sent again, admitted as a typed turn is. While another run is live, its
    /// begin is written first and that run stays live until the store accepts the repeat, so a
    /// refused repeat stops nothing. Its words are the store's to read: the store refuses the
    /// turn when `repeats` can't be repeated.
    pub(super) fn repeated(
        &mut self,
        turn: u32,
        thread: ThreadId,
        repeats: (EventId, RepeatHow),
        working: Option<WorkingTask>,
        sent_on: Option<ScreenRecipient>,
        effects: &mut Vec<Effect>,
    ) {
        if !self.count(effects) {
            return;
        }
        if !self.admits_typed(turn, Some(thread), working)
            || self
                .current
                .live()
                .is_some_and(|current| current.thread == thread)
        {
            let refused = ControlToShell::TurnRefused {
                turn,
                thread: Some(thread),
                reason: None,
            };
            effects.push(Effect::Control(refused));
            return;
        }
        if self.current.occupied() {
            self.admit_repeat(turn, thread, repeats, sent_on, effects);
            return;
        }
        let (event, how) = repeats;
        self.start_turn(
            RunOrigin::Typed { turn },
            Some(thread),
            super::Words::Repeat(event, how),
            super::Start {
                audience: sent_on.map_or(Audience::Any, Audience::SentOn),
                ..super::Start::default()
            },
            effects,
        );
    }

    /// Writes a repeat's begin behind the live run's outcome: the run keeps going until the
    /// store accepts the repeat, and its build waits for that run's outcome to be queued.
    fn admit_repeat(
        &mut self,
        turn: u32,
        thread: ThreadId,
        repeats: (EventId, RepeatHow),
        sent_on: Option<ScreenRecipient>,
        effects: &mut Vec<Effect>,
    ) {
        self.last_run = RunId(self.last_run.0 + 1);
        let run = self.last_run;
        let arrived = self.arrived_now();
        let begin = StoreOp::BeginRepeat {
            thread,
            run,
            repeats,
            local_default: crate::config::DefaultIntent::Unknown,
            audience: sent_on.clone().map_or(Audience::Any, Audience::SentOn),
            local: self.local_for(&arrived),
            replaced: None,
        };
        let live = self.current.take_live();
        let stopped = live.as_ref().map(|run| (run.thread, run.id));
        self.current.set(super::owner::Current::Admitting(Box::new(
            super::owner::Admitting {
                live,
                repeat: super::owner::Repeat {
                    turn,
                    thread,
                    run,
                    begin: Some(begin),
                    default: None,
                    sent_on,
                    local: arrived.local(),
                    local_ready: arrived.get(kumochi_protocol::message::ConnectionKind::LocalChat),
                    stored: false,
                    doomed: false,
                    stopped,
                },
            },
        )));
        self.begin_turns(effects);
    }

    /// Classifies a typed turn just counted: its thread, the preview and its replacement
    /// authority admit it.
    fn admits_typed(
        &mut self,
        turn: u32,
        thread: Option<ThreadId>,
        working: Option<WorkingTask>,
    ) -> bool {
        self.admits(thread)
            && !self.preview_busy()
            && self.replacement_for(thread) == working
            && (working.is_none() || turn == self.turns_read)
    }

    /// Counts a turn or an ask on this connection; `false` once the count would overflow.
    pub(super) fn count(&mut self, effects: &mut Vec<Effect>) -> bool {
        let Some(read) = self.turns_read.checked_add(1) else {
            effects.push(Effect::Broken("more turns than a connection counts"));
            return false;
        };
        self.turns_read = read;
        true
    }

    /// Classifies the turn just counted. Fences the turn has passed retire after.
    pub(super) fn admits(&mut self, thread: Option<ThreadId>) -> bool {
        let read = self.turns_read;
        let refused = self.erasing.is_some()
            || self.current.repeat().is_some()
            || self.preview_busy()
            || thread.is_some_and(|thread| {
                self.deleting_thread(thread)
                    || self
                        .fenced
                        .iter()
                        .any(|&(fenced, before)| fenced == thread && read <= before)
            });
        self.fenced.retain(|&(_, before)| before > read);
        !refused
    }

    /// Fences every turn and ask for a Delete everything before the store checks it, as Clear
    /// sets its own fence before its op; false, with nothing fenced, while work still owns the
    /// profile: a run current or ending, a preview, a lease held or failed closed, a delete or
    /// Clear in flight, the background job, or another erase.
    pub(crate) fn fence_erase(&mut self, key: EraseKey) -> bool {
        if self.erasing.is_some()
            || self.current.occupied()
            || self.preview_busy()
            || !self.ending.is_empty()
            || !self.leases.is_empty()
            || self.deletes_pending()
            || self.job.is_some()
        {
            return false;
        }
        self.erasing = Some(key);
        true
    }

    /// The fenced erase, if any.
    pub(crate) fn erasing(&self) -> Option<EraseKey> {
        self.erasing
    }

    /// An erase that wasn't recorded: turns and asks are admitted again.
    pub(crate) fn release_erase(&mut self) {
        self.erasing = None;
    }

    pub(crate) fn clear_main(&mut self, key: ClearMainKey, after_turns: u32) -> Vec<Effect> {
        let thread = self.main_thread;
        if self.main_clearing()
            || self
                .current
                .owned()
                .chain(&self.ending)
                .any(|run| run.thread == thread || (run.key_granted && run.sent.contains(&thread)))
            || self
                .current
                .repeat()
                .is_some_and(|repeat| repeat.thread == thread)
            || self.leased().contains(&thread)
        {
            return vec![main_chat_answer(key, thread, ClearChatOutcome::Busy)];
        }
        self.clearing_main = Some(ClearingMain {
            key,
            watermark: Some(after_turns),
        });
        let mut effects = Vec::new();
        if let Some(job) = self.job.as_ref().filter(|job| job.key.thread == thread) {
            self.cancel_job_if(job.key, &mut effects);
        }
        self.expose(thread, &mut effects);
        self.fence_mcp(&mut effects);
        self.drawing_sources_changed(&mut effects);
        effects.push(Effect::RetirePreviews {
            thread: Some(thread),
        });
        effects.push(Effect::Store(StoreOp::ClearMain { key, thread }));
        effects
    }

    pub(super) fn main_chat_stored(
        &mut self,
        key: ClearMainKey,
        outcome: MainChatStored,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let clear = self
            .clearing_main
            .take_if(|clear| clear.key == key)
            .ok_or(Stale)?;
        let thread = self.main_thread;
        let answer = match outcome {
            MainChatStored::Committed { last_run } => {
                self.drawing_deleted(thread, effects);
                let removed = self.remove_thread_scenes(thread);
                Self::revoke_thread_scenes(removed, effects);
                if let Some(before) = clear.watermark {
                    self.fence_turns(thread, before, effects);
                    effects.push(Effect::RevokeMainReads { thread });
                } else {
                    effects.push(Effect::Data(DataToShell::EventsChanged { thread }));
                }
                ClearChatOutcome::CleanupPending { last_run }
            }
            MainChatStored::Busy => {
                self.drawing_not_deleted(thread, effects);
                ClearChatOutcome::Busy
            }
            MainChatStored::Failed => {
                self.drawing_not_deleted(thread, effects);
                ClearChatOutcome::Failed
            }
        };
        if clear.watermark.is_some() {
            effects.push(main_chat_answer(key, thread, answer));
        }
        self.unblock(effects);
        Ok(())
    }

    /// A delete or its answer.
    pub(super) fn deletion(
        &mut self,
        input: &Input,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        match *input {
            // The main thread is never deleted: nothing is interrupted, fenced or sent to the store.
            Input::Delete { thread, .. } if thread == self.main_thread => {
                let refused = ControlToShell::ThreadDeleted {
                    thread,
                    outcome: Deleted::NotHidden,
                    last_run: None,
                };
                effects.push(Effect::Control(refused));
                Ok(())
            }
            Input::Delete {
                thread,
                after_turns,
                resend,
            } => {
                let crossed = self.crossed.iter().position(|&crossed| crossed == thread);
                if let Some(at) = crossed {
                    self.crossed.swap_remove(at);
                }
                // This connection already carries the answer a crossed resend asks for.
                if !(crossed.is_some() && resend) {
                    self.delete(thread, after_turns, effects);
                }
                Ok(())
            }
            Input::Deleted {
                thread,
                outcome,
                last_run,
            } => self.deleted(thread, outcome, last_run, effects),
            _ => Err(Stale),
        }
    }

    /// The shell asked to delete `thread`. A delete already in flight answers for this one too.
    fn delete(&mut self, thread: ThreadId, after_turns: u32, effects: &mut Vec<Effect>) {
        if let Some(entry) = self
            .deleting
            .iter_mut()
            .find(|entry| entry.thread == thread)
        {
            entry.watermark = Some(after_turns);
            return;
        }
        if self.deleting.len() >= MAX_DELETING || self.fenced_for_good().contains(&thread) {
            let refused = ControlToShell::ThreadDeleted {
                thread,
                outcome: Deleted::NotHidden,
                last_run: None,
            };
            effects.push(Effect::Control(refused));
            self.refused_delete = true;
            return;
        }
        self.expose(thread, effects);
        if self
            .current
            .live()
            .is_some_and(|current| current.thread == thread)
            && let Some(current) = self.detach()
        {
            let deleted = RunEnd::Interrupted(Interruption::Deleted);
            self.end(current, deleted, None, Notify::Shell, effects);
        }
        // A repeat whose thread is deleted is answered once, and never built.
        if self
            .current
            .repeat()
            .is_some_and(|repeat| repeat.thread == thread)
        {
            if self
                .current
                .repeat()
                .is_some_and(|repeat| repeat.begin.is_some())
            {
                if let Some((live, repeat)) = self.current.take_repeat() {
                    if let Some(live) = live {
                        self.current.set(super::owner::Current::Live(live));
                    }
                    let refused = ControlToShell::TurnRefused {
                        turn: repeat.turn,
                        thread: Some(repeat.thread),
                        reason: None,
                    };
                    effects.push(Effect::Control(refused));
                }
            } else if let Some(repeat) = self.current.repeat_mut() {
                repeat.doomed = true;
            }
        }
        let named = self
            .current
            .live()
            .filter(|current| current.key_granted && current.sent.contains(&thread))
            .map(|current| current.id);
        if let Some(named) = named {
            self.fail(named, Failure::Engine, effects)
                .expect("the run is current");
        }
        let held = self.leased().contains(&thread);
        self.deleting.push(Deleting {
            thread,
            watermark: Some(after_turns),
            named: self.newest_named(thread),
            held,
        });
        self.fence_mcp(effects);
        if !held {
            effects.push(Effect::Store(StoreOp::Delete { thread }));
        }
    }

    /// The store answered a delete. Once the thread is hidden its runs and scenes retire: their
    /// later replies are stale, and the shell hears which scenes left.
    pub(super) fn deleted(
        &mut self,
        thread: ThreadId,
        outcome: Deleted,
        stored: Option<RunId>,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let at = self
            .deleting
            .iter()
            .position(|entry| entry.thread == thread)
            .ok_or(Stale)?;
        let Deleting {
            watermark, named, ..
        } = self.deleting.remove(at);
        if watermark.is_none() {
            self.crossed.push(thread);
        }
        self.unblock(effects);
        if outcome == Deleted::NotHidden {
            let answer = ControlToShell::ThreadDeleted {
                thread,
                outcome,
                last_run: None,
            };
            effects.push(Effect::Control(answer));
            self.drawing_not_deleted(thread, effects);
            return Ok(());
        }
        self.drawing_deleted(thread, effects);
        // Before the runs retire: a turn still held behind an older outcome has no row yet.
        let named = self.newest_named(thread).max(named);
        if let Some(before) = watermark {
            self.fence_turns(thread, before, effects);
        }
        debug_assert!(
            self.current.owned().all(|run| run.thread != thread),
            "a turn naming a thread being deleted is refused"
        );
        // The shell fences every run through `last_run`, whatever its thread: a fence above a
        // still-live run, or above one whose ending the shell hasn't settled, would drop its
        // text and its Stop. The store can name a run the shell never heard of (a repeat's
        // begin), so the fence stops below the oldest run still owned or ending elsewhere.
        let floor = self
            .current
            .live()
            .map(|run| run.id)
            .into_iter()
            .chain(
                self.ending
                    .iter()
                    .filter(|run| run.thread != thread)
                    .map(|run| run.id),
            )
            .min();
        let mut last_run = stored.max(named);
        if let Some(stored) = stored
            && Some(stored) > named
            && let Some(floor) = floor
            && stored >= floor
        {
            let below = RunId(floor.0.saturating_sub(1));
            last_run = Some(named.map_or(below, |named| named.max(below)));
        }
        let removed = self.remove_thread_scenes(thread);
        effects.push(Effect::Control(ControlToShell::ThreadDeleted {
            thread,
            outcome,
            last_run,
        }));
        // Kumo's chat now says a task was deleted.
        effects.push(Effect::Data(DataToShell::EventsChanged {
            thread: self.main_thread,
        }));
        Self::revoke_thread_scenes(removed, effects);
        self.ending.retain(|run| {
            if run.thread != thread {
                return true;
            }
            if run.ending.as_ref().is_some_and(Ending::data_end_unissued) {
                effects.push(Effect::Data(DataToShell::RunEnd { run: run.id }));
            }
            false
        });
        Ok(())
    }

    /// The newest run the shell was told about in `thread`: a run that was never named, like a
    /// repeat's store-only settlement, doesn't count.
    fn newest_named(&self, thread: ThreadId) -> Option<RunId> {
        self.current
            .owned()
            .chain(&self.ending)
            .filter(|run| {
                run.thread == thread && run.ending.as_ref().is_none_or(|ending| !ending.unnamed)
            })
            .map(|run| run.id)
            .max()
    }

    fn fence_turns(&mut self, thread: ThreadId, before: u32, effects: &mut Vec<Effect>) {
        if self.turns_read >= before {
            return;
        }
        if let Some((_, previous)) = self.fenced.iter_mut().find(|(id, _)| *id == thread) {
            *previous = (*previous).max(before);
        } else if thread != self.main_thread
            && self
                .fenced
                .iter()
                .filter(|(id, _)| *id != self.main_thread)
                .count()
                >= MAX_PENDING_DELETES
        {
            effects.push(Effect::Broken("more deletes fenced than the shell holds"));
        } else {
            self.fenced.push((thread, before));
        }
    }

    fn remove_thread_scenes(&mut self, thread: ThreadId) -> Vec<SceneId> {
        let mut removed = Vec::new();
        self.scenes.retain(|state| {
            if state.thread == thread {
                removed.push(state.scene);
                return false;
            }
            true
        });
        removed
    }

    fn revoke_thread_scenes(removed: Vec<SceneId>, effects: &mut Vec<Effect>) {
        if !removed.is_empty() {
            effects.push(Effect::RevokeScenes {
                scenes: removed.clone(),
            });
            effects.push(Effect::Data(DataToShell::ScenesRemoved { scenes: removed }));
        }
    }
}

fn main_chat_answer(key: ClearMainKey, thread: ThreadId, outcome: ClearChatOutcome) -> Effect {
    Effect::Control(ControlToShell::MainChatCleared {
        request: key.request,
        thread,
        outcome,
    })
}
