//! A key drawn as a keycap, at the inline size that sits in a line of body text.

use nsh_base::theme;
use nsh_core::element::{FontWeight, ParentElement, Styled, View, px, text, view};

use super::theme::{Size, length};

/// Paper draws the inline keycap at 6, below the theme's smallest radius.
const RADIUS: f32 = 6.0;

pub(crate) fn keycap(label: String) -> View {
    view()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(RADIUS))
        .border_1()
        .border_b(px(2.0))
        .border_color(|| theme().input)
        .bg(|| theme().secondary)
        .child(
            text(label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(|| px(length(Size::TextKeycap, 11.0)))
                .line_height(|| px(length(Size::LeadingKeycap, 12.0)))
                .text_color(|| theme().foreground)
                .truncate(),
        )
}
