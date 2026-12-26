//! The Mac desktop as the presence places onto it: Quartz displays mapped onto physical pixels,
//! each at its own integer scale, and the primary among them. Plain data, no operating-system
//! calls; a Mac presence adapter reads the displays and the visible frame and hands them here.
//!
//! The mapping is the screen worker's too (`kumochi_protocol::geometry::quartz`), so a physical
//! point names the same pixel to both. A display that doesn't map is left out alone; only a
//! primary that doesn't map leaves nothing to place onto.

use kumochi_protocol::geometry::monitor::{self, Monitor};
use kumochi_protocol::geometry::quartz;
pub use kumochi_protocol::geometry::quartz::{Display, Screen};
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect};

use super::geometry::peek::DisplayTop;

/// Nothing to place onto: the primary doesn't map onto physical pixels exactly. There is no
/// display at the Quartz origin, or the first one there has a mode that can't be read, a
/// fractional scale or a fractional or overflowing rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the primary display doesn't map onto physical pixels exactly")]
pub struct UnsupportedLayout;

/// Every display that maps, each at its own scale, and the primary (the first display Quartz
/// lists at its origin).
#[derive(Debug, PartialEq, Eq)]
pub struct Desktop {
    displays: Vec<Display>,
    primary: usize,
}

/// What `sample` reads, with the arrangement it was read in: `arrangement` is read before it and
/// after it, and the two must agree, or a pointer read before the displays changed would be placed
/// on the ones after. None when they differ or a read fails.
pub fn steady<A: PartialEq, S>(
    arrangement: impl FnMut() -> Option<A>,
    sample: impl FnOnce() -> Option<S>,
) -> Option<(A, S)> {
    bracketed(arrangement, sample).map(|([before, _], read)| (before, read))
}

/// [`steady`], with both reads of the arrangement.
fn bracketed<A: PartialEq, S>(
    mut arrangement: impl FnMut() -> Option<A>,
    sample: impl FnOnce() -> Option<S>,
) -> Option<([A; 2], S)> {
    let before = arrangement()?;
    let read = sample()?;
    let after = arrangement()?;
    (after == before).then_some(([before, after], read))
}

/// Where `cursor` reads the pointer, with the monitor it's on among those `monitors` lists before
/// and after, by the fuller of its two names. None when the two lists differ, a read fails or no
/// monitor holds the pointer.
pub fn pointed_among(
    monitors: impl FnMut() -> Option<Vec<Monitor>>,
    cursor: impl FnOnce() -> Option<PhysicalPoint>,
) -> Option<(PhysicalPoint, Option<DisplayId>)> {
    let ([before, after], at) = bracketed(monitors, cursor)?;
    let mut both = before.iter().zip(&after);
    let (one, other) = both.find(|(monitor, _)| monitor.bounds.contains(at))?;
    Some((at, monitor::follow(one.name, other.name).ok()?))
}

impl Desktop {
    /// # Errors
    /// [`UnsupportedLayout`] when the primary, the first display Quartz lists at its origin,
    /// doesn't map. Another display is never taken for it, not even a mirror's copy over the
    /// same points.
    pub fn map(screens: &[Screen]) -> Result<Self, UnsupportedLayout> {
        let primary = screens
            .iter()
            .find(|screen| screen.origin.map(quartz::whole) == [Some(0), Some(0)])
            .ok_or(UnsupportedLayout)?
            .id;
        let displays = quartz::displays(screens);
        let primary = displays
            .iter()
            .position(|display| display.id == primary && display.origin == [0, 0])
            .ok_or(UnsupportedLayout)?;
        Ok(Self { displays, primary })
    }

    pub fn primary(&self) -> &Display {
        &self.displays[self.primary]
    }

    /// The primary's top edge, rounding the gap between the two usable menu areas outwards.
    pub fn display_top(&self, [left, right, inset]: [f64; 3]) -> Option<DisplayTop> {
        let display = self.primary();
        let width = i32::try_from(display.bounds.size[0]).ok()?;
        let scale = f64::from(display.scale);
        let cutout = if left > 0.0
            && right > 0.0
            && inset > 0.0
            && left + right < f64::from(display.points[0])
        {
            let lo = pixel((left * scale).floor())?;
            let hi = width - pixel((right * scale).floor())?;
            let bottom = pixel((inset * scale).ceil())?;
            if inset > f64::from(display.points[1]) {
                return None;
            }
            Some([lo, hi, bottom])
        } else {
            None
        };
        Some(DisplayTop { width, cutout })
    }

    /// The display under a Quartz point, chosen in points before any scaling, and the point on
    /// that display's physical pixels. A point on no display that maps, or not a finite number,
    /// has neither.
    pub fn physical(&self, point: [f64; 2]) -> Option<(&Display, PhysicalPoint)> {
        let display = self.displays.iter().find(|display| {
            (0..2).all(|axis| {
                let start = f64::from(display.origin[axis]);
                (start..start + f64::from(display.points[axis])).contains(&point[axis])
            })
        })?;
        let scale = f64::from(display.scale);
        let offset = display.offset();
        // Rounded on the display's own scale first, then moved by whole pixels to its place.
        let [x, y] = [0, 1].map(|axis| {
            let own = pixel((point[axis] * scale).floor())?;
            i32::try_from(i64::from(own) + offset[axis]).ok()
        });
        Some((display, PhysicalPoint([x?, y?])))
    }

    /// The primary display's work area on physical pixels, from `AppKit`'s `visibleFrame`
    /// (`[x, y, width, height]` in bottom-left points). A fractional edge rounds inwards to a
    /// whole pixel; a frame that is empty or leaves the primary display has no work area.
    pub fn work_area(&self, visible: [f64; 4]) -> Option<PhysicalRect> {
        let display = self.primary();
        let [x, bottom, width, height] = visible;
        let top = f64::from(display.points[1]) - (bottom + height);
        let [right, low] = [x + width, top + height];
        let [wide, high] = display.points.map(f64::from);
        if !(x >= 0.0 && top >= 0.0 && right <= wide && low <= high) {
            return None;
        }
        let scale = f64::from(display.scale);
        let [left, top] = [x, top].map(|side| edge((side * scale).ceil()));
        let [right, low] = [right, low].map(|side| edge((side * scale).floor()));
        let [left, top, right, low] = [left?, top?, right?, low?];
        let size = [right.checked_sub(left), low.checked_sub(top)]
            .map(|side| side.filter(|&side| side > 0));
        Some(PhysicalRect {
            origin: [i32::try_from(left).ok()?, i32::try_from(top).ok()?],
            size: [size[0]?, size[1]?],
        })
    }
}

/// A whole pixel inside the primary display, which starts at the origin and spans at most
/// `u32::MAX` pixels; not a number has none.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "only a whole value inside u32's range is converted, so nothing is lost"
)]
fn edge(value: f64) -> Option<u32> {
    (value.trunc() == value && value >= 0.0 && value <= f64::from(u32::MAX)).then_some(value as u32)
}

/// A whole pixel coordinate, the full signed range; not a number has none.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::float_cmp,
    reason = "only a whole value inside i32's range is converted, so nothing is lost"
)]
fn pixel(value: f64) -> Option<i32> {
    (value.trunc() == value && value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX))
        .then_some(value as i32)
}

#[cfg(test)]
mod tests;
