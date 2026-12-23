//! A question before something that can't be undone: a solid alert dialog over the window with
//! Cancel first, which takes the focus, and the destructive answer last.

use nsh_base::{dialog, theme};
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, ElementRef, Interactive, IntoElement, ParentElement,
    Styled, View, after_render, element_ref, px, relative, scroll, signal, view, watch_scroll,
};

use super::button::{Kind, action};
use super::control::{RING_REACH, focus_ring};
use super::setting::large_text;
use super::text::heading;
use super::theme::{Size, length};

/// Asks `title` with `body` under it. Escape and Cancel call `close`; the backdrop takes presses
/// and does nothing with them. `answer` is the destructive button's label, disabled while
/// `held`, and `confirm` takes its press.
pub(crate) fn question(
    title: String,
    body: impl IntoElement,
    answers: (String, String),
    held: impl Fn() -> bool + Clone + 'static,
    close: impl Fn() + Clone + 'static,
    confirm: impl Fn() + 'static,
) -> impl IntoElement {
    asking(
        Kind::Destructive,
        title,
        body,
        answers,
        held,
        close,
        confirm,
    )
}

/// [`question`] for something to agree to, whose answer destroys nothing.
pub(crate) fn agreement(
    title: String,
    body: impl IntoElement,
    answers: (String, String),
    held: impl Fn() -> bool + Clone + 'static,
    close: impl Fn() + Clone + 'static,
    agree: impl Fn() + 'static,
) -> impl IntoElement {
    asking(Kind::Primary, title, body, answers, held, close, agree)
}

fn asking(
    kind: Kind,
    title: String,
    body: impl IntoElement,
    answers: (String, String),
    held: impl Fn() -> bool + Clone + 'static,
    close: impl Fn() + Clone + 'static,
    confirm: impl Fn() + 'static,
) -> impl IntoElement {
    let cancel = element_ref();
    // Cancel takes the focus as the dialog mounts, so Enter or Space alone never confirms. Any later
    // and the dialog's first control has it until then, which scrolls a body that holds one to it.
    after_render(move || cancel.focus());
    dialog()
        .role(AccessibilityRole::AlertDialog)
        .label(title.clone())
        .close_on_escape(true)
        .close_on_backdrop_press(false)
        .on_cancel(close.clone())
        // And again as it opens, for a question that was hidden and shows again.
        .on_open(move || cancel.focus())
        .child(
            // As large as the window the question is in, the dock or the pop-out: `window()` is
            // only ever the dock's. In a row the card can be narrower than its content.
            view()
                .size_full()
                .flex_row()
                .items_center()
                .justify_center()
                .py(px(16.0))
                .bg(|| theme().background.opacity(0.6))
                .child(
                    // At most the window's height, less that margin.
                    answered(kind, title, body, answers, held, (cancel, close), confirm)
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .max_w(px(460.0))
                        .max_h(relative(1.0))
                        .rounded(|| px(length(Size::RadiusPopover, 14.0)))
                        .border_1()
                        .border_color(|| theme().border)
                        .bg(|| theme().popover),
                ),
        )
}

/// What a question holds, for the caller to bound: the body scrolls once there isn't room, and the
/// title and the buttons stay in reach however the copy wraps. The caller gives `cancel` the focus.
pub(crate) fn content(
    title: String,
    body: impl IntoElement,
    answers: (String, String),
    held: impl Fn() -> bool + Clone + 'static,
    cancel: (ElementRef, impl Fn() + 'static),
    confirm: impl Fn() + 'static,
) -> View {
    answered(
        Kind::Destructive,
        title,
        body,
        answers,
        held,
        cancel,
        confirm,
    )
}

fn answered(
    kind: Kind,
    title: String,
    body: impl IntoElement,
    (cancel_label, answer): (String, String),
    held: impl Fn() -> bool + Clone + 'static,
    (cancel, close): (ElementRef, impl Fn() + 'static),
    confirm: impl Fn() + 'static,
) -> View {
    let viewport = element_ref();
    let overflows = signal(false);
    watch_scroll(
        move || viewport.node(),
        move |event| {
            overflows
                .set(event.size.height > px(0.0) && event.content_size.height > event.size.height);
        },
    );
    view()
        .p(|| px(length(Size::PadPanel, 20.0)))
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(heading(title.clone(), Size::TextTitle, Size::LeadingTitle))
        .child(
            scroll()
                .element_ref(&viewport)
                .role(AccessibilityRole::Group)
                .label(title)
                .focusable(move || overflows.get())
                .focus_visible(focus_ring)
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
                    action(cancel_label.clone(), Kind::Secondary, || false, close)
                        .accessibility_label(cancel_label)
                        .element_ref(&cancel),
                )
                .child(action(answer.clone(), kind, held, confirm).accessibility_label(answer)),
        )
}
