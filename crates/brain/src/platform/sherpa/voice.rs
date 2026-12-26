//! Supertonic 3 through the same loaded sherpa-onnx: one voice, one whole piece of speech per call.

use std::ffi::CString;
use std::mem;
use std::path::Path;
use std::ptr::{self, NonNull};

use kumochi_protocol::message::SpokenLanguage;
use kumochi_protocol::voice::VoicePart;

use super::super::library::{PinError, check_pin};
use super::super::speech_wire::{check_speech, check_text};
use super::super::{ModelFiles, Untrusted};
use super::abi::{GeneratedAudio, GenerationConfig, RawTts, TtsConfig};
use super::{NativeError, Sherpa, c_path, untrusted};

/// Threads for each of Supertonic's four sessions [guess].
const THREADS: i32 = 4;
/// Flow-matching steps: the count behind the clips the voice was picked from.
const STEPS: i32 = 8;
/// The pack's first voice, picked by ear in Spanish against its other four female ones. Nobody has
/// judged it in French or Portuguese yet.
const SPEAKER: i32 = 0;
/// Supertonic's voice. Dropping it destroys the native engine.
pub(crate) struct Voice<'s> {
    sherpa: &'s Sherpa,
    raw: NonNull<RawTts>,
    _models: ModelFiles,
}

impl Sherpa {
    /// Creates Supertonic's voice from the model files in `models`, each checked against its pin
    /// through the handle that keeps it from being changed until the voice drops.
    pub(crate) fn voice(&self, models: &Path) -> Result<Voice<'_>, NativeError> {
        let mut files = VoicePart::SpokenRepliesMultilingual.files();
        let pins = std::array::from_fn(|_| files.next().expect("the part lists seven files"));
        #[cfg(all(test, windows))]
        let pins = super::tests::voice_pins(self, pins);
        let names = pins.map(|pin| pin.name);
        let mut held = ModelFiles::open(models, &names).map_err(|error| match error {
            Untrusted::Reparse | Untrusted::Unsafe => NativeError::ModelPath,
            error => untrusted(error),
        })?;
        for (file, pin) in held.files.iter_mut().zip(pins) {
            check_pin(file, pin.bytes, pin.sha256, None).map_err(|error| match error {
                PinError::Mismatch => NativeError::Pin,
                PinError::Io => NativeError::Load,
            })?;
        }
        let [duration, encoder, estimator, vocoder, json, indexer, style] =
            names.map(|name| c_path(&models.join(name)));
        let (duration, encoder, estimator, vocoder) = (duration?, encoder?, estimator?, vocoder?);
        let (json, indexer, style) = (json?, indexer?, style?);
        // SAFETY: the struct holds only integers, floats and raw pointers, for which all-zero is
        // valid, and the C API reads a zero field as its default.
        let mut config: TtsConfig = unsafe { mem::zeroed() };
        let model = &mut config.model;
        model.supertonic.duration_predictor = duration.as_ptr();
        model.supertonic.text_encoder = encoder.as_ptr();
        model.supertonic.vector_estimator = estimator.as_ptr();
        model.supertonic.vocoder = vocoder.as_ptr();
        model.supertonic.tts_json = json.as_ptr();
        model.supertonic.unicode_indexer = indexer.as_ptr();
        model.supertonic.voice_style = style.as_ptr();
        model.num_threads = THREADS;
        model.debug = 0;
        model.provider = c"cpu".as_ptr();
        #[cfg(not(all(test, windows)))]
        // SAFETY: `config` matches c-api.h's layout and every string it points to outlives the call.
        let raw = unsafe { (self.fns.create_tts)(&raw const config) };
        #[cfg(all(test, windows))]
        let raw = super::tests::create_tts_for(self, &config);
        let raw = NonNull::new(raw.cast_mut()).ok_or(NativeError::Create)?;
        Ok(Voice {
            sherpa: self,
            raw,
            _models: held,
        })
    }
}

impl Voice<'_> {
    /// Speaks `text` whole: mono 16-bit PCM and its rate. It can't be interrupted.
    pub(crate) fn speak(
        &self,
        text: &str,
        language: SpokenLanguage,
    ) -> Result<(u32, Vec<i16>), NativeError> {
        check_text(text)?;
        let text = CString::new(text).map_err(|_| NativeError::Input)?;
        // SAFETY: the struct holds only integers, floats and raw pointers, for which all-zero is
        // valid, and the C API reads a null pointer as absent.
        let mut config: GenerationConfig = unsafe { mem::zeroed() };
        config.speed = 1.0;
        config.sid = SPEAKER;
        config.num_steps = STEPS;
        config.extra = match language {
            SpokenLanguage::English => c"{\"lang\":\"en\",\"seed\":42}",
            SpokenLanguage::Spanish => c"{\"lang\":\"es\",\"seed\":42}",
            SpokenLanguage::French => c"{\"lang\":\"fr\",\"seed\":42}",
            SpokenLanguage::BrazilianPortuguese => c"{\"lang\":\"pt\",\"seed\":42}",
        }
        .as_ptr();
        // SAFETY: the engine is live, `config` matches c-api.h's layout, the strings outlive the
        // call, and a null callback is allowed.
        let raw = unsafe {
            (self.sherpa.fns.generate)(
                self.raw.as_ptr(),
                text.as_ptr(),
                &raw const config,
                ptr::null(),
                ptr::null_mut(),
            )
        };
        let raw = NonNull::new(raw.cast_mut()).ok_or(NativeError::Synthesis)?;
        AudioGuard { voice: self, raw }.pcm()
    }
}

impl Drop for Voice<'_> {
    fn drop(&mut self) {
        // SAFETY: created by this table's create_tts and destroyed once; every audio borrowed it,
        // so none is left.
        unsafe { (self.sherpa.fns.destroy_tts)(self.raw.as_ptr()) };
    }
}

struct AudioGuard<'v> {
    voice: &'v Voice<'v>,
    raw: NonNull<GeneratedAudio>,
}

impl AudioGuard<'_> {
    /// The samples, copied out and checked: some, finite, and no longer than a segment may be.
    fn pcm(&self) -> Result<(u32, Vec<i16>), NativeError> {
        // SAFETY: the audio is live and laid out as c-api.h declares.
        let audio = unsafe { self.raw.as_ref() };
        let rate = u32::try_from(audio.sample_rate).map_err(|_| NativeError::Synthesis)?;
        let count = usize::try_from(audio.n).map_err(|_| NativeError::Synthesis)?;
        check_speech(rate, count)?;
        if audio.samples.is_null() {
            return Err(NativeError::Synthesis);
        }
        // SAFETY: c-api.h: `samples` holds `n` floats, owned by this live audio.
        let samples = unsafe { std::slice::from_raw_parts(audio.samples, count) };
        let pcm = samples
            .iter()
            .map(|&sample| {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "clamped to ±i16::MAX and rounded first"
                )]
                let pcm = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
                sample.is_finite().then_some(pcm)
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(NativeError::Synthesis)?;
        Ok((rate, pcm))
    }
}

impl Drop for AudioGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: returned by this table's generate and destroyed once.
        unsafe { (self.voice.sherpa.fns.destroy_audio)(self.raw.as_ptr()) };
    }
}
