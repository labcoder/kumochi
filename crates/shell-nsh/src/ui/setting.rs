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
    /// Beside a narrower label, sharing the room left with it.
    Compact,
    /// Wrapping, and as wide as the room left for it on either line.
    Filling,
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

/// What a row says under its label, and the texts it always keeps room for there.
pub(crate) struct Notes {
    shown: View,
    kept: Vec<String>,
}

impl<E: IntoElement> From<E> for Notes {
    fn from(notes: E) -> Self {
        Self {
            shown: view().child(notes),
            kept: Vec::new(),
        }
    }
}

/// Notes as tall whatever the setting's save is doing. `status`, Saving… or why the choice wasn't
/// kept, shows in place of `resting`. A reason shows as "Not saved. Try again.", whole in the
/// tooltip and for screen readers, unless it is one of the texts the row has `kept` room for. A
/// save done within [`SAVING_AFTER`] changes nothing: what the notes said stays until it is
/// answered.
pub(crate) fn saving_notes(
    resting: impl IntoElement,
    status: impl Fn() -> Option<String> + 'static,
    kept: impl IntoIterator<Item = String>,
) -> Notes {
    let saving = catalog().get(Text::SettingsSaving);
    let mut kept: Vec<_> = kept.into_iter().collect();
    kept.push(catalog().get(Text::SettingsRowNotSaved));
    let whole = kept.clone();
    let told = computed(status);
    let status = signal(told.get_untracked());
    effect(move || {
        let told = told.get();
        if told.as_ref() == Some(&saving) {
            // The effect owns the wait, so an answer before its end drops it.
            drop(set_timeout(SAVING_AFTER, move || status.set(told)));
        } else {
            status.set(told);
        }
    });
    let reason = computed(move || {
        let saving = catalog().get(Text::SettingsSaving);
        status
            .get()
            .filter(|text| *text != saving && !whole.contains(text))
    });
    let resting = view()
        .style_when(move || status.with(Option::is_some), Styled::invisible)
        .accessibility_elements_hidden(move || status.with(Option::is_some))
        .child(resting);
    // The text stays mounted, so the first status changes one a screen reader already knows. A
    // reason too long to show is still what it says.
    let said = view()
        .accessibility_live_region(|| LiveRegion::Polite)
        .absolute()
        .inset_0()
        .overflow_hidden()
        .h(move || {
            if status.with(Option::is_some) {
                Length::Auto
            } else {
                px(0.0).into()
            }
        })
        .style_when(
            move || reason.with(Option::is_some),
            |style| style.opacity(0.0),
        )
        .child(caption(move || status.get().unwrap_or_default()));
    let whole = dynamic(move || {
        reason.get().map(|text| {
            let short = caption(catalog().get(Text::SettingsRowNotSaved));
            let seen = view().absolute().inset_0().tooltip(tooltip(text));
            seen.accessibility_elements_hidden(true).child(short)
        })
    });
    Notes {
        shown: view().child(resting).child(said).child(whole),
        kept,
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
    let Notes { shown, kept } = notes.into();
    let notes = shown.element_ref(&described);
    let named = view()
        .flex_1()
        .basis(label_min)
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .gap(px(2.0))
        .child(body(label));
    let named = if kept.is_empty() {
        named.child(notes)
    } else {
        let room = |text| {
            let room = caption(text).accessibility_elements_hidden(true);
            room.invisible().col_start(1).row_start(2)
        };
        named
            .grid()
            .grid_cols(1)
            .children(kept.into_iter().map(room))
            .child(notes.col_start(1).row_start(2).min_w(px(0.0)))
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
                .flex_grow(f32::from(matches!(placement, Placement::Compact)))
                .justify_end()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .max_w(relative(1.0))
                .style_when(
                    move || matches!(placement, Placement::Filling),
                    |style| style.flex_1().basis(px(280.0)),
                )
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
