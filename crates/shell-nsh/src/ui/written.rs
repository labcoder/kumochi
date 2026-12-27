//! A hold's reply being written out on the peek's card: one wrapped text, whose newest lines show
//! and which rolls up as each line fills. With reduced motion a line shows once it's whole, and
//! nothing moves.

use std::cell::Cell;

use kumochi_shell_core::presence::geometry::peek::{CARD_ROOM, CARD_TOP};
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::animation::Easing;
use nsh_core::element::{
    Accessible, Element, Interactive, Memo, ParentElement, Styled, View, animated_value, computed,
    effect, font_scale, px, reduce_motion, signal, text, view, when,
};
use nsh_core::{Bounds, Points};

use crate::platform::shell::PeekCopy;
use crate::ui::theme::{Size, length};
use crate::words::catalog;

const ROLL_MS: f32 = 160.0;

/// How many lines a reply takes on a card `grown` times its usual room, and whether the line under
/// it fits too.
pub(super) fn fit(copy: &PeekCopy, grown: f32) -> (f32, bool) {
    if copy.action.is_some() {
        return (1.0, false);
    }
    room(if copy.notice { 2 } else { 1 }, grown)
}

/// The same with `captions` lines under it and no button: two for a notice.
pub(super) fn room(captions: u8, grown: f32) -> (f32, bool) {
    let line = leading();
    let under = length(Size::LeadingCaption, 16.0) * font_scale() * f32::from(captions);
    let fits = |lines: f32, under: f32| lines * line + under <= CARD_ROOM * grown;
    if captions > 1 && !fits(2.0, under) {
        return (1.0, fits(1.0, under));
    }
    let lines = if fits(2.0, 0.0) { 2.0 } else { 1.0 };
    (lines, fits(lines, under))
}

fn leading() -> f32 {
    length(Size::LeadingBody, 20.0) * font_scale()
}

pub(super) fn lines(copy: Memo<PeekCopy>, grown: Memo<f32>) -> View {
    let height = signal(0.0_f32);
    let reply = computed(move || copy.with(|copy| copy.reply).unwrap_or_default());
    let room = computed(move || copy.with(|copy| fit(copy, grown.get())).0);
    // The lines that show, the last of them only once it's whole when nothing may move.
    let full = computed(move || {
        let lines = (height.get() / leading()).round();
        let writing = reduce_motion() && !reply.get().whole;
        lines - f32::from(writing)
    });
    let roll = animated_value(0.0);
    let last = Cell::new((0, 0.0_f32));
    effect(move || {
        let (before, up) = (
            reply.get().before,
            (room.get() - full.get()).min(0.0) * leading(),
        );
        let (was, from) = last.replace((before, up));
        if reduce_motion() || was != before || up > from {
            roll.set(up);
        } else if up < from {
            drop(roll.timing(up, ROLL_MS, Easing::EaseOut));
        }
    });
    let under = computed(move || {
        let (second, fits) = copy.with(|copy| (copy.second.clone(), fit(copy, grown.get()).1));
        let more = reply.get().before > 0 || full.get() > room.get();
        let line = if second.is_empty() && more {
            catalog().get(Text::PeekReplyMore)
        } else {
            second
        };
        (fits && !line.is_empty()).then_some(line)
    });
    let words = text(move || copy.with(|copy| copy.first.clone()))
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().foreground)
        .on_layout(move |frame: &Bounds<Points>| height.set(frame.size.height.0))
        .bind_translate_y(&roll);
    let speaking = computed(move || copy.with(|copy| copy.speaking));
    let caption = move || {
        text(move || under.get().unwrap_or_default())
            .absolute()
            .top(move || px(room.get() * leading()))
            .left(px(0.0))
            .right(px(0.0))
            .text_center()
            .text_size(|| px(length(Size::TextCaption, 12.0)))
            .line_height(|| px(length(Size::LeadingCaption, 16.0)))
            .text_color(|| theme().muted_foreground)
    };
    view()
        .absolute()
        .top(px(CARD_TOP))
        .left(px(12.0))
        .right(px(12.0))
        // A reader finds the reply here once written, and that Kumo is speaking it until then.
        .accessibility_elements_hidden(move || !reply.get().whole && !speaking.get())
        .child(
            view()
                .accessibility_elements_hidden(move || !reply.get().whole)
                .h(move || px(full.get().min(room.get()) * leading()))
                .overflow_hidden()
                .child(words),
        )
        .child(when(move || under.with(Option::is_some), caption))
}

#[cfg(test)]
#[path = "written_tests.rs"]
mod tests;
