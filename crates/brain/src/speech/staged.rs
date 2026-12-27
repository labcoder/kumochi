use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kumochi_protocol::frame::FrameError;

#[cfg(debug_assertions)]
use super::reply;
use super::reply_unloaded;
use super::wire::{SpeechReply, SpeechRequest};
use super::worker::{Next, fail_stop, loaded_with, read, send, voiced};
use crate::platform::sherpa::{NativeError, Sherpa, c_path, staging_root};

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
