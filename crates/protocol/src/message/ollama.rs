//! Settings may request one specific local model, never a URL or an arbitrary registry name.

use serde::{Deserialize, Serialize};

use super::LocalModelList;
use crate::local_tier::LocalTier;

/// The downloadable tiers, in catalog order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OllamaModel {
    /// LFM3-VL 2B.
    Light,
    /// Gemma 4 12B.
    Balanced,
}

impl OllamaModel {
    /// The files in an Ollama list.
    pub const ALL: [Self; 2] = [Self::Light, Self::Balanced];

    /// The entry for this model in a catalog, in [`Self::ALL`] order.
    #[must_use]
    pub const fn file(self, [light, balanced]: [OllamaFile; 2]) -> OllamaFile {
        match self {
            Self::Light => light,
            Self::Balanced => balanced,
        }
    }

    /// Which suggestion this download belongs to.
    #[must_use]
    pub const fn tier(self) -> LocalTier {
        match self {
            Self::Light => LocalTier::Light,
            Self::Balanced => LocalTier::Balanced,
        }
    }

    /// Explicit GGUF tags: a shorter alias can resolve to a different file on Mac.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Light => "lfm3-vl:2b-q4_K_M",
            Self::Balanced => "gemma4:12b-it-q4_K_M",
        }
    }

    /// Config and all layers together, before any reuse by Ollama.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Light => 1_478_634_721,
            Self::Balanced => 8_021_618_941,
        }
    }

    /// Estimated share of the catalog file already on disk, not a completion signal.
    #[must_use]
    pub fn percent(self, bytes: u64) -> u8 {
        u8::try_from(bytes.min(self.bytes()) * 100 / self.bytes()).unwrap_or(100)
    }
}

/// What Ollama already stores under a download's tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OllamaFile {
    /// Neither list has it.
    Missing,
    /// The manifest in our catalog.
    Known,
    /// A different or unconfirmed manifest. This doesn't prevent selection.
    Untried,
}

/// One press on a download row, scoped to this shell connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OllamaRequest {
    /// Start one job under a fresh number.
    Pull(u64, OllamaModel),
    /// Stop only that job.
    Cancel(u64),
}

/// Progress or a terminal result, never Ollama's own status or error text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PullState {
    /// Bytes already present, including resumed layers.
    Downloading(u64),
    /// Ollama is checking or writing the model.
    Checking,
    /// Re-read the list before offering the model.
    Finished,
    /// Our request ended at the user's request.
    Cancelled,
    /// The installed server is too old.
    Update,
    /// Ollama couldn't write its files.
    DiskFull,
    /// Ollama couldn't reach the registry.
    Offline,
    /// Ollama isn't answering.
    Stopped,
    /// No download could be started.
    Failed,
    /// The stream ended without a clean result.
    Interrupted,
}

/// Only an identified Ollama offers downloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OllamaCatalog {
    /// The server needs an update to run both files.
    Old,
    /// In [`OllamaModel::ALL`] order.
    Ready([OllamaFile; 2]),
}

/// Replies for the default loopback address only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OllamaReply {
    /// An answer to `ListLocalModels` from a confirmed Ollama; no files on an old version.
    List(LocalModelList, OllamaCatalog),
    /// Only the job whose number matches may take this update.
    Progress(u64, PullState),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Pipe;
    use crate::message::{ControlToBrain, ControlToShell};
    use crate::tap::{Direction, Record};

    #[test]
    fn ollama_controls_append_two_closed_download_choices_and_record_no_payload() {
        for (request, bytes) in [
            (
                OllamaRequest::Pull(9, OllamaModel::Light),
                &[54, 0, 9, 0][..],
            ),
            (
                OllamaRequest::Pull(9, OllamaModel::Balanced),
                &[54, 0, 9, 1],
            ),
            (OllamaRequest::Cancel(9), &[54, 1, 9]),
        ] {
            let message = ControlToBrain::Ollama(request);
            assert_eq!(postcard::to_allocvec(&message).unwrap(), bytes);
            assert!(
                Record::of(Pipe::Control, Direction::ToBrain, &message, bytes.len())
                    .unwrap()
                    .payload
                    .is_none()
            );
        }
        assert!(postcard::from_bytes::<ControlToBrain>(&[54, 0, 9, 2]).is_err());
        let reply = ControlToShell::Ollama(OllamaReply::Progress(9, PullState::Finished));
        assert_eq!(postcard::to_allocvec(&reply).unwrap(), [55, 1, 9, 2]);
        assert!(
            Record::of(Pipe::Control, Direction::ToShell, &reply, 4)
                .unwrap()
                .payload
                .is_none()
        );
    }
}
