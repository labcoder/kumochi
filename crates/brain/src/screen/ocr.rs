//! Local word boxes for named marks. Only coordinates leave the recognition thread.

use std::fmt;

use image::{ImageBuffer, Luma};
use kumochi_process::ExcludedBytes;
use kumochi_scene::{Finite, Text};
use zeroize::Zeroizing;

use crate::context::MarkImage;

pub(crate) type Hint = (usize, [Finite; 4], Text);
pub(crate) type Located = Vec<(usize, [Finite; 4])>;
pub(crate) type Bitmap = ImageBuffer<Luma<u8>, ExcludedBytes>;

pub(crate) struct Word {
    pub(crate) text: Zeroizing<String>,
    pub(crate) bounds: [f32; 4],
}

impl fmt::Debug for Word {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Word")
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

pub(super) const DETAIL_CAP: usize = 3840 * 2160 / 4;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Detail {
    size: [u32; 2],
    #[serde(
        serialize_with = "super::context::image_bytes",
        deserialize_with = "pixels"
    )]
    pixels: ExcludedBytes,
}

fn pixels<'de, D: serde::Deserializer<'de>>(input: D) -> Result<ExcludedBytes, D::Error> {
    use serde::{Deserialize as _, de::Error as _};
    let bytes = <&[u8]>::deserialize(input)?;
    if bytes.len() > DETAIL_CAP {
        return Err(D::Error::custom("screen detail exceeds its bound"));
    }
    let mut pixels = ExcludedBytes::zeroed(bytes.len()).map_err(D::Error::custom)?;
    pixels.copy_from_slice(bytes);
    Ok(pixels)
}

impl PartialEq for Detail {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size && *self.pixels == *other.pixels
    }
}

impl fmt::Debug for Detail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Detail")
            .field("bytes", &self.pixels.len())
            .finish_non_exhaustive()
    }
}

impl Detail {
    pub(super) fn pack(frame: &super::sanitize::SanitizedFrame<'_>) -> Option<Self> {
        let (meta, bgra) = frame.image();
        let [w, h] = meta.display.size;
        let stride = (1..=3).find(|&s| {
            usize::try_from((w.div_ceil(s) * h.div_ceil(s)).div_ceil(4))
                .is_ok_and(|len| len <= DETAIL_CAP)
        })?;
        let size = [w.div_ceil(stride), h.div_ceil(stride)];
        let len = usize::try_from((size[0] * size[1]).div_ceil(4)).ok()?;
        let mut detail = Self {
            size,
            pixels: ExcludedBytes::zeroed(len).ok()?,
        };
        let stride = usize::try_from(stride).ok()?;
        let rows = bgra
            .as_chunks::<4>()
            .0
            .chunks_exact(usize::try_from(w).ok()?);
        for (index, &[blue, green, red, _]) in rows
            .step_by(stride)
            .flat_map(|row| row.iter().step_by(stride))
            .enumerate()
        {
            let luma = 77 * u16::from(red) + 150 * u16::from(green) + 29 * u16::from(blue);
            detail.pixels[index / 4] |= u8::try_from(luma >> 14).ok()? << (index % 4 * 2);
        }
        Some(detail)
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "both axes are bounded by the 8192 pixel display; round the search area out to whole pixels"
    )]
    fn crop(&self, picture: [u32; 2], [x, y, width, height]: [f32; 4]) -> Option<Crop> {
        let [cols, rows] = self.size;
        if self
            .size
            .iter()
            .any(|&v| v == 0 || v > super::frame::MAX_SIDE)
            || (cols * rows).div_ceil(4) as usize != self.pixels.len()
            || picture
                .iter()
                .any(|&v| v == 0 || v > super::frame::MAX_SIDE)
            || x < 0.
            || y < 0.
            || width <= 0.
            || height <= 0.
            || x + width > picture[0] as f32
            || y + height > picture[1] as f32
        {
            return None;
        }
        let scale = [
            cols as f32 / picture[0] as f32,
            rows as f32 / picture[1] as f32,
        ];
        let cx = ((x + width / 2.) * scale[0]) as u32;
        let cy = ((y + height / 2.) * scale[1]) as u32;
        let wide = (192. * scale[0]).ceil().min(960.) as u32;
        let high = (30. * scale[1]).ceil().min(150.) as u32;
        let left = cx.saturating_sub(wide);
        let top = cy.saturating_sub(high);
        let width = cols.min(cx + wide) - left;
        let height = rows.min(cy + high) - top;
        let pixels = ExcludedBytes::zeroed((width * height) as usize).ok()?;
        let mut image = Bitmap::from_raw(width, height, pixels)?;
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let at = ((top + y) * cols + left + x) as usize;
            *pixel = Luma([((self.pixels[at / 4] >> (at % 4 * 2)) & 3) * 85]);
        }
        Some(Crop {
            image,
            origin: [left as f32, top as f32],
            scale,
        })
    }
}

struct Crop {
    image: Bitmap,
    origin: [f32; 2],
    scale: [f32; 2],
}

impl Crop {
    fn find(&mut self, text: &str) -> Option<[Finite; 4]> {
        let lines = crate::platform::recognize(&mut self.image)?;
        let [left, top, right, bottom] = unique(&lines, text)?;
        if !(0. <= left
            && left < right
            && f64::from(right) <= f64::from(self.image.width())
            && 0. <= top
            && top < bottom
            && f64::from(bottom) <= f64::from(self.image.height()))
        {
            return None;
        }
        let [x, y] = self.origin;
        let [sx, sy] = self.scale;
        Some(
            [
                (x + left) / sx,
                (y + top) / sy,
                (right - left) / sx,
                (bottom - top) / sy,
            ]
            .map(|v| Finite::try_from(v).expect("inside picture")),
        )
    }
}

pub(crate) fn locate(image: &MarkImage, hints: Vec<Hint>, stopped: impl Fn() -> bool) -> Located {
    hints
        .into_iter()
        .take_while(|_| !stopped())
        .filter_map(|(index, bounds, text)| {
            let mut crop = {
                let image = image.upgrade()?;
                let (detail, size) = image.detail()?;
                detail.crop(size, bounds.map(Finite::get))?
            };
            if stopped() {
                return None;
            }
            Some((index, crop.find(text.as_str())?))
        })
        .collect()
}

fn unique(lines: &[Vec<Word>], text: &str) -> Option<[f32; 4]> {
    let parts: Vec<_> = text.split_whitespace().collect();
    if parts.is_empty() {
        return None;
    }
    let mut found = None;
    for line in lines {
        for words in line.windows(parts.len()) {
            if !words.iter().zip(&parts).all(|(word, &part)| {
                word.text.as_str() == part
                    || word.text.strip_suffix(['.', ',', ';', ':', '!', '?']) == Some(part)
            }) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            let mut rect = [f32::INFINITY, f32::INFINITY, 0.0, 0.0];
            for word in words {
                let [x, y, w, h] = word.bounds;
                if !word.bounds.iter().all(|value| value.is_finite()) || w <= 0.0 || h <= 0.0 {
                    return None;
                }
                rect = [
                    rect[0].min(x),
                    rect[1].min(y),
                    rect[2].max(x + w),
                    rect[3].max(y + h),
                ];
            }
            found = Some(rect);
        }
    }
    found
}

#[cfg(test)]
pub(crate) mod tests;
