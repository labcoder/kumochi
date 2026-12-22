use image::codecs::gif::GifEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, Frame, ImageEncoder, ImageFormat, Rgb, RgbImage, RgbaImage};

use super::{Refusal, Sealed, encode_bounded, seal, seal_for_claude_code};

fn png(pixels: &[u8], width: u32, height: u32, color: ExtendedColorType) -> Vec<u8> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(pixels, width, height, color)
        .unwrap();
    bytes
}

fn jpeg(image: &RgbImage, quality: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(image)
        .unwrap();
    bytes
}

fn webp(value: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    WebPEncoder::new_lossless(&mut bytes)
        .write_image(&[value; 3], 1, 1, ExtendedColorType::Rgb8)
        .unwrap();
    bytes
}

fn decoded(sealed: &Sealed) -> RgbImage {
    image::load_from_memory_with_format(sealed.jpeg(), ImageFormat::Jpeg)
        .unwrap()
        .into_rgb8()
}

#[test]
fn admits_exactly_25_mib_and_checks_length_before_format() {
    let mut bytes = jpeg(&RgbImage::new(1, 1), 85);
    bytes.resize(25 * 1024 * 1024, 0);
    assert_eq!(seal(&bytes).unwrap().size(), [1, 1]);
    bytes.push(0);
    assert_eq!(seal(&bytes).unwrap_err(), Refusal::InputTooLarge);
    bytes[0] = 0;
    assert_eq!(seal(&bytes).unwrap_err(), Refusal::InputTooLarge);
}

#[test]
fn rejects_oversized_headers_before_decoding_pixels() {
    for (width, height, ihdr_crc) in [
        (8193_u32, 1_u32, [0xbc, 0xe2, 0x14, 0x82]),
        (3727, 4293, [0x7d, 0x63, 0x49, 0x8d]),
    ] {
        let mut bytes = png(&[0], 1, 1, ExtendedColorType::L8);
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        bytes[29..33].copy_from_slice(&ihdr_crc);
        assert_eq!(
            seal(&bytes).unwrap_err(),
            Refusal::Dimensions,
            "{width}×{height}"
        );
    }
}

#[test]
fn admits_exact_side_and_pixel_limits_and_does_not_upscale() {
    let thin = png(&[0; 8192], 8192, 1, ExtendedColorType::L8);
    assert_eq!(seal(&thin).unwrap().size(), [1568, 1]);

    let square = png(&vec![0; 16_000_000], 4000, 4000, ExtendedColorType::L8);
    let sealed = seal(&square).unwrap();
    assert_eq!(sealed.size(), [1568, 1568]);
    assert_eq!(decoded(&sealed).dimensions(), (1568, 1568));
}

#[test]
fn refuses_empty_unknown_and_truncated_input() {
    assert_eq!(seal(&[]).unwrap_err(), Refusal::UnsupportedFormat);
    assert_eq!(
        seal(b"P6\n1 1\n255\n\0\0\0").unwrap_err(),
        Refusal::UnsupportedFormat
    );
    let png = png(&[0], 1, 1, ExtendedColorType::L8);
    assert_eq!(seal(&png[..40]).unwrap_err(), Refusal::Decode);
    let mut webp = webp(0);
    webp.pop();
    assert_eq!(seal(&webp).unwrap_err(), Refusal::Decode);
}

#[test]
fn checks_webp_coded_dimensions_not_just_the_canvas() {
    let bytes = b"RIFF\x28\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0VP8 \x0a\0\0\0\
                  \0\0\0\x9d\x01\x2a\x01\x20\x01\0";
    assert_eq!(seal(bytes).unwrap_err(), Refusal::Dimensions);
}

#[test]
fn seals_webp_and_flattens_png_alpha() {
    assert_eq!(decoded(&seal(&webp(255)).unwrap()).into_raw(), [255; 3]);

    let png = png(&[0, 0, 0, 0, 0, 0, 0, 128], 2, 1, ExtendedColorType::Rgba8);
    let image = decoded(&seal(&png).unwrap());
    assert_eq!(image.dimensions(), (2, 1));
    assert_eq!(image.get_pixel(0, 0), &Rgb([255, 255, 255]));
    assert!((124..=130).contains(&image.get_pixel(1, 0).0[0]));
}

#[test]
fn seals_only_the_first_gif_frame() {
    let mut bytes = Vec::new();
    let frame = |value| {
        Frame::new(RgbaImage::from_pixel(
            1,
            1,
            image::Rgba([value, value, value, 255]),
        ))
    };
    GifEncoder::new(&mut bytes)
        .encode_frames([frame(0), frame(255)])
        .unwrap();
    assert_eq!(decoded(&seal(&bytes).unwrap()).into_raw(), [0, 0, 0]);
}

#[test]
fn seals_only_the_first_webp_frame() {
    let mut bytes =
        b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\0\0\0\0\0\0ANIM\x06\0\0\0\0\0\0\0\0\0".to_vec();
    for value in [0, 255] {
        let still = webp(value);
        let chunk = &still[12..];
        bytes.extend_from_slice(b"ANMF");
        bytes.extend_from_slice(&u32::try_from(16 + chunk.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(&[0; 16]);
        bytes.extend_from_slice(chunk);
    }
    let len = u32::try_from(bytes.len() - 8).unwrap().to_le_bytes();
    bytes[4..8].copy_from_slice(&len);
    assert_eq!(decoded(&seal(&bytes).unwrap()).into_raw(), [0; 3]);
}

#[test]
fn applies_orientation_and_drops_exif_and_icc() {
    let pixels = RgbImage::from_fn(16, 8, |x, _| Rgb([if x < 8 { 0 } else { 255 }; 3]));
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 85);
    encoder
        .set_exif_metadata(b"II\x2a\0\x08\0\0\0\x02\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\x25\x88\x04\0\x01\0\0\0\x26\0\0\0\0\0\0\0".to_vec())
        .unwrap();
    encoder
        .set_icc_profile(b"private synthetic profile".to_vec())
        .unwrap();
    encoder.encode_image(&pixels).unwrap();
    assert!(bytes.windows(6).any(|part| part == b"Exif\0\0"));
    assert!(bytes.windows(11).any(|part| part == b"ICC_PROFILE"));

    let sealed = seal(&bytes).unwrap();
    let image = decoded(&sealed);
    assert_eq!(sealed.size(), [8, 16]);
    assert_eq!(image.dimensions(), (8, 16));
    assert_eq!(image.get_pixel(4, 3), &Rgb([0; 3]));
    assert_eq!(image.get_pixel(4, 12), &Rgb([255; 3]));
    assert!(!sealed.jpeg().windows(6).any(|part| part == b"Exif\0\0"));
    assert!(!sealed.jpeg().windows(11).any(|part| part == b"ICC_PROFILE"));
}

#[test]
fn fits_the_claude_code_seed_rectangle() {
    let png = png(&[0; 1024], 1, 1024, ExtendedColorType::L8);
    assert_eq!(seal(&png).unwrap().size(), [1, 1024]);
    assert_eq!(seal_for_claude_code(&png).unwrap().size(), [1, 720]);
}

#[test]
fn claude_seed_bounds_apply_after_orientation() {
    let pixels = RgbImage::from_fn(1200, 600, |x, y| {
        let channel = |value: u32| u8::try_from(value % 256).expect("a wrapped byte");
        Rgb([channel(x), channel(y), channel(x + y)])
    });
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 85);
    encoder
        .set_exif_metadata(b"II\x2a\0\x08\0\0\0\x02\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\x25\x88\x04\0\x01\0\0\0\x26\0\0\0\0\0\0\0".to_vec())
        .unwrap();
    encoder
        .set_icc_profile(b"private synthetic profile".to_vec())
        .unwrap();
    encoder.encode_image(&pixels).unwrap();
    assert!(bytes.windows(6).any(|part| part == b"Exif\0\0"));
    assert!(bytes.windows(11).any(|part| part == b"ICC_PROFILE"));

    let ordinary = seal(&bytes).unwrap();
    assert_eq!(ordinary.size(), [600, 1200]);
    assert_eq!(decoded(&ordinary).dimensions(), (600, 1200));

    let claude = seal_for_claude_code(&bytes).unwrap();
    assert_eq!(claude.size(), [360, 720]);
    assert_eq!(decoded(&claude).dimensions(), (360, 720));

    for sealed in [&ordinary, &claude] {
        assert!(sealed.jpeg().len() <= 2 * 1024 * 1024);
        assert!(!sealed.jpeg().windows(6).any(|part| part == b"Exif\0\0"));
        assert!(!sealed.jpeg().windows(11).any(|part| part == b"ICC_PROFILE"));
    }
}

#[test]
fn retries_an_over_limit_jpeg_at_lower_quality() {
    let mut state = 1_u32;
    let pixels = RgbImage::from_fn(1250, 1250, |_, _| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [r, g, b, _] = state.to_le_bytes();
        Rgb([r, g, b])
    });
    let at_quality_85 = jpeg(&pixels, 85);
    assert!(at_quality_85.len() > 2 * 1024 * 1024);
    let sealed = encode_bounded(&pixels, 2 * 1024 * 1024).unwrap();
    assert!(sealed.jpeg().len() <= 2 * 1024 * 1024);
    assert_eq!(decoded(&sealed).dimensions(), (1250, 1250));
}

#[test]
fn jpeg_budget_includes_the_last_byte() {
    let pixels = RgbImage::from_pixel(1, 1, Rgb([128; 3]));
    let full = jpeg(&pixels, 85);
    assert_eq!(encode_bounded(&pixels, full.len()).unwrap().jpeg(), full);
    assert_eq!(
        encode_bounded(&pixels, full.len() - 1).unwrap_err(),
        Refusal::OutputTooLarge
    );
}

#[test]
fn sealed_debug_prints_dimensions_and_length_not_user_bytes() {
    let sealed: Sealed = Sealed {
        jpeg: b"PRIVATE-IMAGE".to_vec().into(),
        size: [16, 9],
    };
    assert_eq!(format!("{sealed:?}"), "Sealed { bytes: 13, size: [16, 9] }");
}

#[test]
fn refusals_keep_their_exact_messages() {
    for (refusal, message) in [
        (
            Refusal::InputTooLarge,
            "attachment input exceeds the byte limit",
        ),
        (
            Refusal::UnsupportedFormat,
            "attachment format is unsupported",
        ),
        (
            Refusal::Dimensions,
            "attachment dimensions are outside the limits",
        ),
        (Refusal::Decode, "attachment could not be decoded"),
        (Refusal::Encode, "attachment could not be encoded"),
        (
            Refusal::OutputTooLarge,
            "attachment JPEG exceeds the byte limit",
        ),
    ] {
        assert_eq!(refusal.to_string(), message);
    }
}

const KEYFRAME: [u8; 22] = [
    0x30, 0x01, 0x00, 0x9d, 0x01, 0x2a, 0x01, 0x00, 0x01, 0x00, 0x0e, 0xc0, 0xfe, 0x25, 0xa4, 0x00,
    0x03, 0x70, 0, 0, 0, 0,
];

fn riff(body: &[u8]) -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&u32::try_from(body.len() + 4).unwrap().to_le_bytes());
    bytes.extend_from_slice(b"WEBP");
    bytes.extend_from_slice(body);
    bytes
}

fn riff_chunk(kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut bytes = kind.to_vec();
    bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes.resize(bytes.len() + payload.len() % 2, 0);
    bytes
}

fn keyframe(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = KEYFRAME.to_vec();
    bytes[6..8].copy_from_slice(&width.to_le_bytes());
    bytes[8..10].copy_from_slice(&height.to_le_bytes());
    bytes
}

fn animated(frame_payload: &[u8]) -> Vec<u8> {
    let mut body = b"VP8X\x0a\0\0\0\x02\0\0\0\0\0\0\0\0\0ANIM\x06\0\0\0\0\0\0\0\0\0".to_vec();
    body.extend_from_slice(&riff_chunk(*b"ANMF", frame_payload));
    riff(&body)
}

fn frame_of_one_pixel(chunks: &[u8]) -> Vec<u8> {
    [&[0; 16][..], chunks].concat()
}

#[test]
fn a_keyframe_fixture_decodes_at_its_declared_size() {
    for (width, height) in [(1, 1), (2, 2)] {
        let bytes = riff(&riff_chunk(*b"VP8 ", &keyframe(width, height)));
        assert_eq!(
            seal(&bytes).unwrap().size(),
            [u32::from(width), u32::from(height)]
        );
    }
}

#[test]
fn refuses_an_animation_frame_coded_beyond_the_side_limit() {
    let frame = frame_of_one_pixel(&riff_chunk(*b"VP8 ", &keyframe(8193, 1)));
    assert_eq!(seal(&animated(&frame)).unwrap_err(), Refusal::Dimensions);
}

#[test]
fn refuses_an_animation_frame_coded_at_another_size_than_its_header() {
    let chunks = [
        riff_chunk(*b"ALPH", &[0, 255]),
        riff_chunk(*b"VP8 ", &keyframe(2, 2)),
    ]
    .concat();
    assert_eq!(
        seal(&animated(&frame_of_one_pixel(&chunks))).unwrap_err(),
        Refusal::Decode
    );
}

#[test]
fn refuses_a_webp_chunk_that_runs_past_the_end() {
    let mut chunk = riff_chunk(*b"JUNK", &[0; 4]);
    chunk[4..8].copy_from_slice(&6_u32.to_le_bytes());
    assert_eq!(seal(&riff(&chunk)).unwrap_err(), Refusal::Decode);
}

#[test]
fn walks_past_the_pad_byte_of_an_odd_webp_chunk() {
    let wide = riff_chunk(*b"VP8 ", &keyframe(8193, 1));
    let bytes = riff(&[riff_chunk(*b"JUNK", &[0; 3]), wide].concat());
    assert_eq!(seal(&bytes).unwrap_err(), Refusal::Dimensions);

    let mut unpadded = riff_chunk(*b"JUNK", &[0; 3]);
    unpadded.pop();
    assert_eq!(seal(&riff(&unpadded)).unwrap_err(), Refusal::Decode);
}

#[test]
fn refuses_an_animation_frame_shorter_than_its_header() {
    assert_eq!(seal(&animated(&[0; 15])).unwrap_err(), Refusal::Decode);
}
