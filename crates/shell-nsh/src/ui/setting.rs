//! A Settings row as Paper lays them out: the label and what it says under it on the left, the
//! control on the right, and a divider below.

use nsh_base::theme;
use nsh_core::element::{
    Element, ElementRef, IntoElement, IntoReactive, ParentElement, SharedString, Styled, View,
    element_ref, px, view,
};

use super::text::{body, heading};
use super::theme::Size;

/// The narrowest a wrapping row's label column gets before its control takes the next line:
/// below it the title and notes break into word fragments.
const LABEL_MIN: f32 = 160.0;

/// A row named `label`, with `notes` (its description, status and errors) under the label. The
/// control is made with the notes' ref, for screen readers to read them after its name.
pub(crate) fn row<C: IntoElement>(
    label: impl IntoReactive<SharedString>,
    notes: impl IntoElement,
    control: impl FnOnce(ElementRef) -> C,
) -> View {
    labeled_row(label, notes, control, Placement::Beside)
}

/// A row for a wide control in a narrow host: when the label column would fall below
/// [`LABEL_MIN`], the control takes its own line under the label instead of squeezing it.
pub(crate) fn wrapping_row<C: IntoElement>(
    label: impl IntoReactive<SharedString>,
    notes: impl IntoElement,
    control: impl FnOnce(ElementRef) -> C,
) -> View {
    labeled_row(label, notes, control, Placement::Wrapping)
}

/// Where a row puts its control.
#[derive(Clone, Copy)]
enum Placement {
    Beside,
    Wrapping,
}

fn labeled_row<C: IntoElement>(
    label: impl IntoReactive<SharedString>,
    notes: impl IntoElement,
    control: impl FnOnce(ElementRef) -> C,
    placement: Placement,
) -> View {
    let wrapping = matches!(placement, Placement::Wrapping);
    let described = element_ref();
    let row = view()
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(|| theme().border);
    let row = if wrapping {
        row.flex_wrap().gap_y(px(8.0))
    } else {
        row
    };
    row.child(
        view()
            .flex_1()
            .min_w(px(if wrapping { LABEL_MIN } else { 0.0 }))
            .gap(px(2.0))
            .child(body(label))
            .child(view().element_ref(&described).child(notes)),
    )
    .child(
        view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(control(described)),
    )
}

/// Peer actions keep their order and move onto another line when space runs out.
pub(crate) fn action_strip() -> View {
    view().w_full().flex_row().flex_wrap().gap(px(8.0))
}

/// A Settings section's heading, as Paper sizes it.
pub(crate) fn title(content: String) -> impl IntoElement {
    heading(content, Size::TextHeading, Size::LeadingHeading)
}
