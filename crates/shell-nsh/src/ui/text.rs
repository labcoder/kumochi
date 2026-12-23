//! The app's text styles: body, muted, caption and heading, on the theme's type tokens.

use nsh_base::theme;
use nsh_core::element::{
    AccessibilityRole, Accessible, AdaptiveColor, AnyElement, FontWeight, IntoElement,
    IntoReactive, ParentElement, SharedString, Styled, px, text, view,
};

use super::theme::{Size, length};

pub(crate) fn body(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    text(content)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().foreground)
}

pub(crate) fn muted(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    text(content)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().muted_foreground)
}

pub(crate) fn muted_on_card() -> AdaptiveColor {
    let t = theme();
    AdaptiveColor::new(
        t.foreground.light.opacity(0.75),
        t.foreground.dark.opacity(0.85),
    )
}

pub(crate) fn heading(
    content: impl IntoReactive<SharedString>,
    size: Size,
    leading: Size,
) -> nsh_core::element::Text {
    text(content)
        .role(AccessibilityRole::Header)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(move || px(length(size, 20.0)))
        .line_height(move || px(length(leading, 26.0)))
        .text_color(|| theme().foreground)
}

/// What a control's tooltip shows; a screen reader reads the control's own name.
// shortcut: macOS tooltips skip the focus; add a focus caption when the Mac shell comes.
pub(crate) fn tooltip(words: impl Into<SharedString>) -> AnyElement {
    view()
        .accessibility_elements_hidden(true)
        .max_w(px(260.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(|| theme().border)
        .bg(|| theme().popover)
        .child(
            text(words.into())
                .text_size(|| px(length(Size::TextCaption, 12.0)))
                .line_height(|| px(length(Size::LeadingCaption, 16.0)))
                .text_color(|| theme().popover_foreground),
        )
        .into_element()
}

/// A Settings description, status or note: muted, at Paper's caption size.
pub(crate) fn caption(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    text(content)
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}
