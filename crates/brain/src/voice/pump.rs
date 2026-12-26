//! The brain's one reader of TTS. It holds the current Speak's receiver and forwards audio only
//! while the run's [`Reply`](super::reply::Reply) has granted credit, so forwarded audio never passes
//! the window, and a full channel parks the TTS thread instead of the core loop. A segment's end
//! needs no credit, so a full window never hides it.

#[cfg(test)]
mod tests;

use std::future;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use kumochi_protocol::message::{
    Content, MAX_SEGMENT_SECONDS, RunId, SegmentId, SpeechDispatch, SpokenLanguage,
};
use kumochi_protocol::voice::VoicePart;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::gpu::Resident;
use super::supertonic;
use super::tts::{OPENING, Speak, TtsError, TtsEvent, TtsHandle};

/// TTS events one Speak's channel holds before the TTS thread parks [guess].
const CHANNEL: usize = 4;

// shortcut: five seconds is provisional until first PCM is measured on the current build.
const FIRST_PCM_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutputMode {
    Legacy,
    Conducted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FirstPcmDeadline {
    run: RunId,
    segment: SegmentId,
    generation: u32,
    pub(crate) at: Instant,
}

struct Active {
    segment: SegmentId,
    generation: u32,
    events: mpsc::Receiver<TtsEvent>,
    /// The Supertonic this Speak uses, if it does: once that retires, no more of its audio is
    /// forwarded, however long ago it was made.
    supertonic: Option<Weak<supertonic::Resident>>,
    first_pcm: Option<Instant>,
    /// The rate and text to speak again on the CPU if the GPU fails; `None` once that can't happen.
    retry: Option<(u32, String)>,
}

struct Preview {
    ask: u64,
    until: Instant,
    segment: SegmentId,
    rate: u32,
    text: Content,
}

struct Prepared {
    key: SpeechDispatch,
    rate: u32,
    text: Content,
    until: Instant,
    allowed: bool,
    completion: Option<oneshot::Receiver<Option<TtsError>>>,
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared")
            .field("key", &self.key)
            .field("bytes", &self.text.len())
            .field("allowed", &self.allowed)
            .finish_non_exhaustive()
    }
}

enum Admission {
    Forward,
    Failed(TtsError),
    Expired,
}

impl Prepared {
    async fn admission(&mut self, credit: u64) -> Admission {
        loop {
            tokio::select! {
                biased;
                done = async { self.completion.as_mut().expect("enabled").await }, if self.completion.is_some() => {
                    self.completion = None;
                    match done {
                        Ok(Some(error)) => return Admission::Failed(error),
                        Err(_) => return Admission::Failed(TtsError::Synthesis),
                        Ok(None) => {}
                    }
                }
                () = future::ready(()), if self.allowed && credit > 0 => return Admission::Forward,
                () = tokio::time::sleep_until(self.until), if !self.allowed => return Admission::Expired,
                else => return future::pending().await,
            }
        }
    }
}

pub(crate) struct Pump {
    tts: TtsHandle,
    output: OutputMode,
    /// The run whose speech the pump serves; only a Speak changes it.
    run: Option<RunId>,
    /// The language the run speaks, kept if the setting changes during it.
    language: SpokenLanguage,
    /// The GPU voice the run speaks with, or `None` for the CPU's. Weak: only the voice's owner
    /// keeps it, and its container, alive.
    gpu: Option<Weak<Resident>>,
    /// The CPU voice for what Phonon can't speak, as the runtime last found it. Weak for the same
    /// reason.
    supertonic: Option<Weak<supertonic::Resident>>,
    /// How long a GPU voice has to make a reply's [`OPENING`]: as long as that takes to play.
    opening: Duration,
    /// Whether any of the run's audio was forwarded, after which it never changes voice.
    heard: bool,
    /// Samples the pump may still read: granted minus read. A frame may overshoot it.
    credit: u64,
    preview: Option<Preview>,
    prepared: Option<Prepared>,
    active: Option<Active>,
    /// The one event read ahead: audio waiting for permission or credit.
    held: Option<TtsEvent>,
}

impl std::fmt::Debug for Pump {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pump")
            .field("run", &self.run)
            .field("credit", &self.credit)
            .field(
                "segment",
                &self.active.as_ref().map(|active| active.segment),
            )
            .field("held", &self.held.is_some())
            .field("prepared", &self.prepared)
            .finish_non_exhaustive()
    }
}

impl Pump {
    pub(crate) fn new(tts: TtsHandle) -> Self {
        Self {
            tts,
            output: OutputMode::Legacy,
            run: None,
            language: SpokenLanguage::default(),
            gpu: None,
            supertonic: None,
            opening: OPENING,
            heard: false,
            credit: 0,
            preview: None,
            prepared: None,
            active: None,
            held: None,
        }
    }

    pub(crate) fn set_output(&mut self, output: OutputMode) {
        self.output = output;
    }

    /// Gives a GPU voice `limit` for a reply's opening, however slowly a test runs.
    #[cfg(test)]
    pub(crate) fn set_opening(&mut self, limit: Duration) {
        self.opening = limit;
    }

    /// The voice the next Speaks use for what Phonon can't speak.
    pub(crate) fn set_supertonic(&mut self, voice: Option<&Arc<supertonic::Resident>>) {
        self.supertonic = voice.map(Arc::downgrade);
    }

    /// The TTS handle the pump reads, for loads and unloads.
    pub(crate) fn tts(&self) -> &TtsHandle {
        &self.tts
    }

    /// Hands TTS one segment of `run` at the output `rate`, ending any Speak still held. A run's
    /// first segment sets its language and its voice.
    pub(crate) fn speak(
        &mut self,
        run: RunId,
        segment: SegmentId,
        rate: u32,
        text: String,
        language: SpokenLanguage,
        available_gpu: Option<Arc<Resident>>,
    ) {
        let available_gpu = available_gpu.filter(|gpu| gpu.usable());
        self.serve(run, language, available_gpu.as_ref());
        self.stop();
        self.dispatch(segment, rate, text, None);
    }

    pub(crate) fn prepare(&mut self, key: SpeechDispatch, rate: u32, text: Content) -> bool {
        if !self.serves(key.run) || !self.heard || self.output != OutputMode::Conducted {
            return false;
        }
        let (tx, rx) = oneshot::channel();
        self.prepared = Some(Prepared {
            key,
            rate,
            text: text.clone(),
            until: Instant::now() + Duration::from_secs(u64::from(MAX_SEGMENT_SECONDS)),
            allowed: false,
            completion: Some(rx),
        });
        self.dispatch(key.segment, rate, text.into_string(), Some(tx));
        true
    }

    pub(crate) fn preparing(&self) -> bool {
        self.active.is_some() && self.prepared.as_ref().is_some_and(|p| !p.allowed)
    }

    pub(crate) fn release(&mut self, key: SpeechDispatch) {
        let Some(mut prepared) = self.prepared.take_if(|p| p.key == key) else {
            return;
        };
        if self.active.is_some() {
            prepared.allowed = true;
            self.prepared = Some(prepared);
        } else {
            self.dispatch(
                key.segment,
                prepared.rate,
                prepared.text.into_string(),
                None,
            );
        }
    }

    pub(crate) fn wait_for_gpu(
        &mut self,
        run: RunId,
        segment: SegmentId,
        rate: u32,
        text: Content,
        language: SpokenLanguage,
        ask: u64,
    ) {
        self.serve(run, language, None);
        self.preview = Some(Preview {
            ask,
            until: Instant::now() + OPENING,
            segment,
            rate,
            text,
        });
    }

    pub(crate) fn waiting_for_gpu(&self) -> Option<u64> {
        self.preview.as_ref().map(|preview| preview.ask)
    }

    pub(crate) fn start_preview(&mut self, gpu: Option<Arc<Resident>>) {
        if let Some(preview) = self.preview.take() {
            self.gpu = gpu
                .filter(|_| Instant::now() < preview.until)
                .as_ref()
                .map(Arc::downgrade);
            self.dispatch(
                preview.segment,
                preview.rate,
                preview.text.into_string(),
                None,
            );
        }
    }

    fn dispatch(
        &mut self,
        segment: SegmentId,
        rate: u32,
        text: String,
        completion: Option<oneshot::Sender<Option<TtsError>>>,
    ) {
        let retry = (self.gpu.is_some() && !self.heard).then(|| (rate, text.clone()));
        let (out, events) = mpsc::channel(CHANNEL);
        let generation = self.tts.generation();
        // A lost GPU voice or a busy owner drops the Speak, which closes `events`: the segment
        // fails like any stream that ends early.
        let mut supertonic = None;
        let dispatched = match self.gpu.as_ref().map(Weak::upgrade) {
            Some(None) => {
                tracing::warn!("the reply's GPU voice is gone; the segment fails");
                false
            }
            gpu => {
                let gpu = gpu.flatten();
                supertonic = self
                    .supertonic
                    .clone()
                    .filter(|_| gpu.is_none() && self.language != SpokenLanguage::English);
                let speak = Speak {
                    segment: segment.0,
                    generation,
                    rate,
                    text,
                    language: self.language,
                    out,
                    completion,
                    gpu,
                    opening: retry.is_some().then_some(self.opening),
                    supertonic: supertonic.as_ref().and_then(Weak::upgrade),
                };
                let sent = self.tts.try_speak(speak).is_ok();
                if !sent {
                    tracing::warn!("tts was busy; the segment fails");
                }
                sent
            }
        };
        self.active = Some(Active {
            segment,
            generation,
            events,
            supertonic,
            first_pcm: (dispatched && self.output == OutputMode::Conducted)
                .then(|| Instant::now() + FIRST_PCM_LIMIT),
            retry,
        });
    }

    /// Lets the pump forward `samples` more of `run`'s audio. Credit for a run the pump doesn't
    /// serve, such as a late one from a run already replaced, changes nothing.
    pub(crate) fn credit(&mut self, run: RunId, samples: u64) {
        if self.run == Some(run) {
            self.credit = self.credit.saturating_add(samples);
        }
    }

    /// Stops `run`'s current Speak; credit stays for its next one.
    pub(crate) fn cancel(&mut self, run: RunId) {
        if self.run == Some(run) {
            self.stop();
        }
    }

    /// Stops `run`'s speech for good.
    pub(crate) fn revoke(&mut self, run: RunId) {
        if self.run == Some(run) {
            self.stop();
            self.credit = 0;
        }
    }

    pub(crate) fn first_pcm_deadline(&self) -> Option<FirstPcmDeadline> {
        let active = self.active.as_ref()?;
        Some(FirstPcmDeadline {
            run: self.run?,
            segment: active.segment,
            generation: active.generation,
            at: active.first_pcm?,
        })
    }

    pub(crate) fn expire_first_pcm(&mut self, due: FirstPcmDeadline) -> Option<(RunId, SegmentId)> {
        if Instant::now() < due.at || self.first_pcm_deadline() != Some(due) {
            return None;
        }
        let active = self.active.as_mut()?;
        active.first_pcm = None;
        if self.held.is_some() {
            return None;
        }
        // try_recv can park behind a sender that claimed a slot but hasn't published it.
        let event = std::pin::pin!(tokio::task::unconstrained(active.events.recv()))
            .poll(&mut Context::from_waker(Waker::noop()));
        self.held = Some(match event {
            Poll::Ready(Some(event)) => event,
            Poll::Ready(None) => closed(due.segment),
            Poll::Pending => {
                self.active = None;
                self.prepared = None;
                if self.tts.generation() == due.generation {
                    self.tts.cancel();
                }
                return Some((due.run, due.segment));
            }
        });
        None
    }

    /// The next TTS event for the run served. Audio waits for credit; `Done`, a failure, or a
    /// stream that closes without `Done` (a synthesis failure) don't. A failure supersedes
    /// still-private audio. A GPU failure before any of the run's audio was forwarded isn't one of
    /// them: the CPU speaks that segment again, and the rest of the run. Any later one is
    /// [`TtsError::GpuVoice`], which ends the run's speech. Pending while there's nothing to
    /// forward; it's cancel-safe.
    pub(crate) async fn next(&mut self) -> (RunId, TtsEvent) {
        if let Some(preview) = &self.preview {
            tokio::time::sleep_until(preview.until).await;
            self.start_preview(None);
        }
        loop {
            let (Some(run), Some(active)) = (self.run, self.active.as_mut()) else {
                return future::pending().await;
            };
            if self.held.is_none() {
                let event = active
                    .events
                    .recv()
                    .await
                    .unwrap_or_else(|| closed(active.segment));
                active.first_pcm = None;
                self.held = Some(event);
            }
            if let Some(prepared) = &mut self.prepared {
                if matches!(self.held, Some(TtsEvent::Pcm { .. })) {
                    let admission =
                        tokio::task::unconstrained(prepared.admission(self.credit)).await;
                    let lost = self.tts.generation() != active.generation
                        || self
                            .gpu
                            .as_ref()
                            .is_some_and(|gpu| gpu.upgrade().is_none_or(|gpu| !gpu.usable()));
                    match admission {
                        Admission::Failed(error) => {
                            self.held = Some(TtsEvent::Failed {
                                segment: active.segment.0,
                                error,
                            });
                        }
                        _ if lost => self.held = Some(closed(active.segment)),
                        Admission::Expired => {
                            self.active = None;
                            self.held = None;
                            self.tts.cancel();
                            continue;
                        }
                        Admission::Forward => {}
                    }
                }
                self.prepared = None;
            }
            if matches!(self.held, Some(TtsEvent::Pcm { .. })) {
                let retired = |voice: &Weak<supertonic::Resident>| {
                    voice.upgrade().is_none_or(|voice| !voice.usable())
                };
                if active.supertonic.as_ref().is_some_and(retired) {
                    let segment = active.segment;
                    self.stop();
                    return (run, closed(segment));
                }
                if self.credit == 0 {
                    return future::pending().await;
                }
            }
            let mut event = self.held.take().expect("an event was just held");
            match &mut event {
                TtsEvent::Pcm { samples, .. } => {
                    if !self.heard
                        && let Some(voice) = self.gpu.as_ref().and_then(Weak::upgrade)
                    {
                        voice.admission().missed_opening = false;
                    }
                    self.heard = true;
                    active.retry = None;
                    let read = u64::try_from(samples.len()).unwrap_or(u64::MAX);
                    self.credit = self.credit.saturating_sub(read);
                }
                TtsEvent::Done { .. } => self.active = None,
                TtsEvent::Failed { error, .. } => {
                    let (segment, retry) = (active.segment, active.retry.take());
                    self.active = None;
                    if let Some((rate, text)) = retry {
                        tracing::warn!("the GPU voice failed before any sound; the CPU speaks");
                        self.gpu = None;
                        self.dispatch(segment, rate, text, None);
                        continue;
                    }
                    if self.gpu.is_some() {
                        *error = TtsError::GpuVoice;
                    }
                }
            }
            return (run, event);
        }
    }

    pub(crate) fn serves(&self, run: RunId) -> bool {
        self.run == Some(run)
    }

    /// The run whose speech removing `part` stops: it speaks with that voice, or in a language
    /// spoken only while that voice is installed.
    pub(crate) fn needing(&self, part: VoicePart) -> Option<RunId> {
        let needs = part == VoicePart::speaking(self.language)
            || part == VoicePart::SpokenRepliesGpu && self.gpu.is_some();
        self.run.filter(|_| needs)
    }

    fn serve(
        &mut self,
        run: RunId,
        language: SpokenLanguage,
        available_gpu: Option<&Arc<Resident>>,
    ) {
        if self.run != Some(run) {
            self.stop();
            self.run = Some(run);
            self.language = language;
            self.gpu = available_gpu.map(Arc::downgrade);
            self.heard = false;
            self.credit = 0;
        }
    }

    /// Moves TTS's generation and drops the receiver and any held event, which fences every
    /// event still coming.
    fn stop(&mut self) {
        self.preview = None;
        self.prepared = None;
        self.held = None;
        if self.active.take().is_some() {
            self.tts.cancel();
        }
    }
}

fn closed(segment: SegmentId) -> TtsEvent {
    TtsEvent::Failed {
        segment: segment.0,
        error: TtsError::Synthesis,
    }
}
