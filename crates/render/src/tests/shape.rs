//! The layout the label raster draws: a line that falls back to another font is spaced at the
//! face's line, as the measure counts it, on the system's family (Segoe UI on Windows, Helvetica
//! Neue on the Mac).

use crate::stage::{Align, Shaper, Weight, units};

/// A family the system ships.
#[cfg(windows)]
const FAMILY: &str = "Segoe UI";
/// Segoe UI's ascent at 14 px: 2,210 of 2,048 units per em, as `tests/measure.rs` has it.
#[cfg(windows)]
const ASCENT: f32 = 2210.0 / 2048.0 * 14.0;
/// Segoe UI's line at 14 px: its ascent and 514 units of descent.
#[cfg(windows)]
const LINE: f32 = (2210.0 + 514.0) / 2048.0 * 14.0;

/// A family the system ships.
#[cfg(target_os = "macos")]
const FAMILY: &str = "Helvetica Neue";
/// Helvetica Neue's `hhea` ascent at 14 px: 952 of 1,000 units per em, as `tests/measure.rs`
/// has it.
#[cfg(target_os = "macos")]
const ASCENT: f32 = 952.0 / 1000.0 * 14.0;
/// Helvetica Neue's line at 14 px: its ascent and 213 units of descent.
#[cfg(target_os = "macos")]
const LINE: f32 = (952.0 + 213.0) / 1000.0 * 14.0;

#[test]
fn a_kept_layout_spaces_a_fallback_line_at_the_faces_line() {
    let mut system = Shaper::new(FAMILY).expect("the system ships its family");
    let mut text16 = Vec::new();
    units("a\n🙂 नमस्ते", &mut text16);
    let shaped = system
        .shaped(&text16, 14.0, Weight::Regular, None, Align::Left)
        .expect("it lays out");
    assert!(
        (shaped.layout.ascent - ASCENT).abs() < 1e-3,
        "the ascent is {}",
        shaped.layout.ascent
    );
    assert!(
        (shaped.size[1] - 2.0 * LINE).abs() < 1e-3,
        "the measure counts two lines"
    );
    #[cfg(windows)]
    {
        let (uniform, [spacing, spaced, height, baseline]) = shaped.spacing().expect("its metrics");
        assert!(uniform, "the kept layout's spacing is uniform");
        assert!(
            (spacing - LINE).abs() < 1e-3 && (spaced - ASCENT).abs() < 1e-3,
            "the layout holds a spacing of {spacing} and a baseline of {spaced}"
        );
        assert!(
            (height - 2.0 * LINE).abs() < 1e-3,
            "the layout is {height} tall where two lines are {}",
            2.0 * LINE
        );
        assert!(
            (baseline - ASCENT).abs() < 1e-3,
            "the first baseline is {baseline} where the ascent is {ASCENT}"
        );
    }
    #[cfg(target_os = "macos")]
    {
        let baselines: Vec<f32> = shaped
            .layout
            .data
            .iter()
            .map(|(_, [_, down])| *down)
            .collect();
        assert_eq!(baselines.len(), 2, "one line each");
        assert!(
            (baselines[0] - ASCENT).abs() < 1e-3 && (baselines[1] - ASCENT - LINE).abs() < 1e-3,
            "the baselines are {baselines:?} where the ascent is {ASCENT} and the line {LINE}"
        );
    }
}

/// A cut label whose last kept line reads right to left keeps its kept lines: the cut counts its
/// clusters' advances in reading order, so its ellipsis stays on that line.
#[cfg(windows)]
#[test]
fn a_cut_right_to_left_last_line_ends_on_its_kept_lines() {
    let mut system = Shaper::new(FAMILY).expect("the system ships its family");
    let mut text16 = Vec::new();
    units(
        "א
שלום עולם שלום עולם שלום עולם שלום עולם
א",
        &mut text16,
    );
    let shaped = system
        .shaped(&text16, 100.0, Weight::Regular, Some(600.0), Align::Left)
        .expect("it lays out");
    let two = 2.0 * LINE / 14.0 * 100.0;
    assert!(
        (shaped.size[1] - two).abs() < 1e-2,
        "two lines fit the page"
    );
    let (_, [_, _, height, _]) = shaped.spacing().expect("its metrics");
    assert!(
        (height - two).abs() < 1e-2,
        "the cut keeps two lines, {two} tall, not {height}"
    );
}
