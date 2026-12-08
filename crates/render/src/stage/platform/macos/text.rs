//! Core Text's layout of one label for the measure: a family checked to exist, its line height
//! per weight, and a font per weight at the last size asked. Every string, typesetter and line
//! made from a label is let go before the measure answers.

use std::ptr;

use objc2_core_foundation::{
    CFArray, CFAttributedString, CFDictionary, CFIndex, CFRange, CFRetained, CFString, CFType,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontSymbolicTraits, CTLine, CTRun, CTTypesetter,
    kCTFontAttributeName, kCTFontFamilyNameAttribute,
};

use crate::limits::{LABEL_HEIGHT, LABEL_LINE, LABEL_WIDTH};
use crate::stage::Weight;

/// The face Core Text draws a character in when no font on the system has it.
const LAST_RESORT: &str = "LastResort";

/// One family's shaping for the measure, on this thread.
pub(crate) struct Shaper {
    /// The family's faces at Core Text's default size, per weight.
    faces: [CFRetained<CTFont>; 2],
    /// Ascent and descent in ems, per weight.
    ems: [[f32; 2]; 2],
    /// The face at the last size asked, per weight, with that size's bits.
    sized: [Option<(u32, CFRetained<CTFont>)>; 2],
}

impl Shaper {
    /// A shaper for `family`, looked up by family name as DirectWrite's collection is, case
    /// aside; none when the system has no family of that name, since Core Text would otherwise
    /// substitute one without saying so. A family with no bold face is bold in its regular one,
    /// as DirectWrite takes the nearest weight.
    pub(crate) fn new(family: &str) -> Option<Self> {
        let name = CFString::from_str(family);
        // SAFETY: a constant Core Text exports.
        let key = unsafe { kCTFontFamilyNameAttribute };
        let attributes = CFDictionary::<CFString, CFString>::from_slices(&[key], &[&name]);
        // SAFETY: a dictionary of font attribute names to values, which the call copies.
        let descriptor = unsafe { CTFontDescriptor::with_attributes(attributes.as_opaque()) };
        // SAFETY: a descriptor that outlives the call, the default size and no matrix.
        let regular = unsafe { CTFont::with_font_descriptor(&descriptor, 0.0, ptr::null()) };
        // SAFETY: takes nothing.
        let found = unsafe { regular.family_name() }.to_string();
        if found.to_lowercase() != family.to_lowercase() {
            return None;
        }
        // SAFETY: no matrix, so the size and matrix stay.
        let bold = unsafe {
            regular.copy_with_symbolic_traits(
                0.0,
                ptr::null(),
                CTFontSymbolicTraits::TraitBold,
                CTFontSymbolicTraits::TraitBold,
            )
        }
        .unwrap_or_else(|| regular.clone());
        Some(Self {
            ems: [ems(&regular)?, ems(&bold)?],
            faces: [regular, bold],
            sized: [None, None],
        })
    }

    /// The size `text` takes at `size` logical pixels, as the Windows shaper measures: lines of
    /// ascent plus descent, as wide as the widest line unwrapped, trailing spaces included, but
    /// no wider than `wrap`, breaking within a word only when it can't fit a line. Text wider than
    /// [`LABEL_WIDTH`] wraps at it, text taller than [`LABEL_HEIGHT`] keeps the whole lines that
    /// fit, and a line past [`LABEL_LINE`] is refused. `text` breaks lines only at `\n`, as
    /// `units` leaves it.
    pub(crate) fn measure(
        &mut self,
        text: &[u16],
        size: f32,
        weight: Weight,
        wrap: Option<f32>,
    ) -> Option<[f32; 2]> {
        let line = self.line(weight, size);
        if !(line.is_finite() && line > 0.0 && line <= LABEL_LINE) {
            return None;
        }
        let font = self.font(weight, size);
        let attributed = attributed(text, &font)?;
        // SAFETY: an attributed string the typesetter keeps for as long as it lives.
        let typesetter = unsafe { CTTypesetter::with_attributed_string(&attributed) };
        let mut width = 0.0_f32;
        for range in paragraphs(text) {
            if range.length > 0 {
                width = width.max(span(&typesetter, range));
            }
        }
        let wrap = if width > LABEL_WIDTH {
            Some(wrap.map_or(LABEL_WIDTH, |wrap| wrap.min(LABEL_WIDTH)))
        } else {
            wrap
        };
        let mut lines = 0_u32;
        for range in paragraphs(text) {
            lines = lines.saturating_add(wrap.map_or(1, |wrap| broken(&typesetter, range, wrap)));
        }
        let lines = f32::from(u16::try_from(lines).ok()?);
        let kept = lines.min((LABEL_HEIGHT / line).floor()).max(1.0);
        Some([
            wrap.map_or(width, |wrap| wrap.min(width)),
            (line * kept).min(LABEL_HEIGHT),
        ])
    }

    /// One line's height at `size` logical pixels: the face's ascent plus descent.
    pub(crate) fn line(&self, weight: Weight, size: f32) -> f32 {
        let [ascent, descent] = self.ems[index(weight)];
        ascent * size + descent * size
    }

    /// Whether the system's cascade gives every character of `text` a font in `weight`, as
    /// GPUI's shaping finds a glyph for each: Core Text draws a missing one in its last-resort
    /// face without saying so. An empty text has no glyph, so it isn't covered.
    pub(crate) fn covers(&self, text: &[u16], weight: Weight) -> bool {
        if text.is_empty() {
            return false;
        }
        let Some(attributed) = attributed(text, &self.faces[index(weight)]) else {
            return false;
        };
        // SAFETY: an attributed string the line keeps for as long as it lives.
        let line = unsafe { CTLine::with_attributed_string(&attributed) };
        // SAFETY: takes nothing.
        let runs = unsafe { line.glyph_runs() };
        // SAFETY: a line's glyph runs are `CTRun`s.
        let runs = unsafe { CFRetained::cast_unchecked::<CFArray<CTRun>>(runs) };
        // SAFETY: a constant Core Text exports.
        let key = unsafe { kCTFontAttributeName };
        !runs.is_empty()
            && runs.iter().all(|run| {
                // SAFETY: takes nothing.
                let untyped = unsafe { run.attributes() };
                // SAFETY: a run's attributes are keyed by attribute name.
                let keyed = unsafe {
                    CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(untyped)
                };
                keyed
                    .get(key)
                    .and_then(|value| value.downcast::<CTFont>().ok())
                    .is_some_and(|font| {
                        // SAFETY: takes nothing.
                        unsafe { font.post_script_name() }.to_string() != LAST_RESORT
                    })
            })
    }

    /// `weight`'s face at `size`, kept for the next ask at the same size.
    fn font(&mut self, weight: Weight, size: f32) -> CFRetained<CTFont> {
        let at = index(weight);
        if let Some((bits, font)) = &self.sized[at]
            && *bits == size.to_bits()
        {
            return font.clone();
        }
        // SAFETY: no matrix and no attributes: the same face at `size`.
        let font =
            unsafe { self.faces[at].copy_with_attributes(f64::from(size), ptr::null(), None) };
        self.sized[at] = Some((size.to_bits(), font.clone()));
        font
    }
}

/// `text` in `font`, as Core Text lays it out. The string is a copy, let go with the caller's
/// last use of it.
fn attributed(text: &[u16], font: &CTFont) -> Option<CFRetained<CFAttributedString>> {
    let length = CFIndex::try_from(text.len()).ok()?;
    // SAFETY: `length` units that outlive the call, which copies them.
    let string = unsafe { CFString::with_characters(None, text.as_ptr(), length) }?;
    // SAFETY: a constant Core Text exports.
    let key = unsafe { kCTFontAttributeName };
    let font: &CFType = font;
    let attributes = CFDictionary::<CFString, CFType>::from_slices(&[key], &[font]);
    // SAFETY: a string and a dictionary of attribute names to values, which the call copies.
    unsafe { CFAttributedString::new(None, Some(&string), Some(attributes.as_opaque())) }
}

/// Each line `text` starts at a `\n`, without it.
fn paragraphs(text: &[u16]) -> impl Iterator<Item = CFRange> + '_ {
    let mut start = 0;
    text.split(|unit| *unit == u16::from(b'\n'))
        .map(move |paragraph| {
            let range = CFRange {
                location: start,
                length: paragraph.len().cast_signed(),
            };
            start += range.length + 1;
            range
        })
}

/// The width of `range` on one line, trailing spaces included.
fn span(typesetter: &CTTypesetter, range: CFRange) -> f32 {
    // SAFETY: a range inside the typesetter's string.
    let line = unsafe { typesetter.line(range) };
    // SAFETY: no answers asked but the width.
    narrow(unsafe { line.typographic_bounds(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) })
}

/// How many lines `range` takes at `wrap`. Core Text breaks between words, and inside a word
/// only where it can't fit a line, at a cluster, so a combining mark or an emoji sequence stays
/// whole.
fn broken(typesetter: &CTTypesetter, range: CFRange, wrap: f32) -> u32 {
    let end = range.location + range.length;
    let (mut at, mut lines) = (range.location, 1_u32);
    if range.length == 0 {
        return lines;
    }
    loop {
        // SAFETY: a start inside the typesetter's string.
        let step = unsafe { typesetter.suggest_line_break(at, f64::from(wrap)) };
        at += step.max(1);
        if at >= end {
            return lines;
        }
        lines += 1;
    }
}

/// A face's ascent and descent in ems. A face's metrics are whole design units, which Core Text
/// answers at a size in 16.16 fixed point, so each is rounded back to its units.
fn ems(font: &CTFont) -> Option<[f32; 2]> {
    // SAFETY: takes nothing.
    let size = unsafe { font.size() };
    // SAFETY: takes nothing.
    let units = unsafe { font.units_per_em() };
    // SAFETY: takes nothing.
    let ascent = unsafe { font.ascent() };
    // SAFETY: takes nothing.
    let descent = unsafe { font.descent() };
    let em = f64::from(units);
    let whole = |metric: f64| narrow((metric / size * em).round()) / narrow(em);
    (size.is_finite() && size > 0.0 && units > 0).then(|| [whole(ascent), whole(descent)])
}

/// A Core Text length as the stage's.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a label's lengths are bounded far inside f32"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

/// Where `weight`'s face is kept.
fn index(weight: Weight) -> usize {
    match weight {
        Weight::Regular => 0,
        Weight::Bold => 1,
    }
}
