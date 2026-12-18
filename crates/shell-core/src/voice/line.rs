//! A screen hold's pointer line: where the pointer goes while the keys are down, sampled on
//! every frame. The brain paints the same path on the hold's image
//! (`crates/brain/src/screen/ink.rs`) as one capsule per segment, pink inside a white edge. The
//! colours and widths here are that painter's. The brain's test and the shell's stroke test
//! (through `strokes`) pin the same literals; a core-side pin comes with the first shell-nsh
//! consumer.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use kumochi_protocol::geometry::{MAX_PATH_POINTS, PathPoint, PhysicalPoint, PointerPath};
use kumochi_protocol::message::GestureId;
use kumochi_scene::geom::Vec2;

use crate::input::path::{FADE, PathRecorder, alpha_ms};

/// Whether a release carries the whole path opaque, as the GPUI shell draws the line, or the
/// fading line `NativeShell` draws.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trail {
    Whole,
    Fading,
}

/// The painter's colours.
pub const PINK: [u8; 3] = [255, 20, 147];
pub const WHITE: [u8; 3] = [255, 255, 255];
/// The painter's half-widths in image pixels: 3 pixels of pink inside a 1-pixel white edge.
pub const CORE: f32 = 1.5;
pub const EDGE: f32 = 2.5;
/// What the brain shrinks a display's picture to fit; it never enlarges one.
pub const IMAGE_LIMIT: [u32; 2] = [1280, 720];

/// The running screen hold's sampler, shared with the overlay's root, which paints its line.
pub type Held = Rc<RefCell<Option<Sampler>>>;

/// Whether a hold's line has anything to paint.
pub fn drawn(held: &Held) -> bool {
    held.borrow()
        .as_ref()
        .is_some_and(|sampler| sampler.line.len() > 1)
}

/// How many of a display's physical pixels one pixel of its picture covers.
pub fn shrink(display: [u32; 2]) -> f32 {
    let [across, down] = [0, 1].map(|axis| f64::from(display[axis]) / f64::from(IMAGE_LIMIT[axis]));
    narrow(across.max(down).max(1.0))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a picture's shrink is a small ratio"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

/// One screen hold's sampling: its recorder and the line as the overlay strokes it. The host's
/// frames feed it while the hold runs. It has no `Debug`: where the user pointed is theirs.
pub struct Sampler {
    gesture: GestureId,
    recorder: PathRecorder,
    trail: Trail,
    /// The recorder's points and then the pointer's own place, as the overlay strokes them,
    /// copied only when either changes.
    line: Vec<Vec2>,
    /// When each point of `line` was drawn, so its alpha can follow the frame's clock.
    stamps: Vec<Instant>,
    /// The clock of the last frame the line was handed out at.
    drawn: Instant,
    /// Whether a stage presented this line, and [`Self::shown`] replaced it with what it drew.
    shown: bool,
}

impl Sampler {
    /// A sampler for a shell that draws the line whole and opaque: the GPUI shell.
    pub fn new(gesture: GestureId, recorder: PathRecorder) -> Self {
        Self::with(gesture, recorder, Trail::Whole)
    }

    /// A sampler for `NativeShell`, whose line fades behind the pointer: its release carries the
    /// line the last frame drew, each point at the alpha it was drawn at.
    pub fn fading(gesture: GestureId, recorder: PathRecorder) -> Self {
        Self::with(gesture, recorder, Trail::Fading)
    }

    fn with(gesture: GestureId, recorder: PathRecorder, trail: Trail) -> Self {
        Self {
            gesture,
            recorder,
            trail,
            line: Vec::with_capacity(MAX_PATH_POINTS),
            stamps: Vec::with_capacity(MAX_PATH_POINTS),
            drawn: Instant::now(),
            shown: false,
        }
    }

    pub fn gesture(&self) -> GestureId {
        self.gesture
    }

    /// Records where the pointer is at `now`. True when the line changed and the overlay must
    /// repaint: a point was kept, or the pointer the line ends at moved.
    pub fn sample(&mut self, point: PhysicalPoint, now: Instant) -> bool {
        let end = self.recorder.end();
        let changed = self.recorder.sample(point, now) || self.recorder.end() != end;
        if changed {
            let points = self.recorder.points();
            // The kept points trail the pointer by the easing; the line still reaches it.
            let end = self.recorder.end().filter(|end| points.last() != Some(end));
            self.line.clear();
            self.line
                .extend(points.iter().copied().chain(end).map(centre));
            self.stamps.clear();
            self.stamps.extend_from_slice(self.recorder.stamps());
            if end.is_some() {
                self.stamps.push(now);
            }
        }
        changed
    }

    /// Takes the line to `now`: drops the points faded to nothing and remembers the clock, so
    /// the release carries exactly the line this frame drew. The fade moves with the clock
    /// alone, so a shell calls it every frame, whether or not the pointer moved.
    pub fn frame(&mut self, now: Instant) {
        let elapsed = self.elapsed(now);
        let gone = self
            .stamps
            .iter()
            .take_while(|stamp| alpha_ms(elapsed.saturating_sub(self.born_of(**stamp))) == 0)
            .count();
        self.line.drain(..gone);
        self.stamps.drain(..gone);
        if self.trail == Trail::Fading
            && let Some(cutoff) = now.checked_sub(FADE)
        {
            self.recorder.forget_before(cutoff);
        }
        self.drawn = now;
    }

    /// Each point's fade time in whole milliseconds from the line's oldest point, in step with
    /// [`Self::line`]: what the stage's shader counts its fade from.
    pub fn born(&self) -> impl Iterator<Item = u32> + '_ {
        self.stamps.iter().map(|stamp| self.born_of(*stamp))
    }

    /// `now` in whole milliseconds from the line's oldest point.
    pub fn elapsed(&self, now: Instant) -> u32 {
        let Some(origin) = self.origin() else {
            return 0;
        };
        millis(now.saturating_duration_since(origin))
    }

    /// The line's oldest point's stamp, which its fade times count from. It moves when that
    /// point is pruned, and every fade time moves with it.
    fn origin(&self) -> Option<Instant> {
        self.stamps.first().copied()
    }

    fn born_of(&self, stamp: Instant) -> u32 {
        let Some(origin) = self.origin() else {
            return 0;
        };
        millis(stamp.saturating_duration_since(origin))
    }

    /// The alpha each point of [`Self::line`] is drawn at at `now`, oldest first: the fade takes
    /// a point from opaque to nothing over [`crate::input::path::FADE`].
    pub fn faded(&self, now: Instant) -> impl Iterator<Item = u8> + '_ {
        let elapsed = self.elapsed(now);
        self.born()
            .map(move |born| alpha_ms(elapsed.saturating_sub(born)))
    }

    /// The clock of the last frame handed out.
    pub const fn drawn(&self) -> Instant {
        self.drawn
    }

    /// Keeps the line a stage last presented and the clock it drew it at, in place of the newest
    /// sample: a fading release carries what the user saw, not what was sampled after. Only
    /// differences of the times matter, so they hang from a base of their own.
    pub fn shown(&mut self, points: &[[f32; 2]], born: &[u32], now: u32) {
        let base = Instant::now();
        self.line.clear();
        self.line
            .extend(points.iter().map(|&[x, y]| Vec2::new(x, y)));
        self.stamps.clear();
        self.stamps.extend(
            born.iter()
                .map(|at| base + Duration::from_millis(u64::from(*at))),
        );
        self.drawn = base + Duration::from_millis(u64::from(now));
        self.shown = true;
    }

    /// The line so far, in physical pixels from the primary display's origin, which is the
    /// desktop's.
    pub fn line(&self) -> &[Vec2] {
        &self.line
    }

    /// The physical size of the display the line is drawn on.
    pub const fn display(&self) -> [u32; 2] {
        self.recorder.display().size
    }

    /// Stops sampling and gives the path a release carries. The GPUI shell, which draws the line
    /// whole, gets the whole path ending at `pointer`, where the pointer was when the keys came
    /// up. `NativeShell` gets the line the last frame drew, each point at the alpha it was drawn
    /// at: the key-up pointer never adds or restamps a point the user didn't see.
    pub fn finish(self, pointer: PhysicalPoint) -> PointerPath {
        match self.trail {
            Trail::Whole => self.recorder.finish(pointer),
            // Nothing was shown yet: the release carries no ink the user didn't see.
            Trail::Fading if !self.shown => PointerPath(Vec::new()),
            Trail::Fading => {
                let elapsed = self.elapsed(self.drawn);
                let origin = self.origin();
                let born_of = |stamp: Instant| {
                    origin.map_or(0, |origin| millis(stamp.saturating_duration_since(origin)))
                };
                PointerPath(
                    self.line
                        .iter()
                        .zip(&self.stamps)
                        // A point kept after the last frame wasn't drawn; its fade would read
                        // as opaque from a clock before it.
                        .filter(|(_, stamp)| **stamp <= self.drawn)
                        .filter_map(|(at, stamp)| {
                            let alpha = alpha_ms(elapsed.saturating_sub(born_of(*stamp)));
                            (alpha > 0).then_some(PathPoint {
                                at: pixel(*at),
                                alpha,
                            })
                        })
                        .collect(),
                )
            }
        }
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a hold lasts far under u32::MAX milliseconds"
)]
fn millis(since: std::time::Duration) -> u32 {
    since.as_millis() as u32
}

/// The physical pixel a drawn centre lies in: [`centre`] moved back by half a pixel.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a centre lies between desktop coordinates, which are i32"
)]
fn pixel(at: Vec2) -> PhysicalPoint {
    PhysicalPoint([at.x.floor() as i32, at.y.floor() as i32])
}

/// The middle of a physical pixel, which is where the painter puts a point of the path.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "desktop coordinates are far inside the integers f32 holds exactly"
)]
pub fn centre(point: PhysicalPoint) -> Vec2 {
    let [x, y] = point.0;
    Vec2::new(x as f32 + 0.5, y as f32 + 0.5)
}

#[cfg(test)]
#[path = "line_tests.rs"]
mod tests;
