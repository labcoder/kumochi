//! The app's radio: one of a few choices side by side, a ring before its label that fills with a
//! `primary` dot while chosen, as Paper draws Theme and Backdrop.

use nsh_base::{RadioElement, radio, theme};
use nsh_core::element::{ParentElement, Styled, px, text, view};

use super::control::{Pressable, clear};
use super::theme::{Size, length};

/// A choice labelled `label`; `pick` runs when a person chooses it.
pub(crate) fn choice(
    label: String,
    checked: impl Fn() -> bool + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    pick: impl Fn() + 'static,
) -> RadioElement {
    let (ring, dot, dim) = (checked.clone(), checked.clone(), disabled.clone());
    let ink = move || {
        if dim() {
            theme().muted_foreground
        } else {
            theme().foreground
        }
    };
    radio()
        .checked(checked)
        .disabled(disabled)
        .on_change(move |_: &bool| pick())
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(6.0))
        .py(px(4.0))
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .pressable(clear, ink.clone())
        .child(
            view()
                .size(px(18.0))
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(move || {
                    if ring() {
                        theme().primary
                    } else {
                        theme().input
                    }
                })
                .child(
                    view()
                        .size(px(8.0))
                        .rounded_full()
                        .bg(move || if dot() { theme().primary } else { clear() }),
                ),
        )
        .child(
            text(label)
                .text_size(|| px(length(Size::TextBody, 14.0)))
                .line_height(|| px(length(Size::LeadingBody, 20.0)))
                .text_color(ink),
        )
}
