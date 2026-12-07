//! One Mac hold from opening the device to its finalization, through the shared stream
//! sequence: start, wait for valid input, report Running, then drain until key-up or failure.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::MicPcm;

use super::drain::Drain;
use super::source::{Hal, Source, live};
use super::stall_after;
use crate::platform::microphone::stream::{self, Stream};
use crate::platform::microphone::{
    Finalization, Generation, MicError, Mode, POLL, PacketBoundary, Packetizer, Running,
};

/// Runs one hold over `hal`. A registration whose teardown failed while opening is
/// `Unconfirmed`, like one that fails at stop, so the gate stays unavailable.
pub(super) fn capture_with<H: Hal>(
    hal: &H,
    token: &Generation,
    session: &Arc<AtomicBool>,
    running: &Sender<Running>,
    output: &Sender<MicPcm>,
) -> Result<Finalization, MicError> {
    let opened = Source::open(hal, token, session);
    if matches!(opened, Err(MicError::Unconfirmed)) {
        return Err(MicError::Unconfirmed);
    }
    stream::run(
        token,
        session,
        output,
        &mut PacketBoundary::default(),
        opened,
        |source, packets, boundary| {
            collect(source, token, session, running, output, packets, boundary)
        },
    )
}

/// Starts IO, reports Running only once a valid cycle has arrived, then drains every poll.
/// Input that stops advancing for two cycles plus slack is `Unavailable`. At key-up the ring
/// is closed and drained once more, so what the block committed before it is kept.
fn collect<H: Hal>(
    source: &mut Source<'_, H>,
    token: &Generation,
    session: &AtomicBool,
    running: &Sender<Running>,
    output: &Sender<MicPcm>,
    packets: &mut Packetizer,
    boundary: &mut PacketBoundary,
) -> Result<(), MicError> {
    live(token, session)?;
    source.check()?;
    let format = source.format();
    let stall = stall_after(source.cycle_frames(), format.rate)?;
    let mut drain = Drain::new(format, source.cycle_frames())?;
    live(token, session)?;
    boundary.started(Instant::now());
    source.start()?;
    while source.context().valid_cycles() == 0 {
        live(token, session)?;
        source.check()?;
        thread::park_timeout(POLL);
    }
    token.running()?;
    running
        .try_send(Running {
            gesture: token.gesture(),
            rate: format.rate,
        })
        .map_err(|_| MicError::Unavailable)?;
    let mut progress = (source.context().valid_cycles(), Instant::now());
    loop {
        let now = Instant::now();
        let mode = token.mode(session, now)?;
        boundary.observe(mode);
        let ring = source.context().ring();
        if mode == Mode::Release {
            source.close()?;
            return drain.run(ring, token, session, boundary, packets, output);
        }
        drain.run(ring, token, session, boundary, packets, output)?;
        source.check()?;
        let cycles = source.context().valid_cycles();
        if cycles != progress.0 {
            progress = (cycles, now);
        } else if now.saturating_duration_since(progress.1) > stall {
            return Err(MicError::Unavailable);
        }
        thread::park_timeout(POLL);
    }
}

#[cfg(test)]
mod tests;
