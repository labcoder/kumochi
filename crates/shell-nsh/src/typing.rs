//! The transparent Chat content above the dock's glass. Its composer reports committed edits
//! only; the owner keeps the draft across window lifetimes. Enter never submits it.

use crate::ui::{
    motion::ComposerFrame,
    theme::{Size, Tone, text_input},
};
use kumochi_shell_core::presence::navigation::{Intent, Navigation};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{tab, tabs, theme};
use nsh_core::desktop::{WindowAttributes, WindowFrameStyle};
use nsh_core::element::{
    Accessible, ComponentBuilder, Element, ElementRef, FontWeight, Interactive, IntoElement,
    IntoElements, ParentElement, Signal, Styled, color, computed, px, text, view, when,
};
use nsh_core::{LiveRegion, PressEvent};

/// The overlay owns the one glass. The text window contributes no backdrop, shadow or chrome.
pub(crate) fn panel_window_attributes() -> WindowAttributes {
    let mut attrs = WindowAttributes::default();
    attrs.transparent = Some(true);
    attrs.shadow = Some(false);
    attrs.frame = Some(WindowFrameStyle::None);
    attrs.closable = Some(false);
    attrs.resizable = Some(false);
    attrs.movable = Some(false);
    attrs
}

pub(crate) fn composer_layer(
    frame: impl Fn() -> Option<ComposerFrame> + 'static,
    content: impl IntoElement,
) -> impl IntoElement {
    // shortcut: the clip is local to the field's frame until glass and editor share a presentation.
    let frame = computed(frame);
    view()
        .absolute()
        .overflow_hidden()
        .style_with(move |s| {
            let Some(f) = frame.get() else {
                return s.opacity(0.0);
            };
            let [x, y, width, height, radius] = f.glass;
            s.left(px(x - f.panel[0]))
                .top(px(y - f.panel[1]))
                .w(px(width))
                .h(px(height))
                .rounded(px(radius))
                .opacity(f.opacity)
        })
        .child(
            view()
                .absolute()
                .style_with(move |s| {
                    let Some(f) = frame.get() else { return s };
                    let [x, y, width, height, _] = f.panel;
                    s.left(px(x - f.glass[0]))
                        .top(px(y - f.glass[1]))
                        .w(px(width))
                        .h(px(height))
                })
                .child(content),
        )
}

/// The panel's header: Kumo's place (the overlay draws him there), the Chat, Tasks and Settings
/// tabs as one switch, and Kumo's state word. Its tabs take no input until `admitted`, so nothing
/// can take the focus from the field before the opening is confirmed in front.
pub(crate) fn header(
    navigation: Signal<Navigation>,
    admitted: Signal<bool>,
    refs: [ElementRef; 3],
    word: impl Fn() -> Option<Text> + 'static,
    needs_you: impl Fn() -> bool + Copy + 'static,
    choose: impl Fn(Tab, Intent) + Clone + 'static,
    (leading, trailing): (impl IntoElement, impl IntoElement),
) -> impl IntoElement {
    let strings = Strings::english();
    let switch =
        TABS.into_iter().zip(refs).fold(
            tabs()
                .orientation(Some(nsh_core::geometry::Axis::Horizontal))
                .accessibility_label(Some(strings.get(Text::PanelSections).into()))
                .indicator_class(Some("inset-y-[3px] rounded-[9px] bg-background".into()))
                .flex_row()
                .p(px(3.0))
                .rounded(px(12.0))
                .bg(|| theme().muted),
            |list, ((shown, label), control)| {
                let name = strings.get(label);
                let keyed = choose.clone();
                let pointed = choose.clone();
                let selected = move || navigation.get().tab() == shown;
                let marked = move || shown == Tab::Settings && needs_you();
                let ordinary = name.clone();
                let attention = strings.get(Text::ConnectionNeedsYou);
                list.child(
                    tab()
                        .element_ref(&control)
                        .selected(selected)
                        .focusable(move || selected() && admitted.get())
                        .focus_visible(crate::platform::settings_view::focus_ring)
                        .rounded(px(9.0))
                        .disabled(move || !admitted.get())
                        .accessibility_label(move || {
                            Some(if marked() { &attention } else { &ordinary }.clone().into())
                        })
                        // A key or a reader: moving onto another tab roves, the selected one activates.
                        // shortcut: a reader's invoke of an unselected tab counts as a rove, until the
                        // pin tells a reader's activation from an arrow's.
                        .on_press(move || {
                            let intent = if navigation.get_untracked().tab() == shown {
                                Intent::Activated
                            } else {
                                Intent::Roved
                            };
                            keyed(shown, intent);
                        })
                        .child(
                            view()
                                .relative()
                                .h(px(30.0))
                                .px(px(12.0))
                                .items_center()
                                .justify_center()
                                .focusable(false)
                                .accessibility_elements_hidden(true)
                                // A pointer press lands here, before the tab list sees it.
                                .on_press(move |e: &PressEvent| {
                                    if admitted.get_untracked() && e.clicks > 0 {
                                        pointed(shown, Intent::Activated);
                                    }
                                })
                                .child(
                                    text(name)
                                        .text_size(px(14.0))
                                        .line_height(px(20.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .style_with(move |style| {
                                            if selected() { style.underline() } else { style }
                                        })
                                        .text_color(|| theme().foreground),
                                )
                                .child(when(marked, attention_dot)),
                        ),
                )
            },
        );
    view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .h(header_height)
        .flex_shrink_0()
        .px(|| px(theme().number(Size::PadPanel.token()).unwrap_or(16.0)))
        .child(leading)
        .child(switch)
        .child(
            text(move || word().map_or_default(|w| strings.get(w)))
                .accessibility_live_region(|| LiveRegion::Polite)
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(|| theme().muted_foreground),
        )
        .child(trailing)
}

fn attention_dot() -> impl IntoElement {
    view()
        .absolute()
        .top(px(4.0))
        .right(px(4.0))
        .size(px(6.0))
        .rounded(px(3.0))
        .bg(|| {
            theme()
                .color(Tone::Attention.token())
                .unwrap_or(theme().destructive)
        })
}

const TABS: [(Tab, Text); 3] = [
    (Tab::Chat, Text::PanelChat),
    (Tab::Tasks, Text::Threads),
    (Tab::Settings, Text::Settings),
];

pub(crate) fn header_height() -> nsh_core::Points {
    px(theme().number(Size::Header.token()).unwrap_or(60.0))
}

pub(crate) fn focus_tab(refs: [ElementRef; 3], tab: Tab) {
    if let Some((_, control)) = TABS.into_iter().zip(refs).find(|((t, _), _)| *t == tab) {
        control.focus();
    }
}

/// The Tasks body until the task list comes to the panel: neutral copy that claims nothing about
/// the list.
pub(crate) fn tasks() -> impl IntoElement {
    view().size_full().items_center().justify_center().child(
        text(Strings::english().get(Text::PanelTasksLater))
            .text_size(|| px(theme().number(Size::TextBody.token()).unwrap_or(14.0)))
            .line_height(|| px(theme().number(Size::LeadingBody.token()).unwrap_or(20.0)))
            .text_color(|| theme().muted_foreground),
    )
}

/// The composer takes its own space below the conversation, including while the list scrolls.
pub(crate) fn field(
    field: ElementRef,
    (draft, admitted): (Signal<String>, Signal<bool>),
    wide: impl Fn() -> bool + Copy + 'static,
    conversation: impl IntoElements,
    changed: impl Fn(&str) + 'static,
    focused: impl Fn() + 'static,
    dismiss: impl Fn() + 'static,
) -> impl IntoElement {
    let inset = move || {
        px(if wide() {
            28.0
        } else {
            theme().number(Size::PadPanel.token()).unwrap_or(16.0)
        })
    };
    let hint = Strings::english().get(Text::ChatEmpty);
    view()
        .size_full()
        .flex_col()
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .children(conversation.into_elements()),
        )
        .child(
            text_input()
                .element_ref(&field)
                // The name a screen reader says as Chat opens and focuses it.
                .label(hint.clone())
                .placeholder(hint)
                .value(draft)
                .readonly(move || !admitted.get())
                .on_change(changed)
                .on_focus(focused)
                .on_key_press(move |key: &str| {
                    if key == "Escape" {
                        dismiss();
                    }
                })
                .mx(inset)
                .mb(inset)
                .flex_shrink_0()
                .min_h(px(44.0))
                .p(px(12.0))
                .text_size(|| px(theme().number(Size::TextBody.token()).unwrap_or(14.0)))
                .line_height(|| px(theme().number(Size::LeadingBody.token()).unwrap_or(20.0)))
                // Muted text falls under 4.5:1 on Dusk glass over a light desktop; three quarters of the ink holds it.
                .placeholder_color(|| color(theme().foreground.opacity(0.75)))
                .rounded(|| px(theme().number(Size::RadiusBox.token()).unwrap_or(8.0)))
                .bg(|| theme().muted)
                .focus(|s| {
                    s.outline(px(2.0))
                        .outline_offset(px(2.0))
                        .outline_color(|| theme().primary)
                }),
        )
}

#[cfg(test)]
mod tests {
    use nsh_core::element::{Component, Environment, NoEvent, Root, Scope, element_ref, signal};
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    use nsh_platform_windows::DWriteTextEngine;

    use super::*;
    use crate::ui::theme::{self as palette, Look};

    struct Composer;

    struct Header;

    impl Component for Header {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let mut navigation = Navigation::default();
            navigation.choose(Tab::Settings, Intent::Roved);
            header(
                signal(navigation),
                signal(true),
                std::array::from_fn(|_| element_ref()),
                || None,
                || false,
                |_, _| {},
                (view().w(px(40.0)), view()),
            )
        }
    }

    #[test]
    fn only_the_selected_tab_label_is_underlined_without_focus() {
        let mut core = Core::new(
            DWriteTextEngine::default(),
            Extent::new(Points(520.0), Points(60.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Header>(|| ()));
        let batch = core.commit().expect("the unfocused header");
        let labels: Vec<_> = batch
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } if !text.text.is_empty() => Some((
                    text.text.as_str(),
                    text.spans
                        .iter()
                        .any(|span| span.style.decoration.underline),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            labels,
            [("Chat", false), ("Tasks", false), ("Settings", true)]
        );
    }

    struct Withdrawing;

    impl Component for Withdrawing {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            view().size_full().child(composer_layer(
                || {
                    Some(ComposerFrame {
                        glass: [50.0, 22.0, 484.0, 553.0, 21.5],
                        panel: [32.0, 24.0, 520.0, 600.0, 22.0],
                        opacity: 0.8,
                    })
                },
                field(
                    element_ref(),
                    (signal(String::new()), signal(true)),
                    || false,
                    (),
                    |_| {},
                    || {},
                    || {},
                ),
            ))
        }
    }

    #[test]
    fn the_moving_glass_clips_the_final_size_composer_in_panel_coordinates() {
        let mut core = Core::new(
            DWriteTextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Withdrawing>(|| ()));
        let items = core.commit().expect("the composer mounted").items;
        let input = items
            .iter()
            .find_map(|i| match i {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the editor stays mounted");
        let mut id = input;
        let mut origin = nsh_core::Point::new(Points::ZERO, Points::ZERO);
        let mut clipped = None;
        loop {
            let frame = items.iter().rev().find_map(|i| match i {
                MountItem::Frame { id: node, frame } if *node == id => Some(frame),
                _ => None,
            });
            if let Some(f) = frame {
                origin.x += f.origin.x;
                origin.y += f.origin.y;
                if let Some(style) = items.iter().rev().find_map(|i| match i {
                    MountItem::ViewStyle { id: node, style } if *node == id => Some(style),
                    _ => None,
                }) && style.overflow_hidden
                    && id != input
                {
                    clipped = Some((f.origin, f.size, style.border_radius));
                }
            }
            let Some(parent) = items.iter().rev().find_map(|i| match i {
                MountItem::Insert { parent, child, .. } if *child == id => Some(*parent),
                _ => None,
            }) else {
                break;
            };
            id = parent;
        }
        assert_eq!(
            origin,
            nsh_core::Point::new(Points(20.0), Points(536.0)),
            "the editor does not travel with the mask"
        );
        assert_eq!(
            clipped,
            Some((
                nsh_core::Point::new(Points(18.0), Points(-2.0)),
                Extent::new(Points(484.0), Points(553.0)),
                Points(21.5)
            )),
            "part of the editor would otherwise paint below the rounded glass"
        );
    }

    impl Component for Composer {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let frame = [0.0, 0.0, 520.0, 600.0, 22.0];
            composer_layer(
                move || {
                    Some(ComposerFrame {
                        glass: frame,
                        panel: frame,
                        opacity: 1.0,
                    })
                },
                field(
                    element_ref(),
                    (signal("Ag".into()), signal(true)),
                    || false,
                    (),
                    |_| {},
                    || {},
                    || {},
                ),
            )
        }
    }

    #[test]
    fn chat_opens_on_a_composer_a_screen_reader_can_name() {
        let mut core = Core::new(
            DWriteTextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Composer>(|| ()));
        let items = core.commit().expect("the composer mounted").items;
        let input = items
            .iter()
            .find_map(|i| match i {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the editor");
        let label = items.iter().rev().find_map(|i| match i {
            MountItem::ViewProps { id, props } if *id == input => props.accessibility.label.clone(),
            _ => None,
        });
        assert_eq!(
            label.as_deref(),
            Some("Start a conversation."),
            "Narrator says only \"Edit\" for a field without a name"
        );
    }

    #[test]
    fn the_focused_composer_draws_a_two_point_outline_with_a_two_point_gap() {
        let mut core = Core::new(
            DWriteTextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.set_appearance(crate::ui::theme::appearance(Look::Day));
        core.mount_root(&Root::new::<Composer>(|| ()));
        let initial = core.commit().expect("the composer mounted");
        let fields: Vec<_> = initial
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let [input] = fields.as_slice() else {
            panic!("the composer should be the only input");
        };
        let input = *input;
        assert!(
            !initial.items.iter().any(|item| {
                let id = match item {
                    MountItem::ViewProps { id, .. } | MountItem::Events { id, .. }
                        if *id != input =>
                    {
                        id
                    }
                    _ => return false,
                };
                let press = initial.items.iter().any(|item| {
                    matches!(
                        item, MountItem::Events { id: node, events }
                            if node == id && events.contains(nsh_core::EventKind::Press)
                    )
                });
                initial
                    .items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::ViewProps { id: node, props } if node == id => {
                            Some(props.focus_stop(press))
                        }
                        _ => None,
                    })
                    .unwrap_or(press)
            }),
            "the composer must have no additional Tab stop"
        );
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        let focused = core.commit().expect("the focused style");
        let outline = focused
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == input => Some(style.outline),
                _ => None,
            })
            .expect("the editor's outline");
        assert_eq!((outline.width, outline.offset), (Points(2.0), Points(2.0)));
        assert_eq!(outline.color.0, 0x4F48_C9FF);

        core.set_states(input, 0);
        core.run_frame(nsh_core::time::now());
        let unfocused = core.commit().expect("the unfocused style");
        assert!(unfocused.items.iter().any(|item| matches!(
            item, MountItem::ViewStyle { id, style } if *id == input && !style.outline.is_visible()
        )));
    }

    #[test]
    fn composer_mounts_readable_centered_native_text_at_96_and_144_dpi() {
        for ratio in [1.0, 1.5] {
            for (look, ink, hint) in [
                (Look::Day, 0x1B1A_2BFF, 0x1B1A_2BBF),
                (Look::Dusk, 0xF5F3_FFFF, 0xF5F3_FFBF),
            ] {
                let mut core = Core::new(
                    DWriteTextEngine::default(),
                    Extent::new(Points(520.0), Points(600.0)),
                );
                core.set_environment(Environment {
                    pixel_ratio: ratio,
                    ..Default::default()
                });
                core.set_tokens(palette::tokens().expect("the product theme"));
                core.set_appearance(crate::ui::theme::appearance(look));
                core.mount_root(&Root::new::<Composer>(|| ()));
                let items = core.commit().expect("the field mounted").items;
                let (id, config) = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Input { id, config } => Some((*id, config)),
                        _ => None,
                    })
                    .expect("one native editor");
                let frame = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Frame { id: placed, frame } if *placed == id => Some(frame),
                        _ => None,
                    })
                    .expect("the field's hit box");
                let content = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::InputContent {
                            id: placed,
                            content,
                        } if *placed == id => Some(content),
                        _ => None,
                    })
                    .expect("the editing rectangle");
                let top = content.origin.y.0;
                let height = content.size.height.0;
                let bottom = frame.size.height.0 - top - height;
                assert_eq!(
                    (top, height, bottom),
                    (12.0, 20.0, 12.0),
                    "native editing area in points at {ratio}x"
                );
                assert_eq!(
                    (config.style.font_size, config.style.line_height),
                    (Points(14.0), Points(20.0)),
                    "native font in points at {ratio}x"
                );
                assert_eq!(config.style.color.0, ink, "{look:?} at {ratio}x");
                assert_eq!(
                    config.placeholder_color.map(|c| c.0),
                    Some(hint),
                    "{look:?} at {ratio}x"
                );
            }
        }
    }
}
