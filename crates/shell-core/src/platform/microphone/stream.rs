//! What every native input adapter does once it has tried to open its stream: collect, stop,
//! confirm the device, then either finish the packets for release or discard them.

use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::{MicPcm, MicrophoneId};
use zeroize::Zeroize;

use super::pcm::{Format, Packetizer, Sample};
use super::{
    Finalization, Generation, MicError, Mode, POLL, PacketBoundary, PacketStatus, copy_batch,
};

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

/// One acquired native packet, timed in 100 ns units. Its borrowed bytes are valid until the
/// packet is returned.
pub(in crate::platform) trait Packet {
    fn status(&self) -> PacketStatus;
    /// `None` is silence; malformed or missing native data is an error.
    fn samples(&self) -> Result<Option<&[u8]>, MicError>;
    fn release(self) -> Result<(), MicError>;
}

/// A stream whose device holds its audio until the worker asks for it.
pub(in crate::platform) trait Polled: Stream {
    type Packet<'a>: Packet
    where
        Self: 'a;
    /// The oldest packet the device holds, or `None` while it holds none.
    fn next(&mut self) -> Result<Option<Self::Packet<'_>>, MicError>;
}

/// Opens the `saved` microphone while `find` sees it connected, else the system `default`. One that
/// leaves while it opens takes the default too, once `open` has closed it. One still connected
/// ends the hold with its own error, and so does any end that isn't the device's, such as a cancel
/// or an unconfirmed teardown.
pub(in crate::platform) fn open_saved<D, S>(
    saved: Option<&MicrophoneId>,
    find: impl Fn(&MicrophoneId) -> Result<Option<D>, MicError>,
    default: impl FnOnce() -> Result<D, MicError>,
    open: impl Fn(D) -> Result<S, MicError>,
) -> Result<S, MicError> {
    if let Some(id) = saved
        && let Some(device) = find(id)?
    {
        let opened = open(device);
        let left = matches!(opened, Err(MicError::Unavailable | MicError::Format))
            && matches!(find(id), Ok(None));
        if !left {
            return opened;
        }
    }
    open(default()?)
}

/// Polls a started stream into the packetizer until release or failure. At release it reads what
/// the device still holds from before the hold's end. That read can only add to the hold: a packet
/// it can't use, or a failed read, ends it. Only a buffer that won't go back still fails the hold.
pub(in crate::platform) fn poll(
    source: &mut impl Polled,
    token: &Generation,
    session: &AtomicBool,
    output: &Sender<MicPcm>,
    packets: &mut Packetizer,
    raw: &mut [u8],
    boundary: &mut PacketBoundary,
) -> Result<(), MicError> {
    let format = source.format();
    loop {
        let now = Instant::now();
        let mode = token.mode(session, now)?;
        boundary.observe(mode);
        let end = if mode == Mode::Release {
            let Some(end) = token.audio_end(session) else {
                return Ok(());
            };
            Some(end)
        } else {
            None
        };
        let next = match source.next() {
            Err(_) if end.is_some() => return Ok(()),
            next => next?,
        };
        let Some(packet) = next else {
            if end.is_some() {
                return Ok(());
            }
            thread::park_timeout(POLL);
            continue;
        };
        let status = packet.status();
        if end.is_some_and(|end| status.captured_at >= end || !boundary.continues(status)) {
            return packet.release();
        }
        let copied = copy_packet(token, session, boundary, format, packet, raw, now)?;
        // The gate and session are still read per frame; only the deadline clock is per copy.
        let copied_at = Instant::now();
        // The keys may have come up during the copy, which makes this packet the last read's.
        boundary.observe(token.mode(session, copied_at)?);
        if boundary.released() && !packets.fits(copied / format.frame_bytes(), output) {
            return Ok(());
        }
        let pushed = raw[..copied]
            .chunks_exact(format.frame_bytes())
            .try_for_each(|frame| {
                token.mode(session, copied_at)?;
                packets.push(format.mono(frame)?, output)
            });
        raw[..copied].zeroize();
        match pushed {
            Err(_) if boundary.released() => return Ok(()),
            pushed => pushed?,
        }
    }
}

/// Stages eligible audio and returns the native buffer before counting or handing it on. A
/// packet taken while collecting is kept whole. One taken later is cut at the hold's end, and adds
/// nothing if it can't be used.
pub(in crate::platform) fn copy_packet(
    token: &Generation,
    session: &AtomicBool,
    boundary: &mut PacketBoundary,
    format: Format,
    packet: impl Packet,
    raw: &mut [u8],
    now: Instant,
) -> Result<usize, MicError> {
    let mut status = packet.status();
    // Read once the packet is held: if still collecting, all of it came before key-up.
    let mode = token.mode(session, now);
    if let Ok(mode) = mode {
        boundary.observe(mode);
    }
    if boundary.released() && !boundary.continues(status) {
        packet.release()?;
        return Ok(0);
    }
    let staged = boundary
        .packet(token.committed_cutoff(session), status)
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
                || token.committed_cutoff(session).is_some(),
                #[cfg(any(test, feature = "test-support"))]
                || {},
            ))
        });
    packet.release()?;
    let mut copied = match staged {
        Err(_) if boundary.released() => 0,
        staged => staged?,
    };
    if copied != 0 && mode != Ok(Mode::Collecting) {
        let end = token.audio_end(session).unwrap_or(0);
        status.frames = frames_before(end, status, format.rate);
        let kept =
            usize::try_from(status.frames).map_err(|_| MicError::Overflow)? * format.frame_bytes();
        raw[kept..copied].zeroize();
        copied = kept;
    }
    if copied != 0 {
        boundary.kept(status, now);
    }
    Ok(copied)
}

/// How many of a packet's frames were wholly captured by `end`.
fn frames_before(end: u64, packet: PacketStatus, rate: u32) -> u32 {
    let span = u128::from(end.saturating_sub(packet.captured_at));
    u32::try_from(span * u128::from(rate) / 10_000_000)
        .map_or(packet.frames, |frames| frames.min(packet.frames))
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
