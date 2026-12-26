use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kumochi_protocol::frame::FrameError;
use kumochi_protocol::message::SpokenLanguage;

#[cfg(debug_assertions)]
use super::reply;
use super::reply_unloaded;
use super::wire::{SpeechReply, SpeechRequest};
use super::worker::{Next, fail_stop, freed, loaded_with, read, send};
use crate::platform::sherpa::{NativeError, Sherpa, Voice, c_path, staging_root};

/// What a voice speaks at load, unheard, so its first real words don't wait for that.
const VOICE_WARM_UP: &str = "Hola.";

/// Serves stdin/stdout after the caller initializes content-free logging.
///
/// # Errors
/// Returns a framing or transport failure, never request contents.
pub(crate) fn serve() -> Result<(), FrameError> {
    crate::platform::quiet_failures();
    fail_stop(serve_requests)
}

fn serve_requests() -> Result<(), FrameError> {
    let mut input = io::stdin().lock();
    let output = Mutex::new(io::stdout());
    let mut next = read(&mut input)?;
    while let Some((id, request)) = next {
        next = match request {
            SpeechRequest::Load { natives, models } => {
                loaded(&mut input, &output, id, &natives, &models, staging_root)?
            }
            SpeechRequest::LoadVoice { natives, models } => {
                voiced(&mut input, &output, id, &models, || {
                    natives_for(&natives, &models, staging_root)
                })?
            }
            SpeechRequest::Decode { .. } | SpeechRequest::Speak { .. } => {
                send(&output, id, &SpeechReply::NotLoaded)?;
                read(&mut input)?
            }
            SpeechRequest::Unload => {
                reply_unloaded(&mut *output.lock().expect("worker output"), id)?;
                read(&mut input)?
            }
            #[cfg(debug_assertions)]
            SpeechRequest::Fault(fault) => {
                inject(fault, &mut *output.lock().expect("worker output"), id)?;
                read(&mut input)?
            }
        };
    }
    Ok(())
}

/// Loads, answers, then serves decodes until the pipe closes or a request needs the model gone:
/// an unload is answered after the natives are freed, and another load is handed back to run
/// after them.
pub(super) fn loaded<W: io::Write + Send>(
    input: &mut impl io::Read,
    output: &Mutex<W>,
    id: u64,
    natives: &Path,
    models: &Path,
    root: impl FnOnce() -> Result<PathBuf, NativeError>,
) -> Result<Next, FrameError> {
    loaded_with(input, output, id, models, || {
        natives_for(natives, models, root)
    })
}

/// Refuses a models path the C API can't take before staging or loading anything.
fn natives_for(
    natives: &Path,
    models: &Path,
    root: impl FnOnce() -> Result<PathBuf, NativeError>,
) -> Result<Sherpa, NativeError> {
    c_path(models)?;
    Sherpa::load(natives, &root()?)
}

/// [`loaded`] for a voice. It speaks one request at a time, on this thread.
pub(super) fn voiced<W: io::Write>(
    input: &mut impl io::Read,
    output: &Mutex<W>,
    id: u64,
    models: &Path,
    load: impl FnOnce() -> Result<Sherpa, NativeError>,
) -> Result<Next, FrameError> {
    let sherpa = match load() {
        Ok(sherpa) => sherpa,
        Err(error) => {
            send(output, id, &SpeechReply::Failed(error))?;
            return read(input);
        }
    };
    let warm = sherpa.voice(models).and_then(|voice| {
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
            #[cfg(debug_assertions)]
            Some((id, SpeechRequest::Fault(fault))) => {
                inject(fault, &mut *output.lock().expect("worker output"), id)?;
            }
            next => break next,
        }
    };
    drop(voice);
    drop(sherpa);
    freed(input, output, next)
}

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

#[cfg(debug_assertions)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "explicit dev-only panic-hook fixture"
)]
pub(super) fn inject(
    fault: super::SpeechFault,
    output: &mut impl io::Write,
    id: u64,
) -> Result<(), FrameError> {
    use super::SpeechFault;
    match fault {
        SpeechFault::Hang => loop {
            std::thread::park();
        },
        SpeechFault::Crash => std::process::exit(1),
        SpeechFault::Abort => std::process::abort(),
        SpeechFault::AccessViolation => crate::platform::raise_access_violation(),
        SpeechFault::Garbage => {
            output.write_all(&[0xff; 4])?;
            output.flush()?;
            Ok(())
        }
        SpeechFault::Panic => panic!("private speech fault payload"),
        SpeechFault::Throw(path) => {
            let missed = match crate::platform::call_throwing_export(&path) {
                Err(_) => NativeError::Load,
                Ok(()) => NativeError::Decode,
            };
            reply(output, id, &SpeechReply::Failed(missed))
        }
    }
}
