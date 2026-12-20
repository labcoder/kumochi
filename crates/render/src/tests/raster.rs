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
    limits::{PAGE, label_cell},
    stage::{LabelPage, Raster, labels_again},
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
fn a_cell_is_the_public_measure_and_a_one_pixel_margin() {
    let content = "a\tb c\rd ef";
    let [width, height] = Measure::new(FAMILY)
        .expect("the system ships its family")
        .measure(content, style(14.0), Some(30.0))
        .expect("it measures");
    let mut page = raster();
    let (sheet, drawn) = rastered(&mut page, &[text(content, Some(30.0), Align::Left)]);
    assert_eq!(drawn, Ok(()));
    let cell = only(&sheet);
    let margined = [width, height].map(|side| side.ceil() + 2.0);
    assert!(
        (f32::from(cell[2]) - margined[0]).abs() < 1e-3
            && (f32::from(cell[3]) - margined[1]).abs() < 1e-3,
        "{cell:?} for {margined:?}"
    );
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
    // The anchor is in the label's own units, so it stays where the text was put.
    let moved = [0, 1].map(|at| (large.label.anchor[at] - small.label.anchor[at]).abs());
    assert!(
        moved[0] < 1.0 && moved[1] < 1.0,
        "the anchor moved by {moved:?}"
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
    let (sheet, drawn) = rastered(&mut page, &[text("H", None, Align::Left)]);
    assert_eq!(drawn, Ok(()));
    let pixels = pixels(&page.read().expect("the page"), only(&sheet));
    let lowest = pixels
        .iter()
        .rposition(|row| row.iter().any(|pixel| pixel[3] > 0));
    assert_eq!(
        lowest,
        Some(usize::from(sheet.placed()[0].label.baseline) - 1),
        "the row just above the baseline is the last one inked"
    );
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
        page.refuse_end();
        let (_, drawn) = rastered(&mut page, &[text("SENTINEL", None, Align::Left)]);
        assert_eq!(drawn, Err(Failure::Label), "a pass Direct2D won't close");
        assert!(zeroed(&page), "after the end is refused");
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
fn a_real_page_that_fills_at_twice_the_scale_draws_the_whole_part_again_at_its_own() {
    // Five hundred and twelve labels of 400 characters at 1 px: about 202 by 4 pixels each
    // with their margin. The repo already draws 700 of them at 1 on this page, so they fit at
    // their own size; at 2 and 4 the cell is about 402 by 6 and 802 by 10, so the page holds
    // roughly 265 and 64 and the first attempt fills it well before the last label.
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
        // The refusal at the scale, on its own clean sheet and page, through the page seam.
        let mut probe = raster();
        let mut probe_sheet = Sheet::new();
        probe_sheet.begin(labels.id());
        assert_eq!(
            LabelPage::extend(&mut probe, &mut probe_sheet, &input, part, scale),
            Err(Failure::Label),
            "the page fills at {scale}"
        );
        assert!(
            probe_sheet.placed().len() > 1,
            "it drew before refusing at {scale}, it wasn't refused at the first label"
        );
        #[cfg(windows)]
        {
            // The seam's wipe answers the page's own clear: a close Direct2D refuses answers
            // false, and the next clear takes.
            probe.refuse_end();
            assert!(!LabelPage::wipe(&mut probe), "a refused close is not clear");
            assert!(LabelPage::wipe(&mut probe), "the next clear takes");
        }
        drop(probe);
        // From a fresh sheet and page, the retry: it wipes this real page, scaled ink
        // included, and draws the whole part again at 1.
        let mut page = raster();
        let mut sheet = Sheet::new();
        sheet.begin(labels.id());
        assert_eq!(
            labels_again(&mut page, &mut sheet, labels.id(), &input, part, scale),
            Ok(()),
            "the retry at its own takes every label at {scale}"
        );
        assert_eq!(
            sheet.placed(),
            clean_placed,
            "the retry packs and rasters as a first draw at 1 at {scale}"
        );
        assert!(
            page.read().expect("the page") == own,
            "the retry's page is a first draw at 1: no ink of the {scale} attempt is left"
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
    assert_eq!(
        rastered_at(&mut page, std::slice::from_ref(&tall), 2.0).1,
        Err(Failure::Label),
        "a line taller than the page at twice its size"
    );
    assert_eq!(rastered(&mut page, &[tall]).1, Ok(()), "its own size fits");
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
#[cfg(target_os = "macos")]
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

/// Rasters `prim` as an item of `halo`'s bit and a halo paint, rings it as the stage does, and
/// answers its cell's pixels and the cell.
fn ringed(prim: &Prim, item: super::label::Item) -> (Vec<Vec<[u8; 4]>>, [u16; 4]) {
    let paint = Paint::from(Rgb::try_from(0x10_20_30).expect("a colour"));
    let labels = crate::RenderCache::of(
        1,
        Some(paint),
        vec![(
            super::handle(0),
            1.0,
            std::sync::Arc::from(vec![prim.clone()]),
            item == super::label::Item::Haloed,
        )],
    );
    let mut input = BuildInput::new();
    input.add(&labels, Cursor::START).expect("the part copies");
    let part = input.part(labels.id()).expect("its part");
    let mut page = raster();
    let mut sheet = Sheet::new();
    sheet.begin(labels.id());
    assert_eq!(page.extend(&mut sheet, &input, part, 1.0), Ok(()));
    let cell = only(&sheet);
    let placed = sheet.placed().to_vec();
    page.page(cell[1] + cell[3], |bytes, stride| {
        crate::stage::ring(&placed, sheet.halo(), bytes, stride);
    })
    .expect("the page");
    let all = page.read().expect("the page");
    (pixels(&all, cell), cell)
}

#[test]
fn a_haloed_label_keeps_its_ink_two_pixels_further_in_and_rings_it_in_red_coverage() {
    let prim = text("HH", None, Align::Left);
    let (plain, plain_cell) = ringed(&prim, super::label::Item::Plain);
    let (haloed, cell) = ringed(&prim, super::label::Item::Haloed);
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
