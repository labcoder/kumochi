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
    let mut chunks = text::split(text, MAX_CHUNK_BYTES, char::len_utf8);
    let frame = usize::try_from(voice.rate / 10).unwrap_or(usize::MAX);
    let mut pcm = Vec::new().into_iter();
    std::iter::from_fn(move || {
        while pcm.len() == 0 {
            let next = chunks.find(|chunk| chunk.contains(char::is_alphanumeric))?;
            let spoken = runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = generation.wait_for(|g| *g != speak.generation) => None,
                    () = speak.out.closed() => None,
                    spoken = voice.speak(next.to_owned(), speak.language) => Some(spoken),
                }
            })?;
            match spoken {
                Ok(samples) => pcm = samples.into_iter(),
                Err(_) => return Some(Err(TtsError::Synthesis)),
            }
        }
        Some(Ok(pcm
            .by_ref()
            .take(frame)
            .map(|sample| f32::from(sample) / -f32::from(i16::MIN))
            .collect()))
    })
}
