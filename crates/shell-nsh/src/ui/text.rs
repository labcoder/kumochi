//! The app's text styles: body, muted, caption and heading, on the theme's type tokens.

use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{TextViewClasses, TextViewMenuItem, theme};
use nsh_core::element::{
    AccessibilityRole, Accessible, AdaptiveColor, AnyElement, FontWeight, IntoElement,
    IntoReactive, ParentElement, SharedString, Styled, font_scale, px, text, view,
};
use nsh_core::geometry::relative;

use super::theme::{Size, length};

pub(crate) fn link_classes() -> TextViewClasses {
    TextViewClasses {
        link: Some("text-info decoration-info transition-colors hover:bg-secondary active:bg-foreground/20 active:text-foreground focus-visible:bg-info focus-visible:text-primary-foreground".into()),
        ..TextViewClasses::default()
    }
}

pub(crate) fn link_menu(strings: &Strings) -> [TextViewMenuItem; 2] {
    [
        (TextViewMenuItem::OPEN_LINK, Text::ChatOpenLink),
        (TextViewMenuItem::COPY_LINK, Text::ChatCopyLink),
    ]
    .map(|(id, label)| TextViewMenuItem::new(id).with_label(strings.get(label)))
}

/// `words` no wider than what holds them: a word longer than that breaks between its characters,
/// where a text sized by its content would keep the word whole and run out of its column.
fn within(words: nsh_core::element::Text) -> nsh_core::element::Text {
    words.max_w(relative(1.0))
}

pub(crate) fn body(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    within(text(content))
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().foreground)
}

pub(crate) fn muted(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    within(text(content))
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
    within(text(content))
        .role(AccessibilityRole::Header)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(move || px(length(size, 20.0)))
        .line_height(move || px(length(leading, 26.0)))
        .text_color(|| theme().foreground)
}

/// `sentence` before its buttons in a row that wraps: it takes the room they leave, and they go
/// under it where that is less than a few words.
pub(crate) fn before_buttons(sentence: nsh_core::element::Text) -> nsh_core::element::Text {
    sentence
        .w(|| px(160.0 * font_scale()))
        .min_w(px(0.0))
        .flex_grow(1.0)
        .flex_shrink(1.0)
}

/// What a control's tooltip shows; a screen reader reads the control's own name.
// shortcut: macOS tooltips skip the focus; add a focus caption when the Mac shell comes.
pub(crate) fn tooltip(words: impl Into<SharedString>) -> AnyElement {
    let words = words.into();
    note(move || words.clone())
}

/// A Settings description, status or note: muted, at Paper's caption size.
pub(crate) fn caption(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    within(text(content))
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}

/// [`tooltip`] with words that change; with no words there is none.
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
