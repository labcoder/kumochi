//! The drawing worker's private exchange with the shell that started it: one request on its stdin,
//! one reply on its stdout, then it exits. Both sides bound every length before reading.
//!
//! Request: the box's width, height and scale (an `f32`'s bits) and the source's length, as
//! little-endian `u32`s, then the source. Reply: `0`, the picture's width and height as
//! little-endian `u32`s, then exactly its pixels; or one [`Refusal`] code from `1`.

use std::fmt;
use std::io::{self, ErrorKind, Read, Write};

use crate::{Fit, MAX_SIDE, Picture, Refusal, SOURCE_CAP};

const DRAWN: u8 = 0;
const REFUSALS: [Refusal; 3] = [Refusal::TooLarge, Refusal::Invalid, Refusal::Incomplete];

/// What the worker is asked to draw.
#[derive(Clone, PartialEq)]
pub struct Request {
    /// The SVG's source.
    pub svg: String,
    /// The box its picture must fit.
    pub fit: Fit,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("bytes", &self.svg.len())
            .field("fit", &self.fit)
            .finish()
    }
}

/// Writes the request for `svg` drawn to `fit`.
///
/// # Errors
/// `InvalidInput` for a source over [`SOURCE_CAP`], which no request carries; otherwise the
/// writer's error.
pub fn write_request(to: &mut impl Write, svg: &str, fit: Fit) -> io::Result<()> {
    if svg.len() > SOURCE_CAP {
        return Err(ErrorKind::InvalidInput.into());
    }
    let len = u32::try_from(svg.len()).map_err(|_| io::Error::from(ErrorKind::InvalidInput))?;
    for word in [fit.width, fit.height, fit.scale.to_bits(), len] {
        to.write_all(&word.to_le_bytes())?;
    }
    to.write_all(svg.as_bytes())?;
    to.flush()
}

/// Reads one request. A source over [`SOURCE_CAP`] is refused before any of it is read.
///
/// # Errors
/// `InvalidData` for a box no request carries or a source that isn't text; otherwise the reader's
/// error.
pub fn read_request(from: &mut impl Read) -> io::Result<Result<Request, Refusal>> {
    let [width, height, scale, len] = [word(from)?, word(from)?, word(from)?, word(from)?];
    let fit = Fit::new([width, height], f32::from_bits(scale))
        .filter(|_| width <= MAX_SIDE && height <= MAX_SIDE)
        .ok_or(ErrorKind::InvalidData)?;
    let len = usize::try_from(len).map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
    if len > SOURCE_CAP {
        return Ok(Err(Refusal::TooLarge));
    }
    let mut svg = vec![0; len];
    from.read_exact(&mut svg)?;
    let svg = String::from_utf8(svg).map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
    Ok(Ok(Request { svg, fit }))
}

/// Writes the reply that carries `drawn`.
///
/// # Errors
/// The writer's error.
pub fn write_reply(to: &mut impl Write, drawn: &Result<Picture, Refusal>) -> io::Result<()> {
    match drawn {
        Ok(picture) => {
            to.write_all(&[DRAWN])?;
            for side in picture.size {
                to.write_all(&side.to_le_bytes())?;
            }
            to.write_all(&picture.rgba)?;
        }
        Err(refusal) => to.write_all(&[code(*refusal)])?,
    }
    to.flush()
}

/// Reads the reply to a request for `fit`, then its end: nothing may follow the reply.
///
/// # Errors
/// `InvalidData` for a picture `fit` doesn't admit, refused before any pixel is read, an unknown
/// code, or bytes after the reply; `UnexpectedEof` for a reply cut short; otherwise the reader's
/// error.
pub fn read_reply(from: &mut impl Read, fit: Fit) -> io::Result<Result<Picture, Refusal>> {
    let tag = byte(from)?;
    let reply = if tag == DRAWN {
        let size = [word(from)?, word(from)?];
        if !fit.admits(size) {
            return Err(ErrorKind::InvalidData.into());
        }
        let len = usize::try_from(size[0] * size[1] * 4)
            .map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
        let mut rgba = vec![0; len];
        from.read_exact(&mut rgba)?;
        Ok(Picture { rgba, size })
    } else {
        let refusal = REFUSALS
            .get(usize::from(tag) - 1)
            .ok_or_else(|| io::Error::from(ErrorKind::InvalidData))?;
        Err(*refusal)
    };
    match from.read_exact(&mut [0]) {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(reply),
        Err(error) => Err(error),
        Ok(()) => Err(ErrorKind::InvalidData.into()),
    }
}

/// The worker's whole life: reads one request from `from`, draws it with `fonts`, and writes the
/// reply to `to`.
///
/// # Errors
/// As [`read_request`], or the writer's error.
#[cfg(feature = "draw")]
pub fn serve(from: &mut impl Read, to: &mut impl Write, fonts: &crate::Fonts) -> io::Result<()> {
    let drawn =
        read_request(from)?.and_then(|request| crate::draw(&request.svg, request.fit, fonts));
    write_reply(to, &drawn)
}

fn code(refusal: Refusal) -> u8 {
    match refusal {
        Refusal::TooLarge => 1,
        Refusal::Invalid => 2,
        Refusal::Incomplete => 3,
    }
}

fn byte(from: &mut impl Read) -> io::Result<u8> {
    let mut byte = [0];
    from.read_exact(&mut byte)?;
    Ok(byte[0])
}

fn word(from: &mut impl Read) -> io::Result<u32> {
    let mut word = [0; 4];
    from.read_exact(&mut word)?;
    Ok(u32::from_le_bytes(word))
}

#[cfg(test)]
#[path = "exchange_tests.rs"]
mod tests;
