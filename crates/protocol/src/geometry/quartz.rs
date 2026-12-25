//! The Mac desktop on physical pixels: Quartz's displays, which it arranges in points, each
//! mapped at its own integer scale into one space. A display that doesn't map exactly is left
//! out, and the others still map. The shell places with this mapping and the screen worker
//! captures with it, so a physical point names the same pixel to both. Plain data, no
//! operating-system calls: each side reads Quartz itself.
//!
//! A display's pixels are its own, but Quartz arranges displays in points, so the pixel
//! rectangles don't tile once scales differ. Each origin is its Quartz origin times the largest
//! scale on the desktop: every pixel rectangle then lies inside its point rectangle at that
//! scale, and those don't overlap. A display below the largest scale leaves a gap beside and
//! below it, whose pixels belong to no display, like those past the desktop's edge.
// shortcut: a distance across two displays at different scales means nothing. Only a hold's dead
// zone is measured across two, when the hold starts off the line's display; measure on one
// display's own scale if anything ever draws across two.

use super::{DisplayId, PhysicalRect};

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

/// A display on physical pixels: its size is its points × its own scale.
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
    /// Its name in a release, which no display that takes its place shares.
    #[must_use]
    pub fn name(&self) -> Option<DisplayId> {
        DisplayId::new(self.id.into())
    }

    /// Its DPI, 96 for each pixel per point; a mapped display's always fits.
    #[must_use]
    pub fn dpi(&self) -> u32 {
        POINT_DPI.saturating_mul(self.scale)
    }

    /// The whole pixels its place adds to a Quartz point's `points × scale`: zero at the
    /// desktop's largest scale. Round the product first and add this after, so a point at the
    /// display's edge can't round across it. It holds past the edges too, for a window that
    /// hangs off its display.
    #[must_use]
    pub fn offset(&self) -> [i64; 2] {
        [0, 1].map(|axis| {
            i64::from(self.bounds.origin[axis])
                - i64::from(self.origin[axis]) * i64::from(self.scale)
        })
    }
}

/// Every display that maps exactly, each at its own scale, in Quartz's order. One with a
/// fractional scale, a fractional or overflowing rectangle, or points another display already
/// covers (a mirror's copy) is left out. The display at the Quartz origin is decided first, so a
/// copy never displaces it. One left out for its place decides nothing for the others: neither
/// the largest scale nor an overlap. A mirrored display maps like any other; a caller that
/// mustn't use one reads [`Screen::mirrored`] by its ID.
#[must_use]
pub fn displays(screens: &[Screen]) -> Vec<Display> {
    let mut exact: Vec<Exact> = screens.iter().filter_map(Exact::of).collect();
    loop {
        let mut order: Vec<usize> = (0..exact.len()).collect();
        order.sort_by_key(|&at| exact[at].origin != [0, 0]);
        let mut kept: Vec<usize> = Vec::with_capacity(order.len());
        for at in order {
            if !kept.iter().any(|&other| exact[other].overlaps(&exact[at])) {
                kept.push(at);
            }
        }
        kept.sort_unstable();
        let largest = kept.iter().map(|&at| exact[at].scale).max().unwrap_or(1);
        let placed: Vec<Display> = kept
            .iter()
            .filter_map(|&at| exact[at].placed(largest))
            .collect();
        if placed.len() == kept.len() {
            return placed;
        }
        // One that can't be placed at this scale goes, and the rest are decided again without
        // it; the largest scale's own display always can be, so its scale stands.
        exact.retain(|display| display.placed(largest).is_some());
    }
}

/// A display whose pixels are exactly its whole points times a whole scale, and whose origin
/// fits at its own scale, the least it can be placed at; not yet placed.
struct Exact {
    id: u32,
    origin: [i32; 2],
    points: [u32; 2],
    pixels: [u32; 2],
    scale: u32,
}

impl Exact {
    fn of(screen: &Screen) -> Option<Self> {
        let [width, height] = screen.points.map(|side| u32::try_from(whole(side)?).ok());
        let [width, height] = [width?, height?];
        let [wide, high] = screen.pixels.map(|side| u32::try_from(side).ok());
        let pixels = [wide?, high?];
        if width == 0 || pixels[0] % width != 0 {
            return None;
        }
        let scale = pixels[0] / width;
        if scale == 0
            || height == 0
            || pixels[1] != height.checked_mul(scale)?
            || POINT_DPI.checked_mul(scale).is_none()
        {
            return None;
        }
        let [x, y] = screen.origin.map(|side| i32::try_from(whole(side)?).ok());
        let exact = Self {
            id: screen.id,
            origin: [x?, y?],
            points: [width, height],
            pixels,
            scale,
        };
        exact.placed(scale).is_some().then_some(exact)
    }

    /// Whether the two share any point.
    fn overlaps(&self, other: &Self) -> bool {
        (0..2).all(|axis| {
            let [(a0, a1), (b0, b1)] = [self, other].map(|display| {
                let start = i64::from(display.origin[axis]);
                (start, start + i64::from(display.points[axis]))
            });
            a0 < b1 && b0 < a1
        })
    }

    /// On a desktop whose largest scale is `largest`; none where its origin would overflow.
    fn placed(&self, largest: u32) -> Option<Display> {
        let factor = i32::try_from(largest).ok()?;
        let [left, top] = self.origin.map(|side| side.checked_mul(factor));
        Some(Display {
            id: self.id,
            origin: self.origin,
            points: self.points,
            bounds: PhysicalRect {
                origin: [left?, top?],
                size: self.pixels,
            },
            scale: self.scale,
        })
    }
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

#[cfg(test)]
mod tests;
