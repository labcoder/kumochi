use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::message::SpokenLanguage;
use tokio::sync::watch;

use super::LoadEvent;
use super::resident::{Owner, Worker, free};
use crate::platform::Job;
use crate::supervise::Generation;
use crate::voice_gpu::{
    GpuVoiceError, GpuVoiceHandle, GpuVoiceSupervisor, LoadFailure, Speech, memory,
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

impl Worker for GpuVoiceHandle {
    const NAME: &'static str = "gpu";

    fn start(exe: PathBuf, jobs: Arc<Job>, limit: Arc<Job>) -> io::Result<Self> {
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
}

impl Resident {
    pub(crate) fn speak(
        &self,
        language: SpokenLanguage,
        text: String,
    ) -> Result<Speech, GpuVoiceError> {
        let mut admission = self.admission();
        if !self.takes_speaks(&admission) {
            return Err(GpuVoiceError::WorkerLost);
        }
        let seq = admission.next;
        admission.next += 1;
        self.voice.speak_prepared(seq, language, text)
    }

    /// Unloads the voice if the card is short of memory once it has been quiet, unless another Speak
    /// starts first. That Speak's own end decides again. If the card can't be read, what `ended` says
    /// of the worker's own budget decides.
    pub(crate) fn give_way_when_idle(self: &Arc<Self>, ended: &Speech) {
        let at_budget = ended.low_memory();
        if self.card.is_none() && !at_budget {
            return;
        }
        let (next, card) = (self.admission().next, self.card);
        let resident = Arc::downgrade(self);
        drop(tokio::spawn(async move {
            tokio::time::sleep(GIVE_WAY_AFTER).await;
            if !resident.upgrade().is_some_and(|voice| voice.quiet(next)) {
                return;
            }
            let event = match free(card).await {
                Some(free) if memory::short(free) => LoadEvent::NoRoom,
                None if at_budget => LoadEvent::Failed,
                _ => return,
            };
            if let Some(resident) = resident.upgrade() {
                resident.give_way(next, event);
            }
        }));
    }

    fn quiet(&self, next: u64) -> bool {
        self.admission().next == next
    }

    /// Unloads the voice as `event` if the Speak numbered `next` hasn't started.
    fn give_way(&self, next: u64, event: LoadEvent) {
        let admission = self.admission();
        if admission.next == next {
            self.end(admission, event);
        }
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
