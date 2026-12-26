//! Finds the display a capture samples on the Mac desktop's physical pixels, which the shell maps
//! the same way (`kumochi_protocol::geometry::quartz`): each display at its own scale.

use kumochi_protocol::geometry::quartz;
pub(super) use kumochi_protocol::geometry::quartz::{Display, Screen, whole};
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect};

use crate::screen::Refusal;

/// The display under `point`, which the shell named `named`: a rectangle alone could be another
/// display's by now.
///
/// # Errors
/// `DisplayChanged` when the display there isn't the one named, `Layout` when none is there and
/// none was named, `Mirrored` when it is the one named, in a mirroring set.
pub(super) fn display_at(
    screens: &[Screen],
    point: PhysicalPoint,
    named: Option<DisplayId>,
) -> Result<Display, Refusal> {
    let display = quartz::displays(screens)
        .into_iter()
        .find(|display| display.bounds.contains(point))
        .ok_or(match named {
            Some(_) => Refusal::DisplayChanged,
            None => Refusal::Layout,
        })?;
    if named.is_none() || display.name() != named {
        return Err(Refusal::DisplayChanged);
    }
    if mirrored(screens, &display) {
        return Err(Refusal::Mirrored);
    }
    Ok(display)
}

/// The bounds and DPI of display `id` when it still has exactly `bounds`, for the seal's check.
pub(super) fn covering(
    screens: &[Screen],
    id: u32,
    bounds: PhysicalRect,
) -> Option<(PhysicalRect, u32)> {
    quartz::displays(screens)
        .into_iter()
        .find(|display| display.id == id && display.bounds == bounds)
        .filter(|display| !mirrored(screens, display))
        .map(|display| (display.bounds, display.dpi()))
}

/// Whether `display` is in a mirroring set, which a capture may not sample.
// shortcut: whether ScreenCaptureKit's picture of a mirrored display has its mode's pixel size
// isn't measured; admit one here once it is.
fn mirrored(screens: &[Screen], display: &Display) -> bool {
    screens
        .iter()
        .any(|screen| screen.id == display.id && screen.mirrored)
}

#[cfg(test)]
mod tests;
