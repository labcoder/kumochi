//! The model chip and the picker it opens (Picker A): a search, the models grouped by connection
//! and the picked model's levels beside them, each in its own scroll, at one fixed height that only
//! a short window lowers, at larger text. The rules are shell-core's (`picker`); this draws the pump's `PickerShown` and reports presses.

use kumochi_protocol::message::Effort;
use kumochi_shell_core::picker::{Click, Key, connection_title, effort_name};
use kumochi_shell_core::strings::Text;
use nsh_base::{PopoverEvent, popover, theme};
use nsh_core::element::{
    Accessible, Element, ElementRef, Interactive, IntoElement, KeyOptions, Length, Memo,
    ParentElement, PressEvent, SharedString, Styled, View, each, effect, element_ref, font_scale,
    on_key_with, px, scroll, text, view, when, window,
};
use nsh_core::geometry::auto;
use nsh_core::keymap::When;
use nsh_core::overlay::{DEFAULT_SNAP_TO_WINDOW_MARGIN as EDGES, Placement};
use nsh_core::{AccessibilityState, EllipsizeMode, RevealOptions, ScrollAlignment};

use kumochi_shell_core::button::Size as ButtonSize;

use super::button::{Kind, compact, cut_to_fit, growing};
use super::control::{clear, focus_ring, pressable_view};
use super::setting::{field_height, large_text};
use super::text::{caption, muted};
use super::theme::text_input;
use crate::platform::shell::chat::pick::{ChipShown, ModelRow, ModelShown, PickInput, PickerShown};
use crate::words::catalog;

/// The popover's one height, so it never grows or moves as the list filters.
const HEIGHT: f32 = 320.0;

/// The chip's words: the model and its level, or what to do without one.
pub(crate) fn chip_text(model: &ModelShown) -> String {
    let strings = catalog();
    match model {
        ModelShown::Unknown | ModelShown::Checking => strings.get(Text::ModelChoose),
        ModelShown::Model { name, effort: None } => name.clone(),
        ModelShown::Model {
            name,
            effort: Some(effort),
        } => strings.model_effort(name, *effort),
        ModelShown::PickAnother => strings.get(Text::ModelPickAnother),
    }
}

/// What the chip says to assistive technology: its words, or that it's still Checking.
fn chip_label(model: &ModelShown) -> String {
    match model {
        ModelShown::Checking => catalog().get(Text::ModelChecking),
        model => chip_text(model),
    }
}

/// The chip's height at larger text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChipHeight {
    /// Its row's, as in the message box, where the label is cut to fit.
    Row,
    /// What its label takes.
    Label,
}

/// The chip, in the message box's second row or on Settings › Models; pressing it opens the
/// picker at `placement`. It can't be pressed while read-only. Both hosts draw one projection, so
/// only an `admitted` host shows its picker.
pub(crate) fn model_chip(
    chip: Memo<ChipShown>,
    admitted: impl Fn() -> bool + Copy + 'static,
    placement: Placement,
    height: ChipHeight,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    let (changed, keys) = (pick.clone(), pick.clone());
    let search_field = element_ref();
    let open = move || admitted() && chip.with(|c| c.picker.is_some());
    let words = move || SharedString::from(chip.with(|c| chip_text(&c.model)));
    let off = move || !admitted() || chip.with(|c| c.read_only);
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
        .placement(placement)
        .trigger(
            if height == ChipHeight::Label {
                growing(compact(words, Kind::Quiet, off), ButtonSize::Compact)
            } else {
                // The level ends the label, so the cut is in the middle.
                cut_to_fit(
                    words,
                    Kind::Quiet,
                    ButtonSize::Compact,
                    EllipsizeMode::Middle,
                    off,
                )
            }
            .accessibility_label(move || {
                Some(SharedString::from(chip.with(|c| chip_label(&c.model))))
            }),
        )
        .child(content(chip, search_field, pick));
    view()
        .flex_shrink(1.0)
        .min_w(px(0.0))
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
fn shown<T: Default>(chip: Memo<ChipShown>, read: impl Fn(&PickerShown) -> T) -> T {
    chip.with(|c| c.picker.as_ref().map_or_default(read))
}

/// The search over the two sides.
fn content(
    chip: Memo<ChipShown>,
    search_field: ElementRef,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let (search, submit) = (pick.clone(), pick.clone());
    view()
        .w(px(440.0))
        .h(px(HEIGHT))
        .max_w(|| Length::from(window().width - EDGES * 2.0))
        .max_h(|| Length::from(window().height - EDGES * 2.0))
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
                .value(move || shown(chip, |p| p.query.clone()))
                .element_ref(&search_field)
                .on_change(move |query: &str| search(PickInput::Search(query.to_owned())))
                .on_submit(move |_: &str| submit(PickInput::Key(Key::Enter)))
                .h(|| field_height() - px(4.0))
                .px(px(10.0))
                .rounded_md()
                .border_1()
                .border_color(|| theme().input)
                .focus_visible(focus_ring),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .flex_row()
                .gap(px(8.0))
                .child(model_list(chip, pick.clone()))
                .child(level_list(chip, pick)),
        )
}

/// The models under their connections' headings, scrolling on their own.
fn model_list(
    chip: Memo<ChipShown>,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    let entry = pick.clone();
    scroll().flex_1().min_h(px(0.0)).child(
        view()
            .flex_col()
            .child(when(
                move || shown(chip, |p| p.default.is_some()),
                move || default_row(chip, entry.clone()),
            ))
            .child(each(
                move || shown(chip, |p| p.groups.clone()),
                |(connection, _)| *connection,
                move |group, _| {
                    let pick = pick.clone();
                    let connection = group.with_untracked(|(connection, _)| *connection);
                    view()
                        .flex_col()
                        .pb(px(4.0))
                        .child(caption(catalog().get(connection_title(connection))))
                        .child(each(
                            move || group.with(|(_, rows)| rows.clone()),
                            |row| (row.place, row.name.clone()),
                            move |row, _| model_row(chip, row.get_untracked(), pick.clone()),
                        ))
                },
            )),
    )
}

/// The picked model's levels, under Thinking, scrolling where larger text needs it; they never
/// follow the pointer or the models' place.
fn level_list(
    chip: Memo<ChipShown>,
    pick: impl Fn(PickInput) + Clone + 'static,
) -> impl IntoElement {
    scroll()
        .w(|| px(132.0 * font_scale().clamp(1.0, 1.5)))
        .flex_shrink_0()
        .min_h(px(0.0))
        .child(
            view()
                .flex_col()
                .gap(px(2.0))
                .child(muted(catalog().get(Text::ModelThinking)))
                .child(each(
                    move || shown(chip, |p| p.levels.clone()),
                    |effort| Effort::ALL.iter().position(|level| level == effort),
                    move |effort, _| level_row(chip, effort.get_untracked(), pick.clone()),
                )),
        )
}

/// A model: ticked when picked, tinted while the keys are on it. A double-click picks and closes.
fn model_row(
    chip: Memo<ChipShown>,
    row: ModelRow,
    pick: impl Fn(PickInput) + 'static,
) -> impl IntoElement {
    let place = row.place;
    let picked = move || {
        chip.with(|c| {
            c.picker.as_ref().is_some_and(|p| {
                p.groups
                    .iter()
                    .flat_map(|(_, rows)| rows)
                    .any(|row| row.place == place && row.picked)
            })
        })
    };
    let highlighted = move || {
        chip.with(|c| {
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

/// A chat's Use the default, above the models: ticked while the chat follows the default, with
/// the default's model and level under it.
fn default_row(chip: Memo<ChipShown>, pick: impl Fn(PickInput) + 'static) -> impl IntoElement {
    let entry = move || shown(chip, |p| p.default.clone());
    let highlighted = move || entry().is_some_and(|(entry, _)| entry.highlighted);
    let me = element_ref();
    effect(move || {
        if highlighted() {
            me.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
        }
    });
    view()
        .flex_col()
        .pb(px(4.0))
        .child(
            choice_row(
                catalog().get(Text::ModelUseDefault),
                move || entry().is_some_and(|(entry, _)| entry.ticked),
                highlighted,
            )
            .element_ref(&me)
            .on_press(move || pick(PickInput::UseDefault)),
        )
        .child(view().px(px(8.0)).child(caption(move || {
            SharedString::from(entry().map_or_default(|(_, line)| chip_text(&line)))
        })))
}

/// A level of the picked model: ticked when it's the picked level.
fn level_row(
    chip: Memo<ChipShown>,
    effort: Effort,
    pick: impl Fn(PickInput) + 'static,
) -> impl IntoElement {
    let picked = move || chip.with(|c| c.picker.as_ref().is_some_and(|p| p.level == Some(effort)));
    let highlighted = move || {
        chip.with(|c| {
            c.picker
                .as_ref()
                .is_some_and(|p| p.level_highlight == Some(effort))
        })
    };
    let me = element_ref();
    effect(move || {
        if highlighted() {
            me.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
        }
    });
    choice_row(catalog().get(effort_name(effort)), picked, highlighted)
        .element_ref(&me)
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
        .style_when(large_text, |style| style.h(auto()).min_h(px(28.0)))
        .px(px(8.0))
        .rounded(px(6.0))
        .text_color(|| theme().popover_foreground)
        .accessible(true)
        .accessibility_state(move || AccessibilityState {
            selected: picked(),
            ..AccessibilityState::default()
        })
        .label(name.clone())
        .child(text(name).flex_1().min_w(px(0.0)))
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
        || theme().popover_foreground,
    )
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{ConnectionKind, ModelChoice, ModelInfo, ModelName, ModelSlug};
    use kumochi_shell_core::picker::Picker;
    use kumochi_shell_core::settings::Settings;
    use nsh_core::element::{Component, Environment, NoEvent, Root, Scope};
    use nsh_core::platform::Idiom;
    use nsh_core::tailwind::state::HOVERED;
    use nsh_core::{ApproxTextEngine, Core, MountItem, Points, Size};

    use super::*;
    use crate::platform::shell::chat::pick::chip_shown;
    use crate::ui::theme::{Look, appearance, tokens};

    struct Choices;

    impl Component for Choices {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            view()
                .flex_col()
                .child(choice_row("Normal".into(), || false, || false))
                .child(choice_row("Highlighted".into(), || false, || true))
                .child(choice_row("Selected".into(), || true, || false))
        }
    }

    /// The panel and the pop-out, each with a chip on the one open picker the pump projects;
    /// only the pop-out is admitted, as while Chat shows as a window.
    struct TwoHosts;

    impl Component for TwoHosts {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let chip = nsh_core::element::computed(|| ChipShown {
                picker: Some(PickerShown {
                    query: String::new(),
                    groups: vec![(
                        ConnectionKind::ChatGpt,
                        (1..=48)
                            .map(|place| ModelRow {
                                place,
                                name: format!("Model {place}"),
                                picked: false,
                            })
                            .collect(),
                    )],
                    highlight: None,
                    levels: Vec::new(),
                    level: None,
                    level_highlight: None,
                    default: None,
                }),
                ..ChipShown::default()
            });
            view()
                .flex_col()
                .child(model_chip(
                    chip,
                    || false,
                    Placement::Top,
                    ChipHeight::Row,
                    |_| (),
                ))
                .child(model_chip(
                    chip,
                    || true,
                    Placement::Top,
                    ChipHeight::Row,
                    |_| (),
                ))
        }
    }

    fn model(slug: &str, name: &str) -> ModelInfo {
        ModelInfo {
            slug: ModelSlug::new(slug).expect("slug"),
            display_name: ModelName::new(name).expect("name"),
            supported_efforts: None,
        }
    }

    /// An open picker searched for a name that an API key and Claude Code both offer.
    struct SharedName;

    impl Component for SharedName {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let chip = nsh_core::element::computed(|| {
                let mut settings = Settings::default();
                settings.set_models(ConnectionKind::ChatGpt, vec![model("gpt-a", "Luna")]);
                settings.set_models(
                    ConnectionKind::AnthropicKey,
                    vec![
                        model("claude-haiku", "Claude Haiku"),
                        model("claude-opus", "Claude Opus"),
                    ],
                );
                settings.set_models(
                    ConnectionKind::ClaudeCode,
                    vec![model("haiku", "Claude Haiku")],
                );
                let mut picker = Picker::open(&settings, None);
                picker.search(&settings, "claude");
                chip_shown(&settings, Some(&picker))
            });
            model_chip(chip, || true, Placement::Top, ChipHeight::Row, |_| ())
        }
    }

    fn mounted<C: Component<Props = ()>>() -> (Core<ApproxTextEngine>, Vec<MountItem>) {
        let window = Size::new(Points(920.0), Points(720.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            window,
            idiom: Idiom::Desktop,
            ..Environment::default()
        });
        core.set_tokens(tokens().expect("product theme"));
        core.set_tree_order_tracking(true);
        core.mount_root(&Root::new::<C>(|| ()));
        let mut items = core.commit().expect("the chips mounted").items;
        for _ in 0..64 {
            if !core.has_paced_mounts() {
                break;
            }
            items.extend(core.commit().into_iter().flat_map(|batch| batch.items));
        }
        assert!(!core.has_paced_mounts(), "the model list settles");
        (core, items)
    }

    /// Each request on a key is billed, so its rows sit under the key's name, apart from the same
    /// model through Claude Code.
    #[test]
    fn a_billed_keys_rows_name_the_key() {
        let (_core, items) = mounted::<SharedName>();
        let rows = [
            "Anthropic API key",
            "Claude Haiku",
            "Claude Opus",
            "Via Claude Code",
            "Claude Haiku",
        ];
        let order = items.iter().rev().find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order),
            _ => None,
        });
        let said: Vec<_> = (order.expect("the order on screen").iter())
            .filter_map(|node| {
                items.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if id == node => Some(text.text.as_str()),
                    _ => None,
                })
            })
            .filter(|words| *words == "Luna" || rows.contains(words))
            .collect();
        assert_eq!(said, rows);
    }

    /// The tick is on the picked connection's row alone, where another offers the same model, and
    /// stays with it when a catalog comes again in another order.
    #[test]
    fn catalog_arrival_does_not_order_providers_or_change_the_checked_model() {
        use ConnectionKind::{AnthropicKey, ChatGpt, ClaudeCode};
        let row = |slug| model(slug, slug);
        let mut settings = Settings::default();
        settings.set_models(ClaudeCode, vec![row("shared")]);
        settings.set_models(ChatGpt, vec![row("z-first"), row("shared")]);
        settings.set_models(AnthropicKey, vec![row("key")]);
        let choice = ModelChoice {
            model: row("shared").slug,
            effort: Effort::Low,
            connection: ChatGpt,
        };
        let picker = Picker::open(&settings, Some(choice));
        let shown = |settings: &Settings| -> Vec<_> {
            let groups = chip_shown(settings, Some(&picker))
                .picker
                .expect("open")
                .groups;
            (groups.into_iter())
                .flat_map(|(connection, rows)| rows.into_iter().map(move |row| (connection, row)))
                .map(|(connection, row)| (connection, row.name, row.picked))
                .collect()
        };
        let mut rows = [
            (ChatGpt, "z-first", false),
            (ChatGpt, "shared", true),
            (AnthropicKey, "key", false),
            (ClaudeCode, "shared", false),
        ]
        .map(|(connection, name, picked)| (connection, name.to_owned(), picked));
        assert_eq!(shown(&settings), rows);

        settings.set_models(ChatGpt, vec![row("z-first"), row("shared")]);
        assert_eq!(shown(&settings), rows);

        settings.set_models(ChatGpt, vec![row("shared"), row("z-first")]);
        rows.swap(0, 1);
        assert_eq!(shown(&settings), rows);
    }

    #[test]
    fn only_the_admitted_hosts_chip_opens_the_shared_picker() {
        let (mut core, items) = mounted::<TwoHosts>();
        let searches = items
            .iter()
            .filter(|item| matches!(item, MountItem::Input { .. }))
            .count();
        assert_eq!(
            searches, 1,
            "one picker's search field, the admitted host's"
        );
        let said = |items: &[MountItem], words| {
            items
                .iter()
                .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == words))
        };
        assert!(said(&items, "Model 1"));
        assert!(!said(&items, "Model 48"), "far rows aren't mounted yet");
        let (list, height) = items
            .iter()
            .find_map(|item| match item {
                MountItem::ScrollContent { id, size } => Some((*id, size.height)),
                _ => None,
            })
            .expect("the open model list has a scroll range");
        let viewport = core.measure(list).expect("model viewport").frame.size;
        core.set_scroll_offset(
            list,
            nsh_core::geometry::point(Points(0.0), height - viewport.height),
            0,
        );
        let at_end = core.commit().expect("the model list scrolls").items;
        assert!(said(&at_end, "Model 48"));
    }

    #[test]
    fn overlay_picker_labels_and_ticks_keep_the_foreground_across_states() {
        for (look, foreground) in [(Look::Day, 0x1B1A_2BFF), (Look::Dusk, 0xF5F3_FFFF)] {
            let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(320.0)));
            core.set_environment(Environment {
                idiom: Idiom::Desktop,
                ..Environment::default()
            });
            core.set_tokens(tokens().expect("product theme"));
            core.set_appearance(appearance(look));
            core.mount_root(&Root::new::<Choices>(|| ()));
            let mut items = core.commit().expect("picker rows mounted").items;
            let hovered = items
                .iter()
                .find_map(|item| match item {
                    MountItem::ViewProps { id, props }
                        if props.accessibility.label.as_deref() == Some("Selected") =>
                    {
                        Some(*id)
                    }
                    _ => None,
                })
                .expect("the selected row");
            for hover in [false, true] {
                if hover {
                    core.set_states(hovered, HOVERED);
                    items.extend(core.commit().expect("the hover wash changed").items);
                }
                for label in ["Normal", "Highlighted", "Selected", "✓"] {
                    let ink = items
                        .iter()
                        .rev()
                        .find_map(|item| match item {
                            MountItem::Text { text, .. } if text.text == label => {
                                Some(text.spans[0].style.color.0)
                            }
                            _ => None,
                        })
                        .expect("the choice text is rendered");
                    assert_eq!(ink, foreground, "{look:?} {label}, hover: {hover}");
                }
            }
        }
    }
}
