use std::io::{self, Read, Write};

use kumochi_protocol::frame::FrameError;

use super::reply_unloaded;
use super::supervisor::Speech;
use super::wire::{NativeError, SpeechRequest};
use crate::supervise::{Kind as _, read_request};

pub(crate) fn serve(
    input: &mut impl Read,
    output: &mut impl Write,
    check: impl FnOnce() -> Result<(), NativeError>,
) -> Result<(), FrameError> {
    let Some((id, SpeechRequest::Unload)) = read_request(input, Speech::MAX_REQUEST)? else {
        return Err(FrameError::Io(io::ErrorKind::InvalidData.into()));
    };
    check()
        .map_err(|error| FrameError::Io(io::Error::new(io::ErrorKind::PermissionDenied, error)))?;
    reply_unloaded(output, id)?;
    if input.read(&mut [0])? != 0 {
        return Err(FrameError::Io(io::ErrorKind::InvalidData.into()));
    }
    Ok(())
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
            let result = serve(&mut input.as_slice(), &mut output, || Ok(()));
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
                serve(&mut input.as_slice(), &mut output, || Err(refused)),
                Err(FrameError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied
            ));
            assert_eq!(output, NO_BYTES);
        }
    }

    #[test]
    fn speech_fixture_refuses_requests_other_than_unload() {
        for request in [
            SpeechRequest::Load {
                natives: "unused".into(),
                models: "unused".into(),
            },
            SpeechRequest::Decode {
                rate: 16_000,
                pcm: vec![0, 0],
            },
            SpeechRequest::Fault(SpeechFault::Crash),
        ] {
            let mut output = Vec::new();
            assert!(matches!(
                serve(&mut frame(&request).as_slice(), &mut output, || panic!("not an Unload")),
                Err(FrameError::Io(error)) if error.kind() == io::ErrorKind::InvalidData
            ));
            assert_eq!(output, NO_BYTES);
        }
    }
}
