//! Physical desktop coordinates and opaque native window references shared by capture messages.

use std::fmt;
use std::num::{NonZeroU8, NonZeroU64};

use serde::{Deserialize, Serialize};

pub mod monitor;
pub mod quartz;

/// A point in the encoded overview, relative to its top-left corner.
/// The first parser of external coordinates must validate that both values are finite.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverviewPoint(pub [f32; 2]);

/// A point in physical desktop pixels, including the display origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalPoint(pub [i32; 2]);

/// A point in logical units (96 per inch), relative to the captured display origin.
/// The first parser of external coordinates must validate that both values are finite.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogicalPoint(pub [f32; 2]);

/// A rectangle in physical desktop pixels; its origin may be on a negative-coordinate display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalRect {
    /// Top-left desktop coordinate, in physical pixels.
    pub origin: [i32; 2],
    /// Width and height, in physical pixels.
    pub size: [u32; 2],
}

impl PhysicalRect {
    /// Tests half-open containment in physical pixels, including negative display origins.
    #[must_use]
    pub fn contains(self, point: PhysicalPoint) -> bool {
        (0..2).all(|axis| {
            let offset = i64::from(point.0[axis]) - i64::from(self.origin[axis]);
            (0..i64::from(self.size[axis])).contains(&offset)
        })
    }
}

/// The physical bounds of the display containing the pointer when a hold was recognized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayRef(pub PhysicalRect);

/// Which display a release means, in the system's own terms, so that another display which takes
/// over its rectangle can't pass for it: Quartz's display ID on macOS. Opaque, and wide enough for
/// a Windows monitor handle; neither system names a display zero. It says which screen the user
/// pointed at, so `Debug` prints no number.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayId(NonZeroU64);

impl DisplayId {
    /// None for zero, which names no display.
    #[must_use]
    pub const fn new(id: u64) -> Option<Self> {
        match NonZeroU64::new(id) {
            Some(id) => Some(Self(id)),
            None => None,
        }
    }
}

impl fmt::Debug for DisplayId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DisplayId").finish_non_exhaustive()
    }
}

/// An opaque native window reference: an HWND on Windows or a `CGWindowID` on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRef(pub u64);

/// The most points a [`PointerPath`] carries.
pub const MAX_PATH_POINTS: usize = 2_048;

/// A live hold's millisecond clock, relative to its own start. This is not a wire sample.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TrailSample {
    /// Display-local physical pixel in the fixed frame reservation.
    pub offset: [u16; 2],
    /// When the point entered the trail, on the hold's own clock.
    pub born_ms: u32,
}

impl fmt::Debug for TrailSample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrailSample").finish_non_exhaustive()
    }
}

/// How long a point remains opaque.
pub const TRAIL_SOLID_MS: u32 = 1_000;
/// How long a point fades after its opaque interval.
pub const TRAIL_FADE_MS: u32 = 500;

/// The first sample still eligible to form a segment, keeping the head opaque.
#[must_use]
pub fn trail_first(samples: &[TrailSample], at: u32) -> usize {
    samples.split_last().map_or(0, |(_, tail)| {
        tail.partition_point(|sample| {
            at.saturating_sub(sample.born_ms) >= TRAIL_SOLID_MS + TRAIL_FADE_MS
        })
    })
}

/// The shared vertex fade, rounded to the alpha byte before interpolation.
#[must_use]
pub fn trail_alpha(age_ms: u32) -> u8 {
    let remaining = (TRAIL_SOLID_MS + TRAIL_FADE_MS)
        .saturating_sub(age_ms)
        .min(TRAIL_FADE_MS);
    u8::try_from((remaining * 255 + TRAIL_FADE_MS / 2) / TRAIL_FADE_MS).unwrap_or(u8::MAX)
}

/// The pointer's path over a hold, oldest point first, in physical desktop pixels. Where the
/// user pointed is theirs, so `Debug` prints only how many points there are.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointerPath(pub Vec<PhysicalPoint>);

/// A [`PointerPath`] with more than [`MAX_PATH_POINTS`] points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a pointer path has too many points")]
pub struct PathTooLong;

impl PointerPath {
    /// Checks the path's length. An empty path is a hold whose pointer never moved.
    ///
    /// # Errors
    /// [`PathTooLong`] past [`MAX_PATH_POINTS`].
    pub fn check(&self) -> Result<(), PathTooLong> {
        if self.0.len() > MAX_PATH_POINTS {
            return Err(PathTooLong);
        }
        Ok(())
    }
}

impl fmt::Debug for PointerPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PointerPath").field(&self.0.len()).finish()
    }
}

/// One visible sample of the release trail. Alpha zero is not representable.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisiblePoint {
    /// Where this sample was presented, in physical desktop pixels.
    pub point: PhysicalPoint,
    /// The sample's nonzero opacity in 255ths.
    pub alpha: NonZeroU8,
}

impl fmt::Debug for VisiblePoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VisiblePoint").finish_non_exhaustive()
    }
}

/// The visible part of a hold's trail, oldest point first. Empty means no ink.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<VisiblePoint>")]
pub struct VisiblePath(Vec<VisiblePoint>);

/// A visible path must be empty or have enough points for ink, within the path limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a visible path must have zero or 2 to {MAX_PATH_POINTS} points")]
pub struct VisiblePathSize;

impl TryFrom<Vec<VisiblePoint>> for VisiblePath {
    type Error = VisiblePathSize;

    fn try_from(points: Vec<VisiblePoint>) -> Result<Self, Self::Error> {
        if points.len() == 1 || points.len() > MAX_PATH_POINTS {
            return Err(VisiblePathSize);
        }
        Ok(Self(points))
    }
}

impl VisiblePath {
    /// The visible points and their alphas.
    #[must_use]
    pub fn points(&self) -> &[VisiblePoint] {
        &self.0
    }
}

impl fmt::Debug for VisiblePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("VisiblePath").field(&self.0.len()).finish()
    }
}

/// Visible release ink and the display it was presented on.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibleTrail {
    /// The display that showed the trail.
    pub display: DisplayRef,
    /// The part of the trail that was visible, or empty for no ink.
    pub path: VisiblePath,
}

impl fmt::Debug for VisibleTrail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VisibleTrail")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// Where the pointer was when a hold's keys were released, in physical desktop pixels. `Debug`
/// prints no numbers.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasePointer(pub PhysicalPoint);

impl fmt::Debug for ReleasePointer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReleasePointer").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::trail_alpha;

    /// A trail point shows until its last millisecond. Mutation: end the fade 1 ms early.
    #[test]
    fn a_trail_point_shows_until_its_last_millisecond() {
        assert_eq!([1_499, 1_500].map(trail_alpha), [1, 0]);
    }
}
