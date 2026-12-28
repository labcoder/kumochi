use std::ffi::{c_char, c_void};
use std::marker::PhantomData;

use super::abi::{
    GeneratedAudio, GenerationConfig, RawRecognizer, RawStream, RawTts, RecognizerConfig,
    RecognizerResult, TtsConfig,
};
use super::{Fns, NativeError, Sherpa, check_release, telemetry};

unsafe extern "C-unwind" {
    fn SherpaOnnxGetVersionStr() -> *const c_char;
    fn SherpaOnnxGetGitSha1() -> *const c_char;
    fn SherpaOnnxCreateOfflineRecognizer(config: *const RecognizerConfig) -> *const RawRecognizer;
    fn SherpaOnnxDestroyOfflineRecognizer(recognizer: *const RawRecognizer);
    fn SherpaOnnxCreateOfflineStream(recognizer: *const RawRecognizer) -> *const RawStream;
    fn SherpaOnnxDestroyOfflineStream(stream: *const RawStream);
    fn SherpaOnnxAcceptWaveformOffline(
        stream: *const RawStream,
        rate: i32,
        samples: *const f32,
        count: i32,
    );
    fn SherpaOnnxDecodeOfflineStream(recognizer: *const RawRecognizer, stream: *const RawStream);
    fn SherpaOnnxGetOfflineStreamResult(stream: *const RawStream) -> *const RecognizerResult;
    fn SherpaOnnxDestroyOfflineRecognizerResult(result: *const RecognizerResult);
    fn SherpaOnnxCreateOfflineTts(config: *const TtsConfig) -> *const RawTts;
    fn SherpaOnnxDestroyOfflineTts(tts: *const RawTts);
    fn SherpaOnnxOfflineTtsGenerateWithConfig(
        tts: *const RawTts,
        text: *const c_char,
        config: *const GenerationConfig,
        callback: *const c_void,
        data: *mut c_void,
    ) -> *const GeneratedAudio;
    fn SherpaOnnxDestroyOfflineTtsGeneratedAudio(audio: *const GeneratedAudio);
}

impl Sherpa {
    pub(crate) fn linked() -> Result<Self, NativeError> {
        telemetry::disable_linked()?;
        check_release(SherpaOnnxGetVersionStr, SherpaOnnxGetGitSha1)?;
        Ok(Self {
            fns: Fns {
                create_recognizer: SherpaOnnxCreateOfflineRecognizer,
                destroy_recognizer: SherpaOnnxDestroyOfflineRecognizer,
                create_stream: SherpaOnnxCreateOfflineStream,
                destroy_stream: SherpaOnnxDestroyOfflineStream,
                accept_waveform: SherpaOnnxAcceptWaveformOffline,
                decode_stream: SherpaOnnxDecodeOfflineStream,
                get_result: SherpaOnnxGetOfflineStreamResult,
                destroy_result: SherpaOnnxDestroyOfflineRecognizerResult,
                create_tts: SherpaOnnxCreateOfflineTts,
                destroy_tts: SherpaOnnxDestroyOfflineTts,
                generate: SherpaOnnxOfflineTtsGenerateWithConfig,
                destroy_audio: SherpaOnnxDestroyOfflineTtsGeneratedAudio,
            },
            _not_send: PhantomData,
            #[cfg(test)]
            _release: None,
            #[cfg(test)]
            fake: None,
        })
    }
}
