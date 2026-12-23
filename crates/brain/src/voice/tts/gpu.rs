use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::time::Instant;

use super::{Speak, TtsError};
use crate::voice::gpu::Resident;
use crate::voice_gpu::{DEADLINES, End, Speech, Spoken, text};

/// How long a loaded, warmed-up voice may take to its first PCM, under the pump's own limit [guess]:
/// a fresh worker's first Speak on the RTX 3090 took 103 ms and its second 52 ms [measured].
const FIRST_PCM_LIMIT: Duration = Duration::from_secs(3);

pub(super) fn frames<'a>(
    voice: &'a Arc<Resident>,
    text: &'a str,
    speak: &'a Speak,
    runtime: Handle,
    mut generation: watch::Receiver<u32>,
) -> impl Iterator<Item = Result<Vec<f32>, TtsError>> + 'a {
    let mut chunks = text::chunks(text);
    let until = Instant::now() + DEADLINES.speak;
    let mut due = until;
    let mut active: Option<Speech> = None;
    // Whether the Speak running has words that made no sound yet.
    let mut silent = false;
    std::iter::from_fn(move || {
        loop {
            if active.is_none() {
                let next = chunks.next()?;
                let Ok(speech) = voice.speak(speak.language, next.to_owned()) else {
                    return Some(Err(TtsError::Synthesis));
                };
                active = Some(speech);
                silent = next.contains(char::is_alphanumeric);
                due = until.min(Instant::now() + FIRST_PCM_LIMIT);
            }
            let speech = active.as_mut().expect("the next chunk has a Speak");
            let next = runtime.block_on(async {
                Some(tokio::select! {
                    biased;
                    _ = generation.wait_for(|g| *g != speak.generation) => return None,
                    () = speak.out.closed() => return None,
                    next = tokio::time::timeout_at(due, speech.next()) => next.ok().flatten().unwrap_or(Err(crate::voice_gpu::GpuVoiceError::WorkerLost)),
                })
            });
            match next? {
                Ok(Spoken::Pcm(pcm)) => {
                    due = until;
                    silent = false;
                    return Some(Ok(pcm
                        .into_iter()
                        .map(|sample| f32::from(sample) / -f32::from(i16::MIN))
                        .collect()));
                }
                Ok(Spoken::Done(end)) => {
                    if speech.low_memory() {
                        voice.give_way_when_idle();
                    }
                    match end {
                        End::Spoken if !silent => active = None,
                        End::Capped => return Some(Err(TtsError::TooLong)),
                        End::Spoken | End::Cancelled | End::Superseded => {
                            return Some(Err(TtsError::Synthesis));
                        }
                    }
                }
                Err(_) => return Some(Err(TtsError::Synthesis)),
            }
        }
    })
}
