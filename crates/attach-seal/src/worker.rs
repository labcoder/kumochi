//! The sealing worker's private exchange with the shell that started it: one request on its
//! stdin, one reply on its stdout, then it exits. Both sides bound every length before reading.
//!
//! Request: the fit (`0` the default bounds, `1` Claude Code's), the input's length as a
//! little-endian `u32`, then the input. Reply: `0`, the width, height and length as little-endian
//! `u32`s, then the JPEG; or one [`Refusal`] code from `1`.

use std::io::{self, ErrorKind, Read, Write};

use zeroize::Zeroizing;

use crate::{
    CLAUDE_CODE_FIT, FIT, INPUT_CAP, JPEG_CAP, Refusal, Sealed, seal, seal_for_claude_code,
};

/// The bounds an image is sealed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// [`seal`]'s.
    Default,
    /// [`seal_for_claude_code`]'s.
    ClaudeCode,
}

impl Fit {
    /// The largest width and height a sealed image has.
    #[must_use]
    pub const fn bounds(self) -> [u32; 2] {
        match self {
            Self::Default => FIT,
            Self::ClaudeCode => CLAUDE_CODE_FIT,
        }
    }
}

const SEALED: u8 = 0;
const REFUSALS: [Refusal; 6] = [
    Refusal::InputTooLarge,
    Refusal::UnsupportedFormat,
    Refusal::Dimensions,
    Refusal::Decode,
    Refusal::Encode,
    Refusal::OutputTooLarge,
];

/// Writes the request for `input` sealed to `fit`.
///
/// # Errors
/// `InvalidInput` for an input over the input cap, which no request carries; otherwise the
/// writer's error.
pub fn write_request(to: &mut impl Write, fit: Fit, input: &[u8]) -> io::Result<()> {
    if input.len() > INPUT_CAP {
        return Err(ErrorKind::InvalidInput.into());
    }
    let len = u32::try_from(input.len()).map_err(|_| io::Error::from(ErrorKind::InvalidInput))?;
    to.write_all(&[u8::from(fit == Fit::ClaudeCode)])?;
    to.write_all(&len.to_le_bytes())?;
    to.write_all(input)?;
    to.flush()
}

/// The worker's whole life: reads one request from `from`, seals it, and writes the reply to
/// `to`. An input over the cap is refused before any of it is read.
///
/// # Errors
/// `InvalidData` for a malformed request; otherwise the reader's or writer's error.
pub fn serve(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let fit = match byte(from)? {
        0 => Fit::Default,
        1 => Fit::ClaudeCode,
        _ => return Err(ErrorKind::InvalidData.into()),
    };
    let len = usize::try_from(word(from)?).map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
    let sealed = if len > INPUT_CAP {
        Err(Refusal::InputTooLarge)
    } else {
        let mut input = Zeroizing::new(vec![0; len]);
        from.read_exact(&mut input)?;
        match fit {
            Fit::Default => seal(&input),
            Fit::ClaudeCode => seal_for_claude_code(&input),
        }
    };
    match sealed {
        Ok(sealed) => {
            let [width, height] = sealed.size;
            let len = u32::try_from(sealed.jpeg.len()).map_err(|_| io::Error::other("too long"))?;
            to.write_all(&[SEALED])?;
            for word in [width, height, len] {
                to.write_all(&word.to_le_bytes())?;
            }
            to.write_all(&sealed.jpeg)?;
        }
        Err(refusal) => to.write_all(&[code(refusal)])?,
    }
    to.flush()
}

/// Reads the worker's reply to a request for `fit`, then its end: nothing may follow the reply.
/// The JPEG itself is never decoded here; the size the worker gives must be inside `fit`.
///
/// # Errors
/// `InvalidData` for a reply out of `fit`'s bounds or followed by more bytes, `UnexpectedEof` for
/// one cut short; otherwise the reader's error.
pub fn read_reply(from: &mut impl Read, fit: Fit) -> io::Result<Result<Sealed, Refusal>> {
    read_reply_in(from, fit, |len| Ok(Zeroizing::new(vec![0; len])))
}

/// [`read_reply`], into the buffer `zeroed` makes: `len` zero bytes that zero themselves when
/// dropped, asked for once the length is checked and before the JPEG's first byte is read.
///
/// # Errors
/// As [`read_reply`]'s, and `zeroed`'s own.
pub fn read_reply_in<B: AsMut<[u8]>>(
    from: &mut impl Read,
    fit: Fit,
    zeroed: impl FnOnce(usize) -> io::Result<B>,
) -> io::Result<Result<Sealed<B>, Refusal>> {
    let tag = byte(from)?;
    let reply = if tag == SEALED {
        let [width, height, len] = [word(from)?, word(from)?, word(from)?];
        let len = usize::try_from(len).map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
        let [max_width, max_height] = fit.bounds();
        if !(1..=max_width).contains(&width)
            || !(1..=max_height).contains(&height)
            || !(1..=JPEG_CAP).contains(&len)
        {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut jpeg = zeroed(len)?;
        from.read_exact(jpeg.as_mut())?;
        Ok(Sealed {
            jpeg,
            size: [width, height],
        })
    } else {
        let refusal = REFUSALS
            .get(usize::from(tag) - 1)
            .ok_or_else(|| io::Error::from(ErrorKind::InvalidData))?;
        Err(*refusal)
    };
    if from.read(&mut [0])? != 0 {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(reply)
}

fn code(refusal: Refusal) -> u8 {
    let at = REFUSALS
        .iter()
        .position(|known| *known == refusal)
        .expect("every refusal has a code");
    u8::try_from(at + 1).expect("six codes")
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
#[path = "worker_tests.rs"]
mod tests;
