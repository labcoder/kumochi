//! An attached image's upload and its slot: bounds at the exact limit and one over, order, the
//! deadline, a stop, the busy rule, and what a submit holds for its run.

use std::time::Duration;

use kumochi_protocol::message::{
    ConnectionKind, IMAGE_UPLOAD_TIME, ImageBytes, MAX_IMAGE_BYTES, MAX_IMAGE_CHUNK, MAX_IMAGES,
};
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::{NoImage, Uploads};
use crate::coordinator::ImageFrame;
use crate::test_support::{padded_jpeg, sealed_jpeg};

const CHAT: ConnectionKind = ConnectionKind::ChatGpt;

fn on() -> Uploads {
    Uploads {
        on: Some(true),
        ..Uploads::default()
    }
}

fn begin(turn: u32, len: usize) -> ImageFrame {
    begins(turn, &[len])
}

fn begins(turn: u32, lens: &[usize]) -> ImageFrame {
    let lens = lens.iter().map(|&len| u32::try_from(len).expect("small"));
    ImageFrame::Begin {
        turn,
        lens: lens.collect(),
    }
}

fn chunk(turn: u32, bytes: &[u8]) -> ImageFrame {
    ImageFrame::Chunk {
        turn,
        bytes: ImageBytes(Zeroizing::new(bytes.to_vec())),
    }
}

/// A small real JPEG.
fn jpeg() -> Vec<u8> {
    sealed_jpeg(16, 8)
}

/// Uploads `image` as turn `turn`'s in chunks of `MAX_IMAGE_CHUNK`, at `now`.
fn upload(uploads: &mut Uploads, turn: u32, image: &[u8], now: Instant) {
    uploads.frame(begin(turn, image.len()), now).unwrap();
    for part in image.chunks(MAX_IMAGE_CHUNK) {
        uploads.frame(chunk(turn, part), now).unwrap();
    }
}

/// Turn `turn`'s held image's bytes and size, taken for its run.
fn taken(uploads: &mut Uploads, turn: u32) -> Option<(Vec<u8>, [u32; 2])> {
    let images = uploads.take(turn)?;
    let [image] = &images[..] else {
        panic!("one image: {images:?}");
    };
    let (bytes, size) = image.capture().expect("a sized image");
    Some((bytes.to_vec(), size))
}

#[test]
fn the_largest_image_is_held_whole_and_one_byte_more_breaks_the_upload() {
    let now = Instant::now();
    let mut uploads = on();
    let image = padded_jpeg(&jpeg(), MAX_IMAGE_BYTES);
    upload(&mut uploads, 1, &image, now);
    assert_eq!(uploads.submit(1, CHAT, now), Ok(()));
    assert_eq!(uploads.deadline(), None, "a held image has no upload clock");
    assert_eq!(taken(&mut uploads, 1), Some((image, [16, 8])));
    assert_eq!(
        uploads.frame(begin(2, MAX_IMAGE_BYTES + 1), now),
        Err("an image upload's length is out of bounds")
    );
    assert_eq!(
        uploads.frame(begin(2, 0), now),
        Err("an image upload's length is out of bounds")
    );
}

/// The most images are held apart, each with its own bytes and size, in the order they were sent.
/// Mutations: put a chunk in the last image; pair the sizes the other way round.
#[test]
fn several_images_are_held_whole_in_their_order() {
    let now = Instant::now();
    let mut uploads = on();
    let images: Vec<_> = (1..=u32::try_from(MAX_IMAGES).unwrap())
        .map(|at| {
            (
                padded_jpeg(&sealed_jpeg(8 * at, 8), MAX_IMAGE_CHUNK + 1),
                [8 * at, 8],
            )
        })
        .collect();
    let lens: Vec<_> = images.iter().map(|(bytes, _)| bytes.len()).collect();
    uploads.frame(begins(1, &lens), now).unwrap();
    for part in images
        .iter()
        .flat_map(|(bytes, _)| bytes.chunks(MAX_IMAGE_CHUNK))
    {
        uploads.frame(chunk(1, part), now).unwrap();
    }
    assert_eq!(
        uploads.frame(chunk(1, &[1]), now),
        Err("an image chunk past its upload's length")
    );
    assert_eq!(uploads.submit(1, CHAT, now), Ok(()));
    let taken = uploads.take(1).expect("held");
    let taken: Vec<_> = (taken.iter())
        .map(|image| image.capture().expect("a sized image"))
        .map(|(bytes, size)| (bytes.to_vec(), size))
        .collect();
    assert!(taken == images, "each image's own bytes and size, in order");
}

/// A list no turn could have is refused before anything is kept for it. Mutations: allow an empty
/// list or one image more; check only the first length.
#[test]
fn a_bad_list_of_images_keeps_nothing() {
    let now = Instant::now();
    let mut uploads = on();
    for lens in [
        &[][..],
        &[4; MAX_IMAGES + 1],
        &[4, 0],
        &[4, MAX_IMAGE_BYTES + 1],
    ] {
        assert_eq!(
            uploads.frame(begins(1, lens), now),
            Err("an image upload's length is out of bounds"),
            "{lens:?}"
        );
        assert_eq!(uploads.deadline(), None, "{lens:?} opened an upload");
    }
}

/// One image missing, cut short, or not the seal's refuses them all, and a chunk never runs from
/// one image into the next. Mutations: hold what arrived whole; check only the first image; fill
/// the next image with a chunk's rest.
#[test]
fn several_images_are_held_all_or_none() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg();
    let lens = [image.len(); 3];
    for (turn, last) in [(1, &[][..]), (2, &image[..image.len() - 1])] {
        uploads.frame(begins(turn, &lens), now).unwrap();
        for part in [&image[..], &image, last]
            .into_iter()
            .filter(|part| !part.is_empty())
        {
            uploads.frame(chunk(turn, part), now).unwrap();
        }
        assert_eq!(uploads.submit(turn, CHAT, now), Err(NoImage::Missing));
        assert_eq!(uploads.holds(), None);
    }

    let mut png = image.clone();
    png[1] = 0x50;
    uploads.frame(begins(3, &lens), now).unwrap();
    for part in [&image, &png, &image] {
        uploads.frame(chunk(3, part), now).unwrap();
    }
    assert_eq!(uploads.submit(3, CHAT, now), Err(NoImage::NotJpeg));
    assert_eq!(uploads.holds(), None);

    uploads.frame(begins(4, &lens), now).unwrap();
    uploads.frame(chunk(4, &image[1..]), now).unwrap();
    assert_eq!(
        uploads.frame(chunk(4, &image[..2]), now),
        Err("an image chunk past its upload's length")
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

/// Mutation: hold an image without checking its markers, its header, or its fit.
#[test]
fn a_submit_holds_only_its_own_whole_jpeg_within_its_models_fit() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg();
    let cut = image.len() - 1;
    uploads.frame(begin(2, image.len()), now).unwrap();
    uploads.frame(chunk(2, &image[..cut]), now).unwrap();
    assert_eq!(uploads.submit(2, CHAT, now), Err(NoImage::Missing));
    upload(&mut uploads, 3, &image, now);
    assert_eq!(uploads.submit(4, CHAT, now), Err(NoImage::Missing));
    assert_eq!(uploads.deadline(), None, "the other turn's upload closed");
    assert_eq!(uploads.submit(3, CHAT, now), Err(NoImage::Missing));

    let mut png = image.clone();
    png[1] = 0x50;
    let mut unended = image.clone();
    unended[cut] = 0;
    // SOI, filler, EOI: the markers alone, with no frame header to read a size from.
    let mut filler = vec![0x5A; 64];
    filler[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    filler[62..].copy_from_slice(&[0xFF, 0xD9]);
    for (turn, bad) in [(5, png), (6, unended), (7, filler)] {
        upload(&mut uploads, turn, &bad, now);
        assert_eq!(uploads.submit(turn, CHAT, now), Err(NoImage::NotJpeg));
        assert_eq!(uploads.holds(), None);
    }

    for (turn, (width, height), kind, fits) in [
        (10, (1568, 1568), CHAT, true),
        (11, (1569, 4), CHAT, false),
        (12, (4, 1569), CHAT, false),
        (13, (1280, 720), ConnectionKind::ClaudeCode, true),
        (14, (1281, 720), ConnectionKind::ClaudeCode, false),
        (15, (1280, 721), ConnectionKind::ClaudeCode, false),
    ] {
        upload(&mut uploads, turn, &sealed_jpeg(width, height), now);
        let held = uploads.submit(turn, kind, now);
        if fits {
            assert_eq!(held, Ok(()), "{width}x{height}");
            assert_eq!(
                taken(&mut uploads, turn).map(|(_, size)| size),
                Some([width, height])
            );
        } else {
            assert_eq!(held, Err(NoImage::Unfit), "{width}x{height}");
            assert_eq!(uploads.holds(), None);
        }
    }
}

/// A segment of `marker` holding `body`.
fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let declared = u16::try_from(body.len() + 2).expect("a short segment");
    let mut segment = vec![0xFF, marker];
    segment.extend_from_slice(&declared.to_be_bytes());
    segment.extend_from_slice(body);
    segment
}

/// `jpeg` with `inserted` at `at`, counted from its start, or from its end when negative.
fn inserted(jpeg: &[u8], at: isize, inserted: &[u8]) -> Vec<u8> {
    let at = usize::try_from(at).unwrap_or_else(|_| jpeg.len() - at.unsigned_abs());
    [&jpeg[..at], inserted, &jpeg[at..]].concat()
}

/// Only the seal's own single-scan shape is held, starting with its one plain JFIF header: source
/// metadata (Exif or XMP in APP1, ICC in APP2, IPTC in APP13) is refused before the JFIF header,
/// after it and after the scan, as are any other application segment, a comment, a second or
/// different JFIF header, a restart interval or marker, a second scan, a progressive frame, a
/// marker inside the scan and a segment running past the end. Mutations: allow any segment
/// before the scan; stop checking at the scan; allow comments; accept any start.
#[test]
fn a_submit_holds_only_the_seals_own_shape() {
    // After the start marker and the seal's own JFIF header.
    const TABLES: isize = 20;
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg();
    let exif = b"Exif\0\0location";
    let sos = image
        .windows(2)
        .position(|pair| pair == [0xFF, 0xDA])
        .expect("a scan");
    let scan = image[sos..image.len() - 2].to_vec();
    let mut progressive = image.clone();
    let sof = image
        .windows(2)
        .position(|pair| pair == [0xFF, 0xC0])
        .expect("a frame");
    progressive[sof + 1] = 0xC2;
    let tables = TABLES.unsigned_abs();
    let mut overrun = inserted(&image, TABLES, &segment(0xC4, b"c"));
    overrun[tables + 2..tables + 4].copy_from_slice(&u16::MAX.to_be_bytes());
    let mut inches = image.clone();
    inches[13] = 1;
    let mut thumbnail = image.clone();
    thumbnail[4..6].copy_from_slice(&19_u16.to_be_bytes());
    thumbnail[18..20].copy_from_slice(&[1, 1]);
    let thumbnail = inserted(&thumbnail, TABLES, &[1, 2, 3]);
    let cases = [
        (image.clone(), true),
        (
            inserted(&image, TABLES, &segment(0xFE, b"a comment")),
            false,
        ),
        (inserted(&image, TABLES, &image[2..tables]), false),
        (inches, false),
        (thumbnail, false),
        (inserted(&image, 2, &segment(0xE1, exif)), false),
        (inserted(&image, TABLES, &segment(0xE1, exif)), false),
        (inserted(&image, TABLES, &segment(0xE2, exif)), false),
        (inserted(&image, TABLES, &segment(0xED, exif)), false),
        (inserted(&image, TABLES, &segment(0xE3, exif)), false),
        (inserted(&image, TABLES, &segment(0xDD, &[0, 4])), false),
        (inserted(&image, -2, &[0xFF, 0xD0]), false),
        (inserted(&image, -2, &segment(0xE1, exif)), false),
        (inserted(&image, -2, &segment(0xE2, exif)), false),
        (inserted(&image, -2, &segment(0xED, exif)), false),
        (inserted(&image, -2, &scan), false),
        (inserted(&image, -2, &[0xFF, 0xD9]), false),
        (progressive, false),
        (overrun, false),
    ];
    for (turn, (bytes, sealed)) in (1..).zip(cases) {
        upload(&mut uploads, turn, &bytes, now);
        let held = uploads.submit(turn, CHAT, now);
        if sealed {
            assert_eq!(held, Ok(()), "case {turn}");
            assert_eq!(
                taken(&mut uploads, turn).map(|(_, size)| size),
                Some([16, 8])
            );
        } else {
            assert_eq!(held, Err(NoImage::NotJpeg), "case {turn}");
            assert_eq!(uploads.holds(), None);
        }
    }
}

/// A plain submit closes an upload still arriving. Mutation: only an attached submit closes it.
#[test]
fn a_plain_submit_closes_the_arriving_upload() {
    let now = Instant::now();
    let mut uploads = on();
    uploads.frame(begin(1, 10), now).unwrap();
    uploads.close(1, now);
    assert_eq!(uploads.deadline(), None);
}

/// Only the turn the image is held for takes it, and the bytes move: the slot is empty after.
#[test]
fn only_its_own_turn_takes_or_releases_a_held_image() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg();
    upload(&mut uploads, 1, &image, now);
    uploads.submit(1, CHAT, now).unwrap();
    assert_eq!(taken(&mut uploads, 2), None);
    uploads.release(2);
    assert_eq!(uploads.holds(), Some(1));
    assert_eq!(taken(&mut uploads, 1), Some((image, [16, 8])));
    assert_eq!(uploads.holds(), None);
    assert_eq!(taken(&mut uploads, 1), None);
}

#[test]
fn an_upload_lasts_until_its_deadline_and_a_late_chunk_is_dropped() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg();
    uploads.frame(begin(1, image.len()), now).unwrap();
    assert_eq!(uploads.deadline(), Some(now + IMAGE_UPLOAD_TIME));
    let last = now + IMAGE_UPLOAD_TIME - Duration::from_millis(1);
    uploads.frame(chunk(1, &image), last).unwrap();
    assert_eq!(uploads.submit(1, CHAT, last), Ok(()));
    uploads.release(1);

    uploads.frame(begin(2, image.len()), now).unwrap();
    uploads.frame(chunk(2, &image[..5]), now).unwrap();
    uploads.expire(now + IMAGE_UPLOAD_TIME);
    assert_eq!(uploads.deadline(), None);
    let late = now + IMAGE_UPLOAD_TIME;
    uploads.frame(chunk(2, &image[5..]), late).unwrap();
    assert_eq!(uploads.submit(2, CHAT, late), Err(NoImage::Missing));

    // Whole but submitted at its deadline, with no timer having fired.
    upload(&mut uploads, 3, &image, now);
    assert_eq!(uploads.submit(3, CHAT, late), Err(NoImage::Missing));
}

/// Mutation: a stop keeps a held image, or stops the turn after its own.
#[test]
fn a_stop_drops_its_turns_images_at_once_and_for_good() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg();
    upload(&mut uploads, 1, &image, now);
    uploads.submit(1, CHAT, now).unwrap();
    uploads.stop(0);
    assert_eq!(uploads.holds(), Some(1), "an earlier turn's stop");
    uploads.stop(1);
    assert_eq!(
        uploads.holds(),
        None,
        "the held image is dropped at the stop"
    );

    uploads.frame(begin(3, image.len()), now).unwrap();
    uploads.stop(3);
    assert_eq!(uploads.deadline(), None);
    uploads.frame(chunk(3, &image), now).unwrap();
    assert_eq!(uploads.submit(3, CHAT, now), Err(NoImage::Stopped));
    upload(&mut uploads, 2, &image, now);
    assert_eq!(
        uploads.deadline(),
        None,
        "a stopped turn's upload never opens"
    );
    assert_eq!(uploads.submit(2, CHAT, now), Err(NoImage::Stopped));

    uploads.frame(begin(4, image.len()), now).unwrap();
    uploads.frame(ImageFrame::Abort { turn: 3 }, now).unwrap();
    assert!(uploads.deadline().is_some(), "another turn's abort");
    uploads.frame(ImageFrame::Abort { turn: 4 }, now).unwrap();
    uploads.frame(chunk(4, &image), now).unwrap();
    assert_eq!(uploads.submit(4, CHAT, now), Err(NoImage::Missing));
    upload(&mut uploads, 5, &image, now);
    assert_eq!(uploads.submit(5, CHAT, now), Ok(()));
}

/// An upload that begins while another image waits for its run is busy through its submit, even
/// once the first is taken, and its late refusal frees no one else's image. Mutations: refuse a
/// busy Begin's turn by `Missing`; release any held image on a refusal.
#[test]
fn an_upload_begun_while_an_image_waits_is_busy_through_its_submit() {
    let now = Instant::now();
    let mut uploads = on();
    let image = jpeg();
    upload(&mut uploads, 1, &image, now);
    uploads.submit(1, CHAT, now).unwrap();
    upload(&mut uploads, 2, &image, now);
    assert_eq!(uploads.deadline(), None, "a busy upload holds nothing");
    assert_eq!(
        uploads.frame(begin(3, 4), now),
        Err("an image upload began over another")
    );
    assert!(uploads.take(1).is_some());
    assert_eq!(uploads.submit(2, CHAT, now), Err(NoImage::Busy));
    upload(&mut uploads, 3, &image, now);
    assert_eq!(uploads.submit(3, CHAT, now), Ok(()));
    uploads.release(2);
    assert_eq!(uploads.holds(), Some(3));

    // An abort ends a busy upload too.
    upload(&mut uploads, 4, &image, now);
    uploads.frame(ImageFrame::Abort { turn: 4 }, now).unwrap();
    uploads.release(3);
    upload(&mut uploads, 5, &image, now);
    assert_eq!(uploads.submit(5, CHAT, now), Ok(()));
}

/// Mutation: `ATTACH_IMAGES` is off.
#[test]
fn a_shipped_brain_holds_an_attached_image() {
    let now = Instant::now();
    let mut uploads = Uploads::default();
    upload(&mut uploads, 1, &jpeg(), now);
    assert_eq!(uploads.submit(1, CHAT, now), Ok(()));
}

#[test]
fn while_dormant_nothing_is_held_and_every_turn_is_refused() {
    let now = Instant::now();
    let mut uploads = Uploads {
        on: Some(false),
        ..Uploads::default()
    };
    for frame in [
        begin(1, MAX_IMAGE_BYTES + 1),
        begin(1, 10),
        begin(2, 10),
        chunk(1, &vec![0; MAX_IMAGE_CHUNK + 1]),
    ] {
        assert_eq!(uploads.frame(frame, now), Ok(()));
    }
    assert_eq!(uploads.deadline(), None);
    assert_eq!(uploads.submit(1, CHAT, now), Err(NoImage::Dormant));
}

#[test]
fn the_slot_prints_no_image_bytes() {
    let now = Instant::now();
    let marker = b"synthetic-image-sentinel";
    let mut open = on();
    open.frame(begin(1, 64), now).unwrap();
    open.frame(chunk(1, marker), now).unwrap();
    let image = padded_jpeg(&jpeg(), 2048);
    let mut held = on();
    upload(&mut held, 1, &image, now);
    held.submit(1, CHAT, now).unwrap();
    let bytes = format!("{:?}", marker.as_slice()).replace(' ', "");
    let byte_list = bytes.trim_matches(['[', ']']);
    for (uploads, arrived) in [(&open, "arrived:24"), (&held, "arrived:2048")] {
        for mut shown in [format!("{uploads:?}"), format!("{uploads:#?}")] {
            assert!(!shown.contains("synthetic-image-sentinel"));
            shown.retain(|c| !c.is_ascii_whitespace());
            assert!(!shown.contains(byte_list));
            assert!(!shown.contains("99,99,99,99"), "padding bytes: {shown}");
            assert!(shown.contains(arrived), "{shown}");
        }
    }
}
