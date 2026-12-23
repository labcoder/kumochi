//! A question before something that can't be undone: a solid alert dialog over the window with
//! Cancel first, which takes the focus, and the destructive answer last.

use nsh_base::{dialog, theme};
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, IntoElement, Length, ParentElement, Styled,
    element_ref, px, scroll, view, window,
};

use super::button::{Kind, action};
use super::control::RING_REACH;
use super::setting::large_text;
use super::text::heading;
use super::theme::{Size, length};

/// Asks `title` with `body` under it. Escape and Cancel call `close`; the backdrop takes presses
/// and does nothing with them. `answer` is the destructive button's label, disabled while
/// `held`, and `confirm` takes its press.
pub(crate) fn question(
    title: String,
    body: impl IntoElement,
    (cancel_label, answer): (String, String),
    held: impl Fn() -> bool + Clone + 'static,
    close: impl Fn() + Copy + 'static,
    confirm: impl Fn() + 'static,
) -> impl IntoElement {
    let cancel = element_ref();
    dialog()
        .role(AccessibilityRole::AlertDialog)
        .label(title.clone())
        .close_on_escape(true)
        .close_on_backdrop_press(false)
        .on_cancel(close)
        // Cancel takes the focus first, so Enter or Space alone never confirms.
        .on_open(move || cancel.focus())
        .child(
            view()
                .size_full()
                .items_center()
                .justify_center()
                .bg(|| theme().background.opacity(0.6))
                .child(
                    // At most the window's height, less a margin: the body scrolls and the
                    // buttons stay in reach however the copy wraps.
                    view()
                        .max_w(px(460.0))
                        .max_h(|| Length::from(window().height - px(32.0)))
                        .p(|| px(length(Size::PadPanel, 20.0)))
                        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                        .rounded(|| px(length(Size::RadiusPopover, 14.0)))
                        .border_1()
                        .border_color(|| theme().border)
                        .bg(|| theme().popover)
                        .child(heading(title, Size::TextTitle, Size::LeadingTitle))
                        .child(
                            scroll()
                                .keep_content_mounted()
                                .flex_shrink(1.0)
                                .min_h(px(0.0))
                                .mx(px(-RING_REACH))
                                .child(view().px(px(RING_REACH)).child(body)),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .style_when(large_text, Styled::flex_wrap)
                                .justify_end()
                                .gap(px(8.0))
                                .child(
                                    action(cancel_label, Kind::Secondary, || false, close)
                                        .element_ref(&cancel),
                                )
                                .child(action(answer, Kind::Destructive, held, confirm)),
                        ),
                ),
        )
}
