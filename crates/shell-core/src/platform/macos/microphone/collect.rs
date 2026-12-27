//! One Mac hold from opening the device to its finalization, through the shared stream
//! sequence: start, wait for valid input, report Running, then drain until key-up or failure.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Sender;
use kumochi_protocol::message::{MicPcm, MicrophoneId};

use super::drain::Drain;
use super::source::{Hal, Source, live};
use super::stall_after;
use crate::platform::microphone::stream::{self, Stream};
use crate::platform::microphone::{
    Finalization, Generation, MicError, Mode, POLL, PacketBoundary, Packetizer, Running,
};

/// Runs one hold over `hal`, on the `saved` input or the default one.
pub(super) fn capture_with<H: Hal>(
    hal: &H,
    saved: Option<&MicrophoneId>,
    token: &Generation,
    session: &Arc<AtomicBool>,
    running: &Sender<Running>,
    output: &Sender<MicPcm>,
) -> Result<Finalization, MicError> {
    stream::run(
        token,
        session,
        output,
        &mut PacketBoundary::default(),
        Source::open(hal, saved, token, session),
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
    let mut progress = Progress::new(source.context().valid_cycles(), Instant::now());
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
        progress.observe(source.context().valid_cycles(), now, stall)?;
        thread::park_timeout(POLL);
    }
}

/// The valid-cycle count and when it last moved.
struct Progress {
    cycles: u64,
    at: Instant,
}

impl Progress {
    const fn new(cycles: u64, at: Instant) -> Self {
        Self { cycles, at }
    }

    /// Records the count seen at `now`; one unchanged for longer than `stall` is a stalled input.
    fn observe(&mut self, cycles: u64, now: Instant, stall: Duration) -> Result<(), MicError> {
        if cycles != self.cycles {
            *self = Self::new(cycles, now);
        } else if now.saturating_duration_since(self.at) > stall {
            return Err(MicError::Unavailable);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
