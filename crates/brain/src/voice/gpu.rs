use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::local_tier::Memory;
use kumochi_protocol::message::SpokenLanguage;
use tokio::sync::watch;

use super::LoadEvent;
pub(crate) use super::resident::Card;
use super::resident::{Owner, Worker};
use crate::platform::Job;
use crate::supervise::{Ending, Generation, SpawnFailure};
use crate::voice_gpu::{
    GpuVoiceError, GpuVoiceHandle, GpuVoiceSupervisor, LoadFailure, Speech, Spoken, memory,
};

#[cfg(test)]
pub(crate) mod tests;

/// How long the voice stays quiet after a Speak before it may give way to a full card, so the rest of
/// its answer can still be spoken [guess].
// shortcut: a longer pause inside an answer ends its speech; have the coordinator report a reply's
// end if that happens in practice.
const GIVE_WAY_AFTER: Duration = Duration::from_secs(10);

pub(crate) type Gpu = Owner<GpuVoiceHandle>;
pub(crate) type Resident = super::resident::Resident<GpuVoiceHandle>;

/// Whether a computer with `memory` has a card big enough for the voice.
pub(crate) fn fits(memory: Memory) -> bool {
    matches!(memory, Memory::Graphics(bytes) if memory::admits(bytes))
}

impl Worker for GpuVoiceHandle {
    const NAME: &'static str = "gpu";

    fn start(exe: PathBuf, jobs: Arc<Job>, limit: Arc<Job>) -> Result<Self, SpawnFailure> {
        GpuVoiceSupervisor::start_owned(exe, jobs, limit)
    }

    async fn load(&self, dir: PathBuf) -> Result<(u32, Generation), LoadEvent> {
        self.load_tracked(dir)
            .await
            .map(|(model, loaded)| (model.rate, loaded))
            .map_err(|error| {
                tracing::warn!(?error, "GPU voice load refused");
                refused(error)
            })
    }

    fn ended(&self) -> watch::Receiver<Option<Generation>> {
        self.ended()
    }

    fn ending(&self) -> Ending {
        self.ending()
    }
}

impl Resident {
    pub(super) fn missed_opening(&self) {
        let mut admission = self.admission();
        if std::mem::replace(&mut admission.missed_opening, true) {
            self.end(admission, LoadEvent::Lost);
        }
    }

    pub(crate) fn speak(
        self: &Arc<Self>,
        language: SpokenLanguage,
        text: String,
    ) -> Result<Speaking<'_>, GpuVoiceError> {
        let mut admission = self.admission();
        if !self.takes_speaks(&admission) {
            return Err(GpuVoiceError::WorkerLost);
        }
        let seq = admission.next;
        admission.next += 1;
        let speech = self.voice.speak_prepared(seq, language, text)?;
        Ok(Speaking {
            voice: self,
            speech,
            behind_cancel: admission.pending_cancels != 0,
        })
    }

    /// Whether the voice still speaks and the Speak numbered `next` hasn't started.
    fn quiet(&self, next: u64) -> bool {
        let admission = self.admission();
        self.takes_speaks(&admission) && admission.next == next
    }

    /// Unloads the voice as `event` if the Speak numbered `next` hasn't started.
    fn give_way(&self, next: u64, event: LoadEvent) {
        let admission = self.admission();
        if admission.next == next {
            self.end(admission, event);
        }
    }
}

/// A Speak under way. However it ends, a Stop included, the voice then unloads if the card is short
/// of memory once it has been quiet, unless another Speak starts first and decides again. If the card
/// can't be read, what a Speak that ran to its end said of the worker's own budget decides.
pub(crate) struct Speaking<'a> {
    voice: &'a Arc<Resident>,
    speech: Speech,
    pub(super) behind_cancel: bool,
}

impl Speaking<'_> {
    pub(crate) async fn next(&mut self) -> Option<Result<Spoken, GpuVoiceError>> {
        self.speech.next().await
    }
}

impl Drop for Speaking<'_> {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (at_budget, cancel) = (self.speech.low_memory(), self.speech.settle());
        let next = {
            let mut admission = self.voice.admission();
            admission.pending_cancels += usize::from(cancel.is_some());
            admission.next
        };
        let card = self.voice.card.clone();
        let voice = Arc::downgrade(self.voice);
        drop(runtime.spawn(async move {
            if let Some(cancel) = cancel {
                cancel.await;
                let Some(voice) = voice.upgrade() else {
                    return;
                };
                voice.admission().pending_cancels -= 1;
            }
            tokio::time::sleep(GIVE_WAY_AFTER).await;
            if !voice.upgrade().is_some_and(|voice| voice.quiet(next)) {
                return;
            }
            let free = match &card {
                Some(card) => card.free().await,
                None => None,
            };
            let event = match free {
                Some(free) if memory::short(free) => LoadEvent::NoRoom,
                None if at_budget => LoadEvent::Failed,
                _ => return,
            };
            if let Some(voice) = voice.upgrade() {
                voice.give_way(next, event);
            }
        }));
    }
}

fn refused(error: GpuVoiceError) -> LoadEvent {
    if matches!(
        error,
        GpuVoiceError::Grant | GpuVoiceError::Load(LoadFailure::WeightPath)
    ) {
        LoadEvent::ModelPath
    } else {
        LoadEvent::Failed
    }
}
