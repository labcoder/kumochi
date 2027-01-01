//! Local word boxes for named marks. Only coordinates leave the recognition thread.

use std::{fmt, io::Cursor};

use image::{GrayImage, ImageDecoder, Luma, codecs::jpeg::JpegDecoder, imageops};
use kumochi_scene::{Finite, Text};
use zeroize::{Zeroize as _, Zeroizing};

use crate::context::Jpeg;

pub(crate) type Hint = (usize, [Finite; 4], Text);
pub(crate) type Located = Vec<(usize, [Finite; 4])>;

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

pub(crate) fn locate(image: Jpeg, hints: Vec<Hint>, stopped: impl Fn() -> bool) -> Located {
    let Some((rgb, size)) = decode(&image) else {
        return Vec::new();
    };
    drop(image);
    hints
        .into_iter()
        .take_while(|_| !stopped())
        .filter_map(|(index, bounds, text)| {
            let bounds = find(&rgb, size, bounds.map(Finite::get), text.as_str())?;
            Some((
                index,
                bounds.map(|value| Finite::try_from(value).expect("inside the picture")),
            ))
        })
        .collect()
}

fn decode(image: &Jpeg) -> Option<(Zeroizing<Vec<u8>>, [u32; 2])> {
    let (bytes, [w, h]) = image.capture()?;
    let [max_w, max_h] = super::encode::OVERVIEW_LIMIT;
    if w == 0 || h == 0 || w > max_w || h > max_h {
        return None;
    }
    let decoder = JpegDecoder::new(Cursor::new(bytes)).ok()?;
    if decoder.dimensions() != (w, h) || decoder.color_type() != image::ColorType::Rgb8 {
        return None;
    }
    let mut rgb = Zeroizing::new(vec![0; usize::try_from(decoder.total_bytes()).ok()?]);
    decoder.read_image(&mut rgb).ok()?;
    Some((rgb, [w, h]))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "the center is inside a picture of at most 1280 by 720; crop to whole pixels"
)]
fn find(
    rgb: &[u8],
    [cols, rows]: [u32; 2],
    [x, y, width, height]: [f32; 4],
    text: &str,
) -> Option<[f32; 4]> {
    if x < 0.0 || y < 0.0 || x + width > cols as f32 || y + height > rows as f32 {
        return None;
    }
    let cx = (x + width / 2.0) as u32;
    let cy = (y + height / 2.0) as u32;
    let left = cx.saturating_sub(192);
    let top = cy.saturating_sub(30);
    let width = cols.min(cx + 192) - left;
    let height = rows.min(cy + 30) - top;
    let mut crop = GrayImage::from_fn(width, height, |x, y| {
        let start = (((top + y) * cols + left + x) * 3) as usize;
        let [red, green, blue] = rgb[start..start + 3]
            .first_chunk::<3>()
            .expect("RGB pixel")
            .map(u16::from);
        Luma([((77 * red + 150 * green + 29 * blue) >> 8) as u8])
    });
    let mut enlarged = imageops::resize(
        &crop,
        width * 4,
        height * 4,
        imageops::FilterType::CatmullRom,
    );
    crop.as_mut().zeroize();
    let lines = crate::platform::recognize(&mut enlarged);
    enlarged.as_mut().zeroize();
    let [x0, y0, x1, y1] = unique(&lines?, text)?;
    if !(0.0 <= x0
        && x0 < x1
        && x1 <= (width * 4) as f32
        && 0.0 <= y0
        && y0 < y1
        && y1 <= (height * 4) as f32)
    {
        return None;
    }
    Some([
        left as f32 + x0 / 4.0,
        top as f32 + y0 / 4.0,
        (x1 - x0) / 4.0,
        (y1 - y0) / 4.0,
    ])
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
mod tests;
