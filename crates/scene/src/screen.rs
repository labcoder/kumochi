//! The screen surface: what it admits, the brain's stamp, its stored form and its placement.
use crate::{
    Begin, Budget, ErrorCode, FieldPath, Op, Step, StepError,
    geom::Affine,
    limits::{MAX_SCREEN_LABEL_CHARS, MAX_SCREEN_MARKS, MAX_SCREEN_SCALE},
    record::{Anchor, HighlightStyle, ScreenDisplay, Surface, Target},
    text::{Bounded, Finite},
};
use std::num::NonZeroU16;

/// The box every stored screen mark carries in place of the model's: one the format accepts.
pub const PLACEHOLDER_BOX: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// A mark's stroke width, in logical pixels [designer's number].
pub const MARK_STROKE: f32 = 2.0;
/// The contrasting edge on each side of a mark's stroke, in logical pixels [designer's number].
pub const MARK_EDGE: f32 = 1.0;
/// A mark's default colour [designer's number].
pub const MARK_RGB: u32 = 0x006B_5CF0;
/// The colour of a mark's edge [designer's number].
pub const MARK_EDGE_RGB: u32 = 0x00FF_FFFF;
/// The colour a spotlight dims the rest of the screen with [designer's number].
pub const SPOTLIGHT_RGB: u32 = 0x000B_0B10;
/// Default space between the thing and its mark, in logical pixels [designer's number].
pub const MARK_PAD: f32 = 4.0;
/// Corner radius inside a box mark, in logical pixels [designer's number].
pub const MARK_RADIUS: f32 = 6.0;
/// Corner radius inside a ring around a large thing, in logical pixels [placeholder].
pub const RING_RADIUS: f32 = 12.0;
/// Longest padded side, in logical pixels, a ring still loops round [placeholder].
pub const RING_LOOP_MAX: f32 = 96.0;
/// Space between the thing and its underline, in logical pixels [designer's number].
pub const UNDERLINE_GAP: f32 = 2.0;
/// Space between the thing and the edge of its marker's wash, in logical pixels [designer's number].
pub const MARKER_PAD: f32 = 2.0;
/// Corner radius of a marker's wash, in logical pixels [designer's number].
pub const MARKER_RADIUS: f32 = 3.0;
/// Space between the thing and its spotlight's outline, in logical pixels [designer's number].
pub const SPOTLIGHT_PAD: f32 = 6.0;
/// Corner radius inside a spotlight's outline, in logical pixels [designer's number].
pub const SPOTLIGHT_RADIUS: f32 = 8.0;
/// An arrow's length from its tail to its tip, in logical pixels [placeholder].
pub const ARROW_LENGTH: f32 = 48.0;
/// An arrow head's length and its reach each side of the stroke's middle, in logical pixels: the
/// board's length and the designer's reach.
pub const ARROW_HEAD: [f32; 2] = [9.0, 5.0];
/// Space between a mark's outside and its label, in logical pixels [designer's number].
pub const LABEL_GAP: f32 = 6.0;
/// A label's leader stroke width, in logical pixels [placeholder].
pub const LEADER_STROKE: f32 = 1.0;
/// A label's inner padding, in logical pixels [placeholder].
pub const LABEL_PAD: [f32; 2] = [8.0, 5.0];

/// Whether `ch` only picks the form of the character before it: Unicode 17.0.0's
/// `Variation_Selector` (PropList.txt).
#[must_use]
pub fn variation_selector(ch: char) -> bool {
    matches!(ch, '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

/// Whether `ch` is one a screen label can't hold because it draws nothing.
#[must_use]
pub fn hidden_screen_label_char(ch: char) -> bool {
    // Unicode 17.0.0: keep variation selectors out of the Default_Ignorable_Code_Point ranges
    // (DerivedCoreProperties.txt).
    if variation_selector(ch) {
        return false;
    }
    ch.is_control()
        || matches!(
            ch,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{2029}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fff8}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
        // Interlinear annotations and Egyptian layout controls sit outside Default_Ignorable_Code_Point.
        || matches!(ch, '\u{fff9}'..='\u{fffb}' | '\u{13430}'..='\u{13442}')
}

/// What a screen scene's earlier steps put, as its admission counts them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenSeen {
    /// Highlights and callouts.
    pub marks: usize,
    /// Whether any highlight was put.
    pub highlighted: bool,
    /// Whether a spotlight was put.
    pub spotlit: bool,
}

impl ScreenSeen {
    /// Counts `op` as put.
    pub fn put(&mut self, op: &Op) {
        match op {
            Op::Highlight(mark) => {
                self.marks += 1;
                self.highlighted = true;
                self.spotlit |= mark.style == HighlightStyle::Spotlight;
            }
            Op::Callout(_) => self.marks += 1,
            _ => {}
        }
    }
}

/// Checks a step of a screen scene: only marks in Kumochi's own colour that never cover their
/// target, the marker's wash aside, are admitted. A highlight or callout targets a box or a mark,
/// and a label is one short line. Nothing else holds a position, so a box target is the only one.
/// A scene puts at most `MAX_SCREEN_MARKS`. A spotlight refuses every other highlight in its scene
/// and still allows callouts, which may sit under its dim; `seen` is what its earlier steps put.
/// # Errors
/// Returns `Unsupported` at the first other kind or field, at a written `color`, and at the
/// `style` of a spotlight beside another highlight or a highlight beside a spotlight,
/// `OverBudget(ScreenMarks)` at the mark past the cap, `OutOfRange` for a box outside the canvas
/// of `size`, and `LabelTooLong` for a label that is too long, breaks the line or contains
/// hidden formatting controls.
pub fn admit(step: &Step, size: [f32; 2], mut seen: ScreenSeen) -> Result<(), StepError> {
    let fail = |path, code| Err(StepError::in_step(&step.id, path, code));
    if !step.set.is_empty() {
        return fail(FieldPath::default().field("set"), ErrorCode::Unsupported);
    }
    for (index, op) in step.put.iter().enumerate() {
        let at = |field| FieldPath::default().field("put").index(index).field(field);
        let marked = |target: &Target| !matches!(target, Target::Anchor(Anchor::At(_)));
        let boxed = match op {
            Op::Highlight(mark) => Some(&mark.target),
            Op::Callout(label) => Some(&label.target),
            _ => None,
        };
        if let Some(Target::Box([x, y, width, height])) = boxed
            && (x.get() < 0.0
                || y.get() < 0.0
                || x.get() + width.get() > size[0]
                || y.get() + height.get() > size[1])
        {
            return fail(at("target"), ErrorCode::OutOfRange);
        }
        if let Op::Highlight(mark) = op
            && ((mark.style == HighlightStyle::Spotlight && seen.highlighted) || seen.spotlit)
        {
            return fail(at("style"), ErrorCode::Unsupported);
        }
        let refused = match op {
            Op::Highlight(mark) if mark.parent.is_some() => Some(at("in")),
            Op::Highlight(mark) if !marked(&mark.target) => Some(at("target")),
            Op::Highlight(mark) if mark.color.is_some() => Some(at("color")),
            Op::Callout(label) if label.color.is_some() => Some(at("color")),
            Op::Callout(label) if label.parent.is_some() => Some(at("in")),
            Op::Callout(label) if !marked(&label.target) => Some(at("target")),
            Op::Callout(label) if label.at.is_some() => Some(at("at")),
            Op::Callout(label) => {
                let text = label.text.as_str();
                if text.chars().count() > MAX_SCREEN_LABEL_CHARS
                    || text.chars().any(hidden_screen_label_char)
                {
                    return fail(at("text"), ErrorCode::LabelTooLong);
                }
                None
            }
            Op::Highlight(_) => None,
            _ => Some(FieldPath::default().field("put").index(index)),
        };
        if let Some(path) = refused {
            return fail(path, ErrorCode::Unsupported);
        }
        if seen.marks >= MAX_SCREEN_MARKS {
            return fail(
                FieldPath::default().field("put").index(index),
                ErrorCode::OverBudget(Budget::ScreenMarks),
            );
        }
        seen.put(op);
    }
    Ok(())
}

/// Checks the style fields a newly authored Screen step leaves to Kumochi.
/// Use at model ingress, not in shared admission or replay.
///
/// # Errors
/// Returns `Unsupported` at the first populated designer-owned field on a screen mark.
pub fn check_authored_style(step: &Step) -> Result<(), StepError> {
    for (index, op) in step.put.iter().enumerate() {
        let field = match op {
            Op::Highlight(mark) if mark.pad.is_some() => "pad",
            Op::Highlight(mark) if mark.opacity.is_some() => "opacity",
            Op::Callout(label) if label.opacity.is_some() => "opacity",
            _ => continue,
        };
        return Err(StepError::in_step(
            &step.id,
            FieldPath::default().field("put").index(index).field(field),
            ErrorCode::Unsupported,
        ));
    }
    Ok(())
}

/// Stamps a model's screen header with the picture's pixel size and the display it shows.
/// # Errors
/// Refuses another surface or a model-written display as `Unsupported`, and a written size other
/// than the picture's as `SizeNotPicture`.
pub fn stamp(
    begin: &mut Begin,
    picture: [u32; 2],
    display: ScreenDisplay,
) -> Result<(), StepError> {
    let fail = |field, code| Err(StepError::at(FieldPath::default().field(field), code));
    if begin.surface != Surface::Screen {
        return fail("surface", ErrorCode::Unsupported);
    }
    if begin.display.is_some() {
        return fail("display", ErrorCode::Unsupported);
    }
    let size = picture.map(|side| u16::try_from(side).map_or(f32::INFINITY, f32::from));
    let size = size.map(Finite::try_from);
    let (Ok(width), Ok(height)) = (size[0], size[1]) else {
        return fail("size", ErrorCode::OutOfRange);
    };
    if begin.size.is_some_and(|written| written != [width, height]) {
        return fail("size", ErrorCode::SizeNotPicture);
    }
    begin.size = Some([width, height]);
    begin.display = Some(display);
    Ok(())
}

/// The step as it may be stored: every box target replaced by [`PLACEHOLDER_BOX`].
/// # Panics
/// Never: the placeholder is finite and the step keeps its own number of operations.
#[must_use]
pub fn without_boxes(step: &Step) -> Step {
    let placeholder = || {
        Target::Box(
            PLACEHOLDER_BOX.map(|value| Finite::try_from(value).expect("placeholder is finite")),
        )
    };
    let put = step
        .put
        .iter()
        .map(|op| {
            let mut op = op.clone();
            match &mut op {
                Op::Highlight(mark) if matches!(mark.target, Target::Box(_)) => {
                    mark.target = placeholder();
                }
                Op::Callout(label) if matches!(label.target, Target::Box(_)) => {
                    label.target = placeholder();
                }
                _ => {}
            }
            op
        })
        .collect();
    Step {
        id: step.id.clone(),
        say: step.say.clone(),
        put: Bounded::new(put).expect("as many operations as the step's own"),
        set: step.set.clone(),
        remove: step.remove.clone(),
        start: step.start.clone(),
    }
}

/// Both logical placement scales and the stamped DPI, for physical clearances on screen.
pub(crate) fn scales(header: &Begin) -> Option<([f32; 2], NonZeroU16)> {
    let display = header
        .display
        .filter(|_| header.surface == Surface::Screen)?;
    logical_per_unit(display, header.size?.map(Finite::get))
}

/// Puts a screen canvas of `size` picture pixels on an overlay covering `overlay`, in the
/// overlay's logical pixels: `None` unless it is the display the picture was taken of.
#[must_use]
pub fn placement(display: ScreenDisplay, size: [f32; 2], overlay: ScreenDisplay) -> Option<Affine> {
    if display != overlay {
        return None;
    }
    let ([x, y], _) = logical_per_unit(display, size)?;
    Some(Affine([x, 0.0, 0.0, y, 0.0, 0.0]))
}

/// Logical pixels of `display` per canvas unit on each axis and the validated DPI.
pub(crate) fn logical_per_unit(
    display: ScreenDisplay,
    size: [f32; 2],
) -> Option<([f32; 2], NonZeroU16)> {
    let dpi = NonZeroU16::new(display.dpi.try_into().ok()?)?;
    let axis = |physical: u32, units: f32| {
        let physical = f32::from(u16::try_from(physical).ok()?);
        let scale = physical / units * 96.0 / f32::from(dpi.get());
        (units > 0.0 && scale > 0.0 && scale <= MAX_SCREEN_SCALE).then_some(scale)
    };
    let scale = [
        axis(display.size[0], size[0])?,
        axis(display.size[1], size[1])?,
    ];
    Some((scale, dpi))
}
