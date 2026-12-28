//! Parakeet and Supertonic through sherpa-onnx's C API, loaded at run time under a fixed policy (see
//! `docs/development/voice.md`, "Speech input"). Windows stages the DLLs; the Mac fixture checks
//! this ABI on its resident signed pair and can reuse it across recognizers.
//!
//! Nothing here is `Send`: the libraries, the recognizer, its streams and their results all live
//! on the thread that loaded them, and each guard borrows from the one that made it, so the borrow
//! checker keeps the native destroy order: result, stream, recognizer, sherpa-onnx, ONNX Runtime.

mod abi;
#[cfg(test)]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod arm64_fixture;
#[cfg(windows)]
mod staging;
mod telemetry;
mod voice;
// Two attributes, so clippy still sees the module as test code.
#[cfg(test)]
#[cfg(windows)]
pub(crate) mod tests;

use std::ffi::{CStr, CString, c_char, c_void};
use std::marker::PhantomData;
use std::mem;
use std::path::Path;
use std::ptr::NonNull;

use kumochi_protocol::message::MAX_TRANSCRIPT_BYTES;
use kumochi_protocol::voice::ModelFile;

use self::abi::{
    GeneratedAudio, GenerationConfig, RawRecognizer, RawStream, RawTts, RecognizerConfig,
    RecognizerResult, TtsConfig,
};
use super::library::{Library, PinError, RawExport, check_pin};
use super::{ModelFiles, Untrusted};

#[cfg(speech_leaf_fixture)]
pub(crate) use super::speech_fixture::Models;
pub(crate) use super::speech_wire::NativeError;
#[cfg(not(speech_leaf_fixture))]
pub(crate) type Models = Path;
#[cfg(windows)]
pub(crate) use staging::staging_root;
#[cfg(all(has_speech_worker, not(speech_leaf_fixture)))]
pub(crate) use voice::Voice;

/// Decoder threads [S5].
const THREADS: i32 = 8;
const VERSION: &[u8] = b"2.0.1";
/// The v2.0.1 release's short commit, as its `SherpaOnnxGetGitSha1` reports it (read on the
/// reference machine).
const GIT_SHA1: &[u8] = b"af2d8d81";
const MODEL_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];

type CreateRecognizer =
    unsafe extern "C-unwind" fn(*const RecognizerConfig) -> *const RawRecognizer;
type DestroyRecognizer = unsafe extern "C-unwind" fn(*const RawRecognizer);
type CreateStream = unsafe extern "C-unwind" fn(*const RawRecognizer) -> *const RawStream;
type DestroyStream = unsafe extern "C-unwind" fn(*const RawStream);
type AcceptWaveform = unsafe extern "C-unwind" fn(*const RawStream, i32, *const f32, i32);
type DecodeStream = unsafe extern "C-unwind" fn(*const RawRecognizer, *const RawStream);
type GetResult = unsafe extern "C-unwind" fn(*const RawStream) -> *const RecognizerResult;
type DestroyResult = unsafe extern "C-unwind" fn(*const RecognizerResult);
type CreateTts = unsafe extern "C-unwind" fn(*const TtsConfig) -> *const RawTts;
type DestroyTts = unsafe extern "C-unwind" fn(*const RawTts);
/// Its progress callback and the callback's argument are always null here.
type Generate = unsafe extern "C-unwind" fn(
    *const RawTts,
    *const c_char,
    *const GenerationConfig,
    *const c_void,
    *mut c_void,
) -> *const GeneratedAudio;
type DestroyAudio = unsafe extern "C-unwind" fn(*const GeneratedAudio);
type StaticStr = unsafe extern "C-unwind" fn() -> *const c_char;

/// The closed table of the C functions Kumochi calls. Its pointers never leave `Sherpa`.
struct Fns {
    create_recognizer: CreateRecognizer,
    destroy_recognizer: DestroyRecognizer,
    create_stream: CreateStream,
    destroy_stream: DestroyStream,
    accept_waveform: AcceptWaveform,
    decode_stream: DecodeStream,
    get_result: GetResult,
    destroy_result: DestroyResult,
    create_tts: CreateTts,
    destroy_tts: DestroyTts,
    generate: Generate,
    destroy_audio: DestroyAudio,
    version: StaticStr,
    git_sha1: StaticStr,
}

impl Fns {
    fn resolve(sherpa: &Library) -> Result<Self, NativeError> {
        let export = |name: &CStr| sherpa.export(name).ok_or(NativeError::Symbol);
        Ok(Self {
            create_recognizer: {
                let raw = export(c"SherpaOnnxCreateOfflineRecognizer")?;
                // SAFETY: c-api.h: `const SherpaOnnxOfflineRecognizer *
                // SherpaOnnxCreateOfflineRecognizer(const SherpaOnnxOfflineRecognizerConfig *)`.
                unsafe { mem::transmute::<RawExport, CreateRecognizer>(raw) }
            },
            destroy_recognizer: {
                let raw = export(c"SherpaOnnxDestroyOfflineRecognizer")?;
                // SAFETY: c-api.h: `void SherpaOnnxDestroyOfflineRecognizer(
                // const SherpaOnnxOfflineRecognizer *)`.
                unsafe { mem::transmute::<RawExport, DestroyRecognizer>(raw) }
            },
            create_stream: {
                let raw = export(c"SherpaOnnxCreateOfflineStream")?;
                // SAFETY: c-api.h: `const SherpaOnnxOfflineStream *SherpaOnnxCreateOfflineStream(
                // const SherpaOnnxOfflineRecognizer *)`.
                unsafe { mem::transmute::<RawExport, CreateStream>(raw) }
            },
            destroy_stream: {
                let raw = export(c"SherpaOnnxDestroyOfflineStream")?;
                // SAFETY: c-api.h: `void SherpaOnnxDestroyOfflineStream(
                // const SherpaOnnxOfflineStream *)`.
                unsafe { mem::transmute::<RawExport, DestroyStream>(raw) }
            },
            accept_waveform: {
                let raw = export(c"SherpaOnnxAcceptWaveformOffline")?;
                // SAFETY: c-api.h: `void SherpaOnnxAcceptWaveformOffline(
                // const SherpaOnnxOfflineStream *, int32_t, const float *, int32_t)`.
                unsafe { mem::transmute::<RawExport, AcceptWaveform>(raw) }
            },
            decode_stream: {
                let raw = export(c"SherpaOnnxDecodeOfflineStream")?;
                // SAFETY: c-api.h: `void SherpaOnnxDecodeOfflineStream(
                // const SherpaOnnxOfflineRecognizer *, const SherpaOnnxOfflineStream *)`.
                unsafe { mem::transmute::<RawExport, DecodeStream>(raw) }
            },
            get_result: {
                let raw = export(c"SherpaOnnxGetOfflineStreamResult")?;
                // SAFETY: c-api.h: `const SherpaOnnxOfflineRecognizerResult *
                // SherpaOnnxGetOfflineStreamResult(const SherpaOnnxOfflineStream *)`.
                unsafe { mem::transmute::<RawExport, GetResult>(raw) }
            },
            destroy_result: {
                let raw = export(c"SherpaOnnxDestroyOfflineRecognizerResult")?;
                // SAFETY: c-api.h: `void SherpaOnnxDestroyOfflineRecognizerResult(
                // const SherpaOnnxOfflineRecognizerResult *)`.
                unsafe { mem::transmute::<RawExport, DestroyResult>(raw) }
            },
            create_tts: {
                let raw = export(c"SherpaOnnxCreateOfflineTts")?;
                // SAFETY: c-api.h: `const SherpaOnnxOfflineTts *SherpaOnnxCreateOfflineTts(
                // const SherpaOnnxOfflineTtsConfig *)`.
                unsafe { mem::transmute::<RawExport, CreateTts>(raw) }
            },
            destroy_tts: {
                let raw = export(c"SherpaOnnxDestroyOfflineTts")?;
                // SAFETY: c-api.h: `void SherpaOnnxDestroyOfflineTts(const SherpaOnnxOfflineTts *)`.
                unsafe { mem::transmute::<RawExport, DestroyTts>(raw) }
            },
            generate: {
                let raw = export(c"SherpaOnnxOfflineTtsGenerateWithConfig")?;
                // SAFETY: c-api.h: `const SherpaOnnxGeneratedAudio *
                // SherpaOnnxOfflineTtsGenerateWithConfig(const SherpaOnnxOfflineTts *,
                // const char *, const SherpaOnnxGenerationConfig *, callback, void *)`; the callback
                // is a nullable function pointer, as wide as a data pointer.
                unsafe { mem::transmute::<RawExport, Generate>(raw) }
            },
            destroy_audio: {
                let raw = export(c"SherpaOnnxDestroyOfflineTtsGeneratedAudio")?;
                // SAFETY: c-api.h: `void SherpaOnnxDestroyOfflineTtsGeneratedAudio(
                // const SherpaOnnxGeneratedAudio *)`.
                unsafe { mem::transmute::<RawExport, DestroyAudio>(raw) }
            },
            version: {
                let raw = export(c"SherpaOnnxGetVersionStr")?;
                // SAFETY: c-api.h: `const char *SherpaOnnxGetVersionStr()`.
                unsafe { mem::transmute::<RawExport, StaticStr>(raw) }
            },
            git_sha1: {
                let raw = export(c"SherpaOnnxGetGitSha1")?;
                // SAFETY: c-api.h: `const char *SherpaOnnxGetGitSha1()`.
                unsafe { mem::transmute::<RawExport, StaticStr>(raw) }
            },
        })
    }

    fn check_release(&self) -> Result<(), NativeError> {
        // SAFETY: c-api.h's `SherpaOnnxGetVersionStr` takes nothing and returns a static string.
        let version = unsafe { (self.version)() };
        // SAFETY: c-api.h's `SherpaOnnxGetGitSha1` takes nothing and returns a static string.
        let git_sha1 = unsafe { (self.git_sha1)() };
        if version.is_null() || git_sha1.is_null() {
            return Err(NativeError::Abi);
        }
        // SAFETY: non-null, NUL-terminated and static, per c-api.h.
        let version = unsafe { CStr::from_ptr(version) };
        // SAFETY: non-null, NUL-terminated and static, per c-api.h.
        let git_sha1 = unsafe { CStr::from_ptr(git_sha1) };
        release(version, git_sha1)
    }
}

fn release(version: &CStr, git_sha1: &CStr) -> Result<(), NativeError> {
    if version.to_bytes() != VERSION || git_sha1.to_bytes() != GIT_SHA1 {
        return Err(NativeError::Abi);
    }
    Ok(())
}

/// sherpa-onnx and the ONNX Runtime it imports, loaded and checked.
pub(crate) struct Sherpa {
    fns: Fns,
    // Fields drop in order: sherpa-onnx before the ONNX Runtime it imports.
    _sherpa_dll: Option<Library>,
    _ort_dll: Option<Library>,
    _not_send: PhantomData<*const ()>,
    #[cfg(all(test, windows))]
    _release: Option<tests::Release>,
    #[cfg(all(test, windows))]
    fake: Option<std::sync::Arc<std::sync::Mutex<tests::Fake>>>,
}

impl Sherpa {
    #[cfg(target_os = "macos")]
    pub(in crate::platform) fn resident(
        ort: Library,
        sherpa: impl FnOnce() -> Result<Library, NativeError>,
    ) -> Result<Self, NativeError> {
        telemetry::disable(&ort)?;
        Self::new(sherpa()?, ort)
    }

    /// Takes sherpa-onnx and the ONNX Runtime it imports, both loaded under the platform's policy,
    /// and resolves the exports Kumochi calls.
    fn new(sherpa: Library, ort: Library) -> Result<Self, NativeError> {
        let fns = match Fns::resolve(&sherpa) {
            Ok(fns) => fns,
            Err(error) => {
                // sherpa-onnx imports ONNX Runtime, so it's freed first.
                drop(sherpa);
                drop(ort);
                return Err(error);
            }
        };
        let loaded = Self {
            fns,
            _sherpa_dll: Some(sherpa),
            _ort_dll: Some(ort),
            _not_send: PhantomData,
            #[cfg(all(test, windows))]
            _release: None,
            #[cfg(all(test, windows))]
            fake: None,
        };
        loaded.fns.check_release()?;
        Ok(loaded)
    }

    /// Creates Parakeet's recognizer from the model files in `models`, each checked against its
    /// pin on every load.
    pub(crate) fn recognizer(&self, models: &Models) -> Result<Recognizer<'_>, NativeError> {
        #[cfg(speech_leaf_fixture)]
        let (models, held) = models.open(&MODEL_FILES)?;
        #[cfg(not(speech_leaf_fixture))]
        let held = {
            let mut files = kumochi_protocol::voice::VoicePart::SpeechInput.files();
            let pins: [_; 4] =
                std::array::from_fn(|_| files.next().expect("the part lists four files"));
            #[cfg(all(test, windows))]
            let pins = tests::fixture_pins(self, pins);
            pinned(models, &MODEL_FILES, &pins)?
        };
        let [encoder, decoder, joiner, tokens] = MODEL_FILES.map(|name| c_path(&models.join(name)));
        let (encoder, decoder, joiner, tokens) = (encoder?, decoder?, joiner?, tokens?);
        // SAFETY: the struct holds only integers, floats and raw pointers, for which all-zero is
        // valid, and the C API reads a zero field as its default.
        let mut config: RecognizerConfig = unsafe { mem::zeroed() };
        let model = &mut config.model_config;
        model.transducer.encoder = encoder.as_ptr();
        model.transducer.decoder = decoder.as_ptr();
        model.transducer.joiner = joiner.as_ptr();
        model.tokens = tokens.as_ptr();
        model.num_threads = THREADS;
        model.debug = 0;
        model.provider = c"cpu".as_ptr();
        model.model_type = c"nemo_transducer".as_ptr();
        config.decoding_method = c"greedy_search".as_ptr();
        #[cfg(not(all(test, windows)))]
        // SAFETY: `config` matches c-api.h's layout and every string it points to outlives the call.
        let raw = unsafe { (self.fns.create_recognizer)(&raw const config) };
        #[cfg(all(test, windows))]
        let raw = tests::create_for(self, &config);
        let raw = NonNull::new(raw.cast_mut()).ok_or(NativeError::Create)?;
        Ok(Recognizer {
            sherpa: self,
            raw,
            _models: held,
        })
    }

    /// A table of test functions with no library behind it.
    #[cfg(all(test, windows))]
    fn with_fns(fns: Fns, fake: std::sync::Arc<std::sync::Mutex<tests::Fake>>) -> Self {
        Self {
            fns,
            _sherpa_dll: None,
            _ort_dll: None,
            _not_send: PhantomData,
            _release: None,
            fake: Some(fake),
        }
    }
}

/// Paths reach sherpa-onnx as UTF-8.
// shortcut: a non-UTF-8 models path is refused, and non-ASCII paths are untested; test them
// before speech input ships to a user whose profile folder isn't ASCII.
pub(crate) fn c_path(path: &Path) -> Result<CString, NativeError> {
    let path = path.to_str().ok_or(NativeError::Input)?;
    CString::new(path).map_err(|_| NativeError::Input)
}

/// Parakeet's recognizer. Dropping it destroys the native recognizer.
pub(crate) struct Recognizer<'s> {
    sherpa: &'s Sherpa,
    raw: NonNull<RawRecognizer>,
    _models: super::ModelFiles,
}

// SAFETY: sherpa af2d8d81/ORT 33ca9628 CPU NeMo greedy uses per-call streams and concurrent Run;
// only the fixed Parakeet constructor without hotwords, ITN or homophone rules is supported.
// the owner joins every borrow before destruction. Recheck pins, model, provider and normalizers.
unsafe impl Sync for Recognizer<'_> {}

impl Recognizer<'_> {
    /// Transcribes one utterance of mono PCM at its capture rate; sherpa-onnx resamples it.
    pub(crate) fn decode(&self, rate: u32, samples: &[i16]) -> Result<String, NativeError> {
        let rate = i32::try_from(rate)
            .ok()
            .filter(|&rate| rate > 0)
            .ok_or(NativeError::Input)?;
        let count = sample_count(samples.len())?;
        let wave: Vec<f32> = samples
            .iter()
            .map(|&sample| f32::from(sample) / 32_768.0)
            .collect();
        let stream = self.stream()?;
        let fns = &self.sherpa.fns;
        // SAFETY: c-api.h allows one accept per offline stream, and this stream is new; `wave`
        // holds `count` samples and outlives the call.
        unsafe { (fns.accept_waveform)(stream.raw.as_ptr(), rate, wave.as_ptr(), count) };
        // SAFETY: the recognizer and its stream are both live.
        unsafe { (fns.decode_stream)(self.raw.as_ptr(), stream.raw.as_ptr()) };
        stream.result()?.text()
    }

    fn stream(&self) -> Result<Stream<'_>, NativeError> {
        // SAFETY: the recognizer is live.
        let raw = unsafe { (self.sherpa.fns.create_stream)(self.raw.as_ptr()) };
        let raw = NonNull::new(raw.cast_mut()).ok_or(NativeError::Create)?;
        Ok(Stream {
            recognizer: self,
            raw,
        })
    }
}

impl Drop for Recognizer<'_> {
    fn drop(&mut self) {
        // SAFETY: created by this table's create_recognizer, destroyed once; every stream
        // borrowed it, so none is left.
        unsafe { (self.sherpa.fns.destroy_recognizer)(self.raw.as_ptr()) };
    }
}

/// A sample count as the C API takes it: positive and within `i32`.
fn sample_count(len: usize) -> Result<i32, NativeError> {
    i32::try_from(len)
        .ok()
        .filter(|&count| count > 0)
        .ok_or(NativeError::Input)
}

struct Stream<'r> {
    recognizer: &'r Recognizer<'r>,
    raw: NonNull<RawStream>,
}

impl Stream<'_> {
    fn result(&self) -> Result<ResultGuard<'_>, NativeError> {
        // SAFETY: the stream is live and has been decoded.
        let raw = unsafe { (self.recognizer.sherpa.fns.get_result)(self.raw.as_ptr()) };
        let raw = NonNull::new(raw.cast_mut()).ok_or(NativeError::Decode)?;
        Ok(ResultGuard { stream: self, raw })
    }
}

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        // SAFETY: created by this table's create_stream and destroyed once; its result borrowed
        // it, so that's gone.
        unsafe { (self.recognizer.sherpa.fns.destroy_stream)(self.raw.as_ptr()) };
    }
}

struct ResultGuard<'t> {
    stream: &'t Stream<'t>,
    raw: NonNull<RecognizerResult>,
}

impl ResultGuard<'_> {
    /// The transcript, copied out and checked.
    fn text(&self) -> Result<String, NativeError> {
        // SAFETY: the result is live and laid out as c-api.h declares.
        let text = unsafe { self.raw.as_ref() }.text;
        if text.is_null() {
            return Err(NativeError::Decode);
        }
        // SAFETY: `text` is NUL-terminated and owned by the result, which outlives this borrow.
        let text = unsafe { CStr::from_ptr(text) }.to_bytes();
        if text.len() > MAX_TRANSCRIPT_BYTES {
            return Err(NativeError::Text);
        }
        String::from_utf8(text.to_vec()).map_err(|_| NativeError::Text)
    }
}

impl Drop for ResultGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: returned by this table's get_result and destroyed once.
        unsafe { (self.stream.recognizer.sherpa.fns.destroy_result)(self.raw.as_ptr()) };
    }
}

/// Opens `names` in `models` and checks each against its pin through the handle that's then held
/// until the engine made from it drops. On Windows that handle keeps the file from being changed;
/// on the Mac it can't (see `platform::model_files`). A name without a pin is refused, and a
/// refused file is left as it is.
fn pinned(models: &Path, names: &[&str], pins: &[&ModelFile]) -> Result<ModelFiles, NativeError> {
    let mut held = ModelFiles::open(models, names).map_err(|error| match error {
        Untrusted::Reparse | Untrusted::Unsafe => NativeError::ModelPath,
        error => untrusted(error),
    })?;
    for (name, file) in names.iter().zip(&mut held.files) {
        let pin = pins.iter().find(|pin| pin.name == *name);
        let pin = pin.ok_or(NativeError::Pin)?;
        check_pin(file, pin.bytes, pin.sha256, None).map_err(|error| match error {
            PinError::Mismatch => NativeError::Pin,
            PinError::Io => NativeError::Load,
        })?;
    }
    Ok(held)
}

fn untrusted(error: Untrusted) -> NativeError {
    match error {
        Untrusted::Missing => NativeError::Missing,
        Untrusted::Reparse => NativeError::Reparse,
        Untrusted::Unsafe => NativeError::Unsafe,
        Untrusted::Io => NativeError::Load,
        #[cfg(not(windows))]
        Untrusted::Unsupported => NativeError::Load,
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
#[test]
fn a_library_without_the_c_api_lacks_its_exports() {
    let library = Library::load(&super::library::tests::system_library()).expect("it loads");
    assert_eq!(Fns::resolve(&library).map(drop), Err(NativeError::Symbol));
}

#[test]
fn both_sherpa_release_identifiers_are_required() {
    assert_eq!(release(c"2.0.1", c"af2d8d81"), Ok(()));
    assert_eq!(release(c"2.0.0", c"af2d8d81"), Err(NativeError::Abi));
    assert_eq!(release(c"2.0.1", c"af2d8d80"), Err(NativeError::Abi));
}

#[cfg(target_os = "macos")]
#[test]
fn failed_telemetry_or_a_failed_second_open_never_unloads_the_first_image() {
    let scratch = crate::scratch::dir("speech-partial");
    let ort = super::unix::library::tests::cold_image(&scratch, "telemetry");
    let stopped = Sherpa::resident(Library::speech(&ort).unwrap(), || {
        panic!("sherpa opened before telemetry was disabled")
    });
    assert_eq!(stopped.err(), Some(NativeError::Telemetry));
    assert!(Library::preloaded(&ort).unwrap());
    let first = super::unix::library::tests::cold_image(&scratch, "partial");
    let partial = || {
        let _first = Library::speech(&first)?;
        Library::speech(&scratch.join("missing.dylib"))
    };
    assert!(partial().is_err());
    assert!(Library::preloaded(&first).unwrap());
}

#[cfg(all(test, any(windows, target_os = "macos")))]
#[test]
fn only_files_that_match_their_pins_are_held_and_a_refused_one_is_kept() {
    let scratch = crate::test_support::Scratch::trusted("speech-pinned");
    std::fs::create_dir_all(scratch.dir()).expect("the part folder");
    // The Mac admits only private model folders and files sealed read-only.
    #[cfg(unix)]
    let seal = |path: &Path, mode| {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode))
            .expect("its mode");
    };
    #[cfg(unix)]
    seal(scratch.dir(), 0o700);
    let pin = ModelFile {
        part: kumochi_protocol::voice::VoicePart::SpeechInput,
        name: "tokens.txt",
        url: "",
        bytes: 7,
        sha256: "f16d05ec6b29248d2c61adb1e9263f78e4f7bace1b955014a2d17872cfe4064d",
    };
    let path = scratch.dir().join(pin.name);
    let put = |bytes: &[u8]| {
        std::fs::remove_file(&path).ok();
        std::fs::write(&path, bytes).expect("a model file");
        #[cfg(unix)]
        seal(&path, 0o400);
    };
    let load = |pins: &[&ModelFile]| pinned(scratch.dir(), &[pin.name], pins).map(drop);
    for changed in [&b"fixturE"[..], b"fixture."] {
        put(changed);
        assert_eq!(load(&[&pin]), Err(NativeError::Pin));
        assert_eq!(std::fs::read(&path).expect("still there"), changed);
    }
    put(b"fixture");
    assert_eq!(load(&[&pin]), Ok(()));
    assert_eq!(load(&[]), Err(NativeError::Pin));
}
