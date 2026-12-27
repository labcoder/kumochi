use tokio::runtime::Handle;
use tokio::sync::watch;

use super::{Speak, TtsError};
use crate::voice::supertonic::Resident;
use crate::voice_gpu::text;

/// The most text one Speak carries [guess]. Nothing sounds until all of it is made, and a Stop
/// can't interrupt it, so a longer sentence is cut at a clause: 160 bytes is about 10 s of speech.
const MAX_CHUNK_BYTES: usize = 160;

/// Each chunk of `text`, spoken whole and handed on in 100 ms frames.
pub(super) fn frames<'a>(
    voice: &'a Resident,
    text: &'a str,
    speak: &'a Speak,
    runtime: Handle,
    mut generation: watch::Receiver<u32>,
) -> impl Iterator<Item = Result<Vec<f32>, TtsError>> + 'a {
    let mut chunks = text::split(text, MAX_CHUNK_BYTES, char::len_utf8)
        .filter(|chunk| chunk.contains(char::is_alphanumeric))
        .enumerate();
    let rate = usize::try_from(voice.rate).unwrap_or(usize::MAX);
    let mut pcm = Vec::new();
    let mut at = 0;
    std::iter::from_fn(move || {
        while at == pcm.len() {
            let (index, next) = chunks.next()?;
            let spoken = runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = generation.wait_for(|g| *g != speak.generation) => None,
                    () = speak.out.closed() => None,
                    spoken = voice.speak(next.to_owned(), speak.language) => Some(spoken),
                }
            })?;
            let Ok(samples) = spoken else {
                return Some(Err(TtsError::Synthesis));
            };
            pcm = samples;
            at = if index == 0 {
                pcm.iter()
                    .position(|s| s.unsigned_abs() > 98)
                    .unwrap_or(0)
                    .saturating_sub(rate / 20)
            } else {
                0
            };
        }
        let end = (at + rate / 10).min(pcm.len());
        let frame = pcm[at..end]
            .iter()
            .map(|&sample| f32::from(sample) / -f32::from(i16::MIN))
            .collect();
        at = end;
        Some(Ok(frame))
    })
}
