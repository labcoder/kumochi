use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::message::SpokenLanguage;
use tokio::sync::watch;

use super::LoadEvent;
use super::resident::{Owner, Worker};
use crate::platform::Job;
use crate::supervise::Generation;
use crate::voice_gpu::{GpuVoiceError, GpuVoiceHandle, GpuVoiceSupervisor, LoadFailure, Speech};

#[cfg(test)]
mod tests;

/// How long the voice stays loaded after a Speak that ended short of GPU memory, so the rest of its
/// answer can still be spoken [guess].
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

    /// Unloads the voice, with no automatic reload, unless another Speak starts first. That
    /// Speak's own end decides again.
    pub(crate) fn give_way_when_idle(self: &Arc<Self>) {
        let next = self.admission().next;
        let resident = Arc::downgrade(self);
        drop(tokio::spawn(async move {
            tokio::time::sleep(GIVE_WAY_AFTER).await;
            if let Some(resident) = resident.upgrade() {
                resident.give_way(next);
            }
        }));
    }

    /// Unloads the voice if the Speak numbered `next` hasn't started.
    fn give_way(&self, next: u64) {
        let admission = self.admission();
        if admission.next == next {
            self.end(admission, LoadEvent::Failed);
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
