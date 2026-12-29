use std::{fmt, io::Write as _};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kumochi_protocol::message::MAX_IMAGES;
use zeroize::Zeroizing;

use super::super::supervisor::MAX_SEED;
use super::{input_text, instructions};
use crate::context::{BOUND, InputItem, MAX_IMAGE_BASE64, ModelRequest, Role};
use crate::json::spliced;
use crate::screen::JPEG_CAP;

const LINE_START: &[u8] = br#"{"message":{"content":["#;
const LINE_END: &[u8] = b"],\"role\":\"user\"},\"type\":\"user\"}\n";
const IMAGE_START: &[u8] =
    br#",{"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":""#;
const IMAGE_END: &[u8] = br#""}}"#;
// A line at its bound with the most and largest images still fits what one launch is written.
const _: () = assert!(
    BOUND + MAX_IMAGES * (IMAGE_START.len() + MAX_IMAGE_BASE64 + IMAGE_END.len()) <= MAX_SEED,
    "a bound seed with the largest images is over the seed cap"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(in crate::engines::claude_code) enum PictureSeedError {
    #[error("the seed has an image out of place, or two with no label between them")]
    DuplicateImage,
    #[error("the seed has no sealed capture for the newest user message")]
    NoCapture,
    #[error("the seed has no user message")]
    NoUser,
    #[error("the seed JPEG has no JPEG marker")]
    NotJpeg,
    #[error("the seed JPEG has invalid dimensions")]
    Dimensions,
    #[error("the seed JPEG exceeds its size limit")]
    JpegSize,
    #[error("the seed without its image exceeds its size limit")]
    NonImageSize,
    #[error("the pictured seed exceeds its line limit")]
    LineSize,
    #[error("the seed JPEG could not be encoded")]
    Encoding,
}

pub(in crate::engines::claude_code) struct PicturedSeed(Zeroizing<Vec<u8>>);

impl PicturedSeed {
    pub(in crate::engines::claude_code) fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for PicturedSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PicturedSeed")
            .field("len", &self.0.len())
            .finish()
    }
}

/// Packs the sealed captures attached to the newest user message, not permission to send them.
pub(in crate::engines::claude_code) fn attached(
    request: &ModelRequest,
) -> Result<PicturedSeed, PictureSeedError> {
    use PictureSeedError as Error;

    let at = newest_user(request).ok_or(Error::NoUser)? + 1;
    let attached = (request.input[at..].iter())
        .take_while(|item| matches!(item, InputItem::Image(_) | InputItem::ImageLabel(_)))
        .count();
    let mut jpegs = Vec::new();
    for (index, item) in request.input.iter().enumerate() {
        let InputItem::Image(image) = item else {
            continue;
        };
        if !(at..at + attached).contains(&index) {
            continue;
        }
        if matches!(request.input[index - 1], InputItem::Image(_)) {
            return Err(Error::DuplicateImage);
        }
        let (jpeg, size) = image.capture().ok_or(Error::NoCapture)?;
        check(jpeg, size)?;
        jpegs.push(jpeg);
    }
    if jpegs.is_empty() {
        return Err(Error::NoCapture);
    }
    let images = request
        .input
        .iter()
        .filter(|item| matches!(item, InputItem::Image(_)));
    if images.count() > jpegs.len() {
        return Err(Error::DuplicateImage);
    }
    pack(request, &jpegs)
}

fn check(jpeg: &[u8], [width, height]: [u32; 2]) -> Result<(), PictureSeedError> {
    use PictureSeedError as Error;

    if jpeg.len() > JPEG_CAP {
        return Err(Error::JpegSize);
    }
    if !jpeg.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(Error::NotJpeg);
    }
    if !(1..=1280).contains(&width) || !(1..=720).contains(&height) {
        return Err(Error::Dimensions);
    }
    Ok(())
}

/// The seed's line, with `jpegs` where the request has its images.
fn pack(request: &ModelRequest, jpegs: &[&[u8]]) -> Result<PicturedSeed, PictureSeedError> {
    use PictureSeedError as Error;

    check_non_image_lower_bound(request)?;

    let mut non_image = Zeroizing::new(vec![0; BOUND]);
    let mut room = non_image.as_mut_slice();
    room.write_all(LINE_START)
        .map_err(|_| Error::NonImageSize)?;
    serde_json::to_writer(&mut room, &instructions(request)).map_err(|_| Error::NonImageSize)?;
    let mut offsets = Vec::with_capacity(jpegs.len());
    for item in &request.input {
        if matches!(item, InputItem::Image(_)) {
            offsets.push(BOUND - room.len());
        } else if let Some(block) = input_text(item) {
            room.write_all(b",").map_err(|_| Error::NonImageSize)?;
            serde_json::to_writer(&mut room, &block).map_err(|_| Error::NonImageSize)?;
        }
    }
    room.write_all(LINE_END).map_err(|_| Error::NonImageSize)?;
    let non_image_len = BOUND - room.len();
    let lens = jpegs.iter().map(|jpeg| jpeg.len());
    lens.clone().try_fold(non_image_len, |line, jpeg| {
        pictured_len(line, jpeg, MAX_SEED)
    })?;

    let pieces: Vec<_> = offsets.into_iter().zip(lens.map(image_len)).collect();
    let line = spliced(&non_image[..non_image_len], &pieces, |index, out| {
        let (head, rest) = out.split_at_mut(IMAGE_START.len());
        let (data, end) = rest.split_at_mut(rest.len() - IMAGE_END.len());
        head.copy_from_slice(IMAGE_START);
        STANDARD.encode_slice(jpegs[index], data).ok()?;
        end.copy_from_slice(IMAGE_END);
        Some(())
    });
    line.map(PicturedSeed).ok_or(Error::Encoding)
}

fn newest_user(request: &ModelRequest) -> Option<usize> {
    request.input.iter().rposition(|item| {
        matches!(
            item,
            InputItem::Message {
                role: Role::User,
                ..
            }
        )
    })
}

fn check_non_image_lower_bound(request: &ModelRequest) -> Result<(), PictureSeedError> {
    let mut remaining = BOUND;
    let mut charge = |len| -> Result<(), PictureSeedError> {
        remaining = remaining
            .checked_sub(len)
            .ok_or(PictureSeedError::NonImageSize)?;
        Ok(())
    };

    // JSON escaping only adds bytes, so this lower bound cannot reject a line that would fit.
    charge(request.instructions.len())?;
    for item in &request.input {
        match item {
            InputItem::Message { text, .. }
            | InputItem::FunctionOutput { output: text, .. }
            | InputItem::ImageLabel(text) => {
                charge(text.len())?;
            }
            InputItem::FunctionCall {
                name, arguments, ..
            } => {
                charge(name.len())?;
                charge(arguments.len())?;
            }
            InputItem::Native(_) | InputItem::ScreenDraw(_) | InputItem::Image(_) => {}
        }
    }
    Ok(())
}

/// An image's block, its comma included.
fn image_len(jpeg: usize) -> usize {
    IMAGE_START.len() + jpeg.div_ceil(3) * 4 + IMAGE_END.len()
}

/// A line of `line` bytes with an image of `jpeg` more, within `ceiling`.
fn pictured_len(line: usize, jpeg: usize, ceiling: usize) -> Result<usize, PictureSeedError> {
    let total = line + image_len(jpeg);
    (total <= ceiling)
        .then_some(total)
        .ok_or(PictureSeedError::LineSize)
}

#[cfg(test)]
mod tests;
