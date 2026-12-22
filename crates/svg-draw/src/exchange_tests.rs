use std::io::{self, Cursor, ErrorKind};

use super::{Request, read_reply, read_request, write_reply, write_request};
use crate::{Fit, Picture, Refusal, SOURCE_CAP};

fn fit(sides: [u32; 2]) -> Fit {
    Fit::new(sides, 1.5).unwrap()
}

/// The request's bytes, from its four words and its source.
fn request(words: [u32; 4], source: &[u8]) -> Vec<u8> {
    let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    bytes.extend(source);
    bytes
}

/// A drawn reply claiming `size`, carrying `body` bytes.
fn drawn(size: [u32; 2], body: usize) -> Vec<u8> {
    let mut bytes = vec![0];
    bytes.extend(size.iter().flat_map(|side| side.to_le_bytes()));
    bytes.extend(vec![7; body]);
    bytes
}

fn asked(bytes: &[u8]) -> io::Result<Result<Request, Refusal>> {
    read_request(&mut Cursor::new(bytes))
}

fn replied(bytes: &[u8], fit: Fit) -> Result<Result<Picture, Refusal>, ErrorKind> {
    read_reply(&mut Cursor::new(bytes), fit).map_err(|error| error.kind())
}

#[test]
fn a_request_crosses_whole() {
    for svg in ["", "<svg>é</svg>", &"a".repeat(SOURCE_CAP)] {
        let mut bytes = Vec::new();
        write_request(&mut bytes, svg, fit([640, 480])).unwrap();
        let read = asked(&bytes).unwrap().unwrap();
        assert!(read.svg == svg, "{} bytes", svg.len());
        assert_eq!(read.fit, fit([640, 480]));
    }
}

#[test]
fn a_source_over_the_cap_is_never_sent_and_refused_unread() {
    let over = "a".repeat(SOURCE_CAP + 1);
    let sent = write_request(&mut Vec::new(), &over, fit([1, 1]));
    assert_eq!(sent.unwrap_err().kind(), ErrorKind::InvalidInput);
    let len = u32::try_from(over.len()).unwrap();
    let unsent = request([1, 1, 1.0_f32.to_bits(), len], b"");
    assert_eq!(asked(&unsent).unwrap(), Err(Refusal::TooLarge));
}

#[test]
fn a_malformed_or_short_request_is_an_error() {
    let one = 1.0_f32.to_bits();
    for (bytes, name) in [
        (request([0, 1, one, 0], b""), "no width"),
        (request([1, 0, one, 0], b""), "no height"),
        (request([2049, 1, one, 0], b""), "too wide"),
        (request([1, 2049, one, 0], b""), "too tall"),
        (request([1, 1, 0, 0], b""), "no scale"),
        (request([1, 1, f32::NAN.to_bits(), 0], b""), "no number"),
        (request([1, 1, one, 1], b"\xFF"), "not text"),
    ] {
        assert_eq!(
            asked(&bytes).unwrap_err().kind(),
            ErrorKind::InvalidData,
            "{name}"
        );
    }
    let whole = request([1, 1, one, 3], b"abc");
    for end in 0..whole.len() {
        assert_eq!(
            asked(&whole[..end]).unwrap_err().kind(),
            ErrorKind::UnexpectedEof,
            "cut at {end}"
        );
    }
}

#[test]
fn a_reply_crosses_as_its_picture_or_its_own_refusal_code() {
    let picture = Picture {
        rgba: (0..24).collect(),
        size: [3, 2],
    };
    let mut bytes = Vec::new();
    write_reply(&mut bytes, &Ok(picture.clone())).unwrap();
    assert_eq!(replied(&bytes, fit([3, 2])), Ok(Ok(picture)));
    for (wire, refusal) in [
        (1, Refusal::TooLarge),
        (2, Refusal::Invalid),
        (3, Refusal::Incomplete),
    ] {
        let mut bytes = Vec::new();
        write_reply(&mut bytes, &Err(refusal)).unwrap();
        assert_eq!(bytes, [wire], "{refusal:?}");
        assert_eq!(replied(&bytes, fit([1, 1])), Ok(Err(refusal)));
    }
    for unknown in [4, u8::MAX] {
        assert_eq!(
            replied(&[unknown], fit([1, 1])),
            Err(ErrorKind::InvalidData)
        );
    }
}

/// Each size comes with no pixels, so only a check made before they are read calls it invalid.
#[test]
fn a_picture_the_box_doesnt_admit_is_refused_before_its_pixels_are_read() {
    for (size, asked) in [
        ([0, 1], [4, 4]),
        ([1, 0], [4, 4]),
        ([5, 1], [4, 4]),
        ([1, 5], [4, 4]),
        ([2049, 1], [u32::MAX, u32::MAX]),
        ([1601, 1250], [2048, 2048]),
        ([65_536, 65_536], [2048, 2048]),
    ] {
        assert_eq!(
            replied(&drawn(size, 0), fit(asked)),
            Err(ErrorKind::InvalidData),
            "{size:?} in {asked:?}"
        );
    }
    let largest = replied(&drawn([1600, 1250], 8_000_000), fit([2048, 2048]));
    assert_eq!(largest.unwrap().unwrap().rgba().len(), 8_000_000);
}

#[test]
fn a_reply_must_hold_exactly_its_pixels_and_end() {
    let whole = drawn([3, 2], 24);
    for end in 0..whole.len() {
        assert_eq!(
            replied(&whole[..end], fit([4, 4])),
            Err(ErrorKind::UnexpectedEof),
            "cut at {end}"
        );
    }
    assert_eq!(
        replied(&drawn([3, 2], 25), fit([4, 4])),
        Err(ErrorKind::InvalidData)
    );
    assert_eq!(replied(&[1, 0], fit([4, 4])), Err(ErrorKind::InvalidData));
}

#[test]
fn neither_side_prints_what_it_carries() {
    let request = Request {
        svg: "SENTINEL".to_owned(),
        fit: fit([1, 1]),
    };
    let picture = Picture {
        rgba: b"SENTINEL".to_vec(),
        size: [2, 1],
    };
    let bytes = format!("{:?}", b"SENTINEL");
    let bytes = bytes.trim_matches(['[', ']']);
    for debug in [
        format!("{request:?}"),
        format!("{:?}", Ok::<_, Refusal>(picture)),
    ] {
        assert!(
            !debug.contains("SENTINEL") && !debug.contains(bytes),
            "{debug}"
        );
    }
}
