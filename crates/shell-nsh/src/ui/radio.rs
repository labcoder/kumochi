//! The app's radio, as Paper draws Theme and Backdrop: one of a few choices side by side, each a
//! card over a ring that fills with a `primary` dot while chosen, and its label.

use nsh_base::{RadioElement, radio, theme};
use nsh_core::element::{
    Accessible, AdaptiveColor, ComponentBuilder, Element, IntoElement, IntoReactive, ParentElement,
    SharedString, Styled, View, computed, each, effect, element_ref, font_scale, px, signal, text,
    untracked, view,
};

use kumochi_shell_core::button::motion;
use kumochi_shell_core::strings::Text;
use nsh_core::geometry::auto;
use nsh_core::{PointerEvents, RevealOptions, ScrollAlignment};

use super::control::{clear, focus_ring, hovered, pressed};
use super::setting::large_text;
use super::text::caption;
use super::theme::{Size, length};
use crate::words::catalog;

/// The width a card asks for at larger text, taking the next line where it has less. At 100% it is
/// never narrower than its label.
const LARGE_TEXT_MIN: f32 = 160.0;

/// A choice drawn as `preview` in a card, its ring and `label` under it. The card is only a
/// picture: the radio keeps its name, role and checked state. Its edge turns `primary` while
/// chosen, it dims while the choice can't be made, and the pointer's tint stays inside it.
pub(crate) fn card(
    label: String,
    preview: impl IntoElement,
    checked: impl Fn() -> bool + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    pick: impl Fn() + 'static,
) -> RadioElement {
    let ink = ink(disabled.clone());
    let (edge, dim, off) = (checked.clone(), disabled.clone(), disabled.clone());
    // The pointer's tint over the picture: none while the choice can't be made.
    let tint = move || if off() { clear() } else { theme().foreground };
    let [x1, y1, x2, y2] = motion::EASE_OUT;
    chosen(checked.clone(), disabled, pick)
        .flex_1()
        .min_w(auto())
        .style_when(large_text, |style| {
            style.basis(px(LARGE_TEXT_MIN)).min_w(px(0.0))
        })
        .gap(px(8.0))
        .rounded(|| px(length(Size::RadiusCard, 12.0)))
        .group()
        .focus_visible(focus_ring)
        .child(
            view()
                .accessibility_elements_hidden(true)
                .h(px(64.0))
                .opacity(move || if dim() { 0.5_f32 } else { 1.0 })
                .overflow_hidden()
                .rounded(|| px(length(Size::RadiusCard, 12.0)))
                .border_2()
                .border_color(move || {
                    if edge() {
                        theme().primary
                    } else {
                        theme().border
                    }
                })
                .child(preview)
                .child(
                    view()
                        .absolute()
                        .size_full()
                        .pointer_events(|| PointerEvents::None)
                        .bg(clear)
                        .transition_colors()
                        .ease_bezier(x1, y1, x2, y2)
                        .duration(motion::HOVER_OUT_MS)
                        .group_hover(hovered(clear, tint.clone()))
                        .group_active(pressed(clear, tint)),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .style_when(|| !large_text(), Styled::whitespace_nowrap)
                .child(ring(checked).flex_shrink_0())
                .child(label_text(label, ink)),
        )
}

/// A choice on a line of its own in a list: its ring, `label`, and `notes` under it, which are its
/// description for screen readers. The system takes the focus from a disabled control, so one that
/// can no longer be made while it has the focus only dims until the focus leaves: a press on it does
/// nothing, and its name says it's unavailable. While it has the focus it's scrolled to when its
/// `place` in the list changes.
pub(crate) fn row(
    place: impl Fn() -> usize + 'static,
    label: impl Fn() -> String + Clone + 'static,
    notes: impl Fn() -> Vec<String> + 'static,
    checked: impl Fn() -> bool + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    pick: impl Fn() + 'static,
) -> RadioElement {
    let ink = ink(disabled.clone());
    let notes = computed(notes);
    // Level with the label's first line, however tall larger text makes it.
    let level = || px((length(Size::LeadingBody, 20.0) * font_scale().max(1.0) - 18.0) / 2.0);
    let radio = element_ref();
    let held = signal(false);
    radio.on_focus_in(move || held.set(true));
    radio.on_focus_out(move || held.set(false));
    effect(move || {
        place();
        if held.get_untracked() {
            radio.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
        }
    });
    let off = disabled.clone();
    let pick = move || {
        if !untracked(&off) {
            pick();
        }
    };
    let (name, off) = (label.clone(), disabled.clone());
    let name = move || {
        if held.get() && off() {
            catalog().with_model(Text::LocalUnavailable, &name())
        } else {
            name()
        }
    };
    chosen(checked.clone(), move || disabled() && !held.get(), pick)
        .element_ref(&radio)
        .accessibility_description(move || SharedString::from(notes.with(|notes| notes.join(" "))))
        .accessibility_label(move || Some(name().into()))
        .flex_row()
        .gap(px(10.0))
        .py(px(8.0))
        .focus_visible(focus_ring)
        .child(view().flex_shrink_0().pt(level).child(ring(checked)))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(label_text(label, ink))
                .child(each(
                    move || notes.get(),
                    Clone::clone,
                    |note, _| caption(note.get_untracked()),
                )),
        )
}

fn chosen(
    checked: impl Fn() -> bool + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    pick: impl Fn() + 'static,
) -> RadioElement {
    radio()
        .checked(checked)
        .disabled(disabled)
        .on_change(move |_: &bool| pick())
}

/// The label's colour: `foreground`, muted while the choice can't be made.
fn ink(
    disabled: impl Fn() -> bool + Clone + 'static,
) -> impl Fn() -> AdaptiveColor + Clone + 'static {
    move || {
        if disabled() {
            theme().muted_foreground
        } else {
            theme().foreground
        }
    }
}

/// The ring, filled with a `primary` dot while `checked` holds.
fn ring(checked: impl Fn() -> bool + Clone + 'static) -> View {
    let dot = checked.clone();
    view()
        .size(px(18.0))
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(move || {
            if checked() {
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
        )
}

fn label_text(
    label: impl IntoReactive<SharedString>,
    ink: impl Fn() -> AdaptiveColor + 'static,
) -> impl IntoElement {
    text(label)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(ink)
        .style_when(large_text, |style| style.flex_shrink(1.0).min_w(px(0.0)))
}
