//! The Mac desktop on physical pixels: Quartz's displays, which it arranges in points, mapped
//! with one integer scale, refusing any arrangement that doesn't map exactly. The shell places
//! with this mapping and the screen worker captures with it, so a physical point names the same
//! pixel to both. Plain data, no operating-system calls: each side reads Quartz itself.

use super::PhysicalRect;

/// The DPI the screen code reads as one physical pixel per point.
const POINT_DPI: u32 = 96;

/// One active display as Quartz reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Quartz's display ID.
    pub id: u32,
    /// The top-left corner of its global bounds, in points.
    pub origin: [f64; 2],
    /// The size of its global bounds, in points.
    pub points: [f64; 2],
    /// Its mode's size, in pixels.
    pub pixels: [usize; 2],
    /// Whether it is in a mirroring set.
    pub mirrored: bool,
}

/// A display on physical pixels: physical = points × scale, with one scale everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    /// Quartz's display ID.
    pub id: u32,
    /// The top-left corner of its global bounds, in whole points.
    pub origin: [i32; 2],
    /// The size of its global bounds, in whole points.
    pub points: [u32; 2],
    /// Where it is on physical pixels.
    pub bounds: PhysicalRect,
    /// Its physical pixels per point.
    pub scale: u32,
}

impl Display {
    /// Its DPI, 96 for each pixel per point; a mapped display's always fits.
    #[must_use]
    pub fn dpi(&self) -> u32 {
        POINT_DPI.saturating_mul(self.scale)
    }
}

/// Every display mapped with one scale; none for mirroring, a fractional or mixed scale, a
/// fractional or overflowing rectangle, or overlapping displays.
#[must_use]
pub fn displays(screens: &[Screen]) -> Option<Vec<Display>> {
    let mut displays: Vec<Display> = Vec::with_capacity(screens.len());
    for screen in screens {
        let display = mapped(screen)?;
        let mixed = displays
            .first()
            .is_some_and(|first| first.scale != display.scale);
        if mixed
            || displays
                .iter()
                .any(|other| overlap(other.bounds, display.bounds))
        {
            return None;
        }
        displays.push(display);
    }
    Some(displays)
}

fn mapped(screen: &Screen) -> Option<Display> {
    if screen.mirrored {
        return None;
    }
    let [width, height] = screen.points.map(|side| u32::try_from(whole(side)?).ok());
    let [width, height] = [width?, height?];
    let [wide, high] = screen.pixels.map(|side| u32::try_from(side).ok());
    let size = [wide?, high?];
    if width == 0 || size[0] % width != 0 {
        return None;
    }
    let scale = size[0] / width;
    if scale == 0
        || height == 0
        || size[1] != height.checked_mul(scale)?
        || POINT_DPI.checked_mul(scale).is_none()
    {
        return None;
    }
    let factor = i32::try_from(scale).ok()?;
    let [x, y] = screen.origin.map(|side| i32::try_from(whole(side)?).ok());
    let origin = [x?, y?];
    let [left, top] = origin.map(|side| side.checked_mul(factor));
    Some(Display {
        id: screen.id,
        origin,
        points: [width, height],
        bounds: PhysicalRect {
            origin: [left?, top?],
            size,
        },
        scale,
    })
}

/// `value` as a whole number inside `i32`'s range; none for a fraction, not a number or beyond.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::float_cmp,
    reason = "only a whole value inside i32's range is converted, so nothing is lost"
)]
#[must_use]
pub fn whole(value: f64) -> Option<i64> {
    (value.trunc() == value && value.abs() <= f64::from(i32::MAX)).then_some(value as i64)
}

fn span(rect: PhysicalRect, axis: usize) -> (i64, i64) {
    let start = i64::from(rect.origin[axis]);
    (start, start + i64::from(rect.size[axis]))
}

fn overlap(a: PhysicalRect, b: PhysicalRect) -> bool {
    (0..2).all(|axis| {
        let ((a0, a1), (b0, b1)) = (span(a, axis), span(b, axis));
        a0 < b1 && b0 < a1
    })
}
