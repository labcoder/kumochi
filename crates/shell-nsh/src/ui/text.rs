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
) -> impl IntoElement {
    text(content)
        .role(AccessibilityRole::Header)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(move || px(length(size, 20.0)))
        .line_height(move || px(length(leading, 26.0)))
        .text_color(|| theme().foreground)
}

/// A Settings description, status or note: muted, at Paper's caption size.
pub(crate) fn caption(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    text(content)
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}

/// A control's note, for its `tooltip`: what its accessible name says, so screen readers skip the
/// copy. With no words there is none.
pub(crate) fn note(words: impl Fn() -> SharedString + Clone + 'static) -> AnyElement {
    let shown = words.clone();
    view()
        .accessibility_elements_hidden(true)
        .max_w(px(260.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(|| theme().border)
        .bg(|| theme().popover)
        .style_with(move |s| if shown().is_empty() { s.hidden() } else { s })
        .child(
            text(words)
                .text_size(|| px(length(Size::TextCaption, 12.0)))
                .line_height(|| px(length(Size::LeadingCaption, 16.0)))
                .text_color(|| theme().popover_foreground),
        )
        .into_element()
}
