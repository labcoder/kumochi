use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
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
        let support = kumochi_storage::application_support_dir()
            .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let models = models(&support, &seat.speech_lock_path()?)?;
        let mut resident = None;
        requests(
            &mut io::stdin().lock(),
            &Mutex::new(crate::platform::raw_stdout()?),
            &models,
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

fn models(support: &Path, lock: &Path) -> io::Result<PathBuf> {
    if lock != support.join(helpers_name(DATA_DIR)) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(lock.with_file_name(DATA_DIR).join(MODELS_DIR))
}

fn requests<R: Read, W: Write + Send>(
    input: &mut R,
    output: &Mutex<W>,
    root: &Path,
    mut load: impl FnMut(&mut R, &Mutex<W>, u64, SpeechUse, &Path) -> Result<Next, FrameError>,
) -> Result<(), FrameError> {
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
