//! The model chip and the picker it opens (Picker A): a search, the models grouped by connection
//! in a list that alone scrolls, and the picked model's levels beside it, at one fixed height. The
//! rules are shell-core's (`picker`); this draws the pump's `PickerShown` and reports presses.

use kumochi_protocol::message::Effort;
use kumochi_shell_core::picker::{Click, Key, connection_title, effort_name};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{PopoverEvent, popover, theme};
use nsh_core::element::{
    Accessible, Element, ElementRef, Interactive, IntoElement, KeyOptions, ParentElement,
    PressEvent, SharedString, Signal, Styled, View, each, effect, element_ref, on_key_with, px,
    scroll, text, view, when,
};
use nsh_core::keymap::When;
use nsh_core::overlay::Placement;
use nsh_core::{AccessibilityState, RevealOptions, ScrollAlignment};

use super::button::{Kind, compact};
use super::control::{clear, pressable_view};
use super::text::{caption, muted};
use super::theme::text_input;
use crate::platform::shell::chat::compose::Composer;
use crate::platform::shell::chat::pick::{ModelRow, ModelShown, PickInput, PickerShown};

/// The popover's one height, so it never grows or moves as the list filters.
const HEIGHT: f32 = 320.0;

/// The chip's words: the model and its level, or what to do without one.
pub(crate) fn chip_text(model: &ModelShown) -> String {
    let strings = Strings::english();
    match model {
        ModelShown::Unknown => strings.get(Text::ModelChoose),
        ModelShown::Model { name, effort: None } => name.clone(),
        ModelShown::Model {
            name,
            effort: Some(effort),
        } => format!("{name} · {}", strings.get(effort_name(*effort))),
        ModelShown::PickAnother => strings.get(Text::ModelPickAnother),
    }
}

/// The chip in the message box's second row; pressing it opens the picker above it.
pub(crate) fn model_chip(
    composer: Signal<Composer>,
    admitted: Signal<bool>,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    let (changed, keys) = (pick.clone(), pick.clone());
    let search_field = element_ref();
    let open = move || composer.with(|c| c.picker.is_some());
    let picker = popover()
        .open(move || Some(open()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(open, _) = event {
                changed(if *open {
                    PickInput::Open
                } else {
                    PickInput::Close
                });
            }
        })
        .on_open(move || search_field.focus())
        .placement(Placement::Top)
        .trigger(
            compact(
                move || SharedString::from(composer.with(|c| chip_text(&c.model))),
                Kind::Quiet,
                move || !admitted.get(),
            )
            .accessibility_label(move || {
                Some(SharedString::from(composer.with(|c| chip_text(&c.model))))
            }),
        )
        .child(content(composer, search_field, pick));
    view()
        .child(picker)
        .child(when(open, move || picker_keys(keys.clone())))
}

/// Binds the picker's keys while it's open. They come before the search field's own use of
/// them, which a view's key listener can't, and Esc taken here never reaches the panel.
fn picker_keys(pick: impl Fn(PickInput) + Clone + 'static) -> impl IntoElement {
    for (stroke, key) in [
        ("up", Key::Up),
        ("down", Key::Down),
        ("left", Key::Left),
        ("right", Key::Right),
        ("tab", Key::Tab),
        ("escape", Key::Escape),
    ] {
        let pick = pick.clone();
        on_key_with(
            stroke,
            KeyOptions {
                when: When::Always,
                repeat: matches!(key, Key::Up | Key::Down),
                ..KeyOptions::default()
            },
            move |_| pick(PickInput::Key(key)),
        );
    }
    view()
}

/// What the open picker shows through `read`; the default while it's closed.
fn shown<T: Default>(composer: Signal<Composer>, read: impl Fn(&PickerShown) -> T) -> T {
    composer.with(|c| c.picker.as_ref().map_or_default(read))
}

/// The search over the two sides.
fn content(
    composer: Signal<Composer>,
    search_field: ElementRef,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let (search, submit) = (pick.clone(), pick.clone());
    view()
        .w(px(440.0))
        .h(px(HEIGHT))
        .flex_col()
        .gap(px(8.0))
        .p(px(8.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(|| theme().border)
        .bg(|| theme().popover)
        .child(
            text_input()
                .label(strings.get(Text::ModelSearch))
                .placeholder(strings.get(Text::ModelSearch))
                .value(move || shown(composer, |p| p.query.clone()))
                .element_ref(&search_field)
                .on_change(move |query: &str| search(PickInput::Search(query.to_owned())))
                .on_submit(move |_: &str| submit(PickInput::Key(Key::Enter)))
                .h(px(32.0))
                .px(px(10.0))
                .rounded_md()
                .border_1()
                .border_color(|| theme().input),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .flex_row()
                .gap(px(8.0))
                .child(model_list(composer, pick.clone()))
                .child(level_list(composer, pick)),
        )
}

/// The models under their connections' headings: the only part that scrolls.
fn model_list(
    composer: Signal<Composer>,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    scroll()
        .flex_1()
        .min_h(px(0.0))
        .child(view().flex_col().child(each(
            move || shown(composer, |p| p.groups.clone()),
            |(connection, _)| *connection,
            move |group, _| {
                let pick = pick.clone();
                let connection = group.with_untracked(|(connection, _)| *connection);
                view()
                    .flex_col()
                    .pb(px(4.0))
                    .child(caption(
                        Strings::english().get(connection_title(connection)),
                    ))
                    .child(each(
                        move || group.with(|(_, rows)| rows.clone()),
                        |row| (row.place, row.name.clone()),
                        move |row, _| model_row(composer, row.get_untracked(), pick.clone()),
                    ))
            },
        )))
}

/// The picked model's levels, under Thinking; they never follow the pointer or the keys' place.
fn level_list(
    composer: Signal<Composer>,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    view()
        .w(px(132.0))
        .flex_col()
        .gap(px(2.0))
        .child(muted(Strings::english().get(Text::ModelThinking)))
        .child(each(
            move || shown(composer, |p| p.levels.clone()),
            |effort| Effort::ALL.iter().position(|level| level == effort),
            move |effort, _| level_row(composer, effort.get_untracked(), pick.clone()),
        ))
}

/// A model: ticked when picked, tinted while the keys are on it. A double-click picks and closes.
fn model_row(
    composer: Signal<Composer>,
    row: ModelRow,
    pick: impl Fn(PickInput) + 'static,
) -> impl IntoElement {
    let place = row.place;
    let picked = move || {
        composer.with(|c| {
            c.picker.as_ref().is_some_and(|p| {
                p.groups
                    .iter()
                    .flat_map(|(_, rows)| rows)
                    .any(|row| row.place == place && row.picked)
            })
        })
    };
    let highlighted = move || {
        composer.with(|c| {
            c.picker
                .as_ref()
                .is_some_and(|p| p.highlight == Some(place))
        })
    };
    let me = element_ref();
    let keyed = highlighted;
    effect(move || {
        if keyed() {
            me.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
        }
    });
    choice_row(row.name, picked, highlighted)
        .element_ref(&me)
        .on_press(move |event: &PressEvent| {
            pick(PickInput::Model(
                place,
                if event.clicks >= 2 {
                    Click::Double
                } else {
                    Click::Single
                },
            ));
        })
}

/// A level of the picked model: ticked when it's the picked level.
fn level_row(
    composer: Signal<Composer>,
    effort: Effort,
    pick: impl Fn(PickInput) + 'static,
) -> impl IntoElement {
    let picked =
        move || composer.with(|c| c.picker.as_ref().is_some_and(|p| p.level == Some(effort)));
    let highlighted = move || {
        composer.with(|c| {
            c.picker
                .as_ref()
                .is_some_and(|p| p.level_highlight == Some(effort))
        })
    };
    choice_row(
        Strings::english().get(effort_name(effort)),
        picked,
        highlighted,
    )
    .on_press(move || pick(PickInput::Level(effort)))
}

/// One row of either side: its name and, when picked, a tick. The keys' place is tinted; the
/// pointer's hover only shades it, so moving across never picks.
fn choice_row(
    name: String,
    picked: impl Fn() -> bool + Clone + 'static,
    highlighted: impl Fn() -> bool + Clone + 'static,
) -> View {
    let ticked = picked.clone();
    let row = view()
        .flex_row()
        .items_center()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .accessible(true)
        .accessibility_state(move || AccessibilityState {
            selected: picked(),
            ..AccessibilityState::default()
        })
        .label(name.clone())
        .child(text(name).flex_1())
        .child(text(move || {
            SharedString::from(if ticked() { "✓" } else { "" })
        }));
    pressable_view(
        row,
        move || {
            if highlighted() {
                theme().accent
            } else {
                clear()
            }
        },
        || theme().foreground,
    )
}
