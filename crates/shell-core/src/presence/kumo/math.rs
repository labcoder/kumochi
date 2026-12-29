//! The little vector math Kumo's face, lift and trail need.

use std::ops::{Add, Sub};

/// A point or offset in the plane, in cloud units or pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub origin: Vec2,
    pub size: Vec2,
}

pub const fn v2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

/// A colour in display (sRGB-encoded) space, each channel 0..=1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rgb {
    pub(crate) r: f32,
    pub(crate) g: f32,
    pub(crate) b: f32,
}

/// A colour from a 0xRRGGBB literal.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a byte fits f32 exactly, and From isn't const"
)]
pub(crate) const fn hex(c: u32) -> Rgb {
    Rgb {
        r: ((c >> 16) & 0xff) as f32 / 255.0,
        g: ((c >> 8) & 0xff) as f32 / 255.0,
        b: (c & 0xff) as f32 / 255.0,
    }
}

impl Rgb {
    pub(crate) fn lerp(self, o: Self, t: f32) -> Self {
        Self {
            r: mix(self.r, o.r, t),
            g: mix(self.g, o.g, t),
            b: mix(self.b, o.b, t),
        }
    }
}

impl Vec2 {
    pub fn len(self) -> f32 {
        self.x.hypot(self.y)
    }

    pub(crate) fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y
    }
}

impl Add for Vec2 {
    type Output = Self;

    fn add(self, o: Self) -> Self {
        v2(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Vec2 {
    type Output = Self;

    fn sub(self, o: Self) -> Self {
        v2(self.x - o.x, self.y - o.y)
    }
}

pub(crate) fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Hermite step from 0 at `e0` to 1 at `e1`.
pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A cheap integer hash to 0..=1.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "24 bits fit f32's mantissa exactly"
)]
pub(crate) fn hash(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 16_777_215.0
}

#[cfg(test)]
mod tests {
    use super::smoothstep;

    #[test]
    fn smoothstep_clamps_and_centres() {
        for (input, expected) in [
            (1.0, 0.0),
            (2.0, 0.0),
            (3.0, 0.15625),
            (4.0, 0.5),
            (5.0, 0.84375),
            (6.0, 1.0),
            (7.0, 1.0),
        ] {
            assert_eq!(smoothstep(2.0, 6.0, input), expected, "{input}");
        }
    }
}
