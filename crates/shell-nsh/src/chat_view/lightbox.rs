//! A diagram's picture over the dimmed chat, in the panel or window it was opened in. It closes
//! with that host's visit, so hiding the panel or leaving the conversation ends it.

use kumochi_shell_core::strings::Text;
use nsh_base::{dialog, theme};
use nsh_core::color::rgb;
use nsh_core::element::{
    AccessibilityRole, Accessible, AdaptiveColor, Element, Interactive, IntoElement, ParentElement,
    Signal, Styled, cleanup, computed, dynamic, effect, element_ref, pixel_ratio, provide_context,
    px, relative, scroll, signal, view,
};
use nsh_core::geometry::{Bounds, Points, Size as Extent};

use super::answer::picture::{BORDER, LARGER, PLATE, Screen, ask_on_screen, drawn, fit, ink};
use super::pictures::{Form, Opened, Shown};
use super::{Conversation, List};
use crate::ui::button::{Kind, compact, compact_height};
use crate::ui::control::focus_ring;
use crate::ui::theme::{Size, length};

/// The room around the view, and between Close and the picture.
const MARGIN: f32 = 16.0;
const GAP: f32 = 8.0;

/// The picture opened in `list`'s visit, if one is.
pub(super) fn lightbox(list: List) -> impl IntoElement {
    let pictures = list.conversation.pictures;
    let opened = computed(move || {
        let visit = list.visit.get()?;
        pictures.opened().filter(|opened| opened.visit == visit)
    });
    dynamic(move || opened.get().map(|opened| over(list, opened)))
}

/// While its owner lives, tells the pump that `visit` shows something over the chat. The pump takes
/// Esc while a drawing or Kumo's voice has it, and has this closed first.
pub(super) fn hold_escape(conversation: Conversation, visit: u64, close: impl Fn() + 'static) {
    conversation.chat.with(|chat| chat.expand(Some(visit)));
    cleanup(move || {
        // The conversation can be gone by the time this is.
        conversation.chat.try_with(|chat| {
            if chat.expanded() == Some(visit) {
                chat.expand(None);
            }
        });
    });
    effect(move || {
        conversation.version.get();
        if conversation.chat.with(|chat| chat.expanded()) != Some(visit) {
            close();
        }
    });
}

/// What the chat is dimmed with.
pub(super) fn dim() -> AdaptiveColor {
    theme().background.opacity(0.6)
}

fn over(list: List, opened: Opened) -> impl IntoElement {
    let Opened {
        visit,
        at,
        source,
        width,
    } = opened;
    let conversation = list.conversation;
    let pictures = conversation.pictures;
    let close = move || pictures.open(None);
    hold_escape(conversation, visit, close);
    provide_context(Screen {
        list: list.element,
        active: list.active,
    });

    let kind = source.kind;
    let form = computed(move || {
        (!pictures.stuck()).then_some(())?;
        Some(Form {
            fit: fit(width, pixel_ratio(), LARGER)?,
            ink: ink(kind),
            expanded: true,
        })
    });
    let frame = element_ref();
    ask_on_screen(frame, pictures, &source, form, computed(move || Some(at)));
    let shown = computed(move || pictures.shown(&source, form.get()));

    let strings = conversation.strings.get();
    let (plain, collapse) = (strings.get(Text::ChatDiagram), Text::ChatCollapse);
    let name = computed(move || {
        let title = shown.with(|shown| shown.as_ref().and_then(|shown| shown.title.clone()));
        title.unwrap_or_else(|| plain.clone())
    });
    let room = signal(Extent::<Points>::default());
    dialog()
        .label(move || name.get())
        .close_on_escape(true)
        .on_cancel(close)
        .child(
            view()
                .element_ref(&frame)
                .size_full()
                .items_center()
                .justify_center()
                .p(px(MARGIN))
                .bg(dim)
                .on_layout(move |bounds: &Bounds<Points>| room.set(bounds.size))
                // The pointer's alone: Esc and Close are the keyboard's and a screen reader's.
                .child(
                    view()
                        .absolute()
                        .inset_0()
                        .focusable(false)
                        .accessibility_elements_hidden(true)
                        .on_press(close),
                )
                .child(
                    view()
                        .flex_col()
                        .items_end()
                        .gap(px(GAP))
                        .max_w(relative(1.0))
                        .max_h(relative(1.0))
                        .child(
                            compact(strings.get(collapse), Kind::Secondary, || false)
                                .flex_shrink_0()
                                .on_press(close),
                        )
                        .child(dynamic(move || {
                            shown.get().map(|shown| plate(shown, name.get(), room))
                        })),
                ),
        )
}

/// The picture at its own size, on a plate no larger than what `room` leaves under Close. It scrolls
/// inside where it is larger, and Tab then stops at it so the arrow keys can move it.
fn plate(shown: Shown, name: String, room: Signal<Extent<Points>>) -> impl IntoElement {
    let ground = rgb(shown.ink.plate());
    let (picture, [width, height]) = drawn(shown, f32::INFINITY);
    // Worked out, not watched: a picture drawn again must stay a stop, or a Mac takes the focus off
    // it.
    let over =
        move |side: f32, room: f32| side / pixel_ratio() + 2.0 * (PLATE + BORDER) > room + 0.5;
    let wider = move || over(width, room.get().width.0 - 2.0 * MARGIN);
    let taller = move || {
        let above = compact_height().0 + GAP;
        over(height, room.get().height.0 - 2.0 * MARGIN - above)
    };
    let corner = || px(length(Size::RadiusCard, 10.0) - BORDER);
    let across = scroll()
        .horizontal()
        .overflow_hidden()
        .rounded(corner)
        .accessible(true)
        .role(AccessibilityRole::Image)
        .label(name.clone())
        .focusable(wider)
        .focus_visible(focus_ring)
        .child(view().p(px(PLATE)).child(picture.flex_shrink(0.0)));
    view()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .max_w(relative(1.0))
        .border(px(BORDER))
        .border_color(|| theme().border)
        .rounded(|| px(length(Size::RadiusCard, 10.0)))
        .bg(ground)
        .child(
            scroll()
                .rounded(corner)
                .role(AccessibilityRole::Group)
                .label(name)
                .focusable(taller)
                .focus_visible(focus_ring)
                .keep_content_mounted()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(across),
        )
}
