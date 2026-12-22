//! Seal untrusted attachment bytes before they can enter the shell's compose state.
//!
//! This is the pure normalization boundary: bytes in, a bounded JPEG out. It holds no shell
//! runtime, accounts or UI; the sealing worker (`kumochid --seal-worker`) runs it for the shell.

use std::fmt;
use std::io::{Cursor, ErrorKind};

use image::codecs::jpeg::JpegEncoder;
use image::error::LimitErrorKind;
use image::imageops::FilterType;
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, Rgb, RgbImage,
};
use zeroize::Zeroizing;

mod webp;
pub mod worker;

#[cfg(test)]
mod tests;

/// The most bytes an attachment's input may hold.
pub const INPUT_CAP: usize = 25 * 1024 * 1024;
const INPUT_SIDE: u32 = 8192;
const INPUT_PIXELS: u64 = 16_000_000;
const DECODER_ALLOC: u64 = 160 * 1024 * 1024;
const JPEG_CAP: usize = 2 * 1024 * 1024;
const JPEG_QUALITY: u8 = 85;
const RETRY_QUALITY: u8 = 65;
/// The longest side a sealed image has, under either fit.
const SEALED_SIDE: u32 = 1568;
/// The widest and tallest a sealed image is.
pub const FIT: [u32; 2] = [SEALED_SIDE, SEALED_SIDE];
/// The widest and tallest an image sealed for Claude Code is: its seed's bounds.
pub const CLAUDE_CODE_FIT: [u32; 2] = [1280, 720];

/// Newly encoded JPEG pixels, with neither source metadata nor source bytes, in a buffer that
/// zeroes them when dropped: `B`, which [`worker::read_reply_in`]'s caller chooses.
pub struct Sealed<B = Zeroizing<Vec<u8>>> {
    jpeg: B,
    size: [u32; 2],
}

impl<B: AsRef<[u8]>> Sealed<B> {
    /// The sealed JPEG. Its bytes are zeroed when this value is dropped.
    pub fn jpeg(&self) -> &[u8] {
        self.jpeg.as_ref()
    }

    /// The encoded dimensions after orientation and resizing.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
}

impl<B: AsRef<[u8]>> fmt::Debug for Sealed<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sealed")
            .field("bytes", &self.jpeg.as_ref().len())
            .field("size", &self.size)
            .finish()
    }
}

/// A content-free reason for refusing an attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The input is over the 25 MiB byte limit.
    #[error("attachment input exceeds the byte limit")]
    InputTooLarge,
    /// The bytes are not PNG, JPEG, GIF or WebP.
    #[error("attachment format is unsupported")]
    UnsupportedFormat,
    /// The image is over the side or area limit.
    #[error("attachment dimensions are outside the limits")]
    Dimensions,
    /// The image could not be decoded within the limits.
    #[error("attachment could not be decoded")]
    Decode,
    /// The image could not be encoded as JPEG.
    #[error("attachment could not be encoded")]
    Encode,
    /// The JPEG does not fit the 2 MiB output limit even at the retry quality.
    #[error("attachment JPEG exceeds the byte limit")]
    OutputTooLarge,
}

/// Seal supported attachment bytes to a JPEG at most 1568 pixels per side. Run on a worker.
///
/// # Errors
/// Returns [`Refusal`] when the input is too large, unsupported, out of bounds, undecodable or
/// unencodable within the output limit.
pub fn seal(bytes: &[u8]) -> Result<Sealed, Refusal> {
    seal_to_fit(bytes, FIT)
}

/// Seal with Claude Code's narrower 1280×720 seed bounds. Run on a worker.
///
/// # Errors
/// Returns [`Refusal`] under the same conditions as [`seal`].
pub fn seal_for_claude_code(bytes: &[u8]) -> Result<Sealed, Refusal> {
    seal_to_fit(bytes, CLAUDE_CODE_FIT)
}

// shortcut: the WebP lossless decoder ignores our allocation limit, so only the sealing worker's
// job memory cap bounds it; run this only in that worker, until the decoder takes a limit.
fn seal_to_fit(bytes: &[u8], [max_width, max_height]: [u32; 2]) -> Result<Sealed, Refusal> {
    if bytes.len() > INPUT_CAP {
        return Err(Refusal::InputTooLarge);
    }
    let format = image::guess_format(bytes).map_err(|_| Refusal::UnsupportedFormat)?;
    match format {
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Gif => {}
        ImageFormat::WebP => webp::check(bytes)?,
        _ => return Err(Refusal::UnsupportedFormat),
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(INPUT_SIDE);
    limits.max_image_height = Some(INPUT_SIDE);
    limits.max_alloc = Some(DECODER_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(decode_refusal)?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;
    limits
        .reserve(decoder.total_bytes())
        .map_err(decode_refusal)?;
    decoder.set_limits(limits).map_err(decode_refusal)?;

    let orientation = decoder.orientation().map_err(decode_refusal)?;
    let image = DynamicImage::from_decoder(decoder).map_err(decode_refusal)?;
    // Flatten first: rotating the eight-bit RGB copy is smaller than rotating the decoded pixels.
    let mut flat = DynamicImage::ImageRgb8(onto_white(image));
    flat.apply_orientation(orientation);
    if flat.width() > max_width || flat.height() > max_height {
        flat = flat.resize(max_width, max_height, FilterType::Triangle);
    }
    encode_bounded(&flat.into_rgb8(), JPEG_CAP)
}

fn check_dimensions(width: u32, height: u32) -> Result<(), Refusal> {
    if !(1..=INPUT_SIDE).contains(&width)
        || !(1..=INPUT_SIDE).contains(&height)
        || u64::from(width) * u64::from(height) > INPUT_PIXELS
    {
        return Err(Refusal::Dimensions);
    }
    Ok(())
}

fn decode_refusal(error: ImageError) -> Refusal {
    match error {
        ImageError::Limits(limit) if limit.kind() == LimitErrorKind::DimensionError => {
            Refusal::Dimensions
        }
        _ => Refusal::Decode,
    }
}

fn onto_white(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let rgba = image.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, alpha] = rgba.get_pixel(x, y).0;
        let alpha = u16::from(alpha);
        Rgb([r, g, b].map(|channel| {
            let mixed = u16::from(channel) * alpha + 255 * (255 - alpha);
            u8::try_from((mixed + 127) / 255).expect("a white composite is an eight-bit channel")
        }))
    })
}

fn encode_bounded(pixels: &RgbImage, cap: usize) -> Result<Sealed, Refusal> {
    let mut buffer = Zeroizing::new(vec![0; cap]);
    // shortcut: JPEG loses fine screenshot text, retain PNG when the carriage accepts media types.
    for quality in [JPEG_QUALITY, RETRY_QUALITY] {
        let mut writer = Cursor::new(buffer.as_mut_slice());
        match JpegEncoder::new_with_quality(&mut writer, quality).encode_image(pixels) {
            Ok(()) => {
                let len = usize::try_from(writer.position()).map_err(|_| Refusal::Encode)?;
                return Ok(Sealed {
                    jpeg: Zeroizing::new(buffer[..len].to_vec()),
                    size: [pixels.width(), pixels.height()],
                });
            }
            Err(ImageError::IoError(error)) if error.kind() == ErrorKind::WriteZero => {}
            Err(_) => return Err(Refusal::Encode),
        }
    }
    Err(Refusal::OutputTooLarge)
}
