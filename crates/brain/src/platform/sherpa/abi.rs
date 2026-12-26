//! sherpa-onnx v2.0.1's offline recognizer and text-to-speech structs, transcribed field for field from its
//! `c-api.h`. The header is the authority: the size, alignment and offset assertions below pin
//! this transcription, and `measure_sherpa_layout` checks them against the header on the reference
//! machine.

use std::ffi::c_char;

type Str = *const c_char;

#[repr(C)]
pub(super) struct RawRecognizer {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(super) struct RawStream {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(super) struct FeatureConfig {
    pub sample_rate: i32,
    pub feature_dim: i32,
}

#[repr(C)]
pub(super) struct TransducerModelConfig {
    pub encoder: Str,
    pub decoder: Str,
    pub joiner: Str,
}

/// Every model config that is a single `const char *model`.
#[repr(C)]
pub(super) struct SingleModelConfig {
    pub model: Str,
}

#[repr(C)]
pub(super) struct WhisperModelConfig {
    pub encoder: Str,
    pub decoder: Str,
    pub language: Str,
    pub task: Str,
    pub tail_paddings: i32,
    pub enable_token_timestamps: i32,
    pub enable_segment_timestamps: i32,
}

#[repr(C)]
pub(super) struct SenseVoiceModelConfig {
    pub model: Str,
    pub language: Str,
    pub use_itn: i32,
}

#[repr(C)]
pub(super) struct MoonshineModelConfig {
    pub preprocessor: Str,
    pub encoder: Str,
    pub uncached_decoder: Str,
    pub cached_decoder: Str,
    pub merged_decoder: Str,
}

#[repr(C)]
pub(super) struct FireRedAsrModelConfig {
    pub encoder: Str,
    pub decoder: Str,
}

#[repr(C)]
pub(super) struct CanaryModelConfig {
    pub encoder: Str,
    pub decoder: Str,
    pub src_lang: Str,
    pub tgt_lang: Str,
    pub use_pnc: i32,
}

#[repr(C)]
pub(super) struct FunAsrNanoModelConfig {
    pub encoder_adaptor: Str,
    pub llm: Str,
    pub embedding: Str,
    pub tokenizer: Str,
    pub system_prompt: Str,
    pub user_prompt: Str,
    pub max_new_tokens: i32,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: i32,
    pub language: Str,
    pub itn: i32,
    pub hotwords: Str,
}

#[repr(C)]
pub(super) struct Qwen3AsrModelConfig {
    pub conv_frontend: Str,
    pub encoder: Str,
    pub decoder: Str,
    pub tokenizer: Str,
    pub max_total_len: i32,
    pub max_new_tokens: i32,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: i32,
    pub hotwords: Str,
}

#[repr(C)]
pub(super) struct CohereTranscribeModelConfig {
    pub encoder: Str,
    pub decoder: Str,
    pub language: Str,
    pub use_punct: i32,
    pub use_itn: i32,
}

#[repr(C)]
pub(super) struct ModelConfig {
    pub transducer: TransducerModelConfig,
    pub paraformer: SingleModelConfig,
    pub nemo_ctc: SingleModelConfig,
    pub whisper: WhisperModelConfig,
    pub tdnn: SingleModelConfig,
    pub tokens: Str,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: Str,
    pub model_type: Str,
    pub modeling_unit: Str,
    pub bpe_vocab: Str,
    pub telespeech_ctc: Str,
    pub sense_voice: SenseVoiceModelConfig,
    pub moonshine: MoonshineModelConfig,
    pub fire_red_asr: FireRedAsrModelConfig,
    pub dolphin: SingleModelConfig,
    pub zipformer_ctc: SingleModelConfig,
    pub canary: CanaryModelConfig,
    pub wenet_ctc: SingleModelConfig,
    pub omnilingual: SingleModelConfig,
    pub medasr: SingleModelConfig,
    pub funasr_nano: FunAsrNanoModelConfig,
    pub fire_red_asr_ctc: SingleModelConfig,
    pub qwen3_asr: Qwen3AsrModelConfig,
    pub cohere_transcribe: CohereTranscribeModelConfig,
}

#[repr(C)]
pub(super) struct LmConfig {
    pub model: Str,
    pub scale: f32,
}

#[repr(C)]
pub(super) struct HomophoneReplacerConfig {
    pub dict_dir: Str,
    pub lexicon: Str,
    pub rule_fsts: Str,
}

#[repr(C)]
pub(super) struct CtcFstDecoderConfig {
    pub graph: Str,
    pub max_active: i32,
}

#[repr(C)]
pub(super) struct RecognizerConfig {
    pub feat_config: FeatureConfig,
    pub model_config: ModelConfig,
    pub lm_config: LmConfig,
    pub decoding_method: Str,
    pub max_active_paths: i32,
    pub hotwords_file: Str,
    pub hotwords_score: f32,
    pub rule_fsts: Str,
    pub rule_fars: Str,
    pub blank_penalty: f32,
    pub hr: HomophoneReplacerConfig,
    pub ctc_fst_decoder_config: CtcFstDecoderConfig,
}

#[repr(C)]
pub(super) struct RecognizerResult {
    pub text: Str,
    pub timestamps: *mut f32,
    pub count: i32,
    pub tokens: Str,
    pub tokens_arr: *const Str,
    pub json: Str,
    pub lang: Str,
    pub emotion: Str,
    pub event: Str,
    pub durations: *mut f32,
    pub ys_log_probs: *mut f32,
    pub segment_timestamps: *const f32,
    pub segment_durations: *const f32,
    pub segment_texts: Str,
    pub segment_texts_arr: *const Str,
    pub segment_count: i32,
}

#[repr(C)]
pub(super) struct RawTts {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(super) struct VitsConfig {
    pub model: Str,
    pub lexicon: Str,
    pub tokens: Str,
    pub data_dir: Str,
    pub noise_scale: f32,
    pub noise_scale_w: f32,
    pub length_scale: f32,
    pub dict_dir: Str,
}

#[repr(C)]
pub(super) struct MatchaConfig {
    pub acoustic_model: Str,
    pub vocoder: Str,
    pub lexicon: Str,
    pub tokens: Str,
    pub data_dir: Str,
    pub noise_scale: f32,
    pub length_scale: f32,
    pub dict_dir: Str,
}

#[repr(C)]
pub(super) struct KokoroConfig {
    pub model: Str,
    pub voices: Str,
    pub tokens: Str,
    pub data_dir: Str,
    pub length_scale: f32,
    pub dict_dir: Str,
    pub lexicon: Str,
    pub lang: Str,
}

#[repr(C)]
pub(super) struct KittenConfig {
    pub model: Str,
    pub voices: Str,
    pub tokens: Str,
    pub data_dir: Str,
    pub length_scale: f32,
    pub lexicon: Str,
}

#[repr(C)]
pub(super) struct ZipvoiceConfig {
    pub tokens: Str,
    pub encoder: Str,
    pub decoder: Str,
    pub vocoder: Str,
    pub data_dir: Str,
    pub lexicon: Str,
    pub feat_scale: f32,
    pub t_shift: f32,
    pub target_rms: f32,
    pub guidance_scale: f32,
}

#[repr(C)]
pub(super) struct PocketConfig {
    pub lm_flow: Str,
    pub lm_main: Str,
    pub encoder: Str,
    pub decoder: Str,
    pub text_conditioner: Str,
    pub vocab_json: Str,
    pub token_scores_json: Str,
    pub voice_embedding_cache_capacity: i32,
}

#[repr(C)]
pub(super) struct SupertonicConfig {
    pub duration_predictor: Str,
    pub text_encoder: Str,
    pub vector_estimator: Str,
    pub vocoder: Str,
    pub tts_json: Str,
    pub unicode_indexer: Str,
    pub voice_style: Str,
}

#[repr(C)]
pub(super) struct TtsModelConfig {
    pub vits: VitsConfig,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: Str,
    pub matcha: MatchaConfig,
    pub kokoro: KokoroConfig,
    pub kitten: KittenConfig,
    pub zipvoice: ZipvoiceConfig,
    pub pocket: PocketConfig,
    pub supertonic: SupertonicConfig,
}

#[repr(C)]
pub(super) struct TtsConfig {
    pub model: TtsModelConfig,
    pub rule_fsts: Str,
    pub max_num_sentences: i32,
    pub rule_fars: Str,
    pub silence_scale: f32,
}

#[repr(C)]
pub(super) struct GenerationConfig {
    pub silence_scale: f32,
    pub speed: f32,
    pub sid: i32,
    pub reference_audio: *const f32,
    pub reference_audio_len: i32,
    pub reference_sample_rate: i32,
    pub reference_text: Str,
    pub num_steps: i32,
    pub extra: Str,
    pub phoneme_codepoints: *const i32,
    pub phoneme_codepoints_lens: *const i32,
    pub phoneme_codepoints_num_sentences: i32,
    pub tokens: *const Str,
    pub tokens_lens: *const i32,
    pub tokens_num_sentences: i32,
}

#[repr(C)]
pub(super) struct GeneratedAudio {
    pub samples: *const f32,
    pub n: i32,
    pub sample_rate: i32,
}

/// Every size, alignment and offset Kumochi depends on, as `(name, value)`: the structs whole,
/// each field Kumochi writes, and the ones it reads. `measure_sherpa_layout` prints the
/// same names from C.
pub(super) const LAYOUT: [(&str, usize); 31] = [
    (
        "sizeof(SherpaOnnxOfflineRecognizerConfig)",
        size_of::<RecognizerConfig>(),
    ),
    (
        "alignof(SherpaOnnxOfflineRecognizerConfig)",
        align_of::<RecognizerConfig>(),
    ),
    (
        "sizeof(SherpaOnnxOfflineModelConfig)",
        size_of::<ModelConfig>(),
    ),
    (
        "sizeof(SherpaOnnxOfflineRecognizerResult)",
        size_of::<RecognizerResult>(),
    ),
    (
        "alignof(SherpaOnnxOfflineRecognizerResult)",
        align_of::<RecognizerResult>(),
    ),
    (
        "offsetof(SherpaOnnxOfflineRecognizerConfig, model_config)",
        std::mem::offset_of!(RecognizerConfig, model_config),
    ),
    (
        "offsetof(SherpaOnnxOfflineRecognizerConfig, decoding_method)",
        std::mem::offset_of!(RecognizerConfig, decoding_method),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, transducer.encoder)",
        std::mem::offset_of!(ModelConfig, transducer.encoder),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, transducer.decoder)",
        std::mem::offset_of!(ModelConfig, transducer.decoder),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, transducer.joiner)",
        std::mem::offset_of!(ModelConfig, transducer.joiner),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, tokens)",
        std::mem::offset_of!(ModelConfig, tokens),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, num_threads)",
        std::mem::offset_of!(ModelConfig, num_threads),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, debug)",
        std::mem::offset_of!(ModelConfig, debug),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, provider)",
        std::mem::offset_of!(ModelConfig, provider),
    ),
    (
        "offsetof(SherpaOnnxOfflineModelConfig, model_type)",
        std::mem::offset_of!(ModelConfig, model_type),
    ),
    (
        "offsetof(SherpaOnnxOfflineRecognizerResult, text)",
        std::mem::offset_of!(RecognizerResult, text),
    ),
    ("sizeof(SherpaOnnxOfflineTtsConfig)", size_of::<TtsConfig>()),
    (
        "sizeof(SherpaOnnxOfflineTtsModelConfig)",
        size_of::<TtsModelConfig>(),
    ),
    (
        "offsetof(SherpaOnnxOfflineTtsModelConfig, num_threads)",
        std::mem::offset_of!(TtsModelConfig, num_threads),
    ),
    (
        "offsetof(SherpaOnnxOfflineTtsModelConfig, debug)",
        std::mem::offset_of!(TtsModelConfig, debug),
    ),
    (
        "offsetof(SherpaOnnxOfflineTtsModelConfig, provider)",
        std::mem::offset_of!(TtsModelConfig, provider),
    ),
    (
        "offsetof(SherpaOnnxOfflineTtsModelConfig, supertonic)",
        std::mem::offset_of!(TtsModelConfig, supertonic),
    ),
    (
        "sizeof(SherpaOnnxGenerationConfig)",
        size_of::<GenerationConfig>(),
    ),
    (
        "offsetof(SherpaOnnxGenerationConfig, speed)",
        std::mem::offset_of!(GenerationConfig, speed),
    ),
    (
        "offsetof(SherpaOnnxGenerationConfig, sid)",
        std::mem::offset_of!(GenerationConfig, sid),
    ),
    (
        "offsetof(SherpaOnnxGenerationConfig, num_steps)",
        std::mem::offset_of!(GenerationConfig, num_steps),
    ),
    (
        "offsetof(SherpaOnnxGenerationConfig, extra)",
        std::mem::offset_of!(GenerationConfig, extra),
    ),
    (
        "sizeof(SherpaOnnxGeneratedAudio)",
        size_of::<GeneratedAudio>(),
    ),
    (
        "offsetof(SherpaOnnxGeneratedAudio, samples)",
        std::mem::offset_of!(GeneratedAudio, samples),
    ),
    (
        "offsetof(SherpaOnnxGeneratedAudio, n)",
        std::mem::offset_of!(GeneratedAudio, n),
    ),
    (
        "offsetof(SherpaOnnxGeneratedAudio, sample_rate)",
        std::mem::offset_of!(GeneratedAudio, sample_rate),
    ),
];

/// The values `LAYOUT` must have on x64, worked out from the header by hand.
const EXPECTED: [usize; 31] = [
    624, 8, 504, 128, 8, 8, 528, 0, 8, 16, 96, 104, 108, 112, 120, 0, 456, 424, 56, 60, 64, 368,
    104, 4, 8, 40, 48, 16, 0, 8, 12,
];

const _: () = {
    let mut i = 0;
    while i < LAYOUT.len() {
        assert!(
            LAYOUT[i].1 == EXPECTED[i],
            "the sherpa-onnx layout drifted from c-api.h"
        );
        i += 1;
    }
};
