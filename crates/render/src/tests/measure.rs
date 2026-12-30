//! The system's measure: its bounds and refusals, its line and wrap rule on a
//! family the system ships (Segoe UI on Windows, Helvetica Neue on the Mac), and no label left in
//! it or printed from it.

use kumochi_scene::display::MeasureError;
#[cfg(any(windows, target_os = "macos"))]
use kumochi_scene::{
    display::{TextMeasure, TextStyle},
    limits::MAX_COORD,
};

#[cfg(any(windows, target_os = "macos"))]
use super::contains;
use crate::Measure;

/// A family the system ships.
#[cfg(windows)]
const FAMILY: &str = "Segoe UI";

/// Segoe UI's ascent and descent over its 2,048 units per em, at 15 logical pixels.
#[cfg(windows)]
const LINE: f32 = 2210.0 / 2048.0 * 15.0 + 514.0 / 2048.0 * 15.0;

/// Segoe UI Bold's line, the same as its regular face's.
#[cfg(windows)]
const BOLD_LINE: f32 = LINE;

/// A family the system ships.
#[cfg(target_os = "macos")]
const FAMILY: &str = "Helvetica Neue";

/// Helvetica Neue's `hhea` ascent and descent over its 1,000 units per em, at 15 logical pixels.
#[cfg(target_os = "macos")]
const LINE: f32 = 952.0 / 1000.0 * 15.0 + 213.0 / 1000.0 * 15.0;

/// Helvetica Neue Bold's `hhea` ascent and descent, at 15 logical pixels.
#[cfg(target_os = "macos")]
const BOLD_LINE: f32 = 975.0 / 1000.0 * 15.0 + 217.0 / 1000.0 * 15.0;

#[cfg(any(windows, target_os = "macos"))]
const REGULAR: TextStyle = TextStyle {
    size: 15.0,
    bold: false,
};

#[cfg(any(windows, target_os = "macos"))]
fn shipped() -> Measure {
    Measure::new(FAMILY).expect("the system ships its family")
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn without_a_shaper_every_measure_is_refused() {
    assert_eq!(Measure::new("Segoe UI").err(), Some(MeasureError));
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn without_a_shaper_the_system_names_no_family() {
    assert_eq!(crate::system_family(), None);
}

/// The system's UI family under an English UI: the message font.
// Holds under an English Windows UI, where the message font is Segoe UI; OSC-1549 tracks others.
#[cfg(windows)]
const SYSTEM_UI: &str = "Segoe UI";

/// The system's UI family: the system font as Core Text names it.
#[cfg(target_os = "macos")]
const SYSTEM_UI: &str = ".AppleSystemUIFont";

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_system_names_its_ui_family_and_the_measure_takes_it() {
    let family = crate::system_family();
    assert_eq!(
        (family, family.map(|family| Measure::new(family).is_ok())),
        (Some(SYSTEM_UI), Some(true))
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_family_the_system_lacks_is_refused() {
    assert_eq!(
        Measure::new("Kumochi No Such Family 7f3a").err(),
        Some(MeasureError)
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_size_or_wrap_out_of_bounds_is_refused_and_the_bound_itself_is_taken() {
    let mut measure = shipped();
    let style = |size| TextStyle { size, bold: false };
    for value in [0.0, -1.0, f32::NAN, f32::INFINITY, MAX_COORD + 1.0] {
        assert_eq!(
            measure.measure("text", style(value), None),
            Err(MeasureError)
        );
        assert_eq!(
            measure.measure("text", REGULAR, Some(value)),
            Err(MeasureError)
        );
    }
    let unwrapped = measure.measure("text", REGULAR, None);
    assert_eq!(measure.measure("text", REGULAR, Some(MAX_COORD)), unwrapped);
    assert_eq!(
        measure.measure("a", style(MAX_COORD), None),
        Err(MeasureError),
        "a line past the largest coordinate"
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_line_is_ascent_and_descent_and_an_empty_one_counts() {
    let mut measure = shipped();
    let bold = TextStyle {
        size: 15.0,
        bold: true,
    };
    assert_eq!(
        [
            measure.measure("", REGULAR, None),
            measure.measure("\n", REGULAR, None),
            measure.measure("", bold, None),
        ],
        [Ok([0.0, LINE]), Ok([0.0, 2.0 * LINE]), Ok([0.0, BOLD_LINE])]
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_wrap_breaks_between_words_and_the_width_is_the_wrap() {
    let mut measure = shipped();
    let [width, _] = measure.measure("aaaa bbbb", REGULAR, None).expect("shaped");
    let wrap = width - 0.5;
    assert_eq!(
        measure.measure("aaaa bbbb", REGULAR, Some(wrap)),
        Ok([wrap, 2.0 * LINE])
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_word_wider_than_its_line_breaks_inside_it() {
    let mut measure = shipped();
    let [one, _] = measure.measure("W", REGULAR, None).expect("shaped");
    let wrap = 3.0 * one + 0.25;
    assert_eq!(
        measure.measure(&"W".repeat(10), REGULAR, Some(wrap)),
        Ok([wrap, 4.0 * LINE]),
        "three a line, then one"
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn bold_is_wider_than_regular() {
    let mut measure = shipped();
    let bold = TextStyle {
        size: 15.0,
        bold: true,
    };
    let [regular, _] = measure.measure("WWWW", REGULAR, None).expect("shaped");
    let [wide, _] = measure.measure("WWWW", bold, None).expect("shaped");
    assert!(wide > regular, "{wide} > {regular}");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_size_asked_again_measures_as_a_fresh_measure_does() {
    let at = |size| TextStyle { size, bold: false };
    let fresh = |size| shipped().measure("WWWW", at(size), None);
    let mut measure = shipped();
    let again = [15.0, 30.0, 15.0].map(|size| measure.measure("WWWW", at(size), None));
    assert_eq!(again, [fresh(15.0), fresh(30.0), fresh(15.0)]);
    assert_ne!(again[0], again[1]);
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_trailing_space_counts_in_the_width() {
    let mut measure = shipped();
    let [bare, _] = measure.measure("a", REGULAR, None).expect("shaped");
    let [spaced, _] = measure.measure("a ", REGULAR, None).expect("shaped");
    assert!(spaced > bare, "{spaced} > {bare}");
}

/// The height of `text` unwrapped.
#[cfg(any(windows, target_os = "macos"))]
fn height(text: &str) -> Result<f32, MeasureError> {
    shipped()
        .measure(text, REGULAR, None)
        .map(|[_, height]| height)
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_lone_carriage_return_breaks_no_line() {
    assert_eq!(height("a\rb"), Ok(LINE));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_line_tabulation_breaks_no_line() {
    assert_eq!(height("a\u{B}b"), Ok(LINE));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_form_feed_breaks_no_line() {
    assert_eq!(height("a\u{C}b"), Ok(LINE));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_next_line_breaks_no_line() {
    assert_eq!(height("a\u{85}b"), Ok(LINE));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_line_separator_breaks_no_line() {
    assert_eq!(height("a\u{2028}b"), Ok(LINE));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_paragraph_separator_breaks_no_line() {
    assert_eq!(height("a\u{2029}b"), Ok(LINE));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_carriage_return_and_line_feed_break_once() {
    assert_eq!(height("a\r\nb"), Ok(2.0 * LINE));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_tab_is_no_wider_than_a_space() {
    let mut measure = shipped();
    let [tab, _] = measure.measure("a\tb", REGULAR, None).expect("shaped");
    let [space, _] = measure.measure("a b", REGULAR, None).expect("shaped");
    assert!(tab <= space, "{tab} <= {space}");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_measure_prints_no_label_and_zeroes_its_copy() {
    let marker = "MARKER-3a-label-5e1d";
    let mut measure = shipped();
    measure.measure(marker, REGULAR, None).expect("shaped");
    let printed = [format!("{measure:?}"), format!("{measure:#?}")];
    let units: Vec<u16> = marker.encode_utf16().collect();
    for text in &printed {
        assert!(!text.contains(marker) && !contains(text.as_bytes(), marker.as_bytes()));
        let numbers: Vec<u16> = text
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|number| number.parse().ok())
            .collect();
        assert!(
            !numbers.windows(units.len()).any(|run| run == units),
            "the label's UTF-16 units are printed"
        );
    }
    assert_eq!(printed[0], "Measure { room: 800, .. }");
    assert_eq!(
        measure.scratch(),
        [0; 20],
        "the copy is zeroed after the call"
    );
}

/// Labels across the scripts, emoji and symbols the brain's charge has a range for, which the
/// system measures no larger than the brain charges. Measured on macOS 26 and Windows 11: a failure
/// after a runner or system upgrade is first a sign the system's fonts changed, not the measure.
#[cfg(any(windows, target_os = "macos"))]
const WITHIN_THE_CHARGE: [&str; 22] = [
    "The quick brown fox jumps over the lazy dog",
    "WWWWWWWW",
    "0123456789 %$#@!?&*()[]{}",
    "\u{DC}n\u{EF}c\u{F6}d\u{E9} fa\u{E7}ade",
    "\u{395}\u{3BB}\u{3BB}\u{3B7}\u{3BD}\u{3B9}\u{3BA}\u{3AC}",
    "\u{42E}\u{43D}\u{438}\u{43A}\u{43E}\u{434}",
    "\u{5E9}\u{5DC}\u{5D5}\u{5DD} \u{5E2}\u{5D5}\u{5DC}\u{5DD}",
    "\u{645}\u{631}\u{62D}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645}",
    "\u{928}\u{92E}\u{938}\u{94D}\u{924}\u{947}",
    "\u{E2A}\u{E27}\u{E31}\u{E2A}\u{E14}\u{E35}",
    "\u{6570}\u{636E}\u{5E93}\u{8FDE}\u{63A5}\u{6C60}",
    "\u{3053}\u{3093}\u{306B}\u{3061}\u{306F}",
    "\u{C548}\u{B155}\u{D558}\u{C138}\u{C694}",
    "\u{1F680} launch",
    "\u{1F469}\u{200D}\u{1F469}\u{200D}\u{1F467}",
    "\u{1F1FA}\u{1F1F8}\u{1F1EF}\u{1F1F5}",
    "e\u{301}e\u{301}e\u{301}",
    "\u{2211}\u{222B}\u{221A}\u{221E}\u{2260}",
    "\u{E000}\u{E001}",
    "a\tb\nc",
    "\u{B95}\u{BCA} \u{B95}\u{BCB}",
    "A longer label that wraps over several lines when the width is narrow enough to force it",
];

/// Labels the Mac measures wider than the brain charges, which the shell's guard refuses after
/// the call: a ligature drawn as one wide glyph, a cuneiform sign, the three-em dash and a Tamil
/// sign, each wider in the Mac's fonts than in the Windows fonts the charge was measured on.
#[cfg(target_os = "macos")]
const PAST_THE_CHARGE: [&str; 4] = ["\u{FDFD}", "\u{1242B}", "\u{2E3B}", "\u{BF8}"];

/// The built-in table the brain charges by when the shell sends no profile covers Segoe UI: the
/// corpus, wrapped and not, and a run of each printable ASCII character.
#[cfg(windows)]
#[test]
fn the_brains_charge_covers_the_corpus_and_ascii_in_segoe_ui() {
    use kumochi_scene::display::WideMeasure;
    let mut windows = Measure::new("Segoe UI").expect("Windows ships Segoe UI");
    let runs: Vec<String> = (' '..='~').map(|ch| ch.to_string().repeat(20)).collect();
    let texts = (WITHIN_THE_CHARGE.iter().copied()).chain(runs.iter().map(String::as_str));
    for text in texts {
        for (size, bold) in [(15.0, false), (15.0, true), (13.0, false)] {
            for wrap in [None, Some(40.0), Some(120.0), Some(180.0)] {
                let style = TextStyle { size, bold };
                let [width, height] = windows.measure(text, style, wrap).expect("measured");
                let [charged, tall] = WideMeasure.measure(text, style, wrap).expect("charged");
                assert!(
                    width <= charged && height <= tall,
                    "{text:?} at {size}, bold {bold}, wrap {wrap:?}: {width} by {height}, charged {charged} by {tall}"
                );
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_brains_charge_covers_the_corpus_on_the_macs_ui_font_but_four_wide_glyphs() {
    use kumochi_scene::display::WideMeasure;
    let family = crate::system_family().expect("the Mac names its UI family");
    let mut mac = Measure::new(family).expect("the Mac measures in its UI family");
    for bold in [false, true] {
        for wrap in [None, Some(120.0)] {
            let style = TextStyle { size: 15.0, bold };
            let past: Vec<&str> = WITHIN_THE_CHARGE
                .iter()
                .chain(&PAST_THE_CHARGE)
                .copied()
                .filter(|text| {
                    let [width, height] = mac.measure(text, style, wrap).expect("measured");
                    let [charged, tall] = WideMeasure.measure(text, style, wrap).expect("charged");
                    width > charged || height > tall
                })
                .collect();
            assert_eq!(past, PAST_THE_CHARGE, "bold {bold}, wrap {wrap:?}");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_cascade_covers_other_scripts_and_emoji_but_not_an_unassigned_character() {
    use kumochi_shell_core::presenter::text_profile::{Shaper as _, Weight};
    let mut measure = shipped();
    let mut covered = |text: &str| measure.shape(&Weight::Normal, text, 15.0).is_some();
    assert_eq!(
        [
            covered("\u{6570}\u{636E}"),
            covered("\u{1F680}"),
            covered("\u{645}\u{631}"),
            covered("\u{378}"),
            covered("a\u{378}"),
            covered(""),
        ],
        [true, true, true, false, false, false]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_wrap_never_splits_a_cluster() {
    let mut measure = shipped();
    let [one, _] = measure.measure("e\u{301}", REGULAR, None).expect("shaped");
    let wrap = 0.5 * one;
    assert_eq!(
        measure.measure("e\u{301}e\u{301}", REGULAR, Some(wrap)),
        Ok([wrap, 2.0 * LINE]),
        "one letter a line, each with its accent"
    );
    let family = "\u{1F469}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let [whole, _] = measure.measure(family, REGULAR, None).expect("shaped");
    assert_eq!(
        measure.measure(family, REGULAR, Some(whole / 2.0)),
        Ok([whole / 2.0, LINE]),
        "one emoji sequence on one line"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_label_past_the_label_width_wraps_at_it_and_one_past_the_label_height_keeps_the_lines_that_fit()
{
    use crate::limits::{LABEL_HEIGHT, LABEL_WIDTH};
    let mut measure = shipped();
    let [one, _] = measure.measure("W", REGULAR, None).expect("shaped");
    let per_line = (LABEL_WIDTH / one).floor();
    assert!(200.0 * one < 2.0 * LABEL_WIDTH, "two lines, not three");
    assert_eq!(
        measure.measure(&"W".repeat(200), REGULAR, None),
        Ok([LABEL_WIDTH, (200.0 / per_line).ceil() * LINE])
    );
    let [a, _] = measure.measure("a", REGULAR, None).expect("shaped");
    assert_eq!(
        measure.measure(&"a\n".repeat(100), REGULAR, None),
        Ok([a, (LABEL_HEIGHT / LINE).floor() * LINE]),
        "the 18 lines that fit of 101"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn an_empty_line_counts_under_a_wrap_too() {
    let mut measure = shipped();
    assert_eq!(
        [
            measure.measure("", REGULAR, Some(100.0)),
            measure.measure("\n", REGULAR, Some(100.0)),
        ],
        [Ok([0.0, LINE]), Ok([0.0, 2.0 * LINE])]
    );
    let [_, height] = measure
        .measure("a\n\nb\n", REGULAR, Some(100.0))
        .expect("shaped");
    assert_eq!(height, 4.0 * LINE);
}

#[cfg(target_os = "macos")]
#[test]
fn a_wrap_moves_a_whole_word_to_the_next_line_when_it_fits_there() {
    let mut measure = shipped();
    let [width, _] = measure.measure("aaa bb", REGULAR, None).expect("shaped");
    let wrap = width + 0.25;
    assert_eq!(
        measure.measure("aaa bbb ccc", REGULAR, Some(wrap)),
        Ok([wrap, 3.0 * LINE]),
        "a word a line, where breaking inside one would take two"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_family_is_found_by_its_family_name_in_any_case() {
    for family in ["Avenir Next", "helvetica neue"] {
        assert!(Measure::new(family).is_ok(), "{family}");
    }
}
