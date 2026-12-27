use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::{GestureId, MicPcm, MicrophoneId};

use super::super::pcm::{Format, Packetizer, Sample};
use super::super::{
    ARMED, COLLECTING, CollectionGate, Finalization, Generation, MicError, Mode, OPENING,
    PacketBoundary, PacketStatus, RUNNING,
};
use super::{Packet, Polled, Stream, copy_packet, open_saved, poll, run};

const GESTURE: GestureId = GestureId(1);

struct Borrowed<'a> {
    status: PacketStatus,
    gate: &'a CollectionGate,
    bytes: &'a [u8],
    returned: Result<(), MicError>,
}

impl Packet for Borrowed<'_> {
    fn status(&self) -> PacketStatus {
        self.status
    }

    fn samples(&self) -> Result<Option<&[u8]>, MicError> {
        Ok(Some(self.bytes))
    }

    fn release(self) -> Result<(), MicError> {
        self.gate.release(GESTURE);
        self.returned
    }
}

#[test]
fn only_a_staged_and_returned_packet_counts_as_collected() {
    let bytes: &[u8] = &[17, 29];
    let unknown = MicError::Unconfirmed;
    for (captured_at, frames, samples, returned, expected, kept) in [
        (9, 1, bytes, Ok(()), Ok([].as_slice()), 0),
        (10, 1, bytes, Ok(()), Ok([17, 29].as_slice()), 1),
        (0, 1, bytes, Ok(()), Err(MicError::Timestamp), 0),
        (0, 1, bytes, Err(unknown), Err(unknown), 0),
        (10, 1, bytes, Err(unknown), Err(unknown), 0),
        (10, 2, &[17, 29, 7, 8], Ok(()), Err(MicError::Overflow), 0),
        (10, 1, &[17], Ok(()), Err(MicError::Overflow), 0),
    ] {
        let gate = CollectionGate::default();
        let token = gate.arm(GESTURE).unwrap();
        token.advance(ARMED, OPENING).unwrap();
        token.running().unwrap();
        token.accept_edge(|| Ok(10)).unwrap();
        token.advance(RUNNING, COLLECTING).unwrap();
        let session = AtomicBool::new(true);
        let mut boundary = PacketBoundary::default();
        let mut scratch = [0, 0];
        let packet = Borrowed {
            status: PacketStatus {
                frames,
                position: 0,
                captured_at,
                discontinuity: false,
                timestamp_error: false,
            },
            gate: &gate,
            bytes: samples,
            returned,
        };
        let result = copy_packet(
            &token,
            &session,
            &mut boundary,
            CLEAN.format(),
            packet,
            &mut scratch,
            Instant::now(),
        );
        assert_eq!(
            result.map(|copied| &scratch[..copied]),
            expected,
            "capture timestamp {captured_at}, {frames} frames, {} bytes",
            samples.len(),
        );
        assert_eq!(token.mode(&session, Instant::now()), Ok(Mode::Release));
        assert_eq!(boundary.kept_frames, kept);
    }
}

struct Fake {
    stopped: Result<(), MicError>,
    checked: Result<(), MicError>,
    /// A gate the stream revokes as it is destroyed, as a native teardown racing a cancel would.
    cancels_on_drop: Option<CollectionGate>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        if let Some(gate) = &self.cancels_on_drop {
            gate.cancel(GESTURE);
        }
    }
}

impl Stream for Fake {
    fn format(&self) -> Format {
        Format {
            rate: 8_000,
            channels: 1,
            sample: Sample::I16,
        }
    }

    fn stop(&mut self) -> Result<(), MicError> {
        self.stopped
    }

    fn check(&self) -> Result<(), MicError> {
        self.checked
    }
}

const CLEAN: Fake = Fake {
    stopped: Ok(()),
    checked: Ok(()),
    cancels_on_drop: None,
};

struct Hold {
    result: Result<Finalization, MicError>,
    sent: Vec<(u32, bool, Vec<i16>)>,
    mode: Result<Mode, MicError>,
    high_water: usize,
}

/// One hold on an opened stream whose pump is `pump`, with the gate it may release.
fn hold(
    stream: Fake,
    pump: impl FnOnce(
        &CollectionGate,
        &mut Packetizer,
        &mut PacketBoundary,
        &Sender<MicPcm>,
    ) -> Result<(), MicError>,
) -> Hold {
    let gate = CollectionGate::default();
    let token = gate.arm(GESTURE).unwrap();
    token.advance(ARMED, OPENING).unwrap();
    let session = AtomicBool::new(true);
    let (output, queue) = async_channel::bounded(2);
    let mut boundary = PacketBoundary::default();
    let result = run(
        &token,
        &session,
        &output,
        &mut boundary,
        Ok(stream),
        |_, packets, boundary| pump(&gate, packets, boundary, &output),
    );
    let mut sent = Vec::new();
    while let Ok(packet) = queue.try_recv() {
        sent.push((packet.seq, packet.last, packet.samples));
    }
    Hold {
        result,
        sent,
        mode: token.mode(&session, Instant::now()),
        high_water: boundary.queue_high_water,
    }
}

/// Queues three samples, then releases the hold and ends the pump with `ended`.
fn speak_and_release(
    ended: Result<(), MicError>,
) -> impl FnOnce(
    &CollectionGate,
    &mut Packetizer,
    &mut PacketBoundary,
    &Sender<MicPcm>,
) -> Result<(), MicError> {
    move |gate, packets, _, output| {
        for sample in [17, -93, 405] {
            packets.push(sample, output)?;
        }
        gate.release(GESTURE);
        ended
    }
}

#[test]
fn a_released_hold_sends_its_audio_after_a_confirmed_stop_and_check() {
    let hold = hold(CLEAN, speak_and_release(Ok(())));
    assert_eq!(hold.result, Ok(Finalization::Released { packets: 1 }));
    assert_eq!(hold.sent, vec![(0, true, vec![17, -93, 405])]);
    assert_eq!(hold.mode, Ok(Mode::Release));
    assert_eq!(hold.high_water, 1);
}

#[test]
fn a_pump_revoked_after_release_still_releases_what_it_collected() {
    for revoked in [MicError::Cancelled, MicError::Stale] {
        let hold = hold(CLEAN, speak_and_release(Err(revoked)));
        assert_eq!(hold.result, Ok(Finalization::Released { packets: 1 }));
        assert_eq!(hold.sent, vec![(0, true, vec![17, -93, 405])]);
    }
}

#[test]
fn a_pump_failing_before_release_discards_and_cancels() {
    for error in [MicError::Cancelled, MicError::Unavailable] {
        let hold = hold(CLEAN, |_, packets, _, output| {
            packets.push(17, output)?;
            Err(error)
        });
        assert_eq!(hold.result, Ok(Finalization::Discarded(error)));
        assert_eq!(hold.sent, vec![]);
        assert_eq!(hold.mode, Err(MicError::Cancelled));
    }
}

#[test]
fn a_device_check_failing_after_stop_discards_the_collected_audio() {
    let changed = Fake {
        checked: Err(MicError::Format),
        cancels_on_drop: None,
        ..CLEAN
    };
    let hold = hold(changed, speak_and_release(Ok(())));
    assert_eq!(hold.result, Ok(Finalization::Discarded(MicError::Format)));
    assert_eq!(hold.sent, vec![]);
    assert_eq!(hold.mode, Err(MicError::Cancelled));
}

#[test]
fn a_failed_stop_outranks_a_failed_device_check() {
    let gone = Fake {
        stopped: Err(MicError::Unavailable),
        checked: Err(MicError::Format),
        cancels_on_drop: None,
    };
    let hold = hold(gone, speak_and_release(Ok(())));
    assert_eq!(
        hold.result,
        Ok(Finalization::Discarded(MicError::Unavailable))
    );
    assert_eq!(hold.sent, vec![]);
    assert_eq!(hold.mode, Err(MicError::Cancelled));
}

#[test]
fn an_unconfirmed_stop_or_pump_is_an_error_and_never_a_receipt() {
    for (pumped, stopped) in [
        (Ok(()), Err(MicError::Unconfirmed)),
        (Err(MicError::Unavailable), Err(MicError::Unconfirmed)),
        (Err(MicError::Unconfirmed), Ok(())),
    ] {
        let unknown = Fake {
            stopped,
            cancels_on_drop: None,
            ..CLEAN
        };
        let hold = hold(unknown, speak_and_release(pumped));
        assert_eq!(hold.result, Err(MicError::Unconfirmed));
        assert_eq!(hold.sent, vec![]);
    }
}

#[test]
fn a_cancel_while_the_stream_is_destroyed_discards_the_last_packet() {
    let gate = CollectionGate::default();
    let token = gate.arm(GESTURE).unwrap();
    token.advance(ARMED, OPENING).unwrap();
    let session = AtomicBool::new(true);
    let (output, queue) = async_channel::bounded(2);
    let stream = Fake {
        cancels_on_drop: Some(gate.clone()),
        ..CLEAN
    };
    let result = run(
        &token,
        &session,
        &output,
        &mut PacketBoundary::default(),
        Ok(stream),
        |_, packets, boundary| speak_and_release(Ok(()))(&gate, packets, boundary, &output),
    );
    assert_eq!(result, Ok(Finalization::Discarded(MicError::Cancelled)));
    assert!(queue.is_empty());
}

#[test]
fn a_fault_the_boundary_latched_discards_a_pump_that_ended_cleanly() {
    let hold = hold(CLEAN, |gate, packets, boundary, output| {
        packets.push(17, output)?;
        let faulted = PacketStatus {
            frames: 1,
            position: 0,
            captured_at: 0,
            discontinuity: false,
            timestamp_error: true,
        };
        assert_eq!(boundary.packet(None, faulted), Err(MicError::Timestamp));
        gate.release(GESTURE);
        Ok(())
    });
    assert_eq!(
        hold.result,
        Ok(Finalization::Discarded(MicError::Timestamp))
    );
    assert_eq!(hold.sent, vec![]);
    assert_eq!(hold.mode, Err(MicError::Cancelled));
}

#[test]
fn a_pump_that_ends_without_release_discards_its_audio() {
    let hold = hold(CLEAN, |_, packets, _, output| packets.push(17, output));
    assert_eq!(
        hold.result,
        Ok(Finalization::Discarded(MicError::Cancelled))
    );
    assert_eq!(hold.sent, vec![]);
}

#[test]
fn a_full_queue_at_release_discards_and_cancels() {
    let hold = hold(CLEAN, |gate, packets, _, output| {
        for seq in 0..2 {
            output
                .try_send(MicPcm {
                    gesture: GESTURE,
                    seq,
                    rate: 8_000,
                    last: false,
                    samples: vec![1],
                })
                .unwrap();
        }
        packets.push(17, output)?;
        gate.release(GESTURE);
        Ok(())
    });
    assert_eq!(hold.result, Ok(Finalization::Discarded(MicError::Overflow)));
    assert_eq!(hold.sent, vec![(0, false, vec![1]), (1, false, vec![1])]);
    assert_eq!(hold.mode, Err(MicError::Cancelled));
}

#[test]
fn a_stream_that_never_opened_releases_empty_only_when_revoked_by_release() {
    for (error, released, finalization) in [
        (
            MicError::Cancelled,
            true,
            Finalization::Released { packets: 0 },
        ),
        (MicError::Stale, true, Finalization::Released { packets: 0 }),
        (
            MicError::Unavailable,
            true,
            Finalization::Discarded(MicError::Unavailable),
        ),
        (
            MicError::Cancelled,
            false,
            Finalization::Discarded(MicError::Cancelled),
        ),
    ] {
        let gate = CollectionGate::default();
        let token = gate.arm(GESTURE).unwrap();
        token.advance(ARMED, OPENING).unwrap();
        if released {
            gate.release(GESTURE);
        }
        let (output, queue) = async_channel::bounded(2);
        let result = run::<Fake>(
            &token,
            &AtomicBool::new(true),
            &output,
            &mut PacketBoundary::default(),
            Err(error),
            |_, _, _| panic!("a stream that never opened has nothing to collect"),
        );
        assert_eq!(result, Ok(finalization));
        assert!(queue.is_empty());
    }
}

#[test]
fn an_open_whose_teardown_failed_is_an_error_and_never_a_receipt() {
    for released in [false, true] {
        let gate = CollectionGate::default();
        let token = gate.arm(GESTURE).unwrap();
        token.advance(ARMED, OPENING).unwrap();
        if released {
            gate.release(GESTURE);
        }
        let (output, queue) = async_channel::bounded(2);
        let result = run::<Fake>(
            &token,
            &AtomicBool::new(true),
            &output,
            &mut PacketBoundary::default(),
            Err(MicError::Unconfirmed),
            |_, _, _| panic!("a stream that never opened has nothing to collect"),
        );
        assert_eq!(result, Err(MicError::Unconfirmed), "released: {released}");
        assert!(queue.is_empty());
    }
}

/// Capture times are in 100 ns units, so one frame at 8 kHz lasts 1,250.
const FRAME: u64 = 1_250;
const ACCEPTED: u64 = 1_000_000;

#[derive(Clone, Copy, PartialEq)]
enum End {
    KeyUp,
    Cancel,
    SessionLost,
}

/// How far the worker has got through the waiting packets when the hold ends.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Returned(usize),
    Copying(usize),
}

/// A device holding `waiting`, whose hold ends once the worker reaches `ends_at`.
struct Device<'a> {
    gate: &'a CollectionGate,
    session: &'a AtomicBool,
    waiting: VecDeque<(u64, &'a [i16])>,
    end: End,
    ended_at: u64,
    ends_at: At,
    taken: usize,
    returned: usize,
    bytes: Vec<u8>,
}

struct Held<'a, 'b> {
    device: &'b mut Device<'a>,
    status: PacketStatus,
}

impl Device<'_> {
    fn end(&self) {
        self.gate.release_at(GESTURE, || Ok(self.ended_at));
        match self.end {
            End::KeyUp => {}
            End::Cancel => self.gate.cancel(GESTURE),
            End::SessionLost => self.session.store(false, Ordering::Release),
        }
    }
}

impl Stream for Device<'_> {
    fn format(&self) -> Format {
        CLEAN.format()
    }

    fn stop(&mut self) -> Result<(), MicError> {
        Ok(())
    }

    fn check(&self) -> Result<(), MicError> {
        Ok(())
    }
}

impl<'a> Polled for Device<'a> {
    type Packet<'b>
        = Held<'a, 'b>
    where
        Self: 'b;

    fn next(&mut self) -> Result<Option<Held<'a, '_>>, MicError> {
        let Some((captured_at, samples)) = self.waiting.pop_front() else {
            return Ok(None);
        };
        self.taken += 1;
        self.bytes = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let status = PacketStatus {
            frames: u32::try_from(samples.len()).unwrap(),
            position: (captured_at - ACCEPTED) / FRAME,
            captured_at,
            discontinuity: false,
            timestamp_error: false,
        };
        Ok(Some(Held {
            device: self,
            status,
        }))
    }
}

impl Packet for Held<'_, '_> {
    fn status(&self) -> PacketStatus {
        self.status
    }

    fn samples(&self) -> Result<Option<&[u8]>, MicError> {
        if self.device.ends_at == At::Copying(self.device.taken) {
            self.device.end();
        }
        Ok(Some(&self.device.bytes))
    }

    fn release(self) -> Result<(), MicError> {
        self.device.returned += 1;
        if self.device.ends_at == At::Returned(self.device.returned) {
            self.device.end();
        }
        Ok(())
    }
}

/// A hold that ends `after` ticks past its acceptance, once the worker has reached `ends_at` in
/// four packets of four frames each.
fn ended_with_audio_waiting(
    end: End,
    after: u64,
    ends_at: At,
) -> (Result<Finalization, MicError>, Vec<i16>) {
    let gate = CollectionGate::default();
    let session = AtomicBool::new(true);
    let token = gate.arm(GESTURE).unwrap();
    token.advance(ARMED, OPENING).unwrap();
    token.running().unwrap();
    token.accept_edge(|| Ok(ACCEPTED)).unwrap();
    token.advance(RUNNING, COLLECTING).unwrap();
    let device = Device {
        gate: &gate,
        session: &session,
        waiting: [
            [1, 2, 3, 4],
            [5, 6, 7, 8],
            [9, 10, 11, 12],
            [13, 14, 15, 16],
        ]
        .iter()
        .zip((ACCEPTED..).step_by(5_000))
        .map(|(samples, at)| (at, &samples[..]))
        .collect(),
        end,
        ended_at: ACCEPTED + after,
        ends_at,
        taken: 0,
        returned: 0,
        bytes: Vec::new(),
    };
    let (output, queue) = async_channel::bounded(2);
    let result = run(
        &token,
        &session,
        &output,
        &mut PacketBoundary::default(),
        Ok(device),
        |source, packets, boundary| {
            let mut raw = [0; 8];
            let polled = poll(
                source, &token, &session, &output, packets, &mut raw, boundary,
            );
            if polled.is_ok() {
                assert_eq!(raw, [0; 8], "audio left in the scratch");
            }
            polled
        },
    );
    let mut sent = Vec::new();
    while let Ok(packet) = queue.try_recv() {
        sent.extend(packet.samples);
    }
    (result, sent)
}

#[test]
fn key_up_keeps_what_the_device_captured_before_it_and_nothing_after() {
    let released = Ok(Finalization::Released { packets: 1 });
    for (after, kept) in [
        (4 * FRAME, 4),
        (5 * FRAME - 1, 4),
        (5 * FRAME, 5),
        (8 * FRAME, 8),
        (10 * FRAME, 10),
        (16 * FRAME, 16),
        (20 * FRAME, 16),
    ] {
        let (result, sent) = ended_with_audio_waiting(End::KeyUp, after, At::Returned(1));
        assert_eq!(result, released, "key-up after {after} ticks");
        assert_eq!(
            sent,
            (1..=kept).collect::<Vec<i16>>(),
            "key-up after {after} ticks"
        );
    }
}

#[test]
fn key_up_while_a_packet_is_copied_keeps_that_packet() {
    let (result, sent) = ended_with_audio_waiting(End::KeyUp, 8 * FRAME, At::Copying(2));
    assert_eq!(result, Ok(Finalization::Released { packets: 1 }));
    assert_eq!(sent, (1..=8).collect::<Vec<i16>>());
}

#[test]
fn a_hold_ended_any_other_way_leaves_waiting_audio_unsent() {
    for (end, error) in [
        (End::Cancel, MicError::Cancelled),
        (End::SessionLost, MicError::SessionLost),
    ] {
        for ends_at in [At::Returned(2), At::Copying(2)] {
            let (result, sent) = ended_with_audio_waiting(end, 12 * FRAME, ends_at);
            assert_eq!(result, Ok(Finalization::Discarded(error)));
            assert_eq!(sent, [0_i16; 0]);
        }
    }
}

#[test]
fn key_up_before_collection_reads_nothing_even_after_an_earlier_hold() {
    let gate = CollectionGate::default();
    let session = AtomicBool::new(true);
    let earlier = gate.arm(GestureId(1)).unwrap();
    earlier.advance(ARMED, OPENING).unwrap();
    earlier.running().unwrap();
    earlier.accept_edge(|| Ok(ACCEPTED)).unwrap();
    earlier.advance(RUNNING, COLLECTING).unwrap();
    gate.release_at(GestureId(1), || Ok(ACCEPTED + FRAME));
    super::super::transition(&gate.state, GestureId(1), super::super::RETIRED);

    let token = gate.arm(GestureId(2)).unwrap();
    token.advance(ARMED, OPENING).unwrap();
    token.running().unwrap();
    gate.release_at(GestureId(2), || panic!("nothing was collecting"));
    let mut device = Device {
        gate: &gate,
        session: &session,
        waiting: VecDeque::from([(ACCEPTED, &[1, 2][..])]),
        end: End::KeyUp,
        ended_at: 0,
        ends_at: At::Returned(0),
        taken: 0,
        returned: 0,
        bytes: Vec::new(),
    };
    let (output, queue) = async_channel::bounded(2);
    let mut packets = Packetizer::new(GestureId(2), device.format()).unwrap();
    let polled = poll(
        &mut device,
        &token,
        &session,
        &output,
        &mut packets,
        &mut [0; 8],
        &mut PacketBoundary::default(),
    );
    assert_eq!(polled, Ok(()));
    assert_eq!(device.taken, 0);
    assert_eq!(packets.finish(&output), Ok(0));
    assert!(queue.is_empty());
}

type Audio = (u64, &'static [i16]);

/// What happens at one look at a device whose keys come up during it.
#[derive(Clone, Copy, Debug)]
enum Look {
    Good(Audio),
    Unavailable,
    TimestampError(Audio),
    NoTimestamp(Audio),
    ShortBytes(Audio),
    NotFinite(Audio),
    Unreturned(Audio, MicError),
    Empty,
}

/// Plays `looks` in order, calling `before_look` ahead of each and `returned` once its
/// packet is back.
struct Played<'a> {
    looks: VecDeque<Look>,
    at: usize,
    before_look: &'a mut dyn FnMut(usize),
    returned: &'a dyn Fn(),
}

struct PlayedPacket<'a> {
    status: PacketStatus,
    bytes: Vec<u8>,
    released: Result<(), MicError>,
    returned: &'a dyn Fn(),
}

impl Stream for Played<'_> {
    fn format(&self) -> Format {
        Format {
            sample: Sample::F32,
            ..CLEAN.format()
        }
    }

    fn stop(&mut self) -> Result<(), MicError> {
        Ok(())
    }

    fn check(&self) -> Result<(), MicError> {
        Ok(())
    }
}

impl<'a> Polled for Played<'a> {
    type Packet<'b>
        = PlayedPacket<'a>
    where
        Self: 'b;

    fn next(&mut self) -> Result<Option<PlayedPacket<'a>>, MicError> {
        (self.before_look)(self.at);
        self.at += 1;
        let look = self.looks.pop_front().unwrap_or(Look::Empty);
        let (first, samples) = match look {
            Look::Empty => return Ok(None),
            Look::Unavailable => return Err(MicError::Unavailable),
            Look::Good(audio)
            | Look::TimestampError(audio)
            | Look::NoTimestamp(audio)
            | Look::ShortBytes(audio)
            | Look::NotFinite(audio)
            | Look::Unreturned(audio, _) => audio,
        };
        let mut bytes: Vec<u8> = samples
            .iter()
            .map(|&sample| match look {
                Look::NotFinite(_) => f32::NAN,
                _ => f32::from(sample) / 32_768.0,
            })
            .flat_map(f32::to_le_bytes)
            .collect();
        if matches!(look, Look::ShortBytes(_)) {
            bytes.pop();
        }
        Ok(Some(PlayedPacket {
            status: PacketStatus {
                frames: u32::try_from(samples.len()).unwrap(),
                position: first,
                captured_at: if matches!(look, Look::NoTimestamp(_)) {
                    0
                } else {
                    ACCEPTED + first * FRAME
                },
                discontinuity: false,
                timestamp_error: matches!(look, Look::TimestampError(_)),
            },
            bytes,
            released: match look {
                Look::Unreturned(_, error) => Err(error),
                _ => Ok(()),
            },
            returned: self.returned,
        }))
    }
}

impl Packet for PlayedPacket<'_> {
    fn status(&self) -> PacketStatus {
        self.status
    }

    fn samples(&self) -> Result<Option<&[u8]>, MicError> {
        Ok(Some(&self.bytes))
    }

    fn release(self) -> Result<(), MicError> {
        (self.returned)();
        self.released
    }
}

fn collecting(gate: &CollectionGate) -> Generation {
    let token = gate.arm(GESTURE).unwrap();
    token.advance(ARMED, OPENING).unwrap();
    token.running().unwrap();
    token.accept_edge(|| Ok(ACCEPTED)).unwrap();
    token.advance(RUNNING, COLLECTING).unwrap();
    token
}

fn play(
    token: &Generation,
    slots: usize,
    looks: &[Look],
    before_look: &mut dyn FnMut(usize),
    returned: &dyn Fn(),
) -> (Result<Finalization, MicError>, Vec<i16>) {
    let session = AtomicBool::new(true);
    let (output, queue) = async_channel::bounded(slots);
    let result = run(
        token,
        &session,
        &output,
        &mut PacketBoundary::default(),
        Ok(Played {
            looks: looks.iter().copied().collect(),
            at: 0,
            before_look,
            returned,
        }),
        |source, packets, boundary| {
            let mut raw = vec![0; 1_024];
            poll(
                source, token, &session, &output, packets, &mut raw, boundary,
            )
        },
    );
    let mut sent = Vec::new();
    while let Ok(packet) = queue.try_recv() {
        sent.extend(packet.samples);
    }
    (result, sent)
}

/// The release stops between closing collection and publishing its time, for as long as the worker
/// takes to fetch, copy and return `racing`. Key-up is six frames in.
fn released_while_a_packet_is_taken(
    end: End,
    racing: Look,
) -> (Result<Finalization, MicError>, Vec<i16>) {
    let gate = CollectionGate::default();
    let token = collecting(&gate);
    let (closed, collection_closed) = std::sync::mpsc::channel();
    let (back, packet_back) = std::sync::mpsc::channel();
    let wait = std::time::Duration::from_secs(5);
    thread::scope(|scope| {
        let hold = gate.clone();
        let mut release = Some(move || {
            hold.release_at(GESTURE, || {
                closed.send(()).unwrap();
                packet_back.recv_timeout(wait).unwrap();
                packet_back.recv_timeout(wait).unwrap();
                // Long enough that a worker which didn't wait for the time would be done.
                thread::sleep(std::time::Duration::from_millis(20));
                if end == End::Cancel {
                    hold.cancel(GESTURE);
                }
                Ok(ACCEPTED + 6 * FRAME)
            });
        });
        play(
            &token,
            2,
            &[Look::Good((0, &[1, 2, 3, 4])), racing],
            &mut |look| {
                if look == 1 {
                    scope.spawn(release.take().unwrap());
                    collection_closed.recv_timeout(wait).unwrap();
                }
            },
            &|| back.send(()).unwrap(),
        )
    })
}

#[test]
fn a_release_paused_before_its_time_is_published_lets_nothing_later_through() {
    assert_eq!(
        released_while_a_packet_is_taken(End::KeyUp, Look::Good((4, &[5, 6, 7, 8]))),
        (
            Ok(Finalization::Released { packets: 1 }),
            vec![1, 2, 3, 4, 5, 6]
        )
    );
}

#[test]
fn a_bad_packet_taken_during_a_paused_release_adds_nothing() {
    for bad in [
        Look::TimestampError((4, &[5, 6, 7, 8])),
        Look::ShortBytes((4, &[5, 6, 7, 8])),
        Look::Good((5, &[6, 7, 8])),
    ] {
        assert_eq!(
            released_while_a_packet_is_taken(End::KeyUp, bad),
            (Ok(Finalization::Released { packets: 1 }), vec![1, 2, 3, 4]),
            "{bad:?}"
        );
    }
}

#[test]
fn a_cancel_during_a_paused_release_discards_the_hold() {
    assert_eq!(
        released_while_a_packet_is_taken(End::Cancel, Look::Good((4, &[5, 6, 7, 8]))),
        (Ok(Finalization::Discarded(MicError::Cancelled)), vec![])
    );
}

/// Four good frames, then key-up ten frames in, then `last`.
fn last_read(last: &[Look]) -> (Result<Finalization, MicError>, Vec<i16>) {
    let gate = CollectionGate::default();
    let token = collecting(&gate);
    let mut looks = vec![Look::Good((0, &[1, 2, 3, 4])), Look::Empty];
    looks.extend(last);
    play(
        &token,
        2,
        &looks,
        &mut |look| {
            if look == 1 {
                gate.release_at(GESTURE, || Ok(ACCEPTED + 10 * FRAME));
            }
        },
        &|| {},
    )
}

#[test]
fn a_last_read_that_goes_wrong_keeps_what_the_hold_already_had() {
    let faults: [fn(Audio) -> Look; 6] = [
        |_| Look::Unavailable,
        Look::TimestampError,
        Look::NoTimestamp,
        Look::ShortBytes,
        Look::NotFinite,
        |(first, samples)| Look::Good((first + 1, samples)),
    ];
    for fault in faults {
        // The packet behind the fault is good but stays out: the read has ended.
        let first = vec![fault((4, &[5, 6])), Look::Good((6, &[7, 8]))];
        let second = vec![
            Look::Good((4, &[5, 6])),
            fault((6, &[7])),
            Look::Good((7, &[8])),
        ];
        for (looks, kept) in [(first, 4), (second, 6)] {
            let (result, sent) = last_read(&looks);
            assert_eq!(
                result,
                Ok(Finalization::Released { packets: 1 }),
                "{looks:?}"
            );
            assert_eq!(sent, (1..=kept).collect::<Vec<i16>>(), "{looks:?}");
        }
    }
}

#[test]
fn a_last_read_that_cannot_return_its_buffer_still_fails_the_hold() {
    // Before key-up, and after it, where the packet's audio is never asked for.
    for packet in [(4, &[5, 6][..]), (10, &[11, 12][..])] {
        assert_eq!(
            last_read(&[Look::Unreturned(packet, MicError::Unconfirmed)]),
            (Err(MicError::Unconfirmed), vec![])
        );
        assert_eq!(
            last_read(&[Look::Unreturned(packet, MicError::Unavailable)]),
            (Ok(Finalization::Discarded(MicError::Unavailable)), vec![])
        );
    }
}

#[test]
fn the_last_read_stops_at_the_first_packet_it_cannot_use() {
    for (last, key_up) in [
        (Look::Good((5, &[6])), 5),
        (Look::Good((6, &[7])), 8),
        (Look::TimestampError((5, &[6])), 8),
        (Look::NoTimestamp((5, &[6])), 8),
        (Look::Unavailable, 8),
    ] {
        let gate = CollectionGate::default();
        let token = collecting(&gate);
        let looked = std::cell::Cell::new(0);
        let looks = [
            Look::Good((0, &[1, 2, 3, 4])),
            Look::Good((4, &[5])),
            last,
            Look::Good((5, &[6])),
        ];
        let played = play(
            &token,
            2,
            &looks,
            &mut |look| {
                looked.set(look + 1);
                if look == 1 {
                    gate.release_at(GESTURE, || Ok(ACCEPTED + key_up * FRAME));
                }
            },
            &|| {},
        );
        assert_eq!(
            played,
            (
                Ok(Finalization::Released { packets: 1 }),
                vec![1, 2, 3, 4, 5]
            ),
            "{last:?}"
        );
        assert_eq!(looked.get(), 3, "{last:?}");
    }
}

#[test]
fn the_same_faults_before_key_up_still_lose_the_hold() {
    let next: Audio = (4, &[5, 6]);
    for (fault, error) in [
        (Look::Unavailable, MicError::Unavailable),
        (Look::TimestampError(next), MicError::Timestamp),
        (Look::NoTimestamp(next), MicError::Timestamp),
        (Look::ShortBytes(next), MicError::Overflow),
        (Look::NotFinite(next), MicError::Format),
    ] {
        let gate = CollectionGate::default();
        let token = collecting(&gate);
        let looks = [Look::Good((0, &[1, 2, 3, 4])), fault];
        assert_eq!(
            play(&token, 2, &looks, &mut |_| {}, &|| {}),
            (Ok(Finalization::Discarded(error)), vec![]),
            "{fault:?}"
        );
    }
}

#[test]
fn a_last_read_the_queue_has_no_room_for_keeps_what_the_hold_already_had() {
    const CHUNK: &[i16] = &[7; 160];
    for (slots, kept) in [(2, 2), (3, 3), (4, 3)] {
        let gate = CollectionGate::default();
        let token = collecting(&gate);
        let looks = [
            Look::Good((0, CHUNK)),
            Look::Good((160, CHUNK)),
            Look::Good((320, CHUNK)),
        ];
        let (result, sent) = play(
            &token,
            slots,
            &looks,
            &mut |look| {
                if look == 1 {
                    gate.release_at(GESTURE, || Ok(ACCEPTED + 480 * FRAME));
                }
            },
            &|| {},
        );
        assert_eq!(result, Ok(Finalization::Released { packets: kept }));
        assert_eq!(sent.len(), 160 * usize::try_from(kept).unwrap());
    }
}

#[test]
fn key_up_during_a_copy_the_queue_has_no_room_for_keeps_what_the_hold_already_had() {
    const CHUNK: &[i16] = &[7; 160];
    for (slots, kept) in [(1, 1), (2, 2)] {
        let gate = CollectionGate::default();
        let token = collecting(&gate);
        let returned = std::cell::Cell::new(0);
        let (result, sent) = play(
            &token,
            slots,
            &[Look::Good((0, CHUNK)), Look::Good((160, CHUNK))],
            &mut |_| {},
            &|| {
                returned.set(returned.get() + 1);
                if returned.get() == 2 {
                    gate.release_at(GESTURE, || Ok(ACCEPTED + 320 * FRAME));
                }
            },
        );
        assert_eq!(result, Ok(Finalization::Released { packets: kept }));
        assert_eq!(sent.len(), 160 * usize::try_from(kept).unwrap());
    }
}

/// A device's stream while it is open; only one ever is.
struct Opened<'a>(&'static str, &'a std::cell::Cell<bool>);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.1.set(false);
    }
}

/// Opens "usb" as each look finds it, its open ending as `ends`, or else "default". Returns every
/// device opened, in order, and the one that stayed open or the error.
fn opens(
    saved: Option<&MicrophoneId>,
    looks: &[Result<bool, MicError>],
    ends: Result<(), MicError>,
) -> (Vec<&'static str>, Result<&'static str, MicError>) {
    let (open, looks) = (
        std::cell::Cell::new(false),
        std::cell::RefCell::new(looks.iter()),
    );
    let tried = std::cell::RefCell::new(Vec::new());
    let stream = open_saved(
        saved,
        |id| {
            assert_eq!(id.as_str(), "usb");
            let look = *looks.borrow_mut().next().expect("another look");
            look.map(|connected| connected.then_some("usb"))
        },
        || Ok("default"),
        |device| {
            tried.borrow_mut().push(device);
            assert!(!open.replace(true), "the first is closed before the next");
            let stream = Opened(device, &open);
            if device == "usb" { ends } else { Ok(()) }.map(|()| stream)
        },
    )
    .map(|stream| stream.0);
    assert!(looks.into_inner().next().is_none(), "every look was taken");
    (tried.into_inner(), stream)
}

/// Which microphone a start opens, on every system. Mutations: ignore the saved one; refuse an
/// absent one; fall back while it is still connected, or after an end that isn't the device's.
#[test]
fn a_start_opens_the_saved_microphone_and_the_default_only_when_it_is_gone() {
    let usb = MicrophoneId::new("usb").unwrap();
    let usb = Some(&usb);
    let (there, gone) = (Ok(true), Ok(false));
    let unreadable = Err(MicError::Unavailable);
    assert_eq!(opens(None, &[], Ok(())), (vec!["default"], Ok("default")));
    assert_eq!(opens(usb, &[there], Ok(())), (vec!["usb"], Ok("usb")));
    assert_eq!(
        opens(usb, &[gone], Ok(())),
        (vec!["default"], Ok("default"))
    );
    assert_eq!(
        opens(usb, &[unreadable], Ok(())),
        (vec![], Err(MicError::Unavailable))
    );
    for error in [MicError::Unavailable, MicError::Format] {
        assert_eq!(
            opens(usb, &[there, gone], Err(error)),
            (vec!["usb", "default"], Ok("default")),
            "{error:?} as it left"
        );
        for still in [there, unreadable] {
            assert_eq!(
                opens(usb, &[there, still], Err(error)),
                (vec!["usb"], Err(error)),
                "{error:?} while connected"
            );
        }
    }
    for error in [
        MicError::Cancelled,
        MicError::SessionLost,
        MicError::Deadline,
        MicError::Unconfirmed,
    ] {
        assert_eq!(
            opens(usb, &[there], Err(error)),
            (vec!["usb"], Err(error)),
            "{error:?}"
        );
    }
}
