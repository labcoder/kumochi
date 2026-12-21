//! An attached image's upload: its bounds at the exact limit and one over, its order, its deadline,
//! a stop, and what its submit takes.

use std::time::Duration;

use kumochi_protocol::message::{IMAGE_UPLOAD_TIME, ImageBytes, MAX_IMAGE_BYTES, MAX_IMAGE_CHUNK};
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::{NoImage, Uploads};
use crate::coordinator::ImageFrame;

fn on() -> Uploads {
    Uploads {
        on: true,
        ..Uploads::default()
    }
}

fn begin(turn: u32, len: usize) -> ImageFrame {
    ImageFrame::Begin {
        turn,
        len: u32::try_from(len).expect("small"),
    }
}

fn chunk(turn: u32, bytes: &[u8]) -> ImageFrame {
    ImageFrame::Chunk {
        turn,
        bytes: ImageBytes(Zeroizing::new(bytes.to_vec())),
    }
}

/// A whole JPEG of `len` bytes: SOI, filler, EOI.
fn jpeg(len: usize) -> Vec<u8> {
    let mut bytes = vec![0x5A; len];
    bytes[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    bytes[len - 2..].copy_from_slice(&[0xFF, 0xD9]);
    bytes
}

/// Uploads `image` as turn `turn`'s in chunks of `MAX_IMAGE_CHUNK`, at `now`.
fn upload(uploads: &mut Uploads, turn: u32, image: &[u8], now: Instant) {
    uploads.frame(begin(turn, image.len()), now).unwrap();
    for part in image.chunks(MAX_IMAGE_CHUNK) {
        uploads.frame(chunk(turn, part), now).unwrap();
    }
}

fn taken(uploads: &mut Uploads, turn: u32, now: Instant) -> Result<Vec<u8>, NoImage> {
    uploads
        .take(turn, now)
        .map(|upload| upload.bytes.as_slice().to_vec())
}

#[test]
fn the_largest_image_is_taken_whole_and_one_byte_more_breaks_the_upload() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg(MAX_IMAGE_BYTES);
    upload(&mut uploads, 1, &image, now);
    assert_eq!(taken(&mut uploads, 1, now), Ok(image));
    assert_eq!(uploads.deadline(), None);
    assert_eq!(
        uploads.frame(begin(2, MAX_IMAGE_BYTES + 1), now),
        Err("an image upload's length is out of bounds")
    );
    assert_eq!(
        uploads.frame(begin(2, 0), now),
        Err("an image upload's length is out of bounds")
    );
}

#[test]
fn a_chunk_holds_one_to_the_largest_chunk_of_bytes() {
    let now = Instant::now();
    let mut uploads = on();
    uploads.frame(begin(1, MAX_IMAGE_CHUNK + 2), now).unwrap();
    uploads
        .frame(chunk(1, &vec![0xFF; MAX_IMAGE_CHUNK]), now)
        .unwrap();
    for len in [0, MAX_IMAGE_CHUNK + 1] {
        assert_eq!(
            uploads.frame(chunk(1, &vec![0xFF; len]), now),
            Err("an image chunk's length is out of bounds")
        );
    }
}

#[test]
fn an_upload_out_of_order_breaks_the_connection() {
    let now = Instant::now();
    let mut uploads = on();
    uploads.frame(begin(1, 4), now).unwrap();
    assert_eq!(
        uploads.frame(begin(2, 4), now),
        Err("an image upload began over another")
    );
    assert_eq!(
        uploads.frame(chunk(2, &[1]), now),
        Err("an image chunk for another turn's upload")
    );
    uploads.frame(chunk(1, &[1, 2, 3]), now).unwrap();
    assert_eq!(
        uploads.frame(chunk(1, &[4, 5]), now),
        Err("an image chunk past its upload's length")
    );
}

#[test]
fn a_submit_takes_only_its_own_whole_jpeg_and_closes_any_other_upload() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg(10);
    uploads.frame(begin(2, 10), now).unwrap();
    uploads.frame(chunk(2, &image[..9]), now).unwrap();
    assert_eq!(taken(&mut uploads, 2, now), Err(NoImage::Missing));
    upload(&mut uploads, 3, &image, now);
    assert_eq!(taken(&mut uploads, 4, now), Err(NoImage::Missing));
    assert_eq!(uploads.deadline(), None, "the other turn's upload closed");
    assert_eq!(taken(&mut uploads, 3, now), Err(NoImage::Missing));
    let mut png = image.clone();
    png[1] = 0x50;
    upload(&mut uploads, 5, &png, now);
    assert_eq!(taken(&mut uploads, 5, now), Err(NoImage::NotJpeg));
    let mut cut = image.clone();
    cut[9] = 0;
    upload(&mut uploads, 6, &cut, now);
    assert_eq!(taken(&mut uploads, 6, now), Err(NoImage::NotJpeg));
    upload(&mut uploads, 7, &image, now);
    assert_eq!(taken(&mut uploads, 7, now), Ok(image));
}

#[test]
fn an_upload_lasts_until_its_deadline_and_a_late_chunk_is_dropped() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg(10);
    uploads.frame(begin(1, 10), now).unwrap();
    assert_eq!(uploads.deadline(), Some(now + IMAGE_UPLOAD_TIME));
    let last = now + IMAGE_UPLOAD_TIME - Duration::from_millis(1);
    uploads.frame(chunk(1, &image), last).unwrap();
    assert_eq!(taken(&mut uploads, 1, last), Ok(image.clone()));

    uploads.frame(begin(2, 10), now).unwrap();
    uploads.frame(chunk(2, &image[..5]), now).unwrap();
    uploads.expire(now + IMAGE_UPLOAD_TIME);
    assert_eq!(uploads.deadline(), None);
    let late = now + IMAGE_UPLOAD_TIME;
    uploads.frame(chunk(2, &image[5..]), late).unwrap();
    assert_eq!(taken(&mut uploads, 2, late), Err(NoImage::Missing));

    upload(&mut uploads, 3, &image, now);
    assert_eq!(taken(&mut uploads, 3, late), Err(NoImage::Missing));
}

#[test]
fn a_stop_drops_its_turns_uploads_for_good_and_an_abort_its_own() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg(10);
    uploads.frame(begin(3, 10), now).unwrap();
    uploads.stop(3);
    assert_eq!(uploads.deadline(), None);
    uploads.frame(chunk(3, &image), now).unwrap();
    assert_eq!(taken(&mut uploads, 3, now), Err(NoImage::Stopped));
    upload(&mut uploads, 2, &image, now);
    assert_eq!(
        uploads.deadline(),
        None,
        "a stopped turn's upload never opens"
    );
    assert_eq!(taken(&mut uploads, 2, now), Err(NoImage::Stopped));
    uploads.frame(begin(4, 10), now).unwrap();
    uploads.frame(ImageFrame::Abort { turn: 3 }, now).unwrap();
    assert!(uploads.deadline().is_some(), "another turn's abort");
    uploads.frame(ImageFrame::Abort { turn: 4 }, now).unwrap();
    uploads.frame(chunk(4, &image), now).unwrap();
    assert_eq!(taken(&mut uploads, 4, now), Err(NoImage::Missing));
    upload(&mut uploads, 5, &image, now);
    assert_eq!(taken(&mut uploads, 5, now), Ok(image));
}

#[test]
fn while_dormant_nothing_is_held_and_every_turn_is_refused() {
    let now = Instant::now();
    let mut uploads = Uploads::default();
    for frame in [
        begin(1, MAX_IMAGE_BYTES + 1),
        begin(1, 10),
        begin(2, 10),
        chunk(1, &vec![0; MAX_IMAGE_CHUNK + 1]),
    ] {
        assert_eq!(uploads.frame(frame, now), Ok(()));
    }
    assert_eq!(uploads.deadline(), None);
    assert_eq!(taken(&mut uploads, 1, now), Err(NoImage::Dormant));
}

#[test]
fn an_upload_prints_no_image_bytes() {
    let now = Instant::now();
    let mut uploads = on();
    let marker = b"synthetic-image-sentinel";
    uploads.frame(begin(1, 64), now).unwrap();
    uploads.frame(chunk(1, marker), now).unwrap();
    let bytes = format!("{:?}", marker.as_slice()).replace(' ', "");
    let byte_list = bytes.trim_matches(['[', ']']);
    for mut shown in [format!("{uploads:?}"), format!("{uploads:#?}")] {
        assert!(!shown.contains("synthetic-image-sentinel"));
        shown.retain(|c| !c.is_ascii_whitespace());
        assert!(!shown.contains(byte_list));
        assert!(shown.contains("arrived:24"));
    }
}
