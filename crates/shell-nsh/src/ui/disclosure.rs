//! The line that opens and closes what's under it, for NSH's `collapsible`.

use nsh_base::{ButtonElement, button, theme};
use nsh_core::element::{Accessible, ParentElement, Signal, Styled, px, relative, view};

use super::control::{Pressable, clear};
use super::text::caption;
use super::theme::{Size, length};

/// A button reading `line` after an arrow that says whether `open` holds, as a screen reader is
/// told too. `pressed` changes it.
pub(crate) fn trigger(
    line: String,
    open: Signal<bool>,
    pressed: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .accessibility_label(Some(line.clone().into()))
        .expanded(move || Some(open.get()))
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .px(px(6.0))
        .py(px(2.0))
        .max_w(relative(1.0))
        .pressable(clear, || theme().foreground)
        .on_press(pressed)
        .child(
            view()
                .accessibility_elements_hidden(true)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(caption(move || if open.get() { "▾" } else { "▸" }))
                .child(caption(line).flex_shrink(1.0).min_w(px(0.0))),
        )
}
