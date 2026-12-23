//! A Settings row as Paper lays them out: the label and what it says under it on the left, the
//! control on the right, and a divider below.

use std::time::Duration;

use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, Element, ElementRef, Interactive, IntoElement, IntoReactive, ParentElement,
    SharedString, Styled, View, computed, dynamic, effect, element_ref, font_scale, px,
    set_timeout, signal, view,
};
use nsh_core::geometry::{Length, relative};
use nsh_core::{LiveRegion, Points};

use super::text::{body, caption, heading, tooltip};
use super::theme::Size;
use crate::words::catalog;

/// How long a save waits before its row says so, so that a quick one doesn't flicker.
const SAVING_AFTER: Duration = Duration::from_millis(200);

/// The narrowest a wrapping row's label column gets before its control takes the next line:
/// below it the title and notes break into word fragments.
const LABEL_MIN: f32 = 160.0;
const COMPACT_LABEL_MIN: f32 = 128.0;

/// A row named `label`, with `notes` (its description, status and errors) under the label. The
/// control is made with the notes' ref, for screen readers to read them after its name.
pub(crate) fn row<C: IntoElement>(
    label: impl IntoReactive<SharedString>,
    notes: impl Into<Notes>,
    control: impl FnOnce(ElementRef) -> C,
) -> View {
    row_with_placement(label, notes, Placement::Beside, control)
}

/// A row for a wide control in a narrow host: when the label column would fall below
/// [`LABEL_MIN`], the control takes its own line under the label instead of squeezing it.
pub(crate) fn wrapping_row<C: IntoElement>(
    label: impl IntoReactive<SharedString>,
    notes: impl Into<Notes>,
    control: impl FnOnce(ElementRef) -> C,
) -> View {
    row_with_placement(label, notes, Placement::Wrapping, control)
}

/// Where a row puts its control.
#[derive(Clone, Copy)]
pub(crate) enum Placement {
    /// Beside the label, or under it where larger text leaves the label too little room.
    Beside,
    Wrapping,
    Compact,
}

/// Whether text is larger than its usual size, where layouts wrap and stack.
pub(crate) fn large_text() -> bool {
    font_scale() > 1.0
}

/// The narrowest a label beside a control gets at larger text before the control goes under it.
pub(crate) fn large_text_label_min() -> Points {
    px(if large_text() { LABEL_MIN } else { 0.0 })
}

/// A one-line field's height: 36 points, and the line's own growth at larger text.
pub(crate) fn field_height() -> Points {
    px(16.0 + 20.0 * font_scale().max(1.0))
}

/// What a row says under its label, and the longest text it keeps room for there.
pub(crate) struct Notes {
    shown: View,
    room: Option<String>,
}

impl<E: IntoElement> From<E> for Notes {
    fn from(notes: E) -> Self {
        Self {
            shown: view().child(notes),
            room: None,
        }
    }
}

/// Notes as tall whatever the setting's save is doing. `status`, Saving… or why the choice wasn't
/// kept, shows in place of `resting`, in the room `room` takes or else the usual refusals. A
/// longer status shows as Settings not saved, whole in the tooltip and for screen readers. A save
/// done within [`SAVING_AFTER`] changes nothing: what the notes said stays until it is answered.
pub(crate) fn saving_notes(
    resting: impl IntoElement,
    status: impl Fn() -> Option<String> + 'static,
    room: Option<String>,
) -> Notes {
    let room = room.unwrap_or_else(|| catalog().get(Text::SettingsUnavailable));
    let most = room.chars().count();
    let told = computed(status);
    let status = signal(told.get_untracked());
    effect(move || {
        let told = told.get();
        if told.as_ref() == Some(&catalog().get(Text::SettingsSaving)) {
            // The effect owns the wait, so an answer before its end drops it.
            drop(set_timeout(SAVING_AFTER, move || status.set(told)));
        } else {
            status.set(told);
        }
    });
    let long = computed(move || status.get().filter(|text| text.chars().count() > most));
    let short = move || match long.get() {
        Some(_) => catalog().get(Text::SettingsNotSaved),
        None => status.get().unwrap_or_default(),
    };
    let resting = view()
        .style_when(move || status.with(Option::is_some), Styled::invisible)
        .child(resting);
    // The text stays mounted, so the first status changes one a screen reader already knows.
    let said = view()
        .accessibility_live_region(|| LiveRegion::Polite)
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .overflow_hidden()
        .h(move || {
            if status.with(Option::is_some) {
                Length::Auto
            } else {
                px(0.0).into()
            }
        })
        .child(caption(short));
    let whole = dynamic(move || {
        long.get().map(|text| {
            let whole = view().absolute().inset_0().accessible(true);
            whole.label(text.clone()).tooltip(tooltip(text))
        })
    });
    Notes {
        shown: view().child(resting).child(said).child(whole),
        room: Some(room),
    }
}

pub(crate) fn row_with_placement<C: IntoElement>(
    label: impl IntoReactive<SharedString>,
    notes: impl Into<Notes>,
    placement: Placement,
    control: impl FnOnce(ElementRef) -> C,
) -> View {
    let label_min = move || match placement {
        Placement::Beside => large_text_label_min(),
        Placement::Compact if font_scale() <= 1.0 => px(COMPACT_LABEL_MIN),
        _ => px(LABEL_MIN),
    };
    let wrapping = move || label_min() > Points::ZERO;
    let described = element_ref();
    let Notes { shown, room } = notes.into();
    let notes = shown.element_ref(&described);
    let named = view()
        .flex_1()
        .basis(label_min)
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .gap(px(2.0))
        .child(body(label));
    let named = match room {
        Some(room) => {
            let room = caption(room).accessibility_elements_hidden(true);
            named
                .grid()
                .grid_cols(1)
                .child(room.invisible().col_start(1).row_start(2))
                .child(notes.col_start(1).row_start(2).min_w(px(0.0)))
        }
        None => named.child(notes),
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(|| theme().border)
        .style_when(wrapping, |style| style.flex_wrap().gap_y(px(8.0)))
        .child(named)
        .child(
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .max_w(relative(1.0))
                .child(control(described)),
        )
}

/// Peer actions keep their order and move onto another line when space runs out.
pub(crate) fn action_strip() -> View {
    view().w_full().flex_row().flex_wrap().gap(px(8.0))
}

/// A Settings section's heading, as Paper sizes it. It stops growing before the rest of the text,
/// so that beside the sidebar the longest name keeps to one line in a panel of the usual width.
pub(crate) fn title(content: String) -> impl IntoElement {
    heading(content, Size::TextHeading, Size::LeadingHeading).max_font_size_multiplier(1.75)
}
