use super::{Fonts, draw, fitted};
use crate::{Fit, MAX_PIXELS, Picture, Refusal};

fn svg(size: [u32; 2], body: &str) -> String {
    let [width, height] = size;
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{body}</svg>"#
    )
}

fn drawn(source: &str, sides: [u32; 2], scale: f32) -> Result<Picture, Refusal> {
    draw(source, Fit::new(sides, scale).unwrap(), &Fonts::none())
}

#[test]
fn a_drawing_comes_back_as_straight_pixels_on_nothing() {
    let half = svg(
        [4, 2],
        r##"<rect width="2" height="2" fill="#ff8000" opacity="0.5"/>"##,
    );
    let picture = drawn(&half, [4, 2], 1.0).unwrap();
    assert_eq!(picture.size(), [4, 2]);
    let row = [[255, 128, 0, 128], [255, 128, 0, 128], [0; 4], [0; 4]].concat();
    let near = |(got, want): (&u8, &u8)| got.abs_diff(*want) <= 1;
    assert!(
        picture.rgba().iter().zip(&row.repeat(2)).all(near),
        "{:?}",
        picture.rgba()
    );
}

#[test]
fn a_drawing_takes_its_scale_until_a_side_or_the_pixels_run_out() {
    for (natural, sides, scale, size) in [
        ([400.0, 200.0], [1000, 1000], 2.0, [800, 400]),
        ([400.0, 200.0], [600, 1000], 2.0, [600, 300]),
        ([400.0, 200.0], [1000, 100], 2.0, [200, 100]),
        ([4096.0, 1.0], [512, 512], 1.0, [512, 1]),
        ([2000.0, 2000.0], [2048, 2048], 4.0, [1414, 1414]),
    ] {
        let fit = Fit::new(sides, scale).unwrap();
        assert_eq!(fitted(natural, fit), size, "{natural:?} in {fit:?}");
    }
    for width in 1..=4096_u16 {
        let fit = Fit::new([2048, 2048], 8.0).unwrap();
        let size = fitted([f32::from(width), 1517.0], fit);
        assert!(
            fit.admits(size),
            "{width} wide gave {size:?}, over {MAX_PIXELS}"
        );
    }
}

#[test]
fn what_the_renderer_warns_it_left_out_is_refused() {
    let line = |dashes: &str| {
        svg(
            [100, 10],
            &format!(r#"<path d="M0 5H100" stroke="black" stroke-dasharray="{dashes}"/>"#),
        )
    };
    assert_eq!(
        drawn(&line("4 2"), [100, 10], 1.0).unwrap().size(),
        [100, 10]
    );
    for (name, source) in [
        ("dashes too fine to draw", line("0.00001 0.00001")),
        (
            "text no face can set",
            svg(
                [9, 9],
                r#"<rect width="1" height="1"/><text y="9">a</text>"#,
            ),
        ),
        ("nothing at all", svg([9, 9], "")),
        (
            "only what is off the drawing",
            svg([9, 9], r#"<rect x="50" width="1" height="1"/>"#),
        ),
    ] {
        assert_eq!(
            drawn(&source, [100, 100], 1.0),
            Err(Refusal::Incomplete),
            "{name}"
        );
    }
    assert_eq!(drawn("<svg", [9, 9], 1.0), Err(Refusal::Invalid));
}

#[test]
fn one_drawings_warnings_dont_refuse_the_next() {
    let good = svg([9, 9], r#"<rect width="9" height="9"/>"#);
    let warned = svg(
        [9, 9],
        r#"<rect width="9" height="9"/><rect width="-1" height="9"/>"#,
    );
    assert_eq!(drawn(&warned, [9, 9], 1.0), Err(Refusal::Incomplete));
    assert_eq!(drawn(&good, [9, 9], 1.0).unwrap().size(), [9, 9]);
}

/// The renderer can draw an SVG inside an SVG with no image feature on, so this is one it could.
#[test]
fn an_image_it_names_is_never_opened() {
    let inner = svg([9, 9], r#"<rect width="9" height="9"/>"#);
    let path = std::env::temp_dir().join(format!("svg-draw-{}.svg", std::process::id()));
    std::fs::write(&path, &inner).unwrap();
    let data = format!(
        "data:image/svg+xml,{}",
        inner.replace('<', "%3C").replace('"', "'")
    );
    let naming = |href: &str| {
        let image = format!(r#"<image href="{href}" width="9" height="9"/>"#);
        drawn(
            &svg([9, 9], &format!(r#"<rect width="1" height="1"/>{image}"#)),
            [9, 9],
            1.0,
        )
    };
    let pictures = [path.to_str().unwrap(), &data].map(naming);
    std::fs::remove_file(&path).unwrap();
    let alone = drawn(&svg([9, 9], r#"<rect width="1" height="1"/>"#), [9, 9], 1.0);
    assert!(alone.is_ok());
    assert_eq!(pictures, [alone.clone(), alone]);
}

#[test]
fn faces_without_the_text_family_are_none() {
    assert!(Fonts::new([b"not a font".to_vec()], "Segoe UI", "Consolas").is_none());
}
