//! The queued speaker and capture-inhibit fixture types (docs/development/speaker.md).

#[expect(
    dead_code,
    reason = "the drawing conductor and its ports have no live callers yet"
)]
pub(crate) mod conductor;
#[expect(
    dead_code,
    reason = "the worker's Expect, Pause and Resume commands have no production sender yet"
)]
pub(crate) mod queued;
mod tail;

use std::time::Duration;

use kumochi_protocol::message::{MAX_SEGMENTS_PER_RUN, RunId, SegmentId};

pub use tail::{FAULT, RELEASED, Snapshot, Tail, UNKNOWN};

pub(crate) const DRAIN: Duration = Duration::from_millis(500);
pub(crate) const STALL: Duration = Duration::from_millis(200);
pub(crate) const SPEECH_GRACE: Duration = Duration::from_millis(500);

/// Why some of a reply's audio couldn't play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackFailure {
    Unavailable,
    Interrupted,
}

/// The `u64` words of [`Frontier::unspoken`]: one bit per segment of a run.
pub const SEGMENT_WORDS: usize = 4;
const _: () = assert!(
    MAX_SEGMENTS_PER_RUN == 256 && SEGMENT_WORDS * 64 == 256,
    "the frontier's unspoken bitset covers every wire segment"
);

/// How far playback of one run has got. It only moves forward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frontier {
    pub run: RunId,
    /// The latest segment with a due presentation observation on a physical route.
    pub started: Option<SegmentId>,
    /// The latest segment that is over: played, closed with no audio, or discarded.
    pub finished: Option<SegmentId>,
    /// No sound is coming: the worker paces this run with no physical route, or its playback
    /// stopped. Once set, it stays set.
    pub silent: bool,
    /// Every sample the run admitted so far was presented on a physical route, at least one was,
    /// and no stop was asked. Lost, discarded or stopped audio clears it for good.
    pub heard: bool,
    /// Segments that completed with no presentation observation on a physical route, as a bit
    /// set by segment id: word `id / 64`, bit `id % 64`. Set once, at completion, never cleared.
    pub unspoken: [u64; SEGMENT_WORDS],
}

/// Commands observed by the capture-inhibit fixtures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Stop the named run.
    Stop(RunId),
    /// Pause under the inhibit's serial.
    Pause(u32),
    /// Resume under the inhibit's serial.
    Resume(u32),
}
