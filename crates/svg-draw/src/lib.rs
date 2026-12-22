//! Draws an untrusted SVG to bounded pixels, apart from any shell runtime. The shell sends one
//! checked SVG to the drawing worker (`kumochid --svg-worker`) and reads one picture back; this
//! crate holds both sides of that exchange and its limits. The drawing sits behind the `draw`
//! feature, which only the worker's binary turns on, so the shell can't draw in its own process.

use std::fmt;

#[cfg(feature = "draw")]
mod draw;
pub mod exchange;
#[cfg(feature = "draw")]
mod warnings;

#[cfg(feature = "draw")]
pub use draw::{Fonts, draw};

/// The most bytes of SVG source a request carries.
pub const SOURCE_CAP: usize = 256 * 1024;
/// The most pixels along either side of a picture.
pub const MAX_SIDE: u32 = 2048;
/// The most pixels in a picture, so its bytes are at most four times this.
pub const MAX_PIXELS: u32 = 2_000_000;

/// The box a picture must fit, in pixels, and the most pixels one SVG unit may take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    width: u32,
    height: u32,
    scale: f32,
}

impl Fit {
    /// A box of `width` by `height` pixels, each cut to [`MAX_SIDE`], drawing at no more than
    /// `scale` pixels to an SVG unit. None for an empty box or a scale that isn't positive and
    /// finite.
    #[must_use]
    pub fn new([width, height]: [u32; 2], scale: f32) -> Option<Self> {
        (width > 0 && height > 0 && scale > 0.0 && scale.is_finite()).then(|| Self {
            width: width.min(MAX_SIDE),
            height: height.min(MAX_SIDE),
            scale,
        })
    }

    /// Whether a picture of `size` pixels is one this box asked for: neither side is zero or past
    /// the box, and both together are within [`MAX_PIXELS`].
    #[must_use]
    pub fn admits(&self, [width, height]: [u32; 2]) -> bool {
        (1..=self.width).contains(&width)
            && (1..=self.height).contains(&height)
            && width
                .checked_mul(height)
                .is_some_and(|pixels| pixels <= MAX_PIXELS)
    }

    /// Whether a picture of `size` pixels fills this box one way, so a larger box may draw it
    /// larger.
    #[must_use]
    pub fn limits(&self, [width, height]: [u32; 2]) -> bool {
        width >= self.width || height >= self.height
    }
}

/// Straight, not premultiplied, RGBA pixels: four bytes each, by rows from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    rgba: Vec<u8>,
    size: [u32; 2],
}

impl Picture {
    /// The pixels' bytes.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The pixels' bytes, without a copy.
    #[must_use]
    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }

    /// The width and height in pixels.
    #[must_use]
    pub const fn size(&self) -> [u32; 2] {
        self.size
    }
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("bytes", &self.rgba.len())
            .field("size", &self.size)
            .finish()
    }
}

/// A content-free reason the worker gives no picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The source is over [`SOURCE_CAP`].
    #[error("the SVG exceeds the byte limit")]
    TooLarge,
    /// The renderer can't read the source.
    #[error("the SVG couldn't be read")]
    Invalid,
    /// The renderer said it left something out, or drew nothing at all.
    #[error("the SVG couldn't be drawn whole")]
    Incomplete,
}

#[cfg(test)]
mod tests {
    use super::{Fit, MAX_PIXELS, MAX_SIDE};

    #[test]
    fn a_box_needs_two_sides_and_a_real_scale() {
        for (sides, scale) in [
            ([0, 1], 1.0),
            ([1, 0], 1.0),
            ([1, 1], 0.0),
            ([1, 1], -1.0),
            ([1, 1], f32::NAN),
            ([1, 1], f32::INFINITY),
        ] {
            assert_eq!(Fit::new(sides, scale), None, "{sides:?} at {scale}");
        }
    }

    #[test]
    fn a_box_limits_a_picture_that_fills_it_one_way() {
        let fit = Fit::new([300, 200], 1.0).unwrap();
        for (size, limited) in [([300, 1], true), ([1, 200], true), ([299, 199], false)] {
            assert_eq!(fit.limits(size), limited, "{size:?}");
        }
    }

    #[test]
    fn a_picture_is_admitted_up_to_each_limit_and_no_further() {
        let fit = Fit::new([300, 200], 1.0).unwrap();
        for (size, admitted) in [
            ([1, 1], true),
            ([300, 200], true),
            ([0, 200], false),
            ([300, 0], false),
            ([301, 200], false),
            ([300, 201], false),
        ] {
            assert_eq!(fit.admits(size), admitted, "{size:?}");
        }
        assert_eq!((MAX_SIDE, MAX_PIXELS), (2048, 2_000_000));
        let largest = Fit::new([u32::MAX, u32::MAX], 1.0).unwrap();
        for (size, admitted) in [
            ([2048, 976], true),
            ([2049, 1], false),
            ([1, 2049], false),
            ([1600, 1250], true),
            ([1601, 1250], false),
            ([2048, 2048], false),
            ([u32::MAX, u32::MAX], false),
        ] {
            assert_eq!(largest.admits(size), admitted, "{size:?}");
        }
    }
}
