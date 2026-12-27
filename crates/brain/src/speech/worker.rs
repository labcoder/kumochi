use std::borrow::Borrow;
use std::io;
use std::panic::AssertUnwindSafe;
use std::sync::{Mutex, mpsc};
use std::thread::{Scope, ScopedJoinHandle};

use kumochi_protocol::frame::FrameError;
#[cfg(not(speech_leaf_fixture))]
use kumochi_protocol::message::SpokenLanguage;

use super::reply;
#[cfg(all(test, windows))]
use super::staged::loaded;
use super::supervisor::Speech;
use super::wire::{SpeechReply, SpeechRequest, check_audio};
#[cfg(not(speech_leaf_fixture))]
use crate::platform::sherpa::Voice;
use crate::platform::sherpa::{Models, NativeError, Recognizer, Sherpa};
#[cfg(all(test, windows))]
use crate::supervise::write_message;
use crate::supervise::{Kind as _, read_request};

/// The warm-up decode at load: one second of silence at 16 kHz [S5].
const PREWARM_RATE: u32 = 16_000;
static PREWARM: [i16; 16_000] = [0; 16_000];

#[cfg(not(speech_leaf_fixture))]
/// What a voice speaks at load, unheard, so its first real words don't wait for that.
const VOICE_WARM_UP: &str = "Hola.";

pub(crate) type Next = Option<(u64, SpeechRequest)>;

/// Every native call runs inside one fail-stop boundary. sherpa-onnx's functions are declared
/// `C-unwind`, so a C++ exception that escapes one unwinds into Rust in a defined way; a release
/// build (`panic = "abort"`) aborts there, and a debug build either aborts or lands here. Here
/// the process aborts at once, without looking at or dropping what unwound and without serving
/// another request on that native state. A Rust panic ends the same way, after the location-only
/// panic hook logs where.
pub(crate) fn fail_stop<T>(work: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(AssertUnwindSafe(work)) {
        Ok(served) => served,
        Err(_) => std::process::abort(),
    }
}

/// Answers the unload that ended a model, now that it's freed; any other request is next.
pub(super) fn freed(
    input: &mut impl io::Read,
    output: &Mutex<impl io::Write>,
    next: Next,
) -> Result<Next, FrameError> {
    match next {
        Some((id, SpeechRequest::Unload)) => {
            send(output, id, &SpeechReply::Unloaded)?;
            read(input)
        }
        next => Ok(next),
    }
}

pub(crate) fn loaded_with<W: io::Write + Send, S: Borrow<Sherpa>>(
    input: &mut impl io::Read,
    output: &Mutex<W>,
    id: u64,
    models: &Models,
    load: impl FnOnce() -> Result<S, NativeError>,
) -> Result<Next, FrameError> {
    let sherpa = match load() {
        Ok(sherpa) => sherpa,
        Err(error) => {
            send(output, id, &SpeechReply::Failed(error))?;
            return read(input);
        }
    };
    let created = sherpa.borrow().recognizer(models);
    if created.is_err() {
        let error = created.map(drop).expect_err("recognizer creation failed");
        drop(sherpa);
        send(output, id, &SpeechReply::Failed(error))?;
        return read(input);
    }
    let recognizer = created.expect("recognizer creation succeeded");
    if let Err(error) = recognizer.decode(PREWARM_RATE, &PREWARM) {
        drop(recognizer);
        drop(sherpa);
        send(output, id, &SpeechReply::Failed(error))?;
        return read(input);
    }
    send(output, id, &SpeechReply::Loaded)?;
    let next = std::thread::scope(|scope| {
        let mut slots = Slots::new(scope);
        loop {
            match read(input) {
                Ok(Some((id, SpeechRequest::Decode { rate, pcm }))) => {
                    let recognizer = &recognizer;
                    if slots
                        .start(move || send(output, id, &decode(recognizer, rate, &pcm)))
                        .is_err()
                    {
                        send(output, id, &SpeechReply::Failed(NativeError::Decode))?;
                    }
                }
                #[cfg(not(speech_leaf_fixture))]
                Ok(Some((id, SpeechRequest::Speak { .. }))) => {
                    send(output, id, &SpeechReply::NotLoaded)?;
                }
                #[cfg(all(windows, debug_assertions))]
                Ok(Some((id, SpeechRequest::Fault(fault)))) => {
                    if slots
                        .start(move || {
                            super::staged::inject(
                                fault,
                                &mut *output.lock().expect("worker output"),
                                id,
                            )
                        })
                        .is_err()
                    {
                        send(output, id, &SpeechReply::Failed(NativeError::Decode))?;
                    }
                }
                next => {
                    slots.drain();
                    return next;
                }
            }
        }
    });
    drop(recognizer);
    drop(sherpa);
    freed(input, output, next?)
}

#[cfg(not(speech_leaf_fixture))]
/// [`loaded_with`] for a voice. It speaks one request at a time, on this thread.
pub(crate) fn voiced<W: io::Write, S: Borrow<Sherpa>>(
    input: &mut impl io::Read,
    output: &Mutex<W>,
    id: u64,
    models: &std::path::Path,
    load: impl FnOnce() -> Result<S, NativeError>,
) -> Result<Next, FrameError> {
    let sherpa = match load() {
        Ok(sherpa) => sherpa,
        Err(error) => {
            send(output, id, &SpeechReply::Failed(error))?;
            return read(input);
        }
    };
    let warm = sherpa.borrow().voice(models).and_then(|voice| {
        voice
            .speak(VOICE_WARM_UP, SpokenLanguage::Spanish)
            .map(|_| voice)
    });
    if warm.is_err() {
        let error = warm.map(drop).expect_err("the voice failed");
        drop(sherpa);
        send(output, id, &SpeechReply::Failed(error))?;
        return read(input);
    }
    let voice = warm.expect("the voice is warm");
    send(output, id, &SpeechReply::Loaded)?;
    let next = loop {
        match read(input)? {
            Some((id, SpeechRequest::Speak { text, language })) => {
                send(output, id, &spoken(&voice, &text, language))?;
            }
            Some((id, SpeechRequest::Decode { .. })) => {
                send(output, id, &SpeechReply::NotLoaded)?;
            }
            #[cfg(all(windows, debug_assertions))]
            Some((id, SpeechRequest::Fault(fault))) => {
                super::staged::inject(fault, &mut *output.lock().expect("worker output"), id)?;
            }
            next => break next,
        }
    };
    drop(voice);
    drop(sherpa);
    freed(input, output, next)
}

#[cfg(not(speech_leaf_fixture))]
fn spoken(voice: &Voice<'_>, text: &str, language: SpokenLanguage) -> SpeechReply {
    match voice.speak(text, language) {
        Ok((rate, samples)) => SpeechReply::Spoken {
            rate,
            pcm: samples
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect(),
        },
        Err(error) => SpeechReply::Failed(error),
    }
}

struct Slots<'scope, 'env> {
    scope: &'scope Scope<'scope, 'env>,
    running: [Option<ScopedJoinHandle<'scope, ()>>; 2],
    free: mpsc::SyncSender<usize>,
    freed: mpsc::Receiver<usize>,
}

impl<'scope, 'env> Slots<'scope, 'env> {
    fn new(scope: &'scope Scope<'scope, 'env>) -> Self {
        let (free, freed) = mpsc::sync_channel(2);
        Self {
            scope,
            running: [None, None],
            free,
            freed,
        }
    }

    fn start(
        &mut self,
        work: impl FnOnce() -> Result<(), FrameError> + Send + 'scope,
    ) -> io::Result<()> {
        let slot = self
            .running
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| self.reap());
        let free = self.free.clone();
        self.running[slot] = Some(
            std::thread::Builder::new()
                .name("speech-decode".into())
                .spawn_scoped(self.scope, move || {
                    fail_stop(|| {
                        if work().is_err() || free.send(slot).is_err() {
                            std::process::abort();
                        }
                    });
                })?,
        );
        Ok(())
    }

    fn reap(&mut self) -> usize {
        let slot = self
            .freed
            .recv()
            .expect("live decode slots publish completion");
        if self.running[slot]
            .take()
            .expect("the completed slot is occupied")
            .join()
            .is_err()
        {
            std::process::abort();
        }
        slot
    }

    fn drain(&mut self) {
        while self.running.iter().any(Option::is_some) {
            self.reap();
        }
    }
}

pub(crate) fn send(
    output: &Mutex<impl io::Write>,
    id: u64,
    value: &SpeechReply,
) -> Result<(), FrameError> {
    reply(&mut *output.lock().expect("worker output"), id, value)
}

#[cfg(test)]
#[cfg(windows)]
#[path = "worker_tests.rs"]
mod tests;

/// The audio is checked again here: the worker trusts no request.
fn decode(recognizer: &Recognizer<'_>, rate: u32, pcm: &[u8]) -> SpeechReply {
    let (pairs, odd) = pcm.as_chunks::<2>();
    if !odd.is_empty() || check_audio(rate, pairs.len()).is_err() {
        return SpeechReply::Failed(NativeError::Input);
    }
    let samples: Vec<i16> = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    match recognizer.decode(rate, &samples) {
        Ok(text) => SpeechReply::Text(text),
        Err(error) => SpeechReply::Failed(error),
    }
}

pub(crate) fn read(input: &mut impl io::Read) -> Result<Next, FrameError> {
    read_request(input, Speech::MAX_REQUEST)
}
