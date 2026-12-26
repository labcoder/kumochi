use std::borrow::Borrow;
use std::io;
use std::panic::AssertUnwindSafe;
use std::sync::{Mutex, mpsc};
use std::thread::{Scope, ScopedJoinHandle};

use kumochi_protocol::frame::FrameError;
#[cfg(all(test, windows))]
use kumochi_protocol::message::SpokenLanguage;

use super::reply;
#[cfg(all(test, windows))]
use super::staged::{loaded, voiced};
use super::supervisor::Speech;
use super::wire::{SpeechReply, SpeechRequest, check_audio};
use crate::platform::sherpa::{Models, NativeError, Recognizer, Sherpa};
#[cfg(all(test, windows))]
use crate::supervise::write_message;
use crate::supervise::{Kind as _, read_request};

/// The warm-up decode at load: one second of silence at 16 kHz [S5].
const PREWARM_RATE: u32 = 16_000;
static PREWARM: [i16; 16_000] = [0; 16_000];

pub(super) type Next = Option<(u64, SpeechRequest)>;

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

pub(super) fn loaded_with<W: io::Write + Send, S: Borrow<Sherpa>>(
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

pub(super) fn send(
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

pub(super) fn read(input: &mut impl io::Read) -> Result<Next, FrameError> {
    read_request(input, Speech::MAX_REQUEST)
}
