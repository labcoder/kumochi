//! The Settings section list's tab: muted at rest, filled with `secondary` and in `foreground`
//! while its section shows.

use nsh_base::{TabElement, tab, theme};
use nsh_core::element::{Accessible, ComponentBuilder, ParentElement, Styled, px, text, view};

use super::control::{Pressable, clear};
use super::theme::{Size, length};

/// A section tab named `label`, selected while `selected` holds.
pub(crate) fn section_tab(
    label: String,
    selected: impl Fn() -> bool + Copy + 'static,
) -> TabElement {
    let ink = move || {
        if selected() {
            theme().foreground
        } else {
            theme().muted_foreground
        }
    };
    tab()
        .accessibility_label(Some(label.clone().into()))
        .selected(selected)
        .focusable(selected)
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .px(px(12.0))
        .py(px(8.0))
        .pressable(
            move || {
                if selected() {
                    theme().secondary
                } else {
                    clear()
                }
            },
            || theme().foreground,
        )
        .child(
            view().accessibility_elements_hidden(true).child(
                text(label)
                    .text_size(|| px(length(Size::TextBody, 14.0)))
                    .line_height(|| px(length(Size::LeadingBody, 20.0)))
                    .text_color(ink),
            ),
        )
}
