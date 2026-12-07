//! The worker's side of Mac capture: published cycles leave the ring in order, through the
//! shared acceptance edge and copy, into the packetizer. Every cycle in the ring was copied while
//! collecting, so each must carry a whole, forward sample time and a host time.

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::MicPcm;
use zeroize::{Zeroize, Zeroizing};

use super::Positions;
use crate::platform::macos::ring::Ring;
use crate::platform::microphone::stream::{Packet, copy_packet};
use crate::platform::microphone::{
    Format, Generation, MicError, PacketBoundary, PacketStatus, Packetizer,
};

/// One published cycle, borrowed from its slot for the shared copy.
struct Cycle<'a> {
    status: PacketStatus,
    bytes: &'a [u8],
}

impl Packet for Cycle<'_> {
    fn status(&self) -> PacketStatus {
        self.status
    }

    fn samples(&self) -> Result<Option<&[u8]>, MicError> {
        Ok(Some(self.bytes))
    }

    fn release(self) -> Result<(), MicError> {
        Ok(())
    }
}

/// The capture worker's drain state for one hold: one pinned cycle of staging and the next
/// position each cycle must reach.
pub(super) struct Drain {
    format: Format,
    positions: Positions,
    raw: Zeroizing<Box<[u8]>>,
}

impl Drain {
    pub(super) fn new(format: Format, cycle_frames: u32) -> Result<Self, MicError> {
        let bytes = usize::try_from(cycle_frames)
            .ok()
            .and_then(|frames| frames.checked_mul(format.frame_bytes()))
            .ok_or(MicError::Format)?;
        Ok(Self {
            format,
            positions: Positions::default(),
            raw: Zeroizing::new(vec![0; bytes].into_boxed_slice()),
        })
    }

    /// Packetizes every cycle published so far. The first failure returns at once and leaves later
    /// cycles for teardown's scrub; the caller then cancels the hold and never runs it again. The
    /// staging is zeroized after every cycle either way.
    pub(super) fn run(
        &mut self,
        ring: &Ring,
        token: &Generation,
        session: &AtomicBool,
        boundary: &mut PacketBoundary,
        packets: &mut Packetizer,
        output: &Sender<MicPcm>,
    ) -> Result<(), MicError> {
        let Self {
            format,
            positions,
            raw,
        } = self;
        loop {
            let now = Instant::now();
            let Some(copied) = ring.pop(|stamp, bytes| {
                let status = PacketStatus {
                    frames: stamp.frames,
                    position: positions.admit(Some(stamp.sample_time), stamp.frames)?,
                    captured_at: stamp.host_time,
                    discontinuity: false,
                    timestamp_error: false,
                };
                copy_packet(
                    token,
                    session,
                    boundary,
                    *format,
                    Cycle { status, bytes },
                    raw,
                    now,
                )
            }) else {
                return Ok(());
            };
            let copied = copied?;
            let copied_at = Instant::now();
            let pushed = raw[..copied]
                .chunks_exact(format.frame_bytes())
                .try_for_each(|frame| {
                    token.mode(session, copied_at)?;
                    packets.push(format.mono(frame)?, output)
                });
            raw[..copied].zeroize();
            pushed?;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use kumochi_protocol::message::{GestureId, MicPcm};

    use super::Drain;
    use crate::platform::macos::ring::{Produced, Ring, Stamp};
    use crate::platform::microphone::{
        CollectionGate, Format, Generation, MicError, PacketBoundary, Packetizer, Sample,
    };

    const FORMAT: Format = Format {
        rate: 8_000,
        channels: 1,
        sample: Sample::F32,
    };
    /// Eight-frame mono float cycles: 32 bytes each.
    const FRAMES: u32 = 8;
    const EDGE: u64 = 2_000;

    fn publish(ring: &Ring, host_time: u64, sample_time: f64, value: f32) {
        let stamp = Stamp {
            frames: FRAMES,
            host_time,
            sample_time,
        };
        let produced = ring.claim().unwrap().produce(stamp, |raw| {
            for frame in raw.as_chunks_mut::<4>().0 {
                frame.copy_from_slice(&value.to_ne_bytes());
            }
            raw.len()
        });
        assert_eq!(produced, Produced::Published);
    }

    /// Drains `ring` for one collecting hold, then finishes it on success.
    fn drained(ring: &Ring, drain: &mut Drain) -> Result<Vec<MicPcm>, MicError> {
        drained_into(ring, drain, Packetizer::new(GestureId(3), FORMAT).unwrap())
    }

    fn drained_into(
        ring: &Ring,
        drain: &mut Drain,
        mut packets: Packetizer,
    ) -> Result<Vec<MicPcm>, MicError> {
        let gate = CollectionGate::default();
        let token = Generation::collecting_for_tests(&gate, GestureId(3), EDGE).unwrap();
        let session = AtomicBool::new(true);
        let (output, received) = async_channel::bounded(8);
        drain.run(
            ring,
            &token,
            &session,
            &mut PacketBoundary::default(),
            &mut packets,
            &output,
        )?;
        packets.finish(&output)?;
        Ok(std::iter::from_fn(|| received.try_recv().ok()).collect())
    }

    fn ring() -> Ring {
        Ring::new(FORMAT.rate, 1, FRAMES).unwrap()
    }

    #[test]
    fn cycles_before_the_edge_are_dropped_and_the_rest_packetized_in_order() {
        let ring = ring();
        publish(&ring, EDGE - 1, 0.0, 0.25);
        publish(&ring, EDGE, 8.0, 0.5);
        publish(&ring, EDGE + 1_000, 16.0, -0.5);
        let mut drain = Drain::new(FORMAT, FRAMES).unwrap();
        let packets = drained(&ring, &mut drain).unwrap();
        assert_eq!(packets.len(), 1);
        let mut expected = vec![16_384_i16; 8];
        expected.extend([-16_384_i16; 8]);
        assert_eq!(
            (packets[0].seq, packets[0].last, &packets[0].samples),
            (0, true, &expected)
        );
        assert_eq!(ring.pop(|_, _| ()), None);
        assert!(drain.raw.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn a_missing_time_or_a_stalled_position_fails_and_leaves_later_cycles() {
        let cases = [
            ("no sample time", EDGE, f64::NAN, MicError::Timestamp),
            ("no host time", 0, 8.0, MicError::Timestamp),
            ("a repeated position", EDGE, 0.0, MicError::Discontinuity),
            ("a fractional position", EDGE, 8.5, MicError::Discontinuity),
        ];
        for (why, host_time, sample_time, error) in cases {
            let ring = ring();
            publish(&ring, EDGE, 0.0, 0.5);
            publish(&ring, host_time, sample_time, 0.5);
            publish(&ring, EDGE + 1_000, 16.0, 0.5);
            let mut drain = Drain::new(FORMAT, FRAMES).unwrap();
            assert_eq!(drained(&ring, &mut drain), Err(error), "{why}");
            assert!(drain.raw.iter().all(|&byte| byte == 0), "{why}");
            assert_eq!(ring.pop(|stamp, _| stamp.sample_time), Some(16.0), "{why}");
        }
    }

    #[test]
    fn a_refused_push_still_zeroizes_the_staged_cycle() {
        let ring = ring();
        publish(&ring, EDGE, 0.0, 0.5);
        let mut finished = Packetizer::new(GestureId(3), FORMAT).unwrap();
        let (output, _received) = async_channel::bounded(1);
        assert_eq!(finished.finish(&output), Ok(0));
        let mut drain = Drain::new(FORMAT, FRAMES).unwrap();
        assert_eq!(
            drained_into(&ring, &mut drain, finished),
            Err(MicError::Overflow)
        );
        assert!(drain.raw.iter().all(|&byte| byte == 0));
        assert_eq!(ring.pop(|_, _| ()), None);
    }
}
