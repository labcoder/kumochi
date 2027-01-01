use super::*;
use crate::context::Jpeg;
use crate::screen::{
    context::ScreenContext,
    encode::overview,
    frame::RawFrame,
    mask::MaskSet,
    sanitize::sanitize,
    wire::{CaptureId, FrameMeta},
};

pub(crate) fn synthetic(bytes: &[u8], left: usize) -> Jpeg {
    let picture = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .unwrap()
        .into_luma8();
    let mut frame = RawFrame::default();
    let width = 3456;
    let height = 2234;
    let pixels = frame.begin(width, height).unwrap();
    pixels.fill(31);
    for (row, line) in picture.rows().enumerate() {
        let at = (350 + row) * 3456 + left;
        for (offset, pixel) in line.enumerate() {
            pixels[(at + offset) * 4..][..4].copy_from_slice(&[pixel[0], pixel[0], pixel[0], 255]);
        }
    }
    seal(&mut frame, [width, height])
}

fn seal(frame: &mut RawFrame, size: [u32; 2]) -> Jpeg {
    let capture = CaptureId(1);
    frame
        .commit(FrameMeta {
            capture,
            display: kumochi_protocol::geometry::PhysicalRect {
                origin: [0, 0],
                size,
            },
            dpi: 192,
            acquired_after_ms: 0,
        })
        .unwrap();
    let clean = sanitize(frame, &MaskSet::new(capture)).unwrap();
    let encoded = overview(&clean).unwrap();
    let context = ScreenContext::new(encoded).with_detail(&clean);
    let wire = postcard::to_allocvec(&context).unwrap();
    let received: ScreenContext = postcard::from_bytes(&wire).unwrap();
    let image = received.into_jpeg();
    assert_eq!(image.capture().unwrap().0, context.jpeg());
    image
}

#[test]
fn a_mark_borrows_the_private_detail_only_while_the_picture_is_live() {
    let mut frame = RawFrame::default();
    let pixels = frame.begin(5, 1).unwrap();
    for (pixel, gray) in pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip([0, 85, 170, 255, 85])
    {
        pixel.fill(gray);
    }
    let picture = seal(&mut frame, [5, 1]);
    let queued = picture.mark_image();
    let (detail, size) = picture.detail().unwrap();
    let crop = detail.crop(size, [4., 0., 1., 1.]).unwrap();
    assert_eq!(**crop.image.as_raw(), [0, 85, 170, 255, 85]);
    assert!(detail.crop(size, [4., 0., 2., 1.]).is_none());
    assert!(!format!("{detail:?}").contains("228"));
    let sent = Jpeg::sealed(
        Zeroizing::new(picture.capture().unwrap().0.to_vec()),
        size,
        None,
    );
    assert_eq!(picture.data_url(), sent.data_url());
    drop(picture);
    assert!(queued.upgrade().is_none());
}

fn word(text: &str, left: f32) -> Word {
    Word {
        text: Zeroizing::new(text.into()),
        bounds: [left, 4.0, 6.0, 9.0],
    }
}

#[test]
fn only_a_unique_whole_phrase_on_one_line_moves_a_mark() {
    let lines = vec![
        vec![word("código", 2.0), word("4172.", 12.0)],
        vec![word("4172", 8.0), word("14172", 18.0)],
    ];
    assert_eq!(unique(&lines, "código 4172"), Some([2.0, 4.0, 18.0, 13.0]));
    for absent in ["4172", "172", "4172. 4172", "CÓDIGO", "missing", " "] {
        assert!(unique(&lines, absent).is_none());
    }
    assert!(!format!("{lines:?}").contains("código"));
}
