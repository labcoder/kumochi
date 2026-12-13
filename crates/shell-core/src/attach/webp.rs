//! Preflight the VP8 dimensions `image-webp` does not check against the frame.
//! shortcut: this prevents an upstream panic (a lossy frame coded larger than its ANMF frame
//! indexes past the ALPH data, and release builds abort) as well as an oversized allocation.
//! Remove it when the decoder compares the coded size with the frame first.

use super::{Refusal, check_dimensions};

pub(super) fn check(bytes: &[u8]) -> Result<(), Refusal> {
    let (&[_, _, _, _, a, b, c, d, _, _, _, _], mut chunks) =
        bytes.split_first_chunk::<12>().ok_or(Refusal::Decode)?;
    if usize::try_from(u32::from_le_bytes([a, b, c, d])).ok() != Some(bytes.len() - 8) {
        return Err(Refusal::Decode);
    }
    let mut first_frame = true;
    while !chunks.is_empty() {
        let (kind, payload) = chunk(&mut chunks)?;
        match &kind {
            b"VP8 " => {
                vp8_dimensions(payload)?;
            }
            b"ANMF" if first_frame => {
                check_frame(payload)?;
                first_frame = false;
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_frame(payload: &[u8]) -> Result<(), Refusal> {
    let (header, mut chunks) = payload.split_first_chunk::<16>().ok_or(Refusal::Decode)?;
    let width = u32::from_le_bytes([header[6], header[7], header[8], 0]) + 1;
    let height = u32::from_le_bytes([header[9], header[10], header[11], 0]) + 1;
    check_dimensions(width, height)?;

    let (mut kind, mut payload) = chunk(&mut chunks)?;
    if &kind == b"ALPH" {
        (kind, payload) = chunk(&mut chunks)?;
        if &kind != b"VP8 " {
            return Err(Refusal::Decode);
        }
    }
    match &kind {
        b"VP8 " if vp8_dimensions(payload)? == (width, height) => Ok(()),
        b"VP8L" => Ok(()),
        _ => Err(Refusal::Decode),
    }
}

fn vp8_dimensions(bytes: &[u8]) -> Result<(u32, u32), Refusal> {
    let &[tag, _, _, 0x9d, 0x01, 0x2a, a, b, c, d] =
        bytes.first_chunk::<10>().ok_or(Refusal::Decode)?
    else {
        return Err(Refusal::Decode);
    };
    if tag & 1 != 0 {
        return Err(Refusal::Decode);
    }
    let width = u32::from(u16::from_le_bytes([a, b]) & 0x3fff);
    let height = u32::from(u16::from_le_bytes([c, d]) & 0x3fff);
    check_dimensions(width, height)?;
    Ok((width, height))
}

fn chunk<'a>(bytes: &mut &'a [u8]) -> Result<([u8; 4], &'a [u8]), Refusal> {
    let (kind, rest) = bytes.split_first_chunk::<4>().ok_or(Refusal::Decode)?;
    let (encoded_len, rest) = rest.split_first_chunk::<4>().ok_or(Refusal::Decode)?;
    let len = usize::try_from(u32::from_le_bytes(*encoded_len)).map_err(|_| Refusal::Decode)?;
    let (payload, rest) = rest.split_at_checked(len).ok_or(Refusal::Decode)?;
    *bytes = rest.get(len % 2..).ok_or(Refusal::Decode)?;
    Ok((*kind, payload))
}
