//! A thread's model choice, read and written by id. Kumo's main chat takes the same read and write
//! as a task. Answers go only to the pair that asked: each request is stamped with the session at
//! ingress, and an answer for an earlier session is dropped. Reads keep at most
//! [`MAX_PENDING_MODEL_READS`] slots from admission until the reader answers, cancelled ones
//! included, so a shell that reconnects or floods can't grow the reader's queue.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kumochi_protocol::message::{
    ChoiceRead, ConnectionKind, ControlToShell, DataToShell, MAX_PENDING_MODEL_READS, ModelChoice,
    ModelSlug, RunId, ThreadId,
};
use tokio::time::Instant;

use super::{Availability, Coordinator, Effect, StoreOp};
use crate::recall::control::{Control, READ_TIME};

/// One read on the page reader, ordered after every write accepted before it.
#[derive(Clone, Debug)]
pub struct ModelRead {
    pub(crate) session: u64,
    pub(crate) request: u32,
    pub(crate) thread: ThreadId,
    /// Ends at the deadline set at admission, or when the pair that asked is gone.
    pub(crate) control: Control,
}

impl PartialEq for ModelRead {
    fn eq(&self, other: &Self) -> bool {
        (self.session, self.request, self.thread) == (other.session, other.request, other.thread)
    }
}

#[derive(Debug)]
struct Slot {
    session: u64,
    request: u32,
    thread: ThreadId,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    /// Handed to the reader; a parked read waits for its new thread's row to be queued.
    sent: bool,
    /// Already answered `Failed` at its deadline; the reader's late answer is dropped.
    expired: bool,
}

/// The pair's session and its admitted reads.
#[derive(Debug, Default)]
pub(super) struct ModelChoices {
    session: u64,
    slots: Vec<Slot>,
    /// Choices for threads whose turn still waits for the store, oldest first, each with the newest
    /// run when it was asked for: a turn is stored under the choice it was sent under, so a later
    /// choice is written after it, and a turn after that choice is stored under it.
    behind_turns: Vec<(RunId, StoreOp)>,
    /// The deadline the runtime's timer is set to, cleared when it fires.
    armed: Option<Instant>,
}

impl Coordinator {
    /// The pair that owns a thread operation or saved task attention watch.
    pub(crate) fn model_session(&self) -> u64 {
        self.model_choices.session
    }

    /// A pair starts or is lost: its reads are cancelled and none of its answers go out again.
    pub(super) fn begin_model_session(&mut self) {
        self.task_app = None;
        let choices = &mut self.model_choices;
        choices.session = choices
            .session
            .checked_add(1)
            .expect("pair sessions never wrap");
        choices.slots.retain(|slot| {
            slot.cancel.store(true, Ordering::SeqCst);
            slot.sent
        });
    }

    /// Whether the server on this computer is ready and serves `model`.
    pub(crate) fn local_serves(&self, model: &ModelSlug) -> bool {
        matches!(self.availability_of(ConnectionKind::LocalChat), Availability::Ready(ready)
            if ready.models.iter().any(|offered| offered.slug == *model))
    }

    pub(super) fn set_model(
        &mut self,
        request: u32,
        thread: ThreadId,
        choice: Option<ModelChoice>,
        effects: &mut Vec<Effect>,
    ) {
        // A local choice is saved only while its server is ready and serves it.
        if choice.as_ref().is_some_and(|choice| {
            choice.connection == ConnectionKind::LocalChat && !self.local_serves(&choice.model)
        }) {
            effects.push(Effect::Control(ControlToShell::ThreadModelSet {
                request,
                thread,
                result: ChoiceRead::Failed,
            }));
            return;
        }
        let set = StoreOp::SetModel {
            session: self.model_choices.session,
            request,
            thread,
            choice,
        };
        if self.turn_waits(thread, self.last_run) {
            self.model_choices.behind_turns.push((self.last_run, set));
        } else {
            effects.push(Effect::Store(set));
        }
    }

    /// Whether a change of `thread`'s model still waits for an earlier turn.
    pub(super) fn model_waits(&self, thread: ThreadId) -> bool {
        (self.model_choices.behind_turns.iter())
            .any(|(_, set)| matches!(set, StoreOp::SetModel { thread: of, .. } if *of == thread))
    }

    /// Writes the choices whose thread's turn went to the store.
    pub(super) fn release_model_sets(&mut self, effects: &mut Vec<Effect>) {
        for (newest, set) in std::mem::take(&mut self.model_choices.behind_turns) {
            if matches!(&set, StoreOp::SetModel { thread, .. } if self.turn_waits(*thread, newest))
            {
                self.model_choices.behind_turns.push((newest, set));
            } else {
                effects.push(Effect::Store(set));
            }
        }
    }

    pub(super) fn model_set(
        &self,
        session: u64,
        request: u32,
        thread: ThreadId,
        result: ChoiceRead,
        effects: &mut Vec<Effect>,
    ) {
        // The note is stored whichever pair asked, so any open view reads it.
        if matches!(result, ChoiceRead::Found { .. }) {
            effects.push(Effect::Data(DataToShell::EventsChanged { thread }));
        }
        if session == self.model_choices.session {
            effects.push(Effect::Control(ControlToShell::ThreadModelSet {
                request,
                thread,
                result,
            }));
        }
    }

    /// Admits a read, or refuses it at once when every slot is held. A repeat of a request still
    /// held is ignored, so that request is answered once.
    pub(super) fn read_model(&mut self, request: u32, thread: ThreadId, effects: &mut Vec<Effect>) {
        let session = self.model_choices.session;
        let slots = &mut self.model_choices.slots;
        if slots
            .iter()
            .any(|slot| slot.session == session && slot.request == request)
        {
            // The first read with this number answers it, once.
            return;
        }
        if slots.len() >= MAX_PENDING_MODEL_READS {
            effects.push(Effect::Control(ControlToShell::ThreadModelRead {
                request,
                thread,
                result: ChoiceRead::Failed,
            }));
            return;
        }
        slots.push(Slot {
            session,
            request,
            thread,
            deadline: Instant::now() + READ_TIME,
            cancel: Arc::new(AtomicBool::new(false)),
            sent: false,
            expired: false,
        });
    }

    /// Writes the choices no turn holds back, fails reads past their deadline, then hands the
    /// reader every parked read whose thread has no new row or choice waiting to be queued, so the
    /// read is stamped after that write;
    /// arms the earliest deadline still owed an answer, parked or handed out.
    pub(super) fn release_model_reads(&mut self, effects: &mut Vec<Effect>) {
        self.release_model_sets(effects);
        if self.model_choices.slots.is_empty() {
            return;
        }
        self.expire_model_reads(effects);
        if self.model_choices.slots.iter().any(|slot| !slot.sent) {
            let unborn: Vec<ThreadId> =
                self.ending
                    .iter()
                    .chain(self.current.owned())
                    .filter_map(|run| match &run.begin {
                        Some(StoreOp::BeginTurn {
                            thread,
                            title: Some(_),
                            ..
                        }) => Some(*thread),
                        _ => None,
                    })
                    .chain(self.model_choices.behind_turns.iter().filter_map(
                        |(_, set)| match set {
                            StoreOp::SetModel { thread, .. } => Some(*thread),
                            _ => None,
                        },
                    ))
                    .collect();
            for slot in self
                .model_choices
                .slots
                .iter_mut()
                .filter(|slot| !slot.sent && !unborn.contains(&slot.thread))
            {
                slot.sent = true;
                effects.push(Effect::Store(StoreOp::ReadModel(ModelRead {
                    session: slot.session,
                    request: slot.request,
                    thread: slot.thread,
                    control: Control::new(slot.deadline.into_std())
                        .owned_by(Arc::clone(&slot.cancel)),
                })));
            }
        }
        let choices = &mut self.model_choices;
        let next = choices
            .slots
            .iter()
            .filter(|slot| slot.session == choices.session && !slot.expired)
            .map(|slot| slot.deadline)
            .min();
        if let Some(at) = next
            && choices.armed.is_none_or(|armed| at < armed)
        {
            choices.armed = Some(at);
            effects.push(Effect::ArmModelReads { at });
        }
    }

    /// The timer fired; the expiry itself runs with every input's release.
    pub(super) fn model_reads_due(&mut self) {
        self.model_choices.armed = None;
    }

    /// Answers `Failed` once for each read past its deadline, before any parked read is handed
    /// out, so a store acknowledgement taken ahead of the timer can't send an expired read. A
    /// parked one frees its slot; one the reader holds is cancelled and keeps its slot until the
    /// reader lets it go.
    fn expire_model_reads(&mut self, effects: &mut Vec<Effect>) {
        let now = Instant::now();
        let choices = &mut self.model_choices;
        choices.slots.retain_mut(|slot| {
            if slot.expired || slot.deadline > now {
                return true;
            }
            slot.expired = true;
            if slot.session == choices.session {
                effects.push(Effect::Control(ControlToShell::ThreadModelRead {
                    request: slot.request,
                    thread: slot.thread,
                    result: ChoiceRead::Failed,
                }));
            }
            slot.sent
        });
    }

    /// The reader answered: the slot is free again, and the answer goes out only to its pair.
    pub(super) fn model_read(
        &mut self,
        read: &ModelRead,
        result: ChoiceRead,
        effects: &mut Vec<Effect>,
    ) {
        let choices = &mut self.model_choices;
        let Some(at) = choices.slots.iter().position(|slot| {
            slot.sent && slot.session == read.session && slot.request == read.request
        }) else {
            return;
        };
        let slot = choices.slots.swap_remove(at);
        if slot.expired || slot.session != choices.session {
            return;
        }
        // Finished in time but taken after the deadline: still the one Failed it was promised.
        let result = if slot.deadline > Instant::now() {
            result
        } else {
            ChoiceRead::Failed
        };
        effects.push(Effect::Control(ControlToShell::ThreadModelRead {
            request: read.request,
            thread: read.thread,
            result,
        }));
    }
}
