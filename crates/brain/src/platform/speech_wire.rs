use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use kumochi_protocol::message::{MAX_SAY_BYTES, MAX_SEGMENT_SECONDS, SpokenLanguage};

use crate::supervise::WorkerLost;

/// The lowest capture rate accepted, in Hz [guess].
pub const MIN_RATE: u32 = 8_000;
/// The highest capture rate accepted, in Hz [guess].
pub const MAX_RATE: u32 = 48_000;
/// The longest utterance, at any rate [guess].
pub const MAX_SECONDS: u32 = 60;
/// The most PCM one decode carries: [`MAX_SECONDS`] at [`MAX_RATE`], 16-bit.
pub const MAX_PCM_BYTES: usize = 5_760_000;

/// The highest rate a voice may speak at, in Hz; Supertonic's is 44,100.
pub(crate) const MAX_VOICE_RATE: u32 = 48_000;
/// The most PCM one Speak answers with: the longest segment at [`MAX_VOICE_RATE`], 16-bit.
#[expect(clippy::as_conversions, reason = "a small constant; const has no From")]
pub(crate) const MAX_SPOKEN_BYTES: usize = (MAX_VOICE_RATE * MAX_SEGMENT_SECONDS * 2) as usize;

/// Why the speech worker's native side failed. It carries no native text and no paths.
#[derive(
    Debug, thiserror::Error, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub enum NativeError {
    /// A native library is missing.
    #[error("a native library is missing")]
    Missing,
    /// A folder or native library on the load path is a reparse point or resolves elsewhere.
    #[error("a folder or native library on the load path is a reparse point or resolves elsewhere")]
    Reparse,
    /// Someone other than this user or the system can change the load path.
    #[error("someone other than this user or the system can change the load path")]
    Unsafe,
    /// A native library or one of the voice's model files doesn't match its pin.
    #[error("a native library or model file doesn't match its pin")]
    Pin,
    /// A module the native libraries import is already loaded from another folder.
    #[error("a module the native libraries import is already loaded from another folder")]
    Conflict,
    // Keep these two retired DLL errors so later wire tags stay put.
    /// A system library the native libraries need is missing.
    #[error("a system library the native libraries need is missing")]
    Dependency,
    /// Loading brought in a module from an unexpected folder.
    #[error("loading brought in a module from an unexpected folder")]
    Unexpected,
    /// A native library failed to load.
    #[error("a native library failed to load")]
    Load,
    /// A native library lacks an export.
    #[error("a native library lacks an export")]
    Symbol,
    /// The native library isn't the pinned release.
    #[error("the native library isn't the pinned release")]
    Abi,
    /// The recognizer, a stream or the voice couldn't be created.
    #[error("the recognizer, a stream or the voice couldn't be created")]
    Create,
    /// The audio or text can't be handed to the model.
    #[error("the audio or text can't be handed to the model")]
    Input,
    /// Decoding gave no result.
    #[error("decoding gave no result")]
    Decode,
    /// The transcript is too long or isn't UTF-8.
    #[error("the transcript is too long or isn't UTF-8")]
    Text,
    /// The model folder or a model file isn't an ordinary trusted local path.
    #[error("the speech model path is unsafe")]
    ModelPath,
    /// ONNX Runtime's telemetry couldn't be turned off, so nothing may create its environment.
    #[error("ONNX Runtime's telemetry couldn't be turned off")]
    Telemetry,
    /// Synthesis gave no audio, or audio that's too long or not finite.
    #[error("synthesis gave no usable audio")]
    Synthesis,
}

/// Why speech input didn't answer. No native text and no paths cross this boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpeechError {
    /// The worker died, broke its protocol or missed a deadline; this does not prove its exit.
    #[error("speech worker lost")]
    WorkerLost,
    /// A lost worker wasn't seen to exit, so nothing replaces it and speech input stays refused.
    #[error("speech worker exit unconfirmed")]
    ExitUnconfirmed,
    /// The worker has no model loaded.
    #[error("no speech model is loaded")]
    NotLoaded,
    /// The audio's rate or length is out of bounds; nothing was sent.
    #[error("the audio's rate or length is out of bounds")]
    Input,
    /// The worker's native side failed.
    #[error(transparent)]
    Native(#[from] NativeError),
}

impl From<WorkerLost> for SpeechError {
    fn from(lost: WorkerLost) -> Self {
        match lost {
            WorkerLost::Lost => Self::WorkerLost,
            WorkerLost::ExitUnconfirmed => Self::ExitUnconfirmed,
        }
    }
}

/// Checks a capture rate and a sample count against the rate bounds, the byte ceiling and the
/// duration ceiling. Every duration computed later relies on this having passed.
pub(crate) fn check_audio(rate: u32, samples: usize) -> Result<(), SpeechError> {
    let longest = u64::from(rate) * u64::from(MAX_SECONDS);
    let fits = (MIN_RATE..=MAX_RATE).contains(&rate)
        && samples > 0
        && samples
            .checked_mul(2)
            .is_some_and(|bytes| bytes <= MAX_PCM_BYTES)
        && u64::try_from(samples).is_ok_and(|samples| samples <= longest);
    if fits {
        Ok(())
    } else {
        Err(SpeechError::Input)
    }
}

/// Checks the text of one Speak, before sending and again in the worker.
pub(crate) fn check_text(text: &str) -> Result<(), NativeError> {
    if text.trim().is_empty() || text.len() > MAX_SAY_BYTES || text.contains('\0') {
        return Err(NativeError::Input);
    }
    Ok(())
}

/// Checks one Speak's audio: some of it, no longer than a segment may be at its rate. The worker
/// checks before sending and the brain checks again.
pub(crate) fn check_speech(rate: u32, samples: usize) -> Result<(), NativeError> {
    let longest = u64::from(rate) * u64::from(MAX_SEGMENT_SECONDS);
    if rate <= MAX_VOICE_RATE
        && u64::try_from(samples).is_ok_and(|samples| (1..=longest).contains(&samples))
    {
        Ok(())
    } else {
        Err(NativeError::Synthesis)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpeechUse {
    Input,
    Voice,
}

impl SpeechUse {
    pub(crate) const fn fixed(self) -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(self)
        } else {
            None
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) enum SpeechRequest {
    /// Load and warm Parakeet. A Mac leaf resolves the model folder itself and requires an empty path.
    Load { models: PathBuf },
    /// Transcribe mono 16-bit little-endian PCM at `rate`.
    Decode { rate: u32, pcm: Vec<u8> },
    /// Drop the model.
    Unload,
    #[cfg(debug_assertions)]
    Fault(SpeechFault),
    /// As `Load`, but Supertonic's voice instead: a worker holds one model.
    LoadVoice { models: PathBuf },
    /// Speak `text` whole.
    Speak {
        text: String,
        language: SpokenLanguage,
    },
}

impl std::fmt::Debug for SpeechRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpeechRequest(***)")
    }
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SpeechReply {
    Loaded,
    Text(String),
    Unloaded,
    NotLoaded,
    Failed(NativeError),
    /// Mono 16-bit little-endian PCM at `rate`.
    Spoken {
        rate: u32,
        pcm: Vec<u8>,
    },
}

impl std::fmt::Debug for SpeechReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loaded => f.write_str("Loaded"),
            Self::Text(text) => write!(f, "Text({} bytes)", text.len()),
            Self::Spoken { rate, pcm } => write!(f, "Spoken({} bytes at {rate} Hz)", pcm.len()),
            Self::Unloaded => f.write_str("Unloaded"),
            Self::NotLoaded => f.write_str("NotLoaded"),
            Self::Failed(error) => write!(f, "Failed({error:?})"),
        }
    }
}

/// A dev-only, one-request failure fixture, raised inside the worker's native boundary.
#[cfg(debug_assertions)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SpeechFault {
    /// Stop answering.
    Hang,
    /// Exit abnormally.
    Crash,
    /// Abort, as `std::terminate` does.
    Abort,
    /// Raise a noncontinuable access violation through Windows.
    AccessViolation,
    /// Write an invalid frame.
    Garbage,
    /// Panic after installing the location-only hook.
    Panic,
    /// Call `kumochi_test_throw` in the DLL at this path, which throws a C++ exception. If the DLL
    /// doesn't load the reply is `Failed(Load)`, and if the call returns it's `Failed(Decode)`.
    Throw(PathBuf),
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::frame::encode_payload;

    use super::{
        MAX_PCM_BYTES, MAX_SAY_BYTES, NativeError, SpeechError, SpeechReply, SpeechRequest,
        SpokenLanguage, check_audio, check_text,
    };

    #[test]
    fn audio_must_fit_the_rate_bounds_and_both_ceilings() {
        assert_eq!(check_audio(16_000, 16_000 * 60), Ok(()));
        assert_eq!(check_audio(48_000, MAX_PCM_BYTES / 2), Ok(()));
        for (rate, samples) in [
            (16_000, 0),
            (7_999, 100),
            (48_001, 100),
            (16_000, 16_000 * 60 + 1),
            (8_000, 8_000 * 60 + 1),
            (48_000, MAX_PCM_BYTES / 2 + 1),
            (16_000, usize::MAX),
        ] {
            assert_eq!(
                check_audio(rate, samples),
                Err(SpeechError::Input),
                "{rate} {samples}"
            );
        }
    }

    #[test]
    fn spoken_text_must_say_something_within_the_ceiling() {
        assert_eq!(check_text(&"a".repeat(MAX_SAY_BYTES)), Ok(()));
        for text in ["", " \n", "a\0b", &"a".repeat(MAX_SAY_BYTES + 1)] {
            assert_eq!(check_text(text), Err(NativeError::Input));
        }
    }

    /// New variants go last, so no earlier one's tag moves.
    #[test]
    fn wire_tags_stay_put() {
        fn tag(message: &impl serde::Serialize) -> u8 {
            encode_payload(message).expect("encoded")[0]
        }
        let path = std::path::PathBuf::new;
        let requests = [
            SpeechRequest::Load { models: path() },
            SpeechRequest::Decode {
                rate: 0,
                pcm: Vec::new(),
            },
            SpeechRequest::Unload,
            #[cfg(debug_assertions)]
            SpeechRequest::Fault(super::SpeechFault::Hang),
            SpeechRequest::LoadVoice { models: path() },
            SpeechRequest::Speak {
                text: String::new(),
                language: SpokenLanguage::Spanish,
            },
        ];
        // An optimized build has no `Fault`; its brain and worker are one executable.
        #[cfg(debug_assertions)]
        assert_eq!(requests.each_ref().map(tag), [0, 1, 2, 3, 4, 5]);
        #[cfg(not(debug_assertions))]
        assert_eq!(requests.each_ref().map(tag), [0, 1, 2, 3, 4]);
        let replies = [
            SpeechReply::Loaded,
            SpeechReply::Text(String::new()),
            SpeechReply::Unloaded,
            SpeechReply::NotLoaded,
            SpeechReply::Failed(NativeError::Missing),
            SpeechReply::Spoken {
                rate: 0,
                pcm: Vec::new(),
            },
        ];
        assert_eq!(replies.each_ref().map(tag), [0, 1, 2, 3, 4, 5]);
        let errors = [
            NativeError::Text,
            NativeError::ModelPath,
            NativeError::Telemetry,
            NativeError::Synthesis,
        ];
        assert_eq!(errors.each_ref().map(tag), [13, 14, 15, 16]);
    }

    #[test]
    fn debug_shows_no_audio_text_or_paths() {
        let request = SpeechRequest::Load {
            models: "C:\\private\\models".into(),
        };
        assert_eq!(format!("{request:?}"), "SpeechRequest(***)");
        let decode = SpeechRequest::Decode {
            rate: 16_000,
            pcm: vec![7; 4],
        };
        assert_eq!(format!("{decode:?}"), "SpeechRequest(***)");
        let text = SpeechReply::Text("a private sentence".into());
        assert_eq!(format!("{text:?}"), "Text(18 bytes)");
        let speak = SpeechRequest::Speak {
            text: "a private sentence".into(),
            language: SpokenLanguage::Spanish,
        };
        assert_eq!(format!("{speak:?}"), "SpeechRequest(***)");
        let spoken = SpeechReply::Spoken {
            rate: 44_100,
            pcm: vec![7; 4],
        };
        assert_eq!(format!("{spoken:?}"), "Spoken(4 bytes at 44100 Hz)");
    }
}
