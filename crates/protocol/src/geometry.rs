//! Physical desktop coordinates and opaque native window references shared by capture messages.

use std::fmt;

use serde::{Deserialize, Serialize};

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

/// The physical bounds of the display containing the pointer when a hold was recognized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayRef(pub PhysicalRect);

/// An opaque native window reference: an HWND on Windows or a `CGWindowID` on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRef(pub u64);

/// The most points a [`PointerPath`] carries.
pub const MAX_PATH_POINTS: usize = 2_048;

/// One point of a hold's pointer path, with the alpha the overlay drew it at.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathPoint {
    /// In physical desktop pixels, including the display origin.
    pub at: PhysicalPoint,
    /// What the overlay drew it at, 1 to 255: a point faded to nothing is not sent.
    pub alpha: u8,
}

impl PathPoint {
    /// `at`, fully opaque.
    #[must_use]
    pub const fn opaque(at: PhysicalPoint) -> Self {
        Self { at, alpha: u8::MAX }
    }
}

impl fmt::Debug for PathPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathPoint")
            .field("alpha", &self.alpha)
            .finish_non_exhaustive()
    }
}

/// The pointer's path over a hold, oldest point first, in physical desktop pixels. Where the
/// user pointed is theirs, so `Debug` prints only how many points there are.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointerPath(pub Vec<PathPoint>);

/// A [`PointerPath`] with more than [`MAX_PATH_POINTS`] points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a pointer path has too many points")]
pub struct PathTooLong;

impl PointerPath {
    /// `points`, all fully opaque.
    #[must_use]
    pub fn opaque(points: Vec<PhysicalPoint>) -> Self {
        Self(points.into_iter().map(PathPoint::opaque).collect())
    }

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

/// Where the pointer was when a hold's keys were released, in physical desktop pixels. `Debug`
/// prints no numbers.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasePointer(pub PhysicalPoint);

impl fmt::Debug for ReleasePointer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReleasePointer").finish_non_exhaustive()
    }
}
