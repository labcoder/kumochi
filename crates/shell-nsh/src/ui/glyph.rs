//! The shell's small line glyphs, drawn on canvas without the SVG image decoder.

use std::f32::consts::TAU;

use nsh_base::theme;
use nsh_core::canvas::{LineCap, LineJoin};
use nsh_core::element::{
    AdaptiveColor, CanvasView, IntoElement, Painter, ParentElement, Styled, canvas, color,
    computed, px, reduce_motion, view, when,
};
use nsh_core::geometry::{bounds, point, size};

use super::kumo::view::out_of_sight;

/// A window with an arrow out of it.
pub(crate) const AS_WINDOW: &str = "M9 4 H5 A2 2 0 0 0 3 6 V15 A2 2 0 0 0 5 17 H14 A2 2 0 0 0 16 15 V11 \
    M12 3 H17 V8 M17 3 L9.5 10.5";
/// Two cards, the front one crossed out.
pub(crate) const DISMISS_ONE: &str = "M4.5 6.5 H11.5 A2 2 0 0 1 13.5 8.5 V15.5 A2 2 0 0 1 11.5 17.5 H4.5 \
    A2 2 0 0 1 2.5 15.5 V8.5 A2 2 0 0 1 4.5 6.5 Z M6.5 3 H15 A2 2 0 0 1 17 5 V13.5 \
    M6 10 L10 14 M10 10 L6 14";
/// An arrow up.
pub(crate) const UP: &str = "M10 16.5 V3.5 M4.5 9 L10 3.5 L15.5 9";

const MARK_WIDTH: f32 = 1.2;

/// Strokes a path authored in a 20 by 20 box at the requested point size.
pub(crate) fn path(data: &str, side: f32, ink: AdaptiveColor) -> Painter {
    line(data, side, ink, 1.7)
}

/// [`path`] in a heavier line, for a glyph that leads what's beside it.
pub(crate) fn heavy(data: &str, side: f32, ink: AdaptiveColor) -> Painter {
    line(data, side, ink, 2.4)
}

fn line(data: &str, side: f32, ink: AdaptiveColor, width: f32) -> Painter {
    let scale = side / 20.0;
    pen(ink, width).scale(scale, scale).stroke_svg(data)
}

pub(crate) fn eye(shown: impl Fn() -> bool + 'static) -> CanvasView {
    const SIDE: f32 = 18.0;
    canvas(move || {
        let eye = path(
            "M1 10 Q10 -3 19 10 Q10 23 1 10 Z M13 10 A3 3 0 1 0 7 10 A3 3 0 1 0 13 10 Z",
            SIDE,
            theme().foreground,
        );
        if shown() {
            eye.stroke_svg("M2 2 L18 18")
        } else {
            eye
        }
    })
    .size(px(SIDE))
}

fn pen(ink: AdaptiveColor, width: f32) -> Painter {
    Painter::new()
        .stroke_style(color(ink))
        .line_width(width)
        .line_cap(LineCap::Round)
        .line_join(LineJoin::Round)
}

pub(crate) fn spinner() -> impl IntoElement {
    let arc = canvas(|| {
        pen(theme().secondary_foreground, MARK_WIDTH)
            .begin_path()
            .arc(7.0, 7.0, 5.0, 0.0, TAU * 0.75)
            .stroke()
    })
    .size(px(14.0));
    let unseen = out_of_sight();
    let rests = computed(move || reduce_motion() || unseen.get());
    view()
        .size(px(14.0))
        .child(when(move || rests.get(), {
            let still = arc.clone();
            move || still.clone()
        }))
        .child(when(
            move || !rests.get(),
            move || view().size(px(14.0)).animate_spin().child(arc.clone()),
        ))
}

/// An image: a framed sun over hills.
pub(crate) fn picture(ink: AdaptiveColor) -> Painter {
    pen(ink, MARK_WIDTH)
        .begin_path()
        .round_rect(
            bounds(point(px(1.5), px(2.5)), size(px(11.0), px(9.0))),
            px(1.5),
        )
        .stroke()
        .begin_path()
        .arc(4.7, 5.4, 0.9, 0.0, TAU)
        .stroke()
        .begin_path()
        .move_to(2.0, 10.0)
        .line_to(5.7, 7.4)
        .line_to(7.8, 9.0)
        .line_to(9.8, 7.5)
        .line_to(12.0, 9.4)
        .stroke()
}

/// A screen: a display on its stand.
pub(crate) fn screen(ink: AdaptiveColor) -> Painter {
    pen(ink, MARK_WIDTH)
        .begin_path()
        .round_rect(
            bounds(point(px(1.5), px(2.0)), size(px(11.0), px(7.5))),
            px(1.5),
        )
        .stroke()
        .begin_path()
        .move_to(7.0, 9.5)
        .line_to(7.0, 12.0)
        .move_to(4.5, 12.0)
        .line_to(9.5, 12.0)
        .stroke()
}

/// Takes something away.
pub(crate) fn cross(ink: AdaptiveColor) -> Painter {
    pen(ink, MARK_WIDTH)
        .begin_path()
        .move_to(3.5, 3.5)
        .line_to(10.5, 10.5)
        .move_to(10.5, 3.5)
        .line_to(3.5, 10.5)
        .stroke()
}
