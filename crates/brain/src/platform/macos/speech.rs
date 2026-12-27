use std::io::{self, Read, Write};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kumochi_protocol::constants::DATA_DIR;
use kumochi_protocol::frame::FrameError;
use kumochi_protocol::voice::{MODELS_DIR, VoicePart};

use super::instance::helpers_name;
use super::leaf;
use super::speech_package::Package;
use crate::platform::speech_wire::{SpeechReply, SpeechRequest, SpeechUse};
use crate::platform::unix::process::LeafRole;
use crate::speech::worker::{self, Next};

/// Serves a supervised speech worker on its inherited streams, without opening a log.
///
/// # Errors
/// Refuses unsupported builds, a bad package, a changed role or an invalid stream.
pub fn serve_speech_leaf(socket: OwnedFd) -> Result<(), FrameError> {
    if crate::platform::speech_mode() != crate::platform::SpeechMode::Leaf {
        return Err(io::Error::from(io::ErrorKind::Unsupported).into());
    }
    let seat = leaf::admit(LeafRole::Speech, socket);
    worker::fail_stop(|| {
        let mut resident = None;
        requests(
            &mut io::stdin().lock(),
            &Mutex::new(crate::platform::raw_stdout()?),
            || {
                let support = kumochi_storage::application_support_dir()
                    .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
                models(&support, seat.speech_lock()?)
            },
            |input, output, id, purpose, part| {
                let sherpa = match &resident {
                    Some(pair) => pair,
                    None => resident.insert(
                        Package::authenticate(&seat)
                            .and_then(Package::load)
                            .map_err(|error| {
                                io::Error::new(io::ErrorKind::PermissionDenied, error)
                            })?,
                    ),
                };
                match purpose {
                    SpeechUse::Input => worker::loaded_with(input, output, id, part, || Ok(sherpa)),
                    SpeechUse::Voice => worker::voiced(input, output, id, part, || Ok(sherpa)),
                }
            },
        )
    })
}

fn models(support: &Path, lock: BorrowedFd<'_>) -> io::Result<PathBuf> {
    let held = rustix::fs::fstat(lock)?;
    let named = rustix::fs::lstat(support.join(helpers_name(DATA_DIR)))?;
    if held.st_nlink != 1 || (held.st_dev, held.st_ino) != (named.st_dev, named.st_ino) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(support.join(DATA_DIR).join(MODELS_DIR))
}

fn requests<R: Read, W: Write + Send>(
    input: &mut R,
    output: &Mutex<W>,
    resolve: impl FnOnce() -> io::Result<PathBuf>,
    mut load: impl FnMut(&mut R, &Mutex<W>, u64, SpeechUse, &Path) -> Result<Next, FrameError>,
) -> Result<(), FrameError> {
    let root = std::cell::LazyCell::new(resolve);
    let mut bound = None;
    let mut next = worker::read(input)?;
    while let Some((id, request)) = next {
        let (purpose, natives, models) = match request {
            SpeechRequest::Load { natives, models } => (SpeechUse::Input, natives, models),
            SpeechRequest::LoadVoice { natives, models } => (SpeechUse::Voice, natives, models),
            SpeechRequest::Decode { .. } | SpeechRequest::Speak { .. } => {
                worker::send(output, id, &SpeechReply::NotLoaded)?;
                next = worker::read(input)?;
                continue;
            }
            SpeechRequest::Unload => {
                worker::send(output, id, &SpeechReply::Unloaded)?;
                next = worker::read(input)?;
                continue;
            }
            #[cfg(debug_assertions)]
            SpeechRequest::Fault(_) => {
                return Err(io::Error::from(io::ErrorKind::InvalidData).into());
            }
        };
        if !natives.as_os_str().is_empty()
            || !models.as_os_str().is_empty()
            || *bound.get_or_insert(purpose) != purpose
        {
            return Err(io::Error::from(io::ErrorKind::InvalidData).into());
        }
        let root = root.as_ref().map_err(|e| io::Error::from(e.kind()))?;
        let part = match purpose {
            SpeechUse::Input => VoicePart::SpeechInput,
            SpeechUse::Voice => VoicePart::SpokenRepliesMultilingual,
        };
        next = load(input, output, id, purpose, &root.join(part.dir()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
