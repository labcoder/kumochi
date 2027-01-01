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

fn blank(display: [u32; 2], stride: usize) -> Detail {
    let (size, actual) = Detail::sampling(display).unwrap();
    assert_eq!(actual, stride);
    let len = usize::try_from((size[0] * size[1]).div_ceil(4)).unwrap();
    Detail {
        size,
        pixels: ExcludedBytes::zeroed(len).unwrap(),
    }
}

#[test]
fn an_edge_word_maps_inside_the_picture_at_every_sampling_stride() {
    let portrait = blank([2160, 3840], 1)
        .crop([405, 720], [200., 355., 5., 10.])
        .unwrap();
    assert_eq!(portrait.image.dimensions(), (1920, 300));
    let pixels = |n| f32::from(u16::try_from(n).unwrap());
    for (display, picture, stride) in [
        ([3024, 1964], [1108, 720], 1),
        ([5120, 2880], [1280, 720], 2),
        ([8192, 8192], [720, 720], 3),
    ] {
        let detail = blank(display, stride);
        let [w, h] = picture.map(pixels);
        let [cols, rows] = detail.size.map(pixels);
        let expected = [20. * w / cols, 10. * h / rows];
        for right in [false, true] {
            for bottom in [false, true] {
                let guess = [
                    if right { w - 15. } else { 0. },
                    if bottom { h - 9. } else { 0. },
                    15.,
                    9.,
                ];
                let crop = detail.crop(picture, guess).unwrap();
                let mut hit = word("edge", 0.);
                hit.bounds = [
                    if right {
                        pixels(crop.image.width()) - 20.
                    } else {
                        0.
                    },
                    if bottom {
                        pixels(crop.image.height()) - 10.
                    } else {
                        0.
                    },
                    20.,
                    10.,
                ];
                let [x, y, width, height] =
                    crop.find(&[vec![hit]], "edge").unwrap().map(Finite::get);
                assert!(x >= 0. && y >= 0. && x + width <= w && y + height <= h);
                assert!(
                    (width - expected[0]).abs() < 0.001 && (height - expected[1]).abs() < 0.001
                );
                assert!((x - if right { w - width } else { 0. }).abs() < 0.001);
                assert!((y - if bottom { h - height } else { 0. }).abs() < 0.001);
            }
        }
    }
}

#[test]
fn unread_text_is_not_a_reason_to_jump_to_another_word() {
    let size = [800, 300];
    let crop = blank(size, 1).crop(size, [395., 145., 10., 10.]).unwrap();
    let at = |text, x, y| Word {
        bounds: [x, y, 10., 10.],
        ..word(text, x)
    };
    let hit = |x, y| vec![at("Delete", x, y)];
    assert!(crop.find(&[hit(187., 40.)], "Delete").is_none());
    assert!(crop.find(&[hit(220., 25.)], "Delete").is_none());
    assert!(crop.find(&[hit(199., 25.)], "Delete").is_some());
    assert!(crop.find(&[hit(201., 25.)], "Delete").is_none());
    let label = || vec![at("label", 187., 25.)];
    assert!(crop.find(&[label(), hit(300., 25.)], "Delete").is_some());
    for (x, y) in [(0., 25.), (374., 25.), (187., 0.), (187., 50.)] {
        assert!(crop.find(&[label(), hit(x, y)], "Delete").is_none());
    }
}

#[test]
fn only_a_unique_whole_phrase_on_one_line_moves_a_mark() {
    let lines = vec![
        vec![word("código", 2.0), word("4172.", 12.0)],
        vec![word("4172", 8.0), word("14172", 18.0)],
    ];
    assert_eq!(unique(&lines, "código 4172"), Some([2.0, 4.0, 18.0, 13.0]));
    for absent in ["4172", "172", "4172. 4172", "CODIGO", "missing", " "] {
        assert!(unique(&lines, absent).is_none());
    }
    assert!(!format!("{lines:?}").contains("código"));
}

#[test]
fn a_near_match_is_doubt_even_beside_an_exact_one() {
    for line in [
        vec![word("12", 0.), word("12,000", 16.)],
        vec![word("312", 0.), word("12", 16.)],
    ] {
        assert!(unique(&[line], "12").is_none());
    }
    for (near, named) in [
        ("$12", "12"),
        ("(12)", "12"),
        ("12,000", "12"),
        ("$12.50", "12"),
        ("312", "12"),
        ("50%", "50"),
        ("EXPORT", "Export"),
        ("¡Listo!", "Listo"),
        ("Sign-in", "Sign in"),
    ] {
        let exact = named
            .split_whitespace()
            .map(|part| word(part, 22.))
            .collect();
        assert!(
            unique(&[vec![word(near, 2.)], exact], named).is_none(),
            "{near}"
        );
    }
    for (seen, named) in [
        ("$12", "12"),
        ("EXPORT", "Export"),
        ("¡Listo!", "Listo"),
        ("CÓDIGO", "código"),
    ] {
        assert_eq!(
            unique(&[vec![word(seen, 2.)]], named),
            Some([2., 4., 8., 13.])
        );
    }
    for (seen, named) in [
        ("$12.50", "12"),
        ("12,000", "12"),
        ("código", "codigo"),
        ("14172", "4172"),
    ] {
        assert!(unique(&[vec![word(seen, 2.)]], named).is_none());
    }
}
