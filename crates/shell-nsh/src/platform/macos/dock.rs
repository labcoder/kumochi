//! The bound dock's placement, on the UI thread: moved to its envelope in the primary work area and
//! shown above other windows without activating, or hidden in place. The pump is told each placement
//! that changes what it confirmed.

use std::cell::Cell;

use kumochi_shell_core::platform::macos::desktop;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::surface::{Failure, Outcome};
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2_app_kit::{NSScreen, NSWindow};
use nsh_platform_macos::objc2_foundation::{NSPoint, NSRect, NSSize};

use super::binding;
use crate::platform::shell::{DockGeometry, NativeEvent};

thread_local! {
    /// The geometry the pump was last told the dock shows at.
    static PLACED: Cell<Option<DockGeometry>> = const { Cell::new(None) };
}

// shortcut: a display change doesn't place the dock again; watch the screen-parameters
// notification once the dock presents more than its window.
/// Moves `window`, the dock, to `position` and shows it; a desktop it can't be placed on hides it.
pub(super) fn place(window: &NSWindow, position: Position, mtm: MainThreadMarker) -> Outcome {
    let Some((geometry, frame)) = geometry(position, mtm) else {
        hide(window);
        return Outcome::Failed(Failure::Os);
    };
    window.setFrame_display(frame, true);
    window.orderFrontRegardless();
    if PLACED.replace(Some(geometry)) != Some(geometry) {
        binding::tell(NativeEvent::DockPlaced(Some(geometry)));
    }
    Outcome::Done
}

/// Hides `window`, the dock, in place; a dock never placed is hidden already.
pub(super) fn hide(window: &NSWindow) -> Outcome {
    window.orderOut(None);
    if PLACED.take().is_some() {
        binding::tell(NativeEvent::DockPlaced(None));
    }
    Outcome::Done
}

/// The binding retired: the dock it placed hides.
pub(super) fn retire(window: &NSWindow) {
    hide(window);
}

/// The dock's geometry at `position` on the desktop now, and its frame in `AppKit`'s points.
fn geometry(position: Position, mtm: MainThreadMarker) -> Option<(DockGeometry, NSRect)> {
    let (area, scale) = desktop::primary_work_area(mtm).ok()?;
    let geometry = DockGeometry::new(position, area, f32::from(u16::try_from(scale).ok()?), None)?;
    let primary = NSScreen::screens(mtm).firstObject()?.frame().size.height;
    Some((geometry, frame(geometry.envelope, scale, primary)?))
}

/// `envelope` (`[x, y, width, height]`, top-left physical pixels) as a bottom-left frame in points
/// on a primary display `primary` points high; none for an empty rectangle or no scale.
fn frame(envelope: [i32; 4], scale: u32, primary: f64) -> Option<NSRect> {
    let [x, y, width, height] = envelope;
    if width <= 0 || height <= 0 || scale == 0 {
        return None;
    }
    let scale = f64::from(scale);
    let [x, y, width, height] = [x, y, width, height].map(|side| f64::from(side) / scale);
    Some(NSRect::new(
        NSPoint::new(x, primary - (y + height)),
        NSSize::new(width, height),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_envelope_flips_to_a_bottom_left_frame_in_points() {
        let placed = frame([100, 40, 600, 200], 2, 982.0).expect("a frame");
        assert_eq!(
            placed,
            NSRect::new(NSPoint::new(50.0, 862.0), NSSize::new(300.0, 100.0))
        );
        let placed = frame([-1440, 0, 1440, 900], 1, 900.0).expect("a frame");
        assert_eq!(
            placed,
            NSRect::new(NSPoint::new(-1440.0, 0.0), NSSize::new(1440.0, 900.0))
        );
    }

    #[test]
    fn an_empty_envelope_or_no_scale_has_no_frame() {
        assert_eq!(frame([0, 0, 0, 10], 1, 900.0), None);
        assert_eq!(frame([0, 0, 10, -1], 1, 900.0), None);
        assert_eq!(frame([0, 0, 10, 10], 0, 900.0), None);
    }
}
