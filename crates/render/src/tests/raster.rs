//! The label raster on the system's shaper (Segoe UI on Windows, Helvetica Neue on the Mac):
//! cells sized by the public measure, ink inside the margin ring and on the baseline, alignment
//! in the wrapping width, grey coverage in BGRA, the copy zeroed and the pass closed on every
//! refusal, and on Windows the thread's apartment left as it was found.

#[cfg(windows)]
use std::thread;

#[cfg(windows)]
use windows::Win32::System::Com::{COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};

use kumochi_scene::{
    Text,
    display::{Paint, Prim, TextMeasure, TextStyle},
    geom::Vec2,
    record::{Align, Rgb},
};

use super::{cache, empty_rect};
#[cfg(windows)]
use crate::stage::{join, leave};
use crate::{
    BuildInput, Cursor, Failure, Measure, Sheet,
    limits::{LABEL_LAYOUT_BYTES, MAX_LABELS, PAGE, label_cell},
    stage::{LabelPage, Raster},
};

/// A family the system ships.
#[cfg(windows)]
const FAMILY: &str = "Segoe UI";
/// Segoe UI's ascent at 14 px: 2,210 of 2,048 units per em, as `tests/shape.rs` has it.
#[cfg(windows)]
const ASCENT: f32 = 2210.0 / 2048.0 * 14.0;
/// Segoe UI's line at 14 px: its ascent and 514 units of descent, 18.62 px.
#[cfg(windows)]
const LINE: f32 = (2210.0 + 514.0) / 2048.0 * 14.0;
/// The 14 px lines that fit the page's 318 rows: 316.56 px, 319 rows with the margin.
#[cfg(windows)]
const KEPT: u16 = 17;

/// A family the system ships.
#[cfg(target_os = "macos")]
const FAMILY: &str = "Helvetica Neue";
/// Helvetica Neue's `hhea` ascent at 14 px: 952 of 1,000 units per em, as `tests/shape.rs` has it.
#[cfg(target_os = "macos")]
const ASCENT: f32 = 952.0 / 1000.0 * 14.0;
/// Helvetica Neue's line at 14 px: its ascent and 213 units of descent, 16.31 px.
#[cfg(target_os = "macos")]
const LINE: f32 = (952.0 + 213.0) / 1000.0 * 14.0;
/// The 14 px lines that fit the page's 318 rows: 309.89 px, 312 rows with the margin.
#[cfg(target_os = "macos")]
const KEPT: u16 = 19;

/// Where every fixture label's wrapping box, or ink, starts.
const ORIGIN: [f32; 2] = [10.0, 20.0];
const DENSITIES: [(f32, u16); 5] = [(1.25, 320), (1.5, 384), (2.0, 512), (3.0, 768), (4.0, 1024)];

/// The rows a cell of `lines` 14 px lines takes, its margin included.
fn rows(lines: f32) -> u16 {
    let rows = (lines * LINE).ceil() + 2.0;
    (1..=PAGE[1])
        .find(|row| f32::from(*row) >= rows)
        .expect("a whole row count on the page")
}

fn style(size: f32) -> TextStyle {
    TextStyle { size, bold: false }
}

/// A white 14 px label.
fn text(content: &str, wrap: Option<f32>, align: Align) -> Prim {
    sized(content, 14.0, wrap, align)
}

fn sized(content: &str, size: f32, wrap: Option<f32>, align: Align) -> Prim {
    Prim::Text {
        origin: Vec2::new(ORIGIN[0], ORIGIN[1]),
        text: Text::try_from(content.to_owned()).expect("fixture label"),
        style: style(size),
        color: Paint::from(Rgb::try_from(0xFF_FF_FF).expect("white")),
        max_width: wrap,
        align,
    }
}

/// A 14 px label in `rgb`.
fn painted(content: &str, rgb: u32) -> Prim {
    let mut prim = text(content, None, Align::Left);
    if let Prim::Text { color, .. } = &mut prim {
        *color = Paint::from(Rgb::try_from(rgb).expect("a colour"));
    }
    prim
}

fn raster() -> Raster {
    Raster::new(FAMILY).expect("the system ships its family and its raster")
}

/// Rasters `prims`, one geometry's first part, on a fresh sheet, at `scale`.
fn rastered_at(page: &mut Raster, prims: &[Prim], scale: f32) -> (Sheet, Result<(), Failure>) {
    let labels = cache(1, 1, prims);
    let mut input = BuildInput::new();
    input.add(&labels, Cursor::START).expect("the part copies");
    let part = input.part(labels.id()).expect("its part");
    let mut sheet = Sheet::new();
    sheet.begin(labels.id());
    let drawn = page.extend(&mut sheet, &input, part, scale);
    input.wipe();
    (sheet, drawn)
}

/// Rasters `prims`, one geometry's first part, on a fresh sheet.
fn rastered(page: &mut Raster, prims: &[Prim]) -> (Sheet, Result<(), Failure>) {
    rastered_at(page, prims, 1.0)
}

/// The page's pixels in `cell`, row by row, each as B, G, R, A.
fn pixels(page: &[u8], [x, y, width, height]: [u16; 4]) -> Vec<Vec<[u8; 4]>> {
    let at = |row: u16, column: u16| {
        let start = (usize::from(row) * usize::from(PAGE[0]) + usize::from(column)) * 4;
        [0, 1, 2, 3].map(|byte| page[start + byte])
    };
    (y..y + height)
        .map(|row| (x..x + width).map(|column| at(row, column)).collect())
        .collect()
}

/// Whether nothing is drawn on the cell's outermost rows and columns.
fn ring_empty(cell: &[Vec<[u8; 4]>]) -> bool {
    let last = cell[0].len() - 1;
    let edges = cell[0].iter().chain(cell.last().expect("a row"));
    let sides = cell.iter().flat_map(|row| [&row[0], &row[last]]);
    edges.chain(sides).all(|pixel| *pixel == [0; 4])
}

/// The cell's columns that hold ink.
fn lit_columns(cell: &[Vec<[u8; 4]>]) -> Vec<usize> {
    (0..cell[0].len())
        .filter(|&column| cell.iter().any(|row| row[column][3] > 0))
        .collect()
}

fn only(sheet: &Sheet) -> [u16; 4] {
    let [placed] = sheet.placed() else {
        panic!("one label placed");
    };
    placed.cell
}

#[test]
fn a_fresh_raster_s_page_is_clear() {
    let page = raster().read().expect("the page");
    assert!(page.iter().all(|byte| *byte == 0));
}

#[test]
fn the_native_layout_reservation_fits_its_fixed_charge() {
    let mut page = raster();
    let layouts = page.layouts();
    assert_eq!(layouts.len(), 0);
    assert_eq!(layouts.capacity(), MAX_LABELS);
    assert!(
        std::mem::size_of_val(layouts.spare_capacity_mut()) <= LABEL_LAYOUT_BYTES,
        "the actual reserved layout bytes fit their fixed charge"
    );
}

#[test]
fn a_cell_is_the_public_measure_and_a_one_pixel_margin() {
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    let [edge, line] = measure
        .measure("Kumochi", style(14.0), None)
        .expect("one line");
    let mut page = raster();
    for (content, wrap) in [("a\tb c\rd ef", 30.0), ("Kumochi", edge)] {
        let size = measure
            .measure(content, style(14.0), Some(wrap))
            .expect("it measures");
        if wrap.to_bits() == edge.to_bits() {
            assert_eq!(
                size[1].to_bits(),
                line.to_bits(),
                "exact wrap stays one line"
            );
        }
        for (scale, stored) in [(1.0, 256)].into_iter().chain(DENSITIES) {
            assert!(page.wipe());
            let (sheet, drawn) =
                rastered_at(&mut page, &[text(content, Some(wrap), Align::Left)], scale);
            assert_eq!(drawn, Ok(()));
            assert_eq!(sheet.placed()[0].label.scale, stored);
            let [_, _, width, height] = only(&sheet);
            let expected = size.map(|side| (side * scale).ceil() + 2.0);
            assert_eq!(
                [f32::from(width), f32::from(height)].map(f32::to_bits),
                expected.map(f32::to_bits)
            );
        }
    }
}

#[test]
fn a_label_rastered_at_twice_its_size_keeps_its_anchor_and_stores_the_scale() {
    let prim = text("Kumochi", None, Align::Left);
    let mut page = raster();
    let (small, drawn) = rastered(&mut page, std::slice::from_ref(&prim));
    assert_eq!(drawn, Ok(()));
    page.wipe();
    let (large, drawn) = rastered_at(&mut page, &[prim], 2.0);
    assert_eq!(drawn, Ok(()));
    let (small, large) = (small.placed()[0], large.placed()[0]);
    assert_eq!((small.label.scale, large.label.scale), (256, 512));
    // The margins stay a pixel, so all but them doubles.
    let [_, _, wide, high] = large.cell.map(i32::from);
    let [_, _, small_wide, small_high] = small.cell.map(i32::from);
    assert!(
        (wide - (2 * small_wide - 2)).abs() <= 2,
        "{wide} for {small_wide}"
    );
    assert!(
        (high - (2 * small_high - 2)).abs() <= 2,
        "{high} for {small_high}"
    );
    assert_eq!(
        large.label.anchor.map(f32::to_bits),
        small.label.anchor.map(f32::to_bits)
    );
    let pixels = pixels(&page.read().expect("the page"), large.cell);
    assert!(ring_empty(&pixels), "nothing on the margin ring");
    assert!(
        pixels.iter().flatten().any(|pixel| pixel[3] > 0),
        "the label is drawn"
    );
}

#[test]
fn a_two_line_label_with_an_emoji_keeps_its_ink_inside_the_margin_ring() {
    let mut page = raster();
    let (sheet, drawn) = rastered(&mut page, &[text("a\n🙂", None, Align::Left)]);
    assert_eq!(drawn, Ok(()));
    let pixels = pixels(&page.read().expect("the page"), only(&sheet));
    assert!(ring_empty(&pixels), "nothing on the margin ring");
    let lit = pixels.iter().flatten().filter(|pixel| pixel[3] > 0).count();
    assert!(lit > 0, "the label is drawn");
}

#[test]
fn a_label_s_lowest_ink_sits_on_its_stored_baseline() {
    let mut page = raster();
    let mut stem_span = 0;
    for (scale, stored) in [(1.0, 256)].into_iter().chain(DENSITIES) {
        assert!(page.wipe());
        let (sheet, drawn) = rastered_at(&mut page, &[text("H", None, Align::Left)], scale);
        assert_eq!(drawn, Ok(()));
        let placed = &sheet.placed()[0];
        assert_eq!(placed.label.scale, stored);
        let cell = pixels(&page.read().expect("the page"), placed.cell);
        let lowest = cell
            .iter()
            .rposition(|row| row.iter().any(|pixel| pixel[3] > 0));
        let baseline = usize::from(placed.label.baseline);
        assert_eq!(lowest, Some(baseline - 1), "last ink row at scale {scale}");
        assert!(ring_empty(&cell));
        let row = &cell[baseline - 4];
        let left = row
            .iter()
            .position(|pixel| pixel[3] > 0)
            .expect("left stem");
        let right = row
            .iter()
            .rposition(|pixel| pixel[3] > 0)
            .expect("right stem");
        if stored == 256 {
            stem_span = right - left;
        } else if stored == 512 {
            assert!(
                right - left >= 2 * stem_span - 1,
                "native-density stem span"
            );
            assert!(
                row[left..]
                    .iter()
                    .take_while(|pixel| (1..255).contains(&pixel[3]))
                    .count()
                    <= 1,
                "the left edge is at most one partially covered device pixel"
            );
        }
    }
}

#[test]
fn combining_rtl_fallback_and_colour_glyphs_keep_their_logical_cells_at_native_density() {
    let mut page = raster();
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    for (class, content) in [
        ("combining", "e\u{0301} cafe\u{0301}"),
        ("RTL", "שלום עליכם"),
        ("fallback font", "नमस्ते"),
        ("colour glyph", "🙂"),
    ] {
        let wrap = Some(64.0);
        let size = measure
            .measure(content, style(14.0), wrap)
            .expect("it measures");
        let prim = text(content, wrap, Align::Right);
        assert!(page.wipe());
        let (own, draw) = rastered(&mut page, std::slice::from_ref(&prim));
        assert_eq!(draw, Ok(()), "{class}");
        let anchor = own.placed()[0].label.anchor.map(f32::to_bits);
        for (scale, stored) in DENSITIES {
            assert!(page.wipe());
            let (sheet, draw) = rastered_at(&mut page, std::slice::from_ref(&prim), scale);
            assert_eq!(draw, Ok(()), "{class} at {scale}×");
            let placed = &sheet.placed()[0];
            let [x, y, width, height] = placed.cell;
            let expected = size.map(|side| (side * scale).ceil() + 2.0);
            assert_eq!(
                [f32::from(width), f32::from(height)].map(f32::to_bits),
                expected.map(f32::to_bits),
                "{class} at {scale}×"
            );
            assert_eq!(placed.label.scale, stored, "{class} at {scale}×");
            assert_eq!(
                placed.label.anchor.map(f32::to_bits),
                anchor,
                "{class} at {scale}×"
            );
            let all = page.read().expect("the page");
            let cell = pixels(&all, placed.cell);
            if class == "fallback font" || (cfg!(target_os = "macos") && class == "colour glyph") {
                // A substituted face can ink the margin even at 1×. Check the clip.
                assert_eq!([x, y], [0, 0], "one cell on a fresh page");
                assert!(
                    all.chunks_exact(usize::from(PAGE[0]) * 4)
                        .enumerate()
                        .all(|(row, bytes)| {
                            let end = if row < usize::from(height) {
                                usize::from(width) * 4
                            } else {
                                0
                            };
                            bytes[end..].iter().all(|&byte| byte == 0)
                        }),
                    "clip of {class} at {scale}×"
                );
            } else {
                assert!(ring_empty(&cell), "margin of {class} at {scale}×");
            }
            assert!(inked(&cell), "ink for {class} at {scale}×");
            if class == "colour glyph" {
                assert!(!placed.label.recolour);
                assert!(
                    cell.iter()
                        .flatten()
                        .any(|&[b, g, r, a]| a > 0 && (b != g || g != r)),
                    "native coloured ink at {scale}×"
                );
            }
        }
    }
}

#[test]
fn an_aligned_label_is_shifted_within_its_wrap_and_anchored_at_its_ascent() {
    let [width, _] = Measure::new(FAMILY)
        .expect("the system ships its family")
        .measure("Hi", style(14.0), Some(100.0))
        .expect("it measures");
    let mut page = raster();
    let (sheet, drawn) = rastered(
        &mut page,
        &[
            text("Hi", Some(100.0), Align::Center),
            text("Hi", Some(100.0), Align::Right),
            text("Hi", None, Align::Center),
        ],
    );
    assert_eq!(drawn, Ok(()));
    let shifts = [(100.0 - width) / 2.0, 100.0 - width, 0.0];
    for (placed, shift) in sheet.placed().iter().zip(shifts) {
        let [x, y] = [0, 1].map(|at| placed.label.anchor[at] - ORIGIN[at]);
        assert!(
            (x - shift).abs() < 1e-3 && (y - ASCENT).abs() < 1e-3,
            "anchored {x}, {y} from the origin where {shift}, {ASCENT} is due"
        );
    }
}

#[test]
fn a_label_is_drawn_in_its_colour_and_an_emoji_in_its_own() {
    let mut page = raster();
    let (sheet, drawn) = rastered(
        &mut page,
        &[painted("H", 0xFF_00_00), text("🙂", None, Align::Left)],
    );
    assert_eq!(drawn, Ok(()));
    let all = page.read().expect("the page");
    let [red, emoji] = [0, 1].map(|at| pixels(&all, sheet.placed()[at].cell));
    let red: Vec<&[u8; 4]> = red.iter().flatten().filter(|pixel| pixel[3] > 0).collect();
    assert!(
        !red.is_empty()
            && red
                .iter()
                .all(|&&[blue, green, red, alpha]| blue == 0 && green == 0 && red == alpha),
        "red's coverage is in the red channel alone"
    );
    assert!(
        emoji.iter().flatten().any(|&[blue, green, red, alpha]| {
            alpha > 0 && !(blue == alpha && green == alpha && red == alpha)
        }),
        "the white-brushed emoji is drawn in its own colours"
    );
    let recolour: Vec<bool> = sheet
        .placed()
        .iter()
        .map(|placed| placed.label.recolour)
        .collect();
    assert_eq!(
        recolour,
        [true, false],
        "an override reaches the text, not the emoji"
    );
}

#[test]
fn a_centred_label_whose_second_line_is_longer_starts_its_ink_at_the_margin() {
    let mut page = raster();
    let (sheet, drawn) = rastered(
        &mut page,
        &[text("Hi\nHello there", Some(100.0), Align::Center)],
    );
    assert_eq!(drawn, Ok(()));
    let pixels = pixels(&page.read().expect("the page"), only(&sheet));
    assert!(ring_empty(&pixels), "nothing on the margin ring");
    let first = lit_columns(&pixels).first().copied();
    assert!(
        first.is_some_and(|column| (1..=3).contains(&column)),
        "the longer line's ink starts at column {first:?}"
    );
}

#[test]
fn a_white_label_is_drawn_in_grey_coverage_only() {
    let mut page = raster();
    let (sheet, drawn) = rastered(&mut page, &[text("a", None, Align::Left)]);
    assert_eq!(drawn, Ok(()));
    let pixels = pixels(&page.read().expect("the page"), only(&sheet));
    let pixels: Vec<&[u8; 4]> = pixels.iter().flatten().collect();
    assert!(
        pixels.iter().any(|pixel| pixel[3] > 0),
        "the label is drawn"
    );
    assert!(
        pixels
            .iter()
            .all(|&&[blue, green, red, alpha]| blue == alpha && green == alpha && red == alpha),
        "every channel equals the coverage"
    );
}

#[test]
fn an_empty_or_blank_label_still_takes_a_cell_one_line_tall() {
    let mut page = raster();
    let (sheet, drawn) = rastered(
        &mut page,
        &[text("", None, Align::Left), text("  ", None, Align::Left)],
    );
    assert_eq!(drawn, Ok(()));
    let cells: Vec<[u16; 2]> = sheet
        .placed()
        .iter()
        .map(|placed| [placed.cell[2], placed.cell[3]])
        .collect();
    assert_eq!(cells.len(), 2, "both take a cell");
    assert_eq!(
        cells[0],
        [2, rows(1.0)],
        "an empty label is the margin and one line"
    );
    assert!(cells[1][0] > 2 && cells[1][1] == rows(1.0), "{cells:?}");
}

#[test]
fn a_line_past_the_largest_coordinate_fails_without_a_panic() {
    let mut page = raster();
    let (sheet, drawn) = rastered(&mut page, &[sized("x", 20_000.0, None, Align::Left)]);
    assert_eq!(drawn, Err(Failure::Label));
    assert_eq!(sheet.placed().len(), 0);
}

/// A line taller than the page is kept whole and clipped: at 300 px it is 399 px in Segoe UI and
/// 349.5 px in Helvetica Neue, so the measure is the page's 318 rows and the cell its 320.
#[test]
fn a_line_taller_than_the_page_is_kept_and_clipped() {
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    assert_eq!(
        measure.measure("x", style(300.0), None).map(|size| size[1]),
        Ok(318.0)
    );
    let mut page = raster();
    let (sheet, drawn) = rastered(&mut page, &[sized("x", 300.0, None, Align::Left)]);
    assert_eq!(drawn, Ok(()));
    assert_eq!(only(&sheet)[3], 320);
}

/// A label wider than the page wraps at the page's width less a cell's margin, between words or
/// inside one: 400 characters at 14 px take two lines and a cell as wide as the page.
#[test]
fn a_label_wider_than_the_page_wraps_at_its_width() {
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    for (content, what) in [("word ".repeat(80), "words"), ("x".repeat(400), "one word")] {
        assert_eq!(
            measure.measure(&content, style(14.0), None),
            Ok([2046.0, 2.0 * LINE]),
            "{what}"
        );
        let mut page = raster();
        let (sheet, drawn) = rastered(&mut page, &[text(&content, None, Align::Left)]);
        assert_eq!(drawn, Ok(()), "{what}");
        assert_eq!(only(&sheet)[2..], [PAGE[0], rows(2.0)], "{what}");
    }
}

#[test]
fn every_refusal_zeroes_the_label_copy_and_closes_the_pass() {
    let mut page = raster();
    let zeroed = |page: &Raster| {
        let copy = page.scratch();
        !copy.is_empty() && copy.iter().all(|unit| *unit == 0)
    };
    let good = |page: &mut Raster| rastered(page, &[empty_rect(), text("a", None, Align::Left)]);
    let big = sized(&"x".repeat(400), 100.0, None, Align::Left);
    let (_, drawn) = rastered(
        &mut page,
        &[text("SENTINEL", None, Align::Left), big.clone(), big],
    );
    assert_eq!(
        drawn,
        Err(Failure::Label),
        "two cells of two 100 px lines each (133 px in Segoe UI, 116.5 in Helvetica Neue), past \
         the page's 320 rows"
    );
    assert!(zeroed(&page), "after the place is refused");
    assert_eq!(good(&mut page).1, Ok(()), "the refused pass was closed");
    let (_, drawn) = rastered(&mut page, &[sized("SENTINEL", 0.0, None, Align::Left)]);
    assert_eq!(drawn, Err(Failure::Label), "a size with no line");
    assert!(zeroed(&page), "after the shape is refused");
    assert_eq!(good(&mut page).1, Ok(()), "the refused pass was closed");
    #[cfg(windows)]
    {
        let view = cache(1, 1, &[text("SENTINEL", None, Align::Left)]);
        let mut input = BuildInput::new();
        assert_eq!(input.add(&view, Cursor::START), Ok(None));
        let mut sheet = Sheet::new();
        sheet.begin(view.id());
        let part = input.part(view.id()).expect("its part");
        page.refuse_end();
        assert_eq!(
            page.extend(&mut sheet, &input, part, 2.0),
            Err(Failure::Label),
            "a refused Direct2D close cannot fall back to 1×"
        );
        assert_eq!(sheet.placed(), []);
        assert!(zeroed(&page), "after the end is refused");
        assert!(page.wipe(), "failed paint still leaves a page to clear");
        let (sheet, drawn) = good(&mut page);
        assert_eq!(drawn, Ok(()), "a refused end opens no pass");
        assert_eq!(sheet.placed().len(), 1);
    }
}

#[test]
fn a_wipe_answers_whether_the_page_is_clear() {
    let mut page = raster();
    assert!(page.wipe(), "a fresh page is clear");
    let (_, drawn) = rastered(&mut page, &[text("a", None, Align::Left)]);
    assert_eq!(drawn, Ok(()));
    assert!(page.wipe(), "and one it cleared");
    #[cfg(windows)]
    {
        let (_, drawn) = rastered(&mut page, &[text("a", None, Align::Left)]);
        assert_eq!(drawn, Ok(()));
        page.refuse_end();
        assert!(!page.wipe(), "a close Direct2D refuses leaves the ink");
        assert!(page.wipe(), "the next clear takes");
    }
}

#[test]
fn a_real_page_that_fills_at_twice_the_scale_draws_only_at_its_own_size() {
    // Five hundred and twelve labels of 400 characters at 1 px: about 202 by 4 pixels each
    // with their margin. The repo already draws 700 of them at 1 on this page, so they fit at
    // their own size; at 2 and 4 the cell is about 402 by 6 and 802 by 10, so the page holds
    // roughly 265 and 64 and either scaled plan fills it well before the last label.
    let prims: Vec<Prim> = (0..512)
        .map(|_| sized(&"x".repeat(400), 1.0, None, Align::Left))
        .collect();
    let labels = cache(1, 1, &prims);
    let mut input = BuildInput::new();
    assert_eq!(input.add(&labels, Cursor::START), Ok(None));
    let part = input.part(labels.id()).expect("its part");
    // The oracle: a first draw at the part's own size, whose page has ink.
    let mut clean = raster();
    let mut clean_sheet = Sheet::new();
    clean_sheet.begin(labels.id());
    assert_eq!(
        clean.extend(&mut clean_sheet, &input, part, 1.0),
        Ok(()),
        "the whole part fits at its own size"
    );
    let own = clean.read().expect("the page");
    assert!(
        own.iter().any(|byte| *byte != 0),
        "the 1x page is not blank"
    );
    let clean_placed = clean_sheet.placed().to_vec();
    drop(clean);
    for scale in [2.0, 4.0] {
        // From a fresh sheet and page, admission should choose 1× before painting.
        let mut page = raster();
        let mut sheet = Sheet::new();
        sheet.begin(labels.id());
        assert_eq!(
            page.extend(&mut sheet, &input, part, scale),
            Ok(()),
            "the fallback at its own size takes every label for requested {scale}"
        );
        assert_eq!(
            sheet.placed(),
            clean_placed,
            "the fallback packs and rasters like 1× for requested {scale}"
        );
        assert!(
            page.read().expect("the page") == own,
            "the fallback's pixels are the 1× page for requested {scale}"
        );
    }
    input.wipe();
}

#[test]
fn a_single_line_taller_than_the_page_rasteres_at_its_own_size_only() {
    let mut page = raster();
    // 160 px is 213 px of line in Segoe UI and 186 in Helvetica Neue, inside the page's 318;
    // at twice the size it is past it, so that raster would be clipped and is refused.
    let tall = sized(&"x".repeat(10), 160.0, None, Align::Left);
    let (own, drawn) = rastered(&mut page, std::slice::from_ref(&tall));
    assert_eq!(drawn, Ok(()), "its own size fits");
    let ink = page.read().expect("direct 1× ink");
    assert!(page.wipe());
    let (fallback, drawn) = rastered_at(&mut page, &[tall], 2.0);
    assert_eq!(drawn, Ok(()));
    assert_eq!(
        fallback.placed(),
        own.placed(),
        "an oversized scaled cell falls back"
    );
    assert!(page.read().expect("fallback ink") == ink);
}

/// `HRESULT`s a join answers.
#[cfg(windows)]
const S_OK: i32 = 0;
#[cfg(windows)]
const S_FALSE: i32 = 1;

/// On a new thread: joins an apartment first if `before` names one, rasters a label and drops
/// the raster, then joins `before`'s apartment, or a single-threaded one, again. Answers the
/// raster's result and the second join's code.
#[cfg(windows)]
fn apartment(before: Option<COINIT>) -> (Result<(), Failure>, i32) {
    thread::spawn(move || {
        if let Some(model) = before {
            assert_eq!(join(model), S_OK, "the thread's own first join");
        }
        let drawn = rastered(&mut raster(), &[text("a", None, Align::Left)]).1;
        let again = join(before.unwrap_or(COINIT_APARTMENTTHREADED));
        leave();
        if before.is_some() {
            leave();
        }
        (drawn, again)
    })
    .join()
    .expect("the thread ends")
}

#[cfg(windows)]
#[test]
fn the_raster_gives_back_its_own_apartment_count_and_never_another_s() {
    assert_eq!(
        apartment(None),
        (Ok(()), S_OK),
        "on a fresh thread the raster's count went with it"
    );
    assert_eq!(
        apartment(Some(COINIT_APARTMENTTHREADED)),
        (Ok(()), S_FALSE),
        "the thread's own single-threaded count stays"
    );
    assert_eq!(
        apartment(Some(COINIT_MULTITHREADED)),
        (Ok(()), S_FALSE),
        "a multithreaded thread still rasters and keeps its count"
    );
}

/// A label past the page's height keeps the whole lines that fit, in the cell its measure sizes,
/// and ends the last of them in an ellipsis, whether it breaks inside one word or between words.
/// The ellipsis's dots sit just above the baseline, where a W's right edge is its top.
#[test]
fn a_label_past_the_page_height_keeps_its_whole_lines_and_ends_in_an_ellipsis() {
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    for (content, what) in [("W".repeat(400), "one word"), ("WWW ".repeat(100), "words")] {
        assert_eq!(
            measure.measure(&content, style(14.0), Some(200.0)),
            Ok([200.0, f32::from(KEPT) * LINE]),
            "{what}"
        );
        let mut page = raster();
        let (sheet, drawn) = rastered(
            &mut page,
            &[sized(&content, 14.0, Some(200.0), Align::Left)],
        );
        assert_eq!(drawn, Ok(()), "{what}");
        assert_eq!(only(&sheet)[2..], [202, rows(f32::from(KEPT))], "{what}");
        trimmed(&mut page, &sheet, (KEPT, 14.0), what);
    }
}

/// A cut label under a wrap wider than its text ends in an ellipsis inside its cell: its last line
/// is shortened to the cell, not to the wrap, when it is the widest, and a widest first line is
/// still whole. Its lines stay aligned in the wrap: Right's ink ends at the wrap's right edge
/// and Center's is centred on its middle, as an uncut label's. At 100 px, two lines fit the page
/// on both systems.
#[test]
fn a_cut_label_under_a_wide_wrap_ends_in_an_ellipsis_inside_its_cell_aligned_in_the_wrap() {
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    let [widest, _] = measure
        .measure("WW", style(100.0), None)
        .expect("it measures");
    for content in ["W\nWW\nW", "WW\nW\nW"] {
        let [width, height] = measure
            .measure(content, style(100.0), Some(1_000.0))
            .expect("it measures");
        assert_eq!(
            width, widest,
            "{content:?}: the measure is the widest line's"
        );
        for (align, flush) in [
            (Align::Left, 0.0),
            (Align::Center, 0.5),
            (Align::Right, 1.0),
        ] {
            let what = format!("{content:?} {align:?}");
            let mut page = raster();
            let (sheet, drawn) =
                rastered(&mut page, &[sized(content, 100.0, Some(1_000.0), align)]);
            assert_eq!(drawn, Ok(()), "{what}");
            let cell = only(&sheet);
            assert_eq!(
                Some([cell[2], cell[3]]),
                label_cell([width, height], 0).map(|cell| cell.size),
                "{what}: the cell is the measure's"
            );
            let all = page.read().expect("the page");
            let pixels = pixels(&all, cell);
            assert!(ring_empty(&pixels), "{what}: nothing on the margin ring");
            trimmed(&mut page, &sheet, (2, 100.0), &what);
            let placed = &sheet.placed()[0].label;
            let [first, last] = ink_columns(&pixels, 0..pixels.len());
            let x = placed.anchor[0] - ORIGIN[0];
            let [left, right] = [x + first - 1.0, x + last];
            let due = 1_000.0 * flush;
            let at = left + (right - left) * flush;
            assert!(
                (at - due).abs() <= INK_SLACK,
                "{what}: the ink spans {left}..{right} of the wrap, not at {due}"
            );
            if content.starts_with("WW") {
                let baseline = usize::from(placed.baseline);
                let [_, reach] = ink_columns(&pixels, 0..baseline + 1);
                assert!(
                    reach >= f32::from(cell[2]) - 2.0 - INK_SLACK,
                    "{what}: the whole widest first line reaches the cell's right edge, at {reach}"
                );
            }
        }
    }
}

/// How far a 100 px W's or ellipsis's ink may stop short of its advance's edge, in pixels.
const INK_SLACK: f32 = 4.0;

/// The first and the last column of `cell` inked in `rows`.
fn ink_columns(cell: &[Vec<[u8; 4]>], rows: std::ops::Range<usize>) -> [f32; 2] {
    let inked = |column: &usize| cell[rows.clone()].iter().any(|row| row[*column][3] > 0);
    let columns = 0..cell[0].len();
    let [first, last] = [columns.clone().find(inked), columns.rev().find(inked)]
        .map(|column| column.expect("the label has ink"));
    [first, last].map(|column| f32::from(u16::try_from(column).expect("a cell column")))
}

/// Checks that the label on `sheet`, `kept` lines of `size` px, ends its last kept line but one
/// in a W and its last in the ellipsis.
fn trimmed(page: &mut Raster, sheet: &Sheet, (kept, size): (u16, f32), what: &str) {
    let scale = size / 14.0;
    let line = LINE * scale;
    let cell = pixels(&page.read().expect("the page"), only(sheet));
    let row = |index: usize| f32::from(u16::try_from(index).expect("a cell row"));
    let first = f32::from(sheet.placed()[0].label.baseline);
    // How far above the line's baseline the line's rightmost ink reaches, in rows.
    let reach = |kept: f32| {
        let baseline = first + (kept - 1.0) * line;
        let band: Vec<usize> = (0..cell.len())
            .filter(|&at| row(at) > baseline - line && row(at) <= baseline)
            .collect();
        let right = (0..cell[0].len())
            .rev()
            .find(|&column| band.iter().any(|&at| cell[at][column][3] > 0))
            .expect("the line has ink");
        band.iter()
            .filter(|&&at| cell[at][right][3] > 0)
            .map(|&at| baseline - row(at))
            .fold(0.0_f32, f32::max)
    };
    assert!(
        reach(f32::from(kept - 1)) > 6.0 * scale,
        "{what}: a W's right edge is its top"
    );
    assert!(
        reach(f32::from(kept)) <= 4.0 * scale,
        "{what}: the last line ends in the ellipsis's dots"
    );
}

/// Whether `pixel` holds a colour of its own rather than grey coverage of the label's white.
#[cfg(target_os = "macos")]
fn coloured([blue, green, red, alpha]: [u8; 4]) -> bool {
    alpha > 0 && !(blue == alpha && green == alpha && red == alpha)
}

/// The rows of `cell` that its line `at` spans, below the margin row.
#[cfg(target_os = "macos")]
fn line_rows(cell: &[Vec<[u8; 4]>], at: u16) -> Vec<Vec<[u8; 4]>> {
    let top = 1.0 + f32::from(at) * LINE;
    cell.iter()
        .zip(0_u16..)
        .filter(|(_, row)| f32::from(*row) >= top.floor() && f32::from(*row) < (top + LINE).floor())
        .map(|(pixels, _)| pixels.clone())
        .collect()
}

/// Whether any of `rows` holds ink.
fn inked(rows: &[Vec<[u8; 4]>]) -> bool {
    rows.iter().flatten().any(|pixel| pixel[3] > 0)
}

/// A Han label and an emoji label fall back to a font that has them and draw inside the cell the
/// measure sizes, the emoji in its own colours. The emoji's top reaches the face's ascent, which
/// the baseline row rounds, so it may shade the cell's top margin row; it stays in the cell.
#[cfg(target_os = "macos")]
#[test]
fn a_fallback_label_draws_inside_its_measured_cell() {
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    for content in ["汉字", "🙂"] {
        let [width, height] = measure
            .measure(content, style(14.0), None)
            .expect("it measures");
        let mut page = raster();
        let (sheet, drawn) = rastered(&mut page, &[text(content, None, Align::Left)]);
        assert_eq!(drawn, Ok(()), "{content}");
        let cell = only(&sheet);
        assert_eq!(
            [cell[2], cell[3]].map(f32::from),
            [width.ceil() + 2.0, height.ceil() + 2.0],
            "{content}"
        );
        let pixels = pixels(&page.read().expect("the page"), cell);
        let lit = pixels.iter().flatten().filter(|pixel| pixel[3] > 0).count();
        assert!(lit > 20, "{content}: {lit} pixels inked");
    }
    let mut page = raster();
    let (sheet, _) = rastered(&mut page, &[text("🙂", None, Align::Left)]);
    let pixels = pixels(&page.read().expect("the page"), only(&sheet));
    assert!(
        pixels.iter().flatten().any(|pixel| coloured(*pixel)),
        "the emoji is drawn from a colour font"
    );
}

/// A wrap narrower than one cluster puts each on its own line whole: two accented letters take
/// two inked lines, not four, and two emoji families two lines of colour, not ten.
#[cfg(target_os = "macos")]
#[test]
fn a_wrap_draws_each_cluster_whole_on_its_own_line() {
    let mut measure = Measure::new(FAMILY).expect("the system ships its family");
    let family = "\u{1F469}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    for (one, what) in [("e\u{301}", "accented"), (family, "family")] {
        let [width, _] = measure
            .measure(one, style(14.0), None)
            .expect("it measures");
        let mut page = raster();
        let (sheet, drawn) = rastered(
            &mut page,
            &[text(&one.repeat(2), Some(width * 0.75), Align::Left)],
        );
        assert_eq!(drawn, Ok(()), "{what}");
        let cell = only(&sheet);
        assert_eq!(cell[3], rows(2.0), "{what}: two lines");
        let pixels = pixels(&page.read().expect("the page"), cell);
        assert_eq!(
            [0, 1].map(|at| inked(&line_rows(&pixels, at))),
            [true, true],
            "{what}"
        );
    }
    let mut page = raster();
    let [width, _] = measure
        .measure(family, style(14.0), None)
        .expect("it measures");
    let (sheet, _) = rastered(
        &mut page,
        &[text(&family.repeat(2), Some(width * 0.75), Align::Left)],
    );
    let pixels = pixels(&page.read().expect("the page"), only(&sheet));
    assert!(
        (0..2).all(|at| line_rows(&pixels, at)
            .iter()
            .flatten()
            .any(|pixel| coloured(*pixel))),
        "each line holds a family in colour"
    );
}

/// Every label of a geometry draws inside its own cell: nothing else on the page is touched, for
/// aligned, wrapped, cut and fallback labels together, and letters wider than their wrap clipped.
#[cfg(target_os = "macos")]
#[test]
fn no_ink_falls_outside_a_label_s_cell() {
    let mut page = raster();
    let (sheet, drawn) = rastered(
        &mut page,
        &[
            text("Hi\nHello there", Some(100.0), Align::Center),
            text("Right", Some(80.0), Align::Right),
            text("汉字 🙂 e\u{301}", None, Align::Left),
            sized(&"W".repeat(60), 14.0, Some(120.0), Align::Center),
            sized("Ag", 90.0, None, Align::Left),
            painted("gyp", 0xFF_00_00),
            text("WW", Some(5.0), Align::Left),
        ],
    );
    assert_eq!(drawn, Ok(()));
    assert_eq!(sheet.placed().len(), 7);
    let all = page.read().expect("the page");
    let inside = |column: u16, row: u16| {
        sheet.placed().iter().any(|placed| {
            let [x, y, width, height] = placed.cell;
            (x..x + width).contains(&column) && (y..y + height).contains(&row)
        })
    };
    let stray = (0..PAGE[1])
        .flat_map(|row| (0..PAGE[0]).map(move |column| (column, row)))
        .filter(|&(column, row)| !inside(column, row))
        .filter(|&(column, row)| {
            let start = (usize::from(row) * usize::from(PAGE[0]) + usize::from(column)) * 4;
            all[start..start + 4] != [0; 4]
        })
        .count();
    assert_eq!(stray, 0, "pixels inked outside every cell");
    for placed in sheet.placed() {
        assert!(
            pixels(&all, placed.cell)
                .iter()
                .flatten()
                .any(|pixel| pixel[3] > 0),
            "every label is drawn"
        );
    }
}

/// A label the measure cuts, at the page's height or its width, draws inside its cell's margin,
/// every kept line inked and the last ending in the ellipsis, whichever way it is aligned.
#[cfg(target_os = "macos")]
#[test]
fn a_label_the_measure_cuts_fits_its_cell() {
    for align in [Align::Left, Align::Center, Align::Right] {
        let what = format!("{align:?}");
        let mut page = raster();
        let (sheet, drawn) = rastered(
            &mut page,
            &[sized(&"WWW ".repeat(100), 14.0, Some(200.0), align)],
        );
        assert_eq!(drawn, Ok(()), "{what}");
        let cell = only(&sheet);
        assert_eq!(cell[2..], [202, rows(f32::from(KEPT))], "{what}");
        let pixels = pixels(&page.read().expect("the page"), cell);
        assert!(ring_empty(&pixels), "{what}: nothing on the margin ring");
        assert!(
            (0..KEPT).all(|at| inked(&line_rows(&pixels, at))),
            "{what}: every kept line is drawn"
        );
        trimmed(&mut page, &sheet, (KEPT, 14.0), &what);
    }
    let mut page = raster();
    let (sheet, drawn) = rastered(&mut page, &[text(&"x".repeat(400), None, Align::Left)]);
    assert_eq!(drawn, Ok(()));
    let pixels = pixels(&page.read().expect("the page"), only(&sheet));
    assert!(
        ring_empty(&pixels),
        "the width's wrap stays inside the margin"
    );
}

/// A wipe clears every label drawn since the last one.
#[cfg(target_os = "macos")]
#[test]
fn a_wipe_clears_the_page() {
    let mut page = raster();
    let (_, drawn) = rastered(&mut page, &[text("Hi 🙂", None, Align::Left)]);
    assert_eq!(drawn, Ok(()));
    let read = |page: &mut Raster| {
        page.read()
            .expect("the page")
            .iter()
            .filter(|byte| **byte != 0)
            .count()
    };
    assert!(read(&mut page) > 0, "the label is drawn");
    page.wipe();
    assert_eq!(read(&mut page), 0, "nothing is left");
}

/// Rasters an item's labels with a page halo and rings the haloed cells as the stage does.
fn ringed(items: &[(&[Prim], super::label::Item)], scale: f32) -> (Sheet, Vec<u8>) {
    let paint = Paint::from(Rgb::try_from(0x10_20_30).expect("a colour"));
    let labels = crate::RenderCache::of(
        1,
        Some(paint),
        items
            .iter()
            .enumerate()
            .map(|(index, &(prims, item))| {
                (
                    super::handle(index),
                    1.0,
                    std::sync::Arc::from(prims),
                    item == super::label::Item::Haloed,
                )
            })
            .collect(),
    );
    let mut input = BuildInput::new();
    input.add(&labels, Cursor::START).expect("the part copies");
    let part = input.part(labels.id()).expect("its part");
    let mut page = raster();
    let mut sheet = Sheet::new();
    sheet.begin(labels.id());
    assert_eq!(page.extend(&mut sheet, &input, part, scale), Ok(()));
    page.page(crate::stage::extent(sheet.placed())[1], |bytes, stride| {
        crate::stage::ring(sheet.placed(), sheet.halo(), bytes, stride);
    })
    .expect("the page");
    let all = page.read().expect("the page");
    (sheet, all)
}

#[test]
fn a_haloed_label_keeps_its_ink_two_pixels_further_in_and_rings_it_in_red_coverage() {
    use super::label::Item::{Haloed, Plain};
    let prim = [text("HH", None, Align::Left)];
    let (plain, plain_pixels) = ringed(&[(&prim, Plain)], 1.0);
    let (haloed, halo_pixels) = ringed(&[(&prim, Haloed)], 1.0);
    let (plain_cell, cell) = (only(&plain), only(&haloed));
    let (plain, haloed) = (
        pixels(&plain_pixels, plain_cell),
        pixels(&halo_pixels, cell),
    );
    assert_eq!(
        [cell[2] - plain_cell[2], cell[3] - plain_cell[3]],
        [4, 4],
        "two more pixels of margin on every side"
    );
    for (y, row) in plain.iter().enumerate() {
        for (x, texel) in row.iter().enumerate() {
            assert_eq!(texel[3], haloed[y + 2][x + 2][3], "ink alpha at {x},{y}");
        }
    }
    let reach = |x: usize, y: usize| haloed[y][x][2];
    let ringed = haloed.iter().flatten().filter(|texel| texel[2] > 0).count();
    let inked = plain.iter().flatten().filter(|texel| texel[3] > 0).count();
    assert!(
        ringed > inked,
        "the ring is wider than the ink: {ringed} against {inked}"
    );
    assert_eq!(reach(0, 0), 0, "nothing in the cell's corner");
    assert!(
        plain.iter().flatten().all(|texel| texel[2] <= texel[3]),
        "the plain label's red is its ink's, never past its alpha"
    );
}

#[test]
fn scaled_neighbours_keep_their_own_ink_and_do_not_transform_the_following_halo() {
    use super::label::Item::{Haloed, Plain};
    let pair = [painted("H", 0xFF_00_00), painted("H", 0x00_00_FF)];
    let halo = [text("HH", None, Align::Left)];
    let (direct, direct_pixels) = ringed(&[(&halo, Haloed)], 1.0);
    let own = pixels(&direct_pixels, only(&direct));
    for (scale, stored) in DENSITIES {
        let (sheet, all) = ringed(&[(&pair, Plain), (&halo, Haloed)], scale);
        let [red, blue, ring] = sheet.placed() else {
            panic!("two scaled cells and the halo")
        };
        assert_eq!(
            [red.label.scale, blue.label.scale, ring.label.scale],
            [stored, stored, 256]
        );
        assert_eq!(pixels(&all, ring.cell), own);
        for (placed, channel) in [(red, 2), (blue, 0)] {
            let cell = pixels(&all, placed.cell);
            assert!(inked(&cell) && ring_empty(&cell));
            assert!(
                cell.iter()
                    .flatten()
                    .all(|p| { p[channel] == p[3] && p[1] == 0 && p[2 - channel] == 0 })
            );
        }
    }
}

mod glass {
    use std::ops::Range;

    use kumochi_protocol::message::SceneId;
    use kumochi_scene::theme::Theme;
    use kumochi_shell_core::presenter::Stage;

    use crate::{
        BuildInput, Cursor, Drawn, FrameBuf, Gpu, LabelHalo, Measure, Mesh, Page, Placed, Shape,
        Sheet, Stager, Target, View, record,
        stage::{Raster, extent, ring},
        system_family,
        tests::{fixture, render},
    };

    const GLASS: &str = r##"{"step":{"id":"a","start":"now","put":[
    {"text":{"id":"t","at":[130,90],"text":"Brick","color":"#654321","size":22,"bold":true}},
    {"text":{"id":"u","at":[350,90],"text":"Plain"}}
]}}"##;
    const WIDTH: usize = 600;
    const HEIGHT: usize = 180;

    #[test]
    #[ignore = "needs Metal or locked WARP: cargo test --locked --offline -p kumochi-render --lib -- --ignored --exact tests::raster::glass::unbacked_overlay_text_at_one_to_one"]
    fn unbacked_overlay_text_at_one_to_one() {
        let family = system_family().expect("the system UI family");
        #[cfg(windows)]
        let mut gpu = {
            assert_eq!(family, crate::tests::FAMILY, "glass uses Segoe UI");
            let gpu = crate::tests::gpu::shared();
            gpu.assert_windows_warp();
            gpu
        };
        #[cfg(target_os = "macos")]
        let mut gpu = Gpu::open(crate::limits::GPU_BUDGET).expect("a Metal device");
        check_unbacked_overlay(&mut gpu, family);
    }

    fn check_unbacked_overlay(gpu: &mut Gpu, family: &str) {
        let target = gpu.target(600, 180).expect("an offscreen target");
        let mut raster = Raster::new(family).expect("a native label raster");
        let mut measure = Measure::new(family).expect("the system family measures");
        for (palette, theme) in [("Day", Theme::light()), ("Dusk", Theme::default())] {
            let (fg, surface) = (theme.fg.get(), theme.surface.get());
            let scene = fixture::measured_overlay(theme, &[GLASS], [600.0, 180.0], &mut measure);
            let frame = fixture::sample(&scene);
            let mut staged = Stager::new().stage(&scene);
            let mut buf = FrameBuf::new();
            assert_eq!(
                record(&mut buf, SceneId(1), None, None, None, &frame, &mut *staged),
                Ok(true)
            );
            let records = unbacked_records(&buf);

            let cache = render(&*staged);
            let (mut input, mut mesh, mut sheet) = (BuildInput::new(), Mesh::new(), Sheet::new());
            assert_eq!(input.add(cache, Cursor::START), Ok(None));
            let part = input.part(cache.id()).expect("one part");
            mesh.begin(cache.id());
            mesh.extend(&input).expect("the mesh takes the part");
            sheet.begin(cache.id());
            raster
                .extend(&mut sheet, &input, part, 1.0)
                .expect("two real labels");
            mesh.finish().expect("complete geometry");
            sheet.finish();
            let placed = sheet.placed();
            assert_eq!(placed.len(), 2, "two raster cells");
            let resolved = draw_page(gpu, &target, &mut raster, &mesh, &sheet, (&buf, 1.0));
            assert_eq!(resolved.len(), WIDTH * HEIGHT);
            let brick = (
                0x65_43_21,
                Theme::light().surface.get(),
                LabelHalo::Contrast,
                3,
            );
            let plain = (fg, surface, LabelHalo::Page, 1);
            for (name, (ink, halo_rgb, role, minimum)) in [("Brick", brick), ("Plain", plain)] {
                let (record, cell) = records
                    .iter()
                    .find_map(|record| {
                        let object = part.objects.get(usize::try_from(record.object).ok()?)?;
                        let [Shape::Text { text, .. }] = input.shapes(object)? else {
                            return None;
                        };
                        if input.text(*text)? != name.as_bytes() {
                            return None;
                        }
                        Some((
                            record,
                            placed.iter().find(|cell| cell.prim == object.first)?,
                        ))
                    })
                    .expect("a verified raster cell and record for each word");
                assert_eq!(cell.label.halo, role, "{palette} {name}: halo role");
                assert_eq!(cell.label.scale, 256, "{palette} {name}: 1:1 raster");
                let [.., dx, dy] = record.transform;
                assert_eq!(record.transform[..4], [1.0, 0.0, 0.0, 1.0], "1:1 placement");
                let bounds = cell_bounds(cell, [dx, dy], [600, 180], [1, 1]);
                assert_glass_contacts(
                    (&resolved, WIDTH),
                    bounds,
                    ink,
                    halo_rgb,
                    (palette, name, minimum),
                    (1, true),
                );
            }
            input.wipe();
        }
        gpu.release_target(target)
            .expect("the offscreen target retires");
    }

    fn draw_page(
        gpu: &mut Gpu,
        target: &Target,
        raster: &mut Raster,
        mesh: &Mesh,
        sheet: &Sheet,
        (buf, scale): (&FrameBuf, f32),
    ) -> Vec<[u8; 4]> {
        let (placed, halo) = (sheet.placed(), sheet.halo());
        let built = raster
            .page(extent(placed)[1], |pixels, stride| {
                ring(placed, halo, pixels, stride);
                gpu.upload(
                    mesh,
                    Some(Page {
                        placed,
                        pixels,
                        stride,
                        halo,
                    }),
                )
            })
            .expect("the raster page")
            .expect("label upload");
        assert!(raster.wipe(), "the raster clears between draws");
        let view = View {
            origin: [0.0; 2],
            scale,
        };
        assert_eq!(
            gpu.draw(target, buf, None, &[&built], view),
            Ok(Drawn {
                drawn: 1,
                empty: 0,
                unbuilt: 0
            })
        );
        let resolved = gpu.read(target);
        gpu.release_built(built)
            .expect("the uploaded geometry retires");
        resolved
    }

    fn unbacked_picture(buf: &FrameBuf) -> &[crate::Record] {
        let [picture] = buf.pictures() else {
            panic!("one overlay picture");
        };
        assert!(
            picture.backing.is_none() && picture.card.is_none(),
            "no backing or card on the overlay"
        );
        buf.records(picture)
    }

    fn unbacked_records(buf: &FrameBuf) -> &[crate::Record] {
        let records = unbacked_picture(buf);
        assert_eq!(records.len(), 2, "one record per word");
        assert!(
            records.iter().all(|record| record.color.is_none()),
            "no record overrides the prepared ink"
        );
        records
    }

    type Bounds = (Range<usize>, Range<usize>);

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the rounded anchor is checked inside this small offscreen target"
    )]
    fn cell_bounds(
        placed: &Placed,
        [dx, dy]: [f32; 2],
        [width, height]: [u16; 2],
        [zoom, texels]: [u16; 2],
    ) -> Bounds {
        let [x, y] = placed.label.anchor;
        let pixel = zoom / texels;
        assert_eq!(zoom % texels, 0, "integral physical pixel coverage");
        let origin = |value: f32, margin: u16, size: u16, limit: u16| {
            let start = (value * f32::from(zoom) + 0.5).floor() - f32::from(margin * pixel);
            let size = size * pixel;
            assert!(
                size > 0 && start >= 0.0 && start + f32::from(size) <= f32::from(limit),
                "whole cell inside the physical target"
            );
            let start = start as usize;
            start..start + usize::from(size)
        };
        (
            origin(x + dx, placed.label.left, placed.cell[2], width),
            origin(y + dy, placed.label.baseline, placed.cell[3], height),
        )
    }

    fn assert_glass_contacts(
        (pixels, width): (&[[u8; 4]], usize),
        (xs, ys): Bounds,
        ink: u32,
        ring: u32,
        (palette, name, minimum): (&str, &str, usize),
        (zoom, require_aa): (usize, bool),
    ) {
        let [_, ir, ig, ib] = ink.to_be_bytes();
        let [_, rr, rg, rb] = ring.to_be_bytes();
        let pixel = |x: usize, y: usize| pixels[y * width + x];
        assert!(
            xs.clone()
                .any(|x| ys.clone().any(|y| pixel(x, y) == [0; 4])),
            "transparent space within the resolved cell"
        );
        let over = |[b, g, r, alpha]: [u8; 4], ground: u8| {
            [r, g, b].map(|channel| channel.saturating_add(ground.min(255 - alpha)))
        };
        let luminance = |rgb: [u8; 3]| {
            let [r, g, b] = rgb.map(|byte| {
                let c = f64::from(byte) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let grounds = [0, 255];
        let boundary = |third: usize| xs.start + xs.len() * third / 3;
        let columns = [0, 1, 2].map(|third| {
            let mut columns = [0; 4];
            for x in boundary(third)..boundary(third + 1) {
                let mut seen = [false; 3];
                let mut has_ink = false;
                for y in ys.clone() {
                    let stem = pixel(x, y);
                    if !grounds.into_iter().all(|ground| {
                        over(stem, ground)
                            .into_iter()
                            .zip([ir, ig, ib])
                            .all(|(a, b)| a.abs_diff(b) <= 12)
                    }) {
                        continue;
                    }
                    has_ink = true;
                    let mut contacts = [0; 3];
                    let reach = 2 * zoom;
                    for col in xs.start.max(x.saturating_sub(reach))..xs.end.min(x + reach + 1) {
                        for row in ys.start.max(y.saturating_sub(reach))..ys.end.min(y + reach + 1)
                        {
                            let [b, g, r, alpha] = pixel(col, row);
                            let distance = col.abs_diff(x).pow(2) + row.abs_diff(y).pow(2);
                            if !(1..=5 * zoom * zoom).contains(&distance)
                                || !(192..=232).contains(&alpha)
                            {
                                continue;
                            }
                            contacts[0] += 1;
                            let paint =
                                [r, g, b]
                                    .into_iter()
                                    .zip([rr, rg, rb])
                                    .all(|(actual, channel)| {
                                        u32::from(actual).abs_diff(
                                            (u32::from(channel) * u32::from(alpha) + 127) / 255,
                                        ) <= 8
                                    });
                            contacts[1] += usize::from(paint);
                            contacts[2] += usize::from(
                                paint
                                    && grounds.into_iter().all(|ground| {
                                        let a = luminance(over(stem, ground));
                                        let b = luminance(over([b, g, r, alpha], ground));
                                        a.max(b) + 0.05 >= 4.5 * (a.min(b) + 0.05)
                                    }),
                            );
                        }
                    }
                    seen = [0, 1, 2].map(|i| seen[i] || contacts[i] >= 2);
                }
                for (count, passed) in columns.iter_mut().zip([has_ink, seen[0], seen[1], seen[2]])
                {
                    *count += usize::from(passed);
                }
            }
            columns
        });
        for [ink_columns, covered, painted, clear] in columns {
            assert!(
                covered >= minimum,
                "{palette} {name}: too few adjacent contacts {columns:?}"
            );
            assert!(
                painted >= minimum,
                "{palette} {name}: insufficient ring-colour contacts {columns:?}"
            );
            if require_aa {
                assert!(
                    clear >= minimum && 2 * clear > ink_columns,
                    "{palette} {name}: insufficient 4.5:1 contrast on both grounds {columns:?}"
                );
            } else {
                assert_eq!(clear, 0, "{palette} {name}: retained Page is not AA");
            }
        }
    }

    #[test]
    #[should_panic(expected = "insufficient 4.5:1 contrast on both grounds")]
    fn glass_rejects_mostly_missing_contacts_even_when_surviving_contacts_pass() {
        const THIRD: usize = 12;
        const WIDTH: usize = 3 * THIRD;
        let mut pixels = [[0; 4]; WIDTH * 5];
        for start in [0, THIRD, 2 * THIRD] {
            pixels[2 * WIDTH + start..2 * WIDTH + start + 10].fill([33, 67, 101, 255]);
            for row in [1, 3] {
                pixels[row * WIDTH + start + 1] = [230; 4];
            }
        }
        assert_glass_contacts(
            (&pixels, WIDTH),
            (0..WIDTH, 0..5),
            0x65_43_21,
            0xff_ff_ff,
            ("Dusk", "synthetic", 3),
            (1, true),
        );
    }

    mod twice {
        use std::sync::Arc;

        use kumochi_scene::{
            Frame, GlobalBudget, SceneState, SceneView, StopCut,
            layout::{LayoutState, SurfaceGeometry},
            parse_draw_record,
            text::Bounded,
        };
        use kumochi_shell_core::presenter::Stage;

        use super::{
            Bounds, BuildInput, Cursor, FrameBuf, Gpu, LabelHalo, Measure, Mesh, Raster, SceneId,
            Sheet, Stager, Target, Theme, assert_glass_contacts, cell_bounds, draw_page, fixture,
            record, render, system_family, unbacked_picture,
        };

        const PUT: &str = r##"{"step":{"id":"start","put":[
            {"text":{"id":"a","at":[110,90],"text":"Brick","color":"#654321","size":22,"bold":true,"enter":"none"}},
            {"text":{"id":"b","at":[300,90],"text":"Brick","color":"#654321","size":22,"bold":true,"enter":"none"}},
            {"shape":{"id":"c","kind":"rect","box":[215,145,140,80],"fill":"#7aa2ff","width":0,"label":"C","enter":"none"}}
        ]}}"##;
        const TRACK: &str = r##"{"step":{"id":"tint","put":[{"anim":{"target":"b","track":"color","keys":[[0,"#654321"],[100,"white"],[200,"#654321"]]}}]}}"##;
        const RESET: &str = r##"{"step":{"id":"reset","set":[{"target":"b","color":"#654321"}]}}"##;
        const BROWN: u32 = 0x65_43_21;
        const WHITE: u32 = 0xf3_f1_f8;
        const PAGE_RING: u32 = 0x1d_1b_26;
        const LIGHT_RING: u32 = 0xfa_f9_ff;
        const WIDTH: u16 = 1024;
        const HEIGHT: u16 = 512;
        const STRIDE: usize = 1024;

        #[test]
        #[ignore = "needs Metal or locked WARP: cargo test --locked --offline -p kumochi-render --lib -- --ignored --exact tests::raster::glass::twice::dusk_brown_ink_survives_cut_and_reset"]
        fn dusk_brown_ink_survives_cut_and_reset() {
            let family = system_family().expect("the system UI family");
            #[cfg(windows)]
            let mut gpu = {
                assert_eq!(family, crate::tests::FAMILY, "glass uses Segoe UI");
                let gpu = crate::tests::gpu::shared();
                gpu.assert_windows_warp();
                gpu
            };
            #[cfg(target_os = "macos")]
            let mut gpu = Gpu::open(crate::limits::GPU_BUDGET).expect("a Metal device");
            let target = gpu
                .target(u32::from(WIDTH), u32::from(HEIGHT))
                .expect("a 2× target");
            let mut raster = Raster::new(family).expect("a native label raster");
            let mut measure = Measure::new(family).expect("the system family measures");
            let kumochi_scene::Record::Begin(header) = fixture::overlay_header() else {
                panic!("overlay header");
            };
            let mut scene = SceneState::begin(header).expect("scene");
            let mut budget = GlobalBudget::default();
            let mut view = SceneView::new(&LayoutState::new(&scene), 0);
            let theme = Arc::new(Theme::default());
            let mut activate = |scene: &mut SceneState,
                                budget: &mut GlobalBudget,
                                view: &mut SceneView,
                                json: &str| {
                fixture::activate(
                    scene,
                    budget,
                    view,
                    parse_draw_record(json.as_bytes()).expect("step"),
                    &mut measure,
                    SurfaceGeometry::Overlay {
                        default_canvas: [512.0, 256.0],
                    },
                    &theme,
                );
            };
            activate(&mut scene, &mut budget, &mut view, PUT);
            activate(&mut scene, &mut budget, &mut view, TRACK);

            let mut draw =
                |view: &SceneView, sample| draw_dusk(&mut gpu, &target, &mut raster, view, sample);
            let brown = draw(&view, ("same brown, live", 0, Some(BROWN)));
            let white = draw(&view, ("white, live", 100, Some(WHITE)));
            assert!(brown != white, "the color track paints new ink");

            let revealed = Bounded::new(view.stop(200)).expect("bounded cut");
            assert_eq!(revealed.len(), 3, "all three items survive the cut");
            scene
                .stop(
                    &StopCut {
                        activated: view.activated(),
                        revealed,
                    },
                    &mut budget,
                )
                .expect("stop the scene");
            let kept = view.layout().cut(&scene).expect("cut layout");
            let mut cut = SceneView::new(&kept, scene.activated());
            let retained = draw(&cut, ("same brown, cut", 0, Some(BROWN)));
            assert!(
                retained == brown,
                "the cut leaves no white ink or moved edges"
            );

            activate(&mut scene, &mut budget, &mut cut, RESET);
            let reset = draw(&cut, ("same brown, reset", fixture::SETTLED, None));
            for (index, (prior, pixel)) in retained.iter().zip(&reset).enumerate() {
                if index % STRIDE < 420 || index / STRIDE >= 290 {
                    assert_eq!(
                        prior, pixel,
                        "reset leaves the static and filled controls unchanged"
                    );
                }
            }
            gpu.release_target(target)
                .expect("the offscreen target retires");
        }

        fn draw_dusk(
            gpu: &mut Gpu,
            target: &Target,
            raster: &mut Raster,
            scene: &SceneView,
            (phase, now, tracked): (&str, u64, Option<u32>),
        ) -> Vec<[u8; 4]> {
            let mut frame = Frame::new();
            scene.frame(now, &mut frame).expect("sample the overlay");
            let mut staged = Stager::new().stage(scene);
            let mut buf = FrameBuf::new();
            assert_eq!(
                record(&mut buf, SceneId(1), None, None, None, &frame, &mut *staged),
                Ok(true)
            );
            let [still, changed, filled] = unbacked_picture(&buf) else {
                panic!("{phase}: two bare labels and one painted shape");
            };
            assert_eq!([still.object, changed.object, filled.object], [0, 1, 2]);
            assert_eq!(
                [still, changed, filled].map(|item| item.color.map(|color| color.rgb)),
                [None, tracked, None],
                "{phase}: ownership of the same brown"
            );
            let cache = render(&*staged);
            let (mut input, mut mesh, mut sheet) = (BuildInput::new(), Mesh::new(), Sheet::new());
            assert_eq!(input.add(cache, Cursor::START), Ok(None));
            let part = input.part(cache.id()).expect("one complete part");
            mesh.begin(cache.id());
            mesh.extend(&input).expect("the mesh takes the part");
            sheet.begin(cache.id());
            raster
                .extend(&mut sheet, &input, part, 2.0)
                .expect("the mixed part rasters");
            mesh.finish().expect("complete geometry");
            sheet.finish();
            let [still_cell, changed_cell, filled_cell] = sheet.placed() else {
                panic!("{phase}: three native raster cells");
            };
            assert_eq!(
                filled_cell.label.color.rgb,
                fixture::DUSK_FOREGROUND,
                "{phase}: the filled shape label keeps the Dusk foreground"
            );
            let atlas = raster.read().expect("unringed native ink");
            let bounds = [
                (still, still_cell, LabelHalo::Contrast, 1),
                (
                    changed,
                    changed_cell,
                    if tracked.is_some() {
                        LabelHalo::Page
                    } else {
                        LabelHalo::Contrast
                    },
                    1,
                ),
                (filled, filled_cell, LabelHalo::Filled, 2),
            ]
            .map(|(item, cell, role, texels)| {
                let object = &part.objects[usize::try_from(item.object).expect("object index")];
                assert!(
                    (object.first..object.first + object.count).contains(&cell.prim),
                    "{phase}: each record owns its native cell"
                );
                assert_eq!(cell.label.halo, role, "{phase}: label halo role");
                assert_eq!(
                    cell.label.scale,
                    256 * texels,
                    "{phase}: admitted mixed scale, not fallback"
                );
                assert!(
                    super::super::ring_empty(&super::super::pixels(&atlas, cell.cell)),
                    "{phase}: native ink did not reach the cell's clipping edge"
                );
                let [.., dx, dy] = item.transform;
                assert_eq!(
                    item.transform[..4],
                    [1.0, 0.0, 0.0, 1.0],
                    "{phase}: placement"
                );
                cell_bounds(cell, [dx, dy], [WIDTH, HEIGHT], [2, texels])
            });
            let pixels = draw_page(gpu, target, raster, &mesh, &sheet, (&buf, 2.0));
            input.wipe();
            assert_dusk_pixels(&pixels, bounds, (phase, tracked));
            pixels
        }

        fn assert_dusk_pixels(
            pixels: &[[u8; 4]],
            [still, changed, filled]: [Bounds; 3],
            (phase, tracked): (&str, Option<u32>),
        ) {
            assert_eq!(pixels.len(), STRIDE * usize::from(HEIGHT));
            assert_eq!(
                changed,
                (still.0.start + 380..still.0.end + 380, still.1.clone()),
                "{phase}: both bare words have the same whole cell and baseline"
            );
            assert!(
                still.0.end < 420 && changed.0.start >= 420 && still.1.end <= 290,
                "{phase}: separate bare-label and fill regions"
            );
            let expected_ring = if tracked.is_some() {
                PAGE_RING
            } else {
                LIGHT_RING
            };
            let ink = tracked.unwrap_or(BROWN);
            for (bounds, word, ink, ring, aa) in [
                (still.clone(), "static", BROWN, LIGHT_RING, true),
                (
                    changed.clone(),
                    "tracked",
                    ink,
                    expected_ring,
                    tracked != Some(BROWN),
                ),
            ] {
                assert_glass_contacts(
                    (pixels, STRIDE),
                    bounds,
                    ink,
                    ring,
                    (phase, word, 3),
                    (2, aa),
                );
            }
            let at = |x, y| pixels[y * STRIDE + x];
            let (fill_x, fill_y) = (430..710, 290..450);
            assert!(
                filled.0.start > fill_x.start
                    && filled.0.end < fill_x.end
                    && filled.1.start > fill_y.start
                    && filled.1.end < fill_y.end,
                "{phase}: the unringed label fits wholly inside its own fill"
            );
            assert_eq!(at(450, 370), [0xff, 0xa2, 0x7a, 255], "{phase}: blue fill");
            assert!(
                filled.0.into_iter().any(|x| filled
                    .1
                    .clone()
                    .any(|y| fixture::dusk_foreground_pixel(at(x, y)))),
                "{phase}: the unringed 2× label actually draws the Dusk foreground over blue"
            );
            for (index, pixel) in pixels.iter().enumerate() {
                let (x, y) = (index % STRIDE, index / STRIDE);
                assert!(
                    *pixel == [0; 4]
                        || [&still, &changed]
                            .into_iter()
                            .any(|(xs, ys)| xs.contains(&x) && ys.contains(&y))
                        || (fill_x.contains(&x) && fill_y.contains(&y)),
                    "{phase}: unexpected paint outside the three items at ({x}, {y})"
                );
                if tracked.is_none() && changed.0.contains(&x) && changed.1.contains(&y) {
                    assert!(
                        pixel
                            .iter()
                            .zip(at(x - 380, y))
                            .all(|(&a, b)| a.abs_diff(b) <= 1),
                        "{phase}: the reset must match the translated static glyph and ring without old ink"
                    );
                }
            }
        }
    }
}
