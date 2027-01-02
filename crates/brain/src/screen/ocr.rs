//! Local word boxes for named marks. Only coordinates leave the recognition thread.

use std::fmt;

use image::{ImageBuffer, Luma};
use kumochi_process::ExcludedBytes;
use kumochi_scene::{Finite, Text};
use zeroize::Zeroizing;

use crate::context::MarkImage;

pub(crate) type Hint = (usize, [Finite; 4], Text);
pub(crate) type Located = (usize, [Finite; 4]);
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
    fn sampling([w, h]: [u32; 2]) -> Option<([u32; 2], usize)> {
        let stride = (1..=3).find(|&s| {
            usize::try_from((w.div_ceil(s) * h.div_ceil(s)).div_ceil(4))
                .is_ok_and(|len| len <= DETAIL_CAP)
        })?;
        Some((
            [w.div_ceil(stride), h.div_ceil(stride)],
            usize::try_from(stride).ok()?,
        ))
    }

    pub(super) fn pack(frame: &super::sanitize::SanitizedFrame<'_>) -> Option<Self> {
        let (meta, bgra) = frame.image();
        let [w, _] = meta.display.size;
        let (size, stride) = Self::sampling(meta.display.size)?;
        let len = usize::try_from((size[0] * size[1]).div_ceil(4)).ok()?;
        let mut detail = Self {
            size,
            pixels: ExcludedBytes::zeroed(len).ok()?,
        };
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
    fn crop(&self, picture: [u32; 2], suggested: [f32; 4]) -> Option<Crop> {
        let [x, y, width, height] = suggested;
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
            full: [cols as f32, rows as f32],
            picture: picture.map(|n| n as f32),
            suggested,
        })
    }
}

struct Crop {
    image: Bitmap,
    origin: [f32; 2],
    scale: [f32; 2],
    full: [f32; 2],
    picture: [f32; 2],
    suggested: [f32; 4],
}

impl Crop {
    fn project(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let [sx, sy] = self.scale;
        [
            (self.origin[0] + x) / sx,
            (self.origin[1] + y) / sy,
            w / sx,
            h / sy,
        ]
    }

    fn find(&self, lines: &[Vec<Word>], text: &str) -> Option<[Finite; 4]> {
        let [left, top, right, bottom] = unique(lines, text)?;
        for (axis, start, end, limit) in [
            (0, left, right, self.image.width()),
            (1, top, bottom, self.image.height()),
        ] {
            if start < 0.
                || (start == 0. && self.origin[axis] > 0.)
                || f64::from(end) > f64::from(limit)
                || (f64::from(end) >= f64::from(limit) && self.origin[axis] + end < self.full[axis])
            {
                return None;
            }
        }
        let [x, y, w, h] = self.project([left, top, right - left, bottom - top]);
        let [width, height] = self.picture;
        let w = w.min(width - x);
        let h = h.min(height - y);
        if !(x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= width && y + h <= height) {
            return None;
        }
        let [ax, ay, aw, ah] = self.suggested;
        let overlaps = |[l, t, width, height]: [f32; 4]| {
            l < ax + aw && l + width > ax && t < ay + ah && t + height > ay
        };
        let beside = x <= ax + aw + 3. && x + w + 3. >= ax && y < ay + ah && y + h > ay;
        if !beside
            && !lines.iter().flatten().any(|word| {
                word.text.chars().any(char::is_alphanumeric) && overlaps(self.project(word.bounds))
            })
        {
            return None;
        }
        Some([x, y, w, h].map(|v| Finite::try_from(v).expect("inside picture")))
    }
}

pub(crate) fn locate(image: &MarkImage, (index, bounds, text): Hint) -> Option<Located> {
    let mut crop = {
        let image = image.upgrade()?;
        let (detail, size) = image.detail()?;
        detail.crop(size, bounds.map(Finite::get))?
    };
    let lines = crate::platform::recognize(&mut crop.image)?;
    Some((index, crop.find(&lines, text.as_str())?))
}

fn separator(ch: char) -> bool {
    !ch.is_alphanumeric() && !matches!(ch, '\u{300}'..='\u{36f}')
}

fn letters(text: &str) -> impl Iterator<Item = char> + Clone {
    text.chars()
        .filter(|&ch| !separator(ch))
        .flat_map(char::to_lowercase)
}

fn folded(chars: impl Iterator<Item = char> + Clone) -> Zeroizing<String> {
    let len = chars.clone().map(char::len_utf8).sum();
    let mut text = Zeroizing::new(String::with_capacity(len));
    text.extend(chars);
    text
}

fn whole(text: &str) -> impl Iterator<Item = char> {
    text.trim_matches(separator)
        .chars()
        .flat_map(char::to_lowercase)
}

fn unique(lines: &[Vec<Word>], text: &str) -> Option<[f32; 4]> {
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }
    let parts: Vec<_> = text.split_whitespace().collect();
    let needle = folded(letters(text));
    let mut found = None;
    for line in lines {
        let runs = folded(line.iter().flat_map(|word| letters(&word.text)));
        let Some(at) = runs.find(needle.as_str()) else {
            continue;
        };
        if found.is_some() || runs.rfind(needle.as_str()) != Some(at) {
            return None;
        }
        let words = line.windows(parts.len()).find(|words| {
            words
                .iter()
                .zip(&parts)
                .all(|(word, part)| whole(&word.text).eq(whole(part)))
        })?;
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
    found
}

#[cfg(test)]
pub(crate) mod tests;
