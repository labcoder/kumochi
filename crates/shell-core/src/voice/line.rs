//! A screen hold's pointer line: where the pointer goes while the keys are down, sampled on
//! every frame. The brain paints the same path on the hold's image
//! (`crates/brain/src/screen/ink.rs`) as one capsule per segment, pink inside a white edge. The
//! colours and widths here are that painter's. The brain's test and the shell's stroke test
//! (through `strokes`) pin the same literals; a core-side pin comes with the first shell-nsh
//! consumer.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use kumochi_protocol::geometry::{MAX_PATH_POINTS, PhysicalPoint, PointerPath};
use kumochi_protocol::message::GestureId;
use kumochi_scene::geom::Vec2;

use crate::input::path::{PathRecorder, alpha};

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
        .is_some_and(|sampler| !sampler.line.is_empty())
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
    /// The recorder's points and then the pointer's own place, as the overlay strokes them,
    /// copied only when either changes.
    line: Vec<Vec2>,
    /// When each point of `line` was drawn, so its alpha can follow the frame's clock.
    stamps: Vec<Instant>,
    /// The clock of the last frame sampled: the release reads the alphas at it, so the picture
    /// carries the line the user last saw.
    frame: Instant,
}

impl Sampler {
    pub fn new(gesture: GestureId, recorder: PathRecorder) -> Self {
        Self {
            gesture,
            recorder,
            line: Vec::with_capacity(MAX_PATH_POINTS),
            stamps: Vec::with_capacity(MAX_PATH_POINTS),
            frame: Instant::now(),
        }
    }

    pub fn gesture(&self) -> GestureId {
        self.gesture
    }

    /// Records where the pointer is at `now`. True when the line changed and the overlay must
    /// repaint: a point was kept, or the pointer the line ends at moved.
    pub fn sample(&mut self, point: PhysicalPoint, now: Instant) -> bool {
        self.frame = now;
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

    /// The alpha each point of [`Self::line`] is drawn at at `now`, oldest first: the fade takes
    /// a point from opaque to nothing over [`crate::input::path::FADE`].
    pub fn faded(&self, now: Instant) -> impl Iterator<Item = u8> + '_ {
        self.stamps
            .iter()
            .map(move |stamp| alpha(now.saturating_duration_since(*stamp)))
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

    /// Stops sampling and gives the path a release carries, which ends at `pointer`: where
    /// the pointer was when the keys came up.
    pub fn finish(self, pointer: PhysicalPoint) -> PointerPath {
        self.recorder.finish(pointer, self.frame)
    }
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
