//! How much of one live run's reply may show while Kumo speaks it. No
//! clock reads and no I/O: time is passed in, and `revealed` changes only on an input or the
//! one deadline.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

use kumochi_protocol::message::SegmentId;

use crate::speaker::{Frontier, SEGMENT_WORDS};

/// shortcut: the three fail-open waits are guesses, tuned at the desk on the reference machine.
const LATE: Duration = Duration::from_secs(1);
const STALLED: Duration = Duration::from_secs(3);
/// The longest segment is 30 s; a started one that ends nothing for longer is stuck.
const STUCK: Duration = Duration::from_secs(32);

/// How much of one live run's delivered reply may show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pacing {
    state: State,
    /// Bytes of the run's reply received.
    received: usize,
    /// Announced segments not yet reached, oldest first, with when each was announced.
    waiting: VecDeque<(SegmentId, usize, Instant)>,
    last: Option<(SegmentId, usize)>,
    /// The furthest reached segment's end.
    reached: usize,
    started: Option<SegmentId>,
    finished: Option<SegmentId>,
    /// Segments the worker reports completed with no presented audio, by segment id.
    unspoken: [u64; SEGMENT_WORDS],
    /// Announced segment ends in delivered bytes, ascending by id.
    ends: Vec<(SegmentId, usize)>,
    /// When the voice last went idle, once it has spoken.
    idle_from: Option<Instant>,
    /// When the newest started segment began, while it plays.
    busy_from: Option<Instant>,
    /// Hidden text by arrival: each delta's end and when it arrived.
    hidden: VecDeque<(usize, Instant)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    /// Nothing has arrived for the run yet.
    #[default]
    Start,
    /// Text shows as playback reaches it.
    Paced,
    /// Everything received shows, for the rest of the run. Nothing leaves this state.
    Open,
}

impl Pacing {
    /// An unpaced run that received `bytes`.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn replied(bytes: usize) -> Self {
        let mut pacing = Self::default();
        pacing.text(bytes, Instant::now());
        pacing
    }

    /// `ReplySpeech { spoken: true }`: a spoken run says so once, before its first text.
    pub fn spoken(&mut self) {
        match self.state {
            State::Start => self.state = State::Paced,
            State::Paced => self.open(),
            State::Open => {}
        }
    }

    /// `AssistantText` arrived; `received` is the run's reply length so far.
    pub fn text(&mut self, received: usize, now: Instant) {
        self.received = self.received.max(received);
        match self.state {
            State::Start => self.open(),
            State::Paced if self.received > self.revealed_paced() => {
                self.hidden.push_back((self.received, now));
            }
            State::Paced | State::Open => {}
        }
    }

    /// `ReplySegment`: a hint, checked to ascend and to stay within the text received.
    pub fn segment(&mut self, segment: SegmentId, text_end: u32, now: Instant) {
        if self.state != State::Paced {
            self.open();
            return;
        }
        let end = usize::try_from(text_end).unwrap_or(usize::MAX);
        if end > self.received || self.last.is_some_and(|(id, at)| id >= segment || at > end) {
            self.open();
            return;
        }
        self.last = Some((segment, end));
        self.ends.push((segment, end));
        self.waiting.push_back((segment, end, now));
        self.reach();
    }

    /// The worker's level for this run. Before pacing begins it is only remembered.
    pub fn frontier(&mut self, level: Frontier, now: Instant) {
        if self.state == State::Open {
            return;
        }
        if level.silent {
            self.open();
            return;
        }
        let (idle, started) = (self.idle(), self.started);
        if level.started > self.started {
            self.started = level.started;
            self.busy_from = Some(now);
        }
        self.finished = self.finished.max(level.finished);
        for (bits, level) in self.unspoken.iter_mut().zip(level.unspoken) {
            *bits |= level;
        }
        // A segment that started and finished between two reads still ended a busy voice.
        if self.idle() {
            self.busy_from = None;
            if !idle || self.started > started {
                self.idle_from = Some(now);
            }
        }
        if self.state == State::Paced {
            self.reach();
        }
    }

    /// The armed deadline fired.
    pub fn tick(&mut self, now: Instant) {
        if self.deadline().is_some_and(|deadline| deadline <= now) {
            self.open();
        }
    }

    /// `RunEnd`, or `ReplySpeech { spoken: false }`: no more text, or no more segments.
    pub fn ended(&mut self) {
        self.open();
    }

    /// Any stop of this run's speech. Sticky, whenever it arrives.
    pub fn stopped(&mut self) {
        self.open();
    }

    /// Bytes of the delivered reply that may show.
    #[must_use]
    pub fn revealed(&self) -> usize {
        match self.state {
            State::Start | State::Open => self.received,
            State::Paced => self.revealed_paced(),
        }
    }

    /// Text shows as playback reaches it, so it can change with no text arriving.
    #[must_use]
    pub fn paced(&self) -> bool {
        self.state == State::Paced
    }

    /// The delivered byte ranges of the reply whose segments completed with no audio presented,
    /// ascending and merged. Empty unless the run is paced. A range is clipped to what may show,
    /// so a bit that arrives before its segment's end or reveal names nothing yet.
    #[must_use]
    pub fn unspoken(&self) -> Unspoken<'_> {
        Unspoken {
            ends: if self.state == State::Paced {
                &self.ends
            } else {
                &[]
            },
            bits: &self.unspoken,
            shown: self.revealed(),
            index: 0,
            start: 0,
        }
    }

    /// What the accessible name depends on while paced: the unspoken bits and how many segment
    /// ends are known. The shell's pacing fingerprint carries this, so a skip-only change
    /// refreshes the name even when the visible text does not move.
    #[must_use]
    pub fn name_state(&self) -> ([u64; SEGMENT_WORDS], usize) {
        if self.state != State::Paced {
            return ([0; SEGMENT_WORDS], 0);
        }
        // Bits for a segment no `ReplySegment` announced cannot name anything, so they do not
        // belong in the fingerprint that decides whether to publish the row again.
        let mut bits = [0; SEGMENT_WORDS];
        for &(id, _) in &self.ends {
            if !unspoken_bit(&self.unspoken, id) {
                continue;
            }
            let Ok(index) = usize::try_from(id.0) else {
                continue;
            };
            if let Some(word) = bits.get_mut(index / 64) {
                *word |= 1_u64 << (index % 64);
            }
        }
        (bits, self.ends.len())
    }

    /// When to call `tick` next.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        if self.state != State::Paced {
            return None;
        }
        if let Some(busy) = self.busy_from {
            return Some(busy + STUCK);
        }
        let after_idle = |at: Instant| self.idle_from.map_or(at, |idle| idle.max(at));
        let late = self
            .waiting
            .front()
            .map(|&(_, _, at)| after_idle(at) + LATE);
        let stalled = self.hidden.front().map(|&(_, at)| after_idle(at) + STALLED);
        late.into_iter().chain(stalled).min()
    }

    fn revealed_paced(&self) -> usize {
        self.reached.min(self.received)
    }

    /// No segment has started without finishing.
    fn idle(&self) -> bool {
        self.started <= self.finished
    }

    /// Shows up to the furthest segment playback has reached, and forgets what that covers.
    fn reach(&mut self) {
        let mark = self.started.max(self.finished);
        while let Some(&(id, end, _)) = self.waiting.front() {
            if Some(id) > mark {
                break;
            }
            self.reached = self.reached.max(end);
            self.waiting.pop_front();
        }
        let shown = self.revealed_paced();
        while self.hidden.front().is_some_and(|&(end, _)| end <= shown) {
            self.hidden.pop_front();
        }
    }

    fn open(&mut self) {
        self.state = State::Open;
        self.waiting = VecDeque::new();
        self.hidden = VecDeque::new();
    }
}

/// The ranges [`Pacing::unspoken`] yields, ascending and merged.
pub struct Unspoken<'a> {
    ends: &'a [(SegmentId, usize)],
    bits: &'a [u64; SEGMENT_WORDS],
    shown: usize,
    index: usize,
    start: usize,
}

impl Iterator for Unspoken<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(&(id, end)) = self.ends.get(self.index) {
            let start = self.start;
            self.start = end;
            self.index += 1;
            if !unspoken_bit(self.bits, id) {
                continue;
            }
            let mut range = start..end.min(self.shown);
            if range.start >= range.end {
                continue;
            }
            while let Some(&(next_id, next_end)) = self.ends.get(self.index) {
                if !unspoken_bit(self.bits, next_id) {
                    break;
                }
                self.start = next_end;
                self.index += 1;
                range.end = next_end.min(self.shown);
                if range.end < next_end {
                    break;
                }
            }
            return Some(range);
        }
        None
    }
}

fn unspoken_bit(bits: &[u64; SEGMENT_WORDS], id: SegmentId) -> bool {
    usize::try_from(id.0).is_ok_and(|id| {
        bits.get(id / 64)
            .is_some_and(|word| word & (1_u64 << (id % 64)) != 0)
    })
}

#[cfg(test)]
#[path = "pacing_tests.rs"]
mod tests;
