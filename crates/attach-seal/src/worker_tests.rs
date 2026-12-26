use std::io::{Cursor, ErrorKind};

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};

use super::{Fit, code, read_reply, serve, write_request};
use crate::{INPUT_CAP, JPEG_CAP, Refusal, seal, seal_for_claude_code};

fn png(width: u32, height: u32) -> Vec<u8> {
    let pixels = vec![0x5A; usize::try_from(width * height * 3).unwrap()];
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(&pixels, width, height, ExtendedColorType::Rgb8)
        .unwrap();
    bytes
}

/// What the worker replies to `request`.
fn served(request: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut reply = Vec::new();
    serve(&mut Cursor::new(request), &mut reply)?;
    Ok(reply)
}

fn exchange(fit: Fit, input: &[u8]) -> Result<crate::Sealed, Refusal> {
    let mut request = Vec::new();
    write_request(&mut request, fit, input).unwrap();
    read_reply(&mut Cursor::new(served(&request).unwrap()), fit).unwrap()
}

#[test]
fn an_image_comes_back_sealed_as_in_process_under_either_fit() {
    let input = png(2000, 1000);
    for (fit, local) in [
        (Fit::Default, seal(&input)),
        (Fit::ClaudeCode, seal_for_claude_code(&input)),
    ] {
        let local = local.unwrap();
        let remote = exchange(fit, &input).unwrap();
        assert_eq!(remote.size(), local.size(), "{fit:?}");
        assert_eq!(remote.jpeg(), local.jpeg(), "{fit:?}");
    }
    assert_eq!(
        exchange(Fit::ClaudeCode, &input).unwrap().size(),
        [1280, 640]
    );
}

#[test]
fn every_refusal_crosses_by_its_own_code() {
    assert_eq!(
        exchange(Fit::Default, b"not an image").unwrap_err(),
        Refusal::UnsupportedFormat
    );
    for (wire, refusal) in [
        (1, Refusal::InputTooLarge),
        (2, Refusal::UnsupportedFormat),
        (3, Refusal::Dimensions),
        (4, Refusal::Decode),
        (5, Refusal::Encode),
        (6, Refusal::OutputTooLarge),
    ] {
        assert_eq!(code(refusal), wire, "{refusal:?}");
        assert_eq!(
            read_reply(&mut Cursor::new([wire]), Fit::Default)
                .unwrap()
                .unwrap_err(),
            refusal
        );
    }
    for tag in [7, u8::MAX] {
        assert_eq!(
            read_reply(&mut Cursor::new([tag]), Fit::Default)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
    }
}

#[test]
fn an_input_over_the_cap_is_refused_unread_and_never_requested() {
    let over = u32::try_from(INPUT_CAP + 1).unwrap();
    let mut request = vec![0];
    request.extend(over.to_le_bytes());
    assert_eq!(
        served(&request).unwrap(),
        [1],
        "InputTooLarge, with no input sent"
    );
    assert_eq!(
        write_request(&mut Vec::new(), Fit::Default, &vec![0; INPUT_CAP + 1])
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn an_input_at_the_cap_or_empty_is_read_and_sealed() {
    for len in [INPUT_CAP, 0] {
        let mut request = Vec::new();
        write_request(&mut request, Fit::Default, &vec![0; len]).unwrap();
        assert_eq!(request.len(), 5 + len);
        assert_eq!(
            served(&request).unwrap(),
            [2],
            "{len} bytes: UnsupportedFormat"
        );
    }
}

#[test]
fn a_malformed_or_short_request_gets_no_reply() {
    let mut whole = Vec::new();
    write_request(&mut whole, Fit::Default, b"abc").unwrap();
    let mut bad_fit = whole.clone();
    bad_fit[0] = 2;
    assert_eq!(served(&bad_fit).unwrap_err().kind(), ErrorKind::InvalidData);
    for end in 0..whole.len() {
        assert_eq!(
            served(&whole[..end]).unwrap_err().kind(),
            ErrorKind::UnexpectedEof,
            "cut at {end}"
        );
    }
}

#[test]
fn a_sealed_reply_out_of_bounds_cut_short_or_followed_by_more_is_refused() {
    let reply = |width: u32, height: u32, len: u32, body: usize| {
        let mut bytes = vec![0];
        for word in [width, height, len] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(vec![0xFF; body]);
        bytes
    };
    let cap = u32::try_from(JPEG_CAP).unwrap();
    for (width, height, len, body) in [
        (0, 1, 1, 1),
        (1569, 1, 1, 1),
        (1, 0, 1, 1),
        (1, 1569, 1, 1),
        (1, 1, 0, 0),
        (1, 1, cap + 1, 1),
    ] {
        assert_eq!(
            read_reply(
                &mut Cursor::new(reply(width, height, len, body)),
                Fit::Default
            )
            .unwrap_err()
            .kind(),
            ErrorKind::InvalidData,
            "{width}x{height}, {len} bytes"
        );
    }
    let edge = read_reply(&mut Cursor::new(reply(1568, 1568, 2, 2)), Fit::Default)
        .unwrap()
        .unwrap();
    assert_eq!((edge.size(), edge.jpeg().len()), ([1568, 1568], 2));
    let full = read_reply(&mut Cursor::new(reply(1, 1, cap, JPEG_CAP)), Fit::Default)
        .unwrap()
        .unwrap();
    assert_eq!(full.jpeg().len(), JPEG_CAP);
    let whole = reply(1, 1, 2, 2);
    for end in 0..whole.len() {
        assert_eq!(
            read_reply(&mut Cursor::new(&whole[..end]), Fit::Default)
                .unwrap_err()
                .kind(),
            ErrorKind::UnexpectedEof,
            "cut at {end}"
        );
    }
    assert_eq!(
        read_reply(&mut Cursor::new(reply(1, 1, 2, 3)), Fit::Default)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        read_reply(&mut Cursor::new([1, 0]), Fit::Default)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn a_reply_must_fit_the_bounds_it_was_asked_for() {
    let reply = |width: u32, height: u32| {
        let mut bytes = vec![0];
        for word in [width, height, 2] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend([0xFF, 0xD8]);
        bytes
    };
    for (width, height) in [(1281, 720), (1280, 721), (1568, 1568)] {
        assert_eq!(
            read_reply(&mut Cursor::new(reply(width, height)), Fit::ClaudeCode)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData,
            "{width}x{height}"
        );
    }
    let edge = read_reply(&mut Cursor::new(reply(1280, 720)), Fit::ClaudeCode)
        .unwrap()
        .unwrap();
    assert_eq!(edge.size(), [1280, 720]);
    assert_eq!(Fit::Default.bounds(), [1568, 1568]);
}
