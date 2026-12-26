use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::time::Instant;

use super::{Speak, TtsError};
use crate::voice::gpu::{Resident, Speaking};
use crate::voice_gpu::{DEADLINES, End, Spoken, text};

/// After a reply has been heard, wait less than the pump's own limit for first PCM [guess].
const FIRST_PCM_LIMIT: Duration = Duration::from_secs(3);

/// How much audio a reply's first sentence needs before any of it plays, made at least as fast as it
/// plays: so much in at most as long, or the CPU speaks the reply. On an RTX 3090 a free card took
/// about 0.1 s and a full one 2.6 s or more [worked out from first PCM, total time and an even pace].
// shortcut: it judges only the start, so a card that fills up mid-reply can still leave gaps; time
// later sentences too, once a reply can change voice after it was heard.
pub(crate) const OPENING: Duration = Duration::from_millis(400);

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
    let mut active: Option<Speaking<'_>> = None;
    // Whether the Speak running has words that made no sound yet.
    let mut silent = false;
    // The opening's deadline and the samples it still lacks, until it's whole or the text ends.
    let mut opening = speak.opening.map(|limit| {
        (
            until.min(Instant::now() + limit),
            samples(voice.rate, OPENING),
        )
    });
    let mut held = VecDeque::new();
    std::iter::from_fn(move || {
        loop {
            if opening.is_none()
                && let Some(frame) = held.pop_front()
            {
                return Some(Ok(frame));
            }
            if active.is_none() {
                let Some(next) = chunks.next() else {
                    opening.take()?;
                    continue;
                };
                let Ok(speech) = voice.speak(speak.language, next.to_owned()) else {
                    return Some(Err(TtsError::Synthesis));
                };
                active = Some(speech);
                silent = next.contains(char::is_alphanumeric);
                due = opening.map_or_else(
                    || until.min(Instant::now() + FIRST_PCM_LIMIT),
                    |(due, _)| due,
                );
            }
            let speech = active.as_mut().expect("the next chunk has a Speak");
            let next = runtime.block_on(async {
                Some(tokio::select! {
                    biased;
                    _ = generation.wait_for(|g| *g != speak.generation) => return None,
                    () = speak.out.closed() => return None,
                    next = tokio::time::timeout_at(due, speech.next()) => next,
                })
            });
            // `timeout_at` still takes a reply that was ready by the time it was polled, so what
            // came after the opening's deadline is refused here.
            let next = match next? {
                Ok(Some(Ok(spoken))) => Some(spoken),
                Err(_) => None,
                _ => return Some(Err(TtsError::Synthesis)),
            };
            if let Some((_, lacking)) = opening
                && let Some(error) = opening_miss(due, speech, &held, next.as_ref())
            {
                if error == TtsError::SlowOpening {
                    tracing::warn!(lacking, "the GPU voice missed its opening deadline");
                }
                return Some(Err(error));
            }
            let Some(next) = next else {
                return Some(Err(TtsError::Synthesis));
            };
            match next {
                Spoken::Pcm(pcm) => {
                    silent = false;
                    if let Some((_, lacking)) = &mut opening {
                        *lacking = lacking.saturating_sub(pcm.len());
                        if *lacking == 0 {
                            opening = None;
                        }
                    }
                    if opening.is_none() {
                        due = until;
                    }
                    held.push_back(
                        pcm.into_iter()
                            .map(|sample| f32::from(sample) / -f32::from(i16::MIN))
                            .collect(),
                    );
                }
                Spoken::Done(end) => match end {
                    End::Spoken if !silent => active = None,
                    End::Capped => return Some(Err(TtsError::TooLong)),
                    End::Spoken | End::Cancelled | End::Superseded => {
                        return Some(Err(TtsError::Synthesis));
                    }
                },
            }
        }
    })
}

fn opening_miss(
    due: Instant,
    speech: &Speaking<'_>,
    held: &VecDeque<Vec<f32>>,
    next: Option<&Spoken>,
) -> Option<TtsError> {
    if Instant::now() < due {
        None
    } else if next.is_none() && held.is_empty() && speech.behind_cancel {
        Some(TtsError::Cancelling)
    } else {
        Some(TtsError::SlowOpening)
    }
}

fn samples(rate: u32, length: Duration) -> usize {
    let samples = u128::from(rate) * length.as_millis() / 1_000;
    usize::try_from(samples).unwrap_or(usize::MAX)
}

#[tokio::test]
async fn a_first_sample_at_the_opening_deadline_counts_even_behind_a_cancel() {
    use kumochi_protocol::message::SpokenLanguage::English;

    let mut rig = crate::supervise::fixture::start();
    let (commands, _events) = tokio::sync::mpsc::unbounded_channel();
    let voice = crate::voice::gpu::tests::resident(&rig, &commands);
    let first = voice.speak(English, "First.".into()).unwrap();
    let _speak = rig.next().await;
    drop(first);
    let _cancel = rig.next().await;
    let speech = voice.speak(English, "Next.".into()).unwrap();
    tokio::time::pause();
    let due = Instant::now() + OPENING;
    let held = VecDeque::new();
    let first = Spoken::Pcm(vec![1]);
    assert_eq!(opening_miss(due, &speech, &held, Some(&first)), None);
    tokio::time::advance(OPENING).await;
    assert_eq!(
        opening_miss(due, &speech, &held, None),
        Some(TtsError::Cancelling)
    );
    assert_eq!(
        opening_miss(due, &speech, &held, Some(&first)),
        Some(TtsError::SlowOpening)
    );
    rig.actor.abort();
}
