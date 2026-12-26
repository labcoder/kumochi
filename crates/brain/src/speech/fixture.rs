use std::io::{self, Read, Write};
use std::sync::Mutex;

use kumochi_protocol::frame::FrameError;

use super::supervisor::Speech;
use super::wire::{NativeError, SpeechReply, SpeechRequest};
use super::{reply_unloaded, worker};
use crate::platform::sherpa::{Models, Sherpa};
use crate::supervise::{Kind as _, read_request};

pub(crate) fn serve(
    input: &mut impl Read,
    output: &mut (impl Write + Send),
    check: impl FnOnce() -> Result<Option<Sherpa>, NativeError>,
    models: impl FnOnce() -> io::Result<Models>,
) -> Result<(), FrameError> {
    let Some((id, request)) = read_request(input, Speech::MAX_REQUEST)? else {
        return Err(FrameError::Io(io::ErrorKind::InvalidData.into()));
    };
    let unload = matches!(request, SpeechRequest::Unload);
    if !(unload || cfg!(feature = "speech-leaf-libraries") && fixed_load(&request)) {
        return Err(FrameError::Io(io::ErrorKind::InvalidData.into()));
    }
    let resident = check()
        .map_err(|error| FrameError::Io(io::Error::new(io::ErrorKind::PermissionDenied, error)))?;
    if unload {
        reply_unloaded(output, id)?;
        if input.read(&mut [0])? != 0 {
            return Err(FrameError::Io(io::ErrorKind::InvalidData.into()));
        }
        return Ok(());
    }
    let sherpa = resident.ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))?;
    let models = models()?;
    let output = Mutex::new(output);
    let mut next = Some((id, request));
    while let Some((id, request)) = next {
        if fixed_load(&request) {
            next = worker::loaded_with(input, &output, id, &models, || Ok(&sherpa))?;
            continue;
        }
        let response = match request {
            SpeechRequest::Decode { .. } => SpeechReply::NotLoaded,
            SpeechRequest::Unload => SpeechReply::Unloaded,
            _ => return Err(FrameError::Io(io::ErrorKind::InvalidData.into())),
        };
        worker::send(&output, id, &response)?;
        next = worker::read(input)?;
    }
    Ok(())
}

fn fixed_load(request: &SpeechRequest) -> bool {
    matches!(request, SpeechRequest::Load { natives, models }
        if natives.as_os_str().is_empty() && models.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::wire::{SpeechFault, SpeechReply};
    use crate::supervise::write_message;

    const NO_BYTES: [u8; 0] = [];

    fn frame(request: &SpeechRequest) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_message(&mut bytes, 7, request, Speech::MAX_REQUEST).unwrap();
        bytes
    }

    #[test]
    fn speech_fixture_replies_once_to_empty_unload() {
        for repeated in [false, true] {
            let mut input = frame(&SpeechRequest::Unload);
            if repeated {
                input.extend(frame(&SpeechRequest::Unload));
            }
            let mut output = Vec::new();
            let result = serve(
                &mut input.as_slice(),
                &mut output,
                || Ok(None),
                || panic!("no model"),
            );
            if repeated {
                assert!(matches!(result, Err(FrameError::Io(error))
                    if error.kind() == io::ErrorKind::InvalidData));
            } else {
                result.expect("one unload then EOF");
            }
            let mut reply = output.as_slice();
            assert_eq!(
                read_request(&mut reply, Speech::MAX_REPLY).unwrap(),
                Some((7, SpeechReply::Unloaded))
            );
            assert_eq!(reply, NO_BYTES);
        }
    }

    #[test]
    fn speech_fixture_never_acknowledges_a_failed_package_check() {
        let input = frame(&SpeechRequest::Unload);
        for refused in [
            NativeError::Unsafe,
            NativeError::Pin,
            NativeError::Conflict,
            NativeError::Load,
            NativeError::Symbol,
            NativeError::Telemetry,
            NativeError::Abi,
        ] {
            let mut output = Vec::new();
            assert!(matches!(
                serve(&mut input.as_slice(), &mut output, || Err(refused), || panic!("no model")),
                Err(FrameError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied
            ));
            assert_eq!(output, NO_BYTES);
        }
    }

    #[test]
    fn speech_fixture_only_a_fixed_load_reaches_the_signed_package() {
        let load = SpeechRequest::Load {
            natives: "".into(),
            models: "".into(),
        };
        let mut output = Vec::new();
        let result = serve(
            &mut frame(&load).as_slice(),
            &mut output,
            || Err(NativeError::Abi),
            || panic!("no model after package failure"),
        );
        let expected = if cfg!(feature = "speech-leaf-libraries") {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::InvalidData
        };
        assert!(matches!(result, Err(FrameError::Io(error)) if error.kind() == expected));
        assert_eq!(output, NO_BYTES);
    }

    #[test]
    fn speech_fixture_refuses_requests_other_than_unload() {
        for request in [
            SpeechRequest::Load {
                natives: "unused".into(),
                models: "unused".into(),
            },
            SpeechRequest::Load {
                natives: "elsewhere".into(),
                models: "".into(),
            },
            SpeechRequest::Load {
                natives: "".into(),
                models: "elsewhere".into(),
            },
            SpeechRequest::LoadVoice {
                natives: "".into(),
                models: "".into(),
            },
            SpeechRequest::Speak {
                text: String::new(),
                language: kumochi_protocol::message::SpokenLanguage::Spanish,
            },
            SpeechRequest::Decode {
                rate: 16_000,
                pcm: vec![0, 0],
            },
            SpeechRequest::Fault(SpeechFault::Crash),
        ] {
            let mut output = Vec::new();
            assert!(matches!(
                serve(&mut frame(&request).as_slice(), &mut output, || panic!("not an Unload"), || panic!("no model")),
                Err(FrameError::Io(error)) if error.kind() == io::ErrorKind::InvalidData
            ));
            assert_eq!(output, NO_BYTES);
        }
    }
}
