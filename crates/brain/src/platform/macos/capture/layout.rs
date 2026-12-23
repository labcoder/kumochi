//! Finds the display a capture samples on the Mac desktop's physical pixels, which the shell maps
//! the same way (`kumochi_protocol::geometry::quartz`): each display at its own scale.

use kumochi_protocol::geometry::quartz;
pub(super) use kumochi_protocol::geometry::quartz::{Display, Screen, whole};
use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};

use crate::screen::Refusal;

/// The display under `point`.
///
/// # Errors
/// `Layout` when no display a capture may sample holds the point.
pub(super) fn display_at(screens: &[Screen], point: PhysicalPoint) -> Result<Display, Refusal> {
    capturable(screens)
        .find(|display| display.bounds.contains(point))
        .ok_or(Refusal::Layout)
}

/// The bounds and DPI of display `id` when it still has exactly `bounds`, for the seal's check.
pub(super) fn covering(
    screens: &[Screen],
    id: u32,
    bounds: PhysicalRect,
) -> Option<(PhysicalRect, u32)> {
    capturable(screens)
        .find(|display| display.id == id && display.bounds == bounds)
        .map(|display| (display.bounds, display.dpi()))
}

/// The displays a capture may sample: each that maps, but none in a mirroring set.
// shortcut: whether ScreenCaptureKit's picture of a mirrored display has its mode's pixel size
// isn't measured; admit one here once it is.
fn capturable(screens: &[Screen]) -> impl Iterator<Item = Display> + '_ {
    quartz::displays(screens).into_iter().filter(|display| {
        !screens
            .iter()
            .any(|screen| screen.id == display.id && screen.mirrored)
    })
}

#[cfg(test)]
mod tests;
