//! Finds the display a capture samples on the Mac desktop's physical pixels, which the shell maps
//! the same way (`kumochi_protocol::geometry::quartz`), and refuses any arrangement that doesn't
//! map exactly.

use kumochi_protocol::geometry::quartz;
pub(super) use kumochi_protocol::geometry::quartz::{Display, Screen, whole};
use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};

use crate::screen::Refusal;

/// The display under `point`.
///
/// # Errors
/// `Layout` when the arrangement doesn't map exactly or no display holds the point.
pub(super) fn display_at(screens: &[Screen], point: PhysicalPoint) -> Result<Display, Refusal> {
    map(screens)?
        .into_iter()
        .find(|display| display.bounds.contains(point))
        .ok_or(Refusal::Layout)
}

/// The bounds and DPI of display `id` when it still has exactly `bounds`, for the seal's check.
pub(super) fn covering(
    screens: &[Screen],
    id: u32,
    bounds: PhysicalRect,
) -> Option<(PhysicalRect, u32)> {
    map(screens)
        .ok()?
        .into_iter()
        .find(|display| display.id == id && display.bounds == bounds)
        .map(|display| (display.bounds, display.dpi()))
}

/// Every display mapped with one scale.
///
/// # Errors
/// `Layout` for no display, mirroring, a fractional or mixed scale, a fractional or overflowing
/// rectangle, or overlapping displays.
fn map(screens: &[Screen]) -> Result<Vec<Display>, Refusal> {
    quartz::displays(screens)
        .filter(|displays| !displays.is_empty())
        .ok_or(Refusal::Layout)
}

#[cfg(test)]
mod tests;
