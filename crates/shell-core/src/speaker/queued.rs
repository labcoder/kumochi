//! Per-run source queue and playback state for the internal queued output path.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    MAX_AHEAD_SEGMENTS, MAX_SEGMENTS_PER_RUN, MAX_UNPLAYED_SECONDS, OutputGeneration, RunId,
    SegmentId, SpeechPcm,
};
use zeroize::Zeroize as _;

use super::{PlaybackFailure, SEGMENT_WORDS, SPEECH_GRACE};
use crate::voice::level::VoiceLevel;

mod backend;
mod receipts;
mod timeline;
mod worker;

#[cfg(not(windows))]
#[cfg(any(test, feature = "test-support"))]
pub(crate) use backend::FixturePlayback;
#[cfg(windows)]
#[cfg(any(test, feature = "test-support"))]
pub use backend::{FixturePlayback, await_fake_disposal, serialize_playback};

#[cfg(test)]
mod tests;

#[cfg(windows)]
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(
    not(test),
    expect(unused_imports, reason = "only the crate's own tests use it")
)]
pub(crate) use backend::hold_fake_opens;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use worker::FakeOutput;
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(
    not(test),
    expect(unused_imports, reason = "only the crate's own tests use it")
)]
pub(crate) use worker::unattended;
pub(crate) use worker::{
    Command, DrawingIo, Input, Ordered, OwnerExit, StopSignal, spawn, spawn_plain,
};
pub(crate) const RATE: u32 = 24_000;
const CAPACITY: usize = 480_000;
const SEGMENT_SLOTS: usize = 256;
const _: () = assert!(
    MAX_SEGMENTS_PER_RUN == 256,
    "source gate slots cover every wire segment"
);
const _: () = assert!(
    RATE * MAX_UNPLAYED_SECONDS == 480_000,
    "capacity follows the wire source window"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Credit {
    origin: u64,
    bytes: u32,
}

pub(crate) struct Packet {
    credit: Credit,
    pcm: SpeechPcm,
}

impl Packet {
    pub(crate) fn wire(pcm: SpeechPcm, origin: u64, bytes: u32) -> Self {
        Self {
            pcm,
            credit: Credit { origin, bytes },
        }
    }

    pub(crate) fn sound(&self) -> bool {
        !self.pcm.samples.is_empty()
    }
}

impl fmt::Debug for Packet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Packet")
            .field("credit", &self.credit)
            .field("pcm", &self.pcm)
            .finish()
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        self.pcm.samples.zeroize();
    }
}

/// Expiring evidence that a run's audio is presenting: it holds Esc, never admits a microphone.
#[derive(Clone)]
pub(crate) struct Speech {
    base: Instant,
    until: Arc<AtomicU64>,
    published: Arc<Published>,
    changed: async_channel::Sender<()>,
    /// What the speaker plays, shared by every run of one output owner.
    spoken: VoiceLevel,
}

#[derive(Default)]
struct Published {
    /// Started and finished as id + 1 (0 for none), heard and silent.
    frontier: AtomicU64,
    unspoken: [AtomicU64; SEGMENT_WORDS],
    failure: OnceLock<PlaybackFailure>,
}

impl fmt::Debug for Speech {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Speech").finish_non_exhaustive()
    }
}

impl Speech {
    pub(crate) fn new(changed: async_channel::Sender<()>, spoken: VoiceLevel) -> Self {
        Self {
            base: Instant::now(),
            until: Arc::default(),
            published: Arc::default(),
            changed,
            spoken,
        }
    }

    /// Speech whose evidence holds for `held` from now.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn presented_for(changed: async_channel::Sender<()>, held: Duration) -> Self {
        let speech = Self::new(changed, VoiceLevel::default());
        let nanos = u64::try_from(held.as_nanos()).unwrap_or(u64::MAX);
        speech.until.store(nanos, Ordering::Release);
        speech
    }

    /// Holds to a grace past the frame's absolute presentation time.
    fn hold(&self, presented: Instant) {
        let now = Instant::now();
        let Some(until) = presented
            .checked_add(SPEECH_GRACE)
            .filter(|&until| presented <= now && until > now)
        else {
            return;
        };
        let nanos = u64::try_from(until.saturating_duration_since(self.base).as_nanos())
            .unwrap_or(u64::MAX)
            .max(1);
        let before = self.at(self.until.fetch_max(nanos, Ordering::AcqRel));
        let now = Instant::now();
        if until > now && before.is_none_or(|at| at <= now) {
            let _woken = self.changed.try_send(());
        }
    }

    fn clear(&self) {
        if self.until.swap(0, Ordering::AcqRel) != 0 {
            let _woken = self.changed.try_send(());
        }
    }

    /// Publishes how far playback has got, waking the reader only when it moved. The packed
    /// frontier and every unspoken word are stored before the wake, so a reader that catches a
    /// half-updated snapshot is woken again by the change it missed.
    pub(crate) fn reached(&self, level: crate::speaker::Frontier) {
        let mark = |id: Option<SegmentId>| id.map_or(0, |id| u64::from(id.0) + 1);
        let silent = level.silent || self.published.frontier.load(Ordering::Acquire) >> 63 == 1;
        let packed = mark(level.started)
            | mark(level.finished) << 32
            | u64::from(level.heard) << 62
            | u64::from(silent) << 63;
        let mut changed = self.published.frontier.swap(packed, Ordering::AcqRel) != packed;
        for (slot, word) in self.published.unspoken.iter().zip(level.unspoken) {
            let before = slot.load(Ordering::Acquire);
            if word & !before != 0 {
                let before = slot.fetch_or(word, Ordering::AcqRel);
                changed |= word & !before != 0;
            }
        }
        if changed {
            let _woken = self.changed.try_send(());
        }
    }

    /// No more sound comes for this run: its playback stopped, by Esc, a revoke or a fault, or
    /// it was bound with talk-back off.
    pub(crate) fn silenced(&self) {
        if self.published.frontier.fetch_or(1 << 63, Ordering::AcqRel) >> 63 == 0 {
            let _woken = self.changed.try_send(());
        }
    }

    pub(crate) fn failed(&self, reason: PlaybackFailure) {
        if self.published.failure.set(reason).is_ok() {
            tracing::warn!(kind = ?reason, "speech playback missed audio");
            let _woken = self.changed.try_send(());
        }
    }

    pub(crate) fn failure(&self) -> Option<PlaybackFailure> {
        self.published.failure.get().copied()
    }

    /// How far playback of `run`, this speech's run, has got.
    pub(crate) fn frontier(&self, run: RunId) -> crate::speaker::Frontier {
        let packed = self.published.frontier.load(Ordering::Acquire);
        let mark = |bits: u64| {
            u32::try_from(bits & 0xffff_ffff)
                .ok()
                .and_then(|id| id.checked_sub(1))
                .map(SegmentId)
        };
        let mut unspoken = [0; SEGMENT_WORDS];
        for (word, slot) in unspoken.iter_mut().zip(self.published.unspoken.iter()) {
            *word = slot.load(Ordering::Acquire);
        }
        crate::speaker::Frontier {
            run,
            started: mark(packed),
            finished: mark(packed >> 32 & 0x3fff_ffff),
            silent: packed >> 63 == 1,
            heard: packed >> 62 & 1 == 1,
            unspoken,
        }
    }

    /// When the evidence runs out, while it still holds.
    pub(crate) fn until(&self) -> Option<Instant> {
        self.until_at(Instant::now())
    }

    fn until_at(&self, now: Instant) -> Option<Instant> {
        self.at(self.until.load(Ordering::Acquire))
            .filter(|at| *at > now)
    }

    fn at(&self, nanos: u64) -> Option<Instant> {
        (nanos != 0).then(|| self.base + Duration::from_nanos(nanos))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Admission {
    Return(Credit),
    Held,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Delivery,
    Order,
    Size,
}

struct Segment {
    id: SegmentId,
    first: u64,
    samples: u32,
    next_seq: u32,
    ended: bool,
}

impl Segment {
    fn end(&self) -> u64 {
        self.first + u64::from(self.samples)
    }
}

struct Queue {
    run: RunId,
    logical: OutputGeneration,
    stopped: bool,
    retired: u64,
    received: u64,
    next_segment: u32,
    completed: u32,
    completed_samples: [u32; SEGMENT_SLOTS],
    discarded: [bool; SEGMENT_SLOTS],
    staged: [bool; SEGMENT_SLOTS],
    unheard: [bool; SEGMENT_SLOTS],
    /// Segments with a due presentation observation on a physical route.
    presented: [u64; SEGMENT_WORDS],
    /// Segments that completed with no presented sample, by segment id.
    unspoken: [u64; SEGMENT_WORDS],
    samples: VecDeque<i16>,
    segments: VecDeque<Segment>,
    held: Option<Packet>,
}

impl Queue {
    fn new(run: RunId, logical: OutputGeneration) -> Self {
        Self {
            run,
            logical,
            stopped: false,
            retired: 0,
            received: 0,
            next_segment: 0,
            completed: 0,
            completed_samples: [0; SEGMENT_SLOTS],
            discarded: [false; SEGMENT_SLOTS],
            staged: [false; SEGMENT_SLOTS],
            unheard: [false; SEGMENT_SLOTS],
            presented: [0; SEGMENT_WORDS],
            unspoken: [0; SEGMENT_WORDS],
            samples: VecDeque::with_capacity(CAPACITY),
            segments: VecDeque::new(),
            held: None,
        }
    }

    fn segment(&self, id: SegmentId) -> Option<&Segment> {
        self.segments.iter().find(|segment| segment.id == id)
    }

    fn discarded(&self, id: SegmentId) -> bool {
        usize::try_from(id.0)
            .ok()
            .and_then(|index| self.discarded.get(index))
            .copied()
            .unwrap_or(false)
    }

    fn note_staged(&mut self, id: SegmentId) {
        if let Ok(index) = usize::try_from(id.0)
            && let Some(staged) = self.staged.get_mut(index)
        {
            *staged = true;
        }
    }

    fn was_staged(&self, id: SegmentId) -> bool {
        usize::try_from(id.0).is_ok_and(|index| self.staged.get(index) == Some(&true))
    }

    fn has_unheard(&self, id: SegmentId) -> bool {
        usize::try_from(id.0).is_ok_and(|index| self.unheard.get(index) == Some(&true))
    }

    /// A physical route presented `id`: it is spoken, whatever completes it later.
    fn note_presented(&mut self, id: SegmentId) {
        if let Ok(index) = usize::try_from(id.0)
            && let Some(word) = self.presented.get_mut(index / 64)
        {
            *word |= 1_u64 << (index % 64);
        }
    }

    fn note_unheard(&mut self, through: u64) {
        for segment in self
            .segments
            .iter()
            .take_while(|segment| segment.first < through)
        {
            if segment.samples != 0
                && segment.end() > self.retired
                && let Ok(index) = usize::try_from(segment.id.0)
                && let Some(unheard) = self.unheard.get_mut(index)
            {
                *unheard = true;
            }
        }
    }

    fn current(&self, pcm: &SpeechPcm) -> bool {
        !self.stopped && pcm.run == self.run && pcm.output_generation == self.logical
    }

    fn offer(&mut self, packet: Packet) -> Result<Admission, Fault> {
        if packet.pcm.output_generation != self.logical {
            return Ok(Admission::Return(packet.credit));
        }
        if packet.pcm.run > self.run {
            return Err(Fault::Order);
        }
        if self.stopped || packet.pcm.run < self.run {
            return Ok(Admission::Return(packet.credit));
        }
        if self.held.is_some() {
            return Err(Fault::Order);
        }
        let pcm = &packet.pcm;
        pcm.check(RATE).map_err(|_| Fault::Size)?;
        let continuing = self.segments.back().filter(|segment| !segment.ended);
        let (samples, next_seq) = if let Some(segment) = continuing {
            if segment.id != pcm.segment {
                return Err(Fault::Order);
            }
            (segment.samples, segment.next_seq)
        } else {
            if pcm.segment.0 != self.next_segment || self.next_segment >= MAX_SEGMENTS_PER_RUN {
                return Err(Fault::Order);
            }
            (0, 0)
        };
        if pcm.seq != next_seq {
            return Err(Fault::Order);
        }
        let count = u32::try_from(pcm.samples.len()).map_err(|_| Fault::Size)?;
        let total = samples.checked_add(count).ok_or(Fault::Size)?;
        if total > RATE * kumochi_protocol::message::MAX_SEGMENT_SECONDS
            || pcm.last.is_some_and(|last| last != total)
        {
            return Err(Fault::Size);
        }
        let ahead = u32::try_from(self.segments.len()).map_err(|_| Fault::Size)?;
        if self.samples.len() + pcm.samples.len() > CAPACITY
            || continuing.is_none() && ahead > MAX_AHEAD_SEGMENTS
        {
            self.held = Some(packet);
            return Ok(Admission::Held);
        }
        if continuing.is_none() {
            self.segments.push_back(Segment {
                id: pcm.segment,
                first: self.received,
                samples: 0,
                next_seq: 0,
                ended: false,
            });
            self.next_segment += 1;
        }
        let segment = self.segments.back_mut().ok_or(Fault::Order)?;
        segment.samples = total;
        segment.next_seq = next_seq.checked_add(1).ok_or(Fault::Size)?;
        segment.ended = pcm.last.is_some();
        self.received += u64::from(count);
        self.samples.extend(pcm.samples.iter().copied());
        self.complete_segments();
        Ok(Admission::Return(packet.credit))
    }

    fn retry(&mut self) -> Result<Option<Credit>, Fault> {
        let Some(packet) = self.held.take() else {
            return Ok(None);
        };
        match self.offer(packet)? {
            Admission::Return(credit) => Ok(Some(credit)),
            Admission::Held => Ok(None),
        }
    }

    fn retire(&mut self, count: usize) -> usize {
        let count = count.min(self.samples.len());
        for sample in self.samples.range_mut(..count) {
            sample.zeroize();
        }
        self.samples.drain(..count);
        self.retired += u64::try_from(count).expect("bounded source queue");
        self.complete_segments();
        count
    }

    fn complete_segments(&mut self) {
        while self
            .segments
            .front()
            .is_some_and(|segment| segment.ended && segment.end() <= self.retired)
        {
            let segment = self
                .segments
                .pop_front()
                .expect("checked the completed segment");
            let index = usize::try_from(self.completed).expect("bounded segment id");
            self.completed_samples[index] = segment.samples;
            let id = usize::try_from(segment.id.0).expect("bounded segment id");
            let presented = self
                .presented
                .get(id / 64)
                .is_some_and(|word| word & (1_u64 << (id % 64)) != 0);
            if !presented && let Some(word) = self.unspoken.get_mut(id / 64) {
                *word |= 1_u64 << (id % 64);
            }
            self.completed += 1;
        }
    }

    fn stop(&mut self) -> (usize, Option<Credit>) {
        self.stopped = true;
        let discarded = self.samples.len();
        for sample in &mut self.samples {
            sample.zeroize();
        }
        self.samples.clear();
        self.segments.clear();
        (discarded, self.held.take().map(|packet| packet.credit))
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        for sample in &mut self.samples {
            sample.zeroize();
        }
    }
}
