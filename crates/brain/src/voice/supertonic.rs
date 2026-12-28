//! Supertonic 3, the CPU voice for the languages Phonon doesn't speak, in a speech worker of its
//! own beside speech input's.

use std::path::PathBuf;
use std::sync::Arc;

use kumochi_protocol::message::SpokenLanguage;
use tokio::sync::watch;

use super::LoadEvent;
use super::resident::{Owner, Worker};
use crate::platform::Job;
use crate::speech::{NativeError, SpeechError, SpeechHandle, SpeechSupervisor};
use crate::supervise::{Ending, Generation, SpawnFailure};

#[cfg(test)]
pub(crate) mod tests;

/// The rate `tts.json`, whose hash is pinned, sets for every Speak.
const RATE: u32 = 44_100;

pub(crate) type Supertonic = Owner<SpeechWorker>;
pub(crate) type Resident = super::resident::Resident<SpeechWorker>;

/// A speech worker, with the folder its native libraries are staged from.
pub(crate) struct SpeechWorker {
    speech: SpeechHandle,
    natives: PathBuf,
}

impl Worker for SpeechWorker {
    const NAME: &'static str = "supertonic";

    fn start(exe: PathBuf, jobs: Arc<Job>, limit: Arc<Job>) -> Result<Self, SpawnFailure> {
        let natives = exe.parent().map_or_else(PathBuf::new, PathBuf::from);
        Ok(Self {
            speech: SpeechSupervisor::start_owned(exe, jobs, limit)?,
            natives,
        })
    }

    async fn load(&self, dir: PathBuf) -> Result<(u32, Generation), LoadEvent> {
        self.speech
            .load_voice(self.natives.clone(), dir)
            .await
            .map(|loaded| (RATE, loaded))
            .map_err(|error| {
                tracing::warn!(?error, "Supertonic load refused");
                match error {
                    SpeechError::Native(NativeError::ModelPath) => LoadEvent::ModelPath,
                    SpeechError::Native(NativeError::Pin) => LoadEvent::Corrupt,
                    _ => LoadEvent::Failed,
                }
            })
    }

    fn ended(&self) -> watch::Receiver<Option<Generation>> {
        self.speech.ended()
    }

    fn ending(&self) -> Ending {
        self.speech.ending()
    }
}

impl Resident {
    /// Speaks `text` whole. A retired voice is sent nothing. An answer that isn't about the text
    /// itself retires the voice.
    pub(crate) async fn speak(
        &self,
        text: String,
        language: SpokenLanguage,
    ) -> Result<Vec<i16>, SpeechError> {
        let spoken = {
            let admission = self.admission();
            if !self.takes_speaks(&admission) {
                return Err(SpeechError::WorkerLost);
            }
            self.voice.speech.speak(text, language)
        };
        match spoken.await {
            Ok((rate, pcm)) if rate == self.rate => Ok(pcm),
            Ok(_) => Err(NativeError::Synthesis.into()),
            Err(error) => {
                if !matches!(error, SpeechError::Native(_)) {
                    self.lost();
                }
                Err(error)
            }
        }
    }
}
