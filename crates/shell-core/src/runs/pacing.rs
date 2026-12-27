//! How much of one live run's reply may show while Kumo speaks it. No
//! clock reads and no I/O: time is passed in, and `revealed` changes only on an input or the
//! one deadline.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{MAX_DRAW_STEPS_PER_RUN, MAX_SEGMENTS_PER_RUN, SegmentId};

use crate::speaker::{Frontier, SEGMENT_WORDS};

/// shortcut: the three fail-open waits are guesses, tuned at the desk on the reference machine.
const LATE: Duration = Duration::from_millis(500);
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
    unsegmented: Vec<Range<usize>>,
    /// When the voice last went idle, once it has spoken.
    idle_from: Option<Instant>,
    /// When the newest started segment began, while it plays.
    busy_from: Option<Instant>,
    /// Hidden text by arrival: each delta's end and when it arrived.
    hidden: VecDeque<(usize, Instant)>,
    /// The voice can't be placed in the text any more: its speech stopped, or a hint was wrong.
    lost: bool,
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
        if self.state == State::Start || self.lost {
            self.open();
            return;
        }
        let end = usize::try_from(text_end).unwrap_or(usize::MAX);
        if segment.0 >= MAX_SEGMENTS_PER_RUN
            || end > self.received
            || self.last.is_some_and(|(id, at)| id >= segment || at > end)
            || self
                .unsegmented
                .last()
                .is_some_and(|range| range.end >= end)
        {
            self.stopped();
            return;
        }
        self.last = Some((segment, end));
        self.ends.push((segment, end));
        if self.state == State::Paced {
            self.waiting.push_back((segment, end, now));
            self.reach();
        }
    }

    pub(super) fn unsegmented(&mut self, range: Range<u32>, kept: &str) {
        if self.lost {
            return;
        }
        let (Ok(start), Ok(end)) = (usize::try_from(range.start), usize::try_from(range.end))
        else {
            self.open();
            return;
        };
        if self.state == State::Start
            || start >= end
            || end != self.received
            || self.last.is_some_and(|(_, end)| end > start)
            || self
                .unsegmented
                .last()
                .is_some_and(|range| range.end > start)
            || self.unsegmented.len() >= MAX_DRAW_STEPS_PER_RUN
            || [start, end]
                .into_iter()
                .any(|at| at <= kept.len() && !kept.is_char_boundary(at))
        {
            self.open();
            return;
        }
        self.unsegmented.push(start..end);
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

    /// `RunEnd`: no more text.
    pub fn ended(&mut self) {
        self.open();
    }

    /// Any stop of this run's speech, or `ReplySpeech { spoken: false }`: what plays from here on may
    /// not be all of its sentence. Sticky, whenever it arrives.
    pub fn stopped(&mut self) {
        self.lost = true;
        self.open();
    }

    /// Where the sentence of `segment` stands in the delivered reply, also once a late voice opened
    /// the run. None once speech stopped, and for what isn't in the reply, as a drawing's line.
    #[must_use]
    pub fn sentence(&self, segment: SegmentId) -> Option<Range<usize>> {
        if self.lost {
            return None;
        }
        let at = (self.ends)
            .binary_search_by_key(&segment, |&(id, _)| id)
            .ok()?;
        let end = self.ends[at].1;
        let before = at.checked_sub(1).map_or(0, |before| self.ends[before].1);
        // Drawing lines written in before it aren't said.
        let silent = (self.unsegmented.iter().rev()).find(|range| range.end <= end);
        Some(silent.map_or(before, |range| range.end.max(before))..end)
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

    /// The delivered ranges of silent drawing lines and segments with no audio presented, in
    /// ascending order and merged. Empty unless paced, and clipped to what may show.
    #[must_use]
    pub fn unspoken(&self) -> Unspoken<'_> {
        Unspoken {
            ends: if self.state == State::Paced {
                &self.ends
            } else {
                &[]
            },
            unsegmented: &self.unsegmented,
            bits: &self.unspoken,
            shown: self.revealed(),
            start: 0,
            next: None,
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
            .filter(|_| self.finished.is_some())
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
    unsegmented: &'a [Range<usize>],
    bits: &'a [u64; SEGMENT_WORDS],
    shown: usize,
    start: usize,
    next: Option<Range<usize>>,
}

impl Unspoken<'_> {
    fn next_piece(&mut self) -> Option<Range<usize>> {
        while let Some((&(id, end), ends)) = self.ends.split_first() {
            if self.start >= self.shown {
                break;
            }
            let end = end.min(self.shown);
            let skipped = unspoken_bit(self.bits, id);
            while let Some((marker, rest)) = self.unsegmented.split_first() {
                if marker.end > end {
                    break;
                }
                self.unsegmented = rest;
                if !skipped {
                    return Some(marker.clone());
                }
            }
            let start = self.start;
            self.start = end;
            self.ends = ends;
            if skipped && start < end {
                return Some(start..end);
            }
        }
        None
    }
}

impl Iterator for Unspoken<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut range = self.next.take().or_else(|| self.next_piece())?;
        while let Some(piece) = self.next_piece() {
            if range.end < piece.start {
                self.next = Some(piece);
                break;
            }
            range.end = range.end.max(piece.end);
        }
        Some(range)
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
