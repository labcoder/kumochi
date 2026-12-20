//! Core Text's layout of one label, for the measure and the label raster: a family checked to
//! exist, its line height per weight, and a font per weight at the last size asked. Every string,
//! typesetter and line made from a label is let go before the measure answers, and `shaped`'s
//! caller lets the lines it keeps go once it has drawn them.

use std::ptr;

use objc2_core_foundation::{
    CFArray, CFAttributedString, CFBoolean, CFDictionary, CFIndex, CFRange, CFRetained, CFString,
    CFType,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontSymbolicTraits, CTFontUIFontType, CTLine, CTLineTruncationType,
    CTRun, CTTypesetter, kCTFontAttributeName, kCTFontFamilyNameAttribute,
    kCTForegroundColorFromContextAttributeName,
};

use crate::stage::platform::Fit;
use crate::stage::{Align, Weight};

/// The face Core Text draws a character in when no font on the system has it.
const LAST_RESORT: &str = "LastResort";

/// The ellipsis a cut label's last line ends in.
const ELLIPSIS: [u16; 1] = [0x2026];

/// One label laid out as it was measured. The lines keep the label's text.
pub(crate) struct Shaped {
    /// The kept lines, top to bottom, each with where its pen starts in the box: across from the
    /// box's left edge, aligned in it, and down from its top to the line's baseline. A cut label's
    /// last line is followed by the ellipsis on the same baseline.
    pub(crate) lines: Vec<(CFRetained<CTLine>, [f32; 2])>,
    /// The measure's size.
    pub(crate) size: [f32; 2],
    /// Where the leftmost line starts in the box, after alignment.
    pub(crate) left: f32,
    /// The face's ascent at this size: where each line's baseline sits below its top.
    pub(crate) ascent: f32,
    /// Whether the page's width or height limited it: wrapped narrower than asked, cut, or
    /// taller than it.
    pub(crate) limited: bool,
}

/// One line of a label, as the wrap breaks it.
struct Row {
    /// Its characters, trailing spaces included.
    range: CFRange,
    /// Where its paragraph ends, before the `\n`.
    end: CFIndex,
}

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

    /// The system UI font's family as Core Text names it, which `new` finds by that name.
    pub(crate) fn system_family() -> Option<String> {
        // SAFETY: a UI font type, the default size and the user's language.
        let font =
            unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, 0.0, None) }?;
        // SAFETY: takes nothing.
        Some(unsafe { font.family_name() }.to_string())
    }

    /// The size `text` takes at `size` logical pixels, as the Windows shaper measures: lines of
    /// ascent plus descent, as wide as the widest line unwrapped, trailing spaces included, but
    /// no wider than `wrap`, breaking within a word only when it can't fit a line, fitted to the
    /// page as [`Fit`] has it. `text` breaks lines only at `\n`, as `units` leaves it.
    pub(crate) fn measure(
        &mut self,
        text: &[u16],
        size: f32,
        weight: Weight,
        wrap: Option<f32>,
    ) -> Option<[f32; 2]> {
        self.shaped(text, size, weight, wrap, Align::Left)
            .map(|shaped| shaped.size)
    }

    /// `text` laid out as `measure` sizes it, aligned by `align` in a box as wide as the wrap
    /// or, unwrapped, as the text. Each line's baseline is the face's ascent below its top and
    /// lines are spaced at the face's line, as the measure counts them. A cut label's last kept
    /// line runs on to its paragraph's end, cut to leave room in its cell, not the box, for the
    /// ellipsis drawn after it; the alignment box stays the wrap.
    pub(crate) fn shaped(
        &mut self,
        text: &[u16],
        size: f32,
        weight: Weight,
        wrap: Option<f32>,
        align: Align,
    ) -> Option<Shaped> {
        let line = self.line(weight, size);
        if !Fit::admits(line) {
            return None;
        }
        let font = self.font(weight, size);
        let string = attributed(text, &font)?;
        // SAFETY: an attributed string the typesetter keeps for as long as it lives.
        let typesetter = unsafe { CTTypesetter::with_attributed_string(&string) };
        let mut width = 0.0_f32;
        for range in paragraphs(text) {
            if range.length > 0 {
                width = width.max(span(&typesetter, range));
            }
        }
        let fit = Fit::new(line, width, wrap);
        let mut rows = Vec::new();
        for paragraph in paragraphs(text) {
            broken(&typesetter, paragraph, fit.wrap, &mut rows);
        }
        let kept = fit.kept(u32::try_from(rows.len()).ok()?)?;
        let limited = kept.cut || kept.capped || kept.clipped;
        let room = fit.wrap.unwrap_or(width);
        let flush = match align {
            Align::Left => 0.0,
            Align::Center => 0.5,
            Align::Right => 1.0,
        };
        let ascent = self.ems[index(weight)][0] * size;
        let mut lines = Vec::new();
        for (row, at) in rows.iter().zip(0_u16..) {
            let at = f32::from(at);
            if at >= kept.lines {
                break;
            }
            let down = ascent + at * line;
            if kept.cut && at + 1.0 >= kept.lines {
                let token = attributed(&ELLIPSIS, &font)?;
                // SAFETY: an attributed string the line keeps for as long as it lives.
                let token = unsafe { CTLine::with_attributed_string(&token) };
                let range = CFRange {
                    location: row.range.location,
                    length: row.end - row.range.location,
                };
                let cut = if range.length > 0 {
                    // SAFETY: a range inside the typesetter's string, not empty, so it isn't read
                    // as running to the string's end.
                    let rest = unsafe { typesetter.line(range) };
                    let short = f64::from(kept.size[0] - wide(&token));
                    // SAFETY: no token, so the line is cut short of the room the ellipsis takes.
                    unsafe { rest.truncated_line(short, CTLineTruncationType::End, None) }
                } else {
                    None
                };
                let ink = cut.as_deref().map_or(0.0, inked);
                let across = ((room - ink - wide(&token)) * flush).max(0.0);
                lines.extend(cut.map(|cut| (cut, [across, down])));
                lines.push((token, [across + ink, down]));
            } else if row.range.length > 0 {
                // SAFETY: a range inside the typesetter's string, not empty.
                let drawn = unsafe { typesetter.line(row.range) };
                let across = ((room - inked(&drawn)) * flush).max(0.0);
                lines.push((drawn, [across, down]));
            }
        }
        Some(Shaped {
            left: lines
                .iter()
                .map(|(_, [across, _])| *across)
                .fold(room * flush, f32::min),
            lines,
            size: kept.size,
            ascent,
            limited,
        })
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

/// `text` in `font`, as Core Text lays it out, drawn in the context's fill colour where a font
/// has no colours of its own. The string is a copy, let go with the caller's last use of it.
fn attributed(text: &[u16], font: &CTFont) -> Option<CFRetained<CFAttributedString>> {
    let length = CFIndex::try_from(text.len()).ok()?;
    // SAFETY: `length` units that outlive the call, which copies them.
    let string = unsafe { CFString::with_characters(None, text.as_ptr(), length) }?;
    // SAFETY: a constant Core Text exports.
    let key = unsafe { kCTFontAttributeName };
    // SAFETY: a constant Core Text exports.
    let colour = unsafe { kCTForegroundColorFromContextAttributeName };
    let font: &CFType = font;
    let attributes = CFDictionary::<CFString, CFType>::from_slices(
        &[key, colour],
        &[font, CFBoolean::new(true)],
    );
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

/// The width of `range` on one line, trailing spaces included; `range` isn't empty.
fn span(typesetter: &CTTypesetter, range: CFRange) -> f32 {
    // SAFETY: a range inside the typesetter's string.
    let line = unsafe { typesetter.line(range) };
    wide(&line)
}

/// A line's width, trailing spaces included.
fn wide(line: &CTLine) -> f32 {
    // SAFETY: no answers asked but the width.
    narrow(unsafe { line.typographic_bounds(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) })
}

/// A line's width without its trailing spaces, which hang past an alignment.
fn inked(line: &CTLine) -> f32 {
    // SAFETY: takes nothing.
    wide(line) - narrow(unsafe { line.trailing_whitespace_width() })
}

/// Appends the lines `paragraph` takes at `wrap`, or its one line unwrapped; an empty one takes
/// one empty line. Core Text breaks between words, and inside a word only where it can't fit a
/// line, at a cluster, so a combining mark or an emoji sequence stays whole.
fn broken(typesetter: &CTTypesetter, paragraph: CFRange, wrap: Option<f32>, rows: &mut Vec<Row>) {
    let end = paragraph.location + paragraph.length;
    let mut at = paragraph.location;
    loop {
        let step = match wrap {
            Some(wrap) if at < end => {
                // SAFETY: a start inside the typesetter's string.
                unsafe { typesetter.suggest_line_break(at, f64::from(wrap)) }.max(1)
            }
            _ => end - at,
        };
        rows.push(Row {
            range: CFRange {
                location: at,
                length: step.min(end - at),
            },
            end,
        });
        at += step;
        if at >= end {
            return;
        }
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
