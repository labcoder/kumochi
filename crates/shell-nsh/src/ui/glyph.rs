//! Small line glyphs on a 14-point square, drawn in the ink they're given.

use std::f32::consts::TAU;

use nsh_base::theme;
use nsh_core::canvas::{LineCap, LineJoin};
use nsh_core::element::{
    AdaptiveColor, IntoElement, Painter, ParentElement, Styled, canvas, color, px, reduce_motion,
    view, when,
};
use nsh_core::geometry::{bounds, point, size};

pub(crate) fn pen(ink: AdaptiveColor) -> Painter {
    Painter::new()
        .stroke_style(color(ink))
        .line_width(1.2)
        .line_cap(LineCap::Round)
        .line_join(LineJoin::Round)
}

pub(crate) fn spinner() -> impl IntoElement {
    let arc = canvas(|| {
        pen(theme().secondary_foreground)
            .begin_path()
            .arc(7.0, 7.0, 5.0, 0.0, TAU * 0.75)
            .stroke()
    })
    .size(px(14.0));
    view()
        .size(px(14.0))
        .child(when(reduce_motion, {
            let still = arc.clone();
            move || still.clone()
        }))
        .child(when(
            || !reduce_motion(),
            move || view().size(px(14.0)).animate_spin().child(arc.clone()),
        ))
}

/// An image: a framed sun over hills.
pub(crate) fn picture(ink: AdaptiveColor) -> Painter {
    pen(ink)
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
    pen(ink)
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
    pen(ink)
        .begin_path()
        .move_to(3.5, 3.5)
        .line_to(10.5, 10.5)
        .move_to(10.5, 3.5)
        .line_to(3.5, 10.5)
        .stroke()
}
