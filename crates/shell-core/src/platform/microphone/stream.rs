//! What every native input adapter does once it has tried to open its stream: collect, stop,
//! confirm the device, then either finish the packets for release or discard them.

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::MicPcm;

use super::pcm::{Format, Packetizer, Sample};
use super::{Finalization, Generation, MicError, Mode, PacketBoundary, PacketStatus, copy_batch};

#[cfg(test)]
mod tests;

/// An open native input stream, as the shared capture sequence drives it.
pub(in crate::platform) trait Stream {
    fn format(&self) -> Format;
    /// Stops the device; `Unconfirmed` when its state afterwards is unknown.
    fn stop(&mut self) -> Result<(), MicError>;
    /// Fails unless the device is still present with the format it opened with.
    fn check(&self) -> Result<(), MicError>;
}

/// One acquired native packet. Its borrowed bytes are valid until the packet is returned.
pub(in crate::platform) trait Packet {
    fn status(&self) -> PacketStatus;
    /// `None` is silence; malformed or missing native data is an error.
    fn samples(&self) -> Result<Option<&[u8]>, MicError>;
    fn release(self) -> Result<(), MicError>;
}

/// Stages eligible audio and returns the native buffer before counting or handing it on.
pub(in crate::platform) fn copy_packet(
    token: &Generation,
    session: &AtomicBool,
    boundary: &mut PacketBoundary,
    format: Format,
    packet: impl Packet,
    raw: &mut [u8],
    now: Instant,
) -> Result<usize, MicError> {
    let status = packet.status();
    let staged = boundary
        .packet(token.capture_cutoff(session), status)
        .and_then(|allowed| {
            let bytes = usize::try_from(status.frames)
                .ok()
                .and_then(|frames| frames.checked_mul(format.frame_bytes()))
                .filter(|&bytes| bytes <= raw.len())
                .ok_or(MicError::Overflow)?;
            if !allowed {
                return Ok(0);
            }
            let samples = packet.samples()?;
            if samples.is_some_and(|samples| samples.len() != bytes) {
                return Err(MicError::Overflow);
            }
            Ok(copy_batch(
                &mut raw[..bytes],
                samples,
                if format.sample == Sample::U8 { 128 } else { 0 },
                || token.collecting(session),
                #[cfg(any(test, feature = "test-support"))]
                || {},
            ))
        });
    packet.release()?;
    let copied = staged?;
    if copied != 0 {
        boundary.kept(status, now);
    }
    Ok(copied)
}

/// Drives one opened (or failed) stream to its finalization. `collect` runs the adapter's
/// pump until release or failure; the stream drops before the last packet is sent.
pub(in crate::platform) fn run<S: Stream>(
    token: &Generation,
    session: &AtomicBool,
    output: &Sender<MicPcm>,
    boundary: &mut PacketBoundary,
    opened: Result<S, MicError>,
    collect: impl FnOnce(&mut S, &mut Packetizer, &mut PacketBoundary) -> Result<(), MicError>,
) -> Result<Finalization, MicError> {
    let mut source = match opened {
        Ok(source) => source,
        Err(MicError::Unconfirmed) => return Err(MicError::Unconfirmed),
        Err(error) => {
            return Ok(match (error, token.mode(session, Instant::now())) {
                (MicError::Cancelled | MicError::Stale, Ok(Mode::Release)) => {
                    Finalization::Released { packets: 0 }
                }
                _ => Finalization::Discarded(error),
            });
        }
    };
    let mut packets = Packetizer::new(token.gesture(), source.format())?;
    let mut result = collect(&mut source, &mut packets, boundary);
    boundary.queued(packets.high_water());
    if matches!(result, Err(MicError::Stale | MicError::Cancelled))
        && token.mode(session, Instant::now()) == Ok(Mode::Release)
    {
        result = Ok(());
    }
    if result.is_err() {
        token.cancel();
        packets.clear();
    }
    let stopped = source.stop();
    if stopped == Err(MicError::Unconfirmed) {
        return Err(MicError::Unconfirmed);
    }
    result = boundary.finish(result.and(stopped).and_then(|()| source.check()));
    if result.is_err() {
        token.cancel();
        packets.clear();
    }
    drop(source);
    if result == Err(MicError::Unconfirmed) {
        return Err(MicError::Unconfirmed);
    }
    match result {
        Ok(()) => match token.mode(session, Instant::now()) {
            Ok(Mode::Release) => {
                let finished = packets.finish(output);
                boundary.queued(packets.high_water());
                Ok(match finished {
                    Ok(packets) => Finalization::Released { packets },
                    Err(error) => {
                        token.cancel();
                        Finalization::Discarded(error)
                    }
                })
            }
            Err(error) => Ok(Finalization::Discarded(error)),
            _ => Ok(Finalization::Discarded(MicError::Cancelled)),
        },
        Err(error) => Ok(Finalization::Discarded(error)),
    }
}
