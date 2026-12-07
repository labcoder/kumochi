//! Shared Settings sections. Hosts choose the destination, authenticate saves and handle Delete.

use std::time::Instant;

use kumochi_protocol::message::{Backdrop, KumoRate, Look};
use kumochi_shell_core::presence::navigation::Section;
use kumochi_shell_core::settings::{AppearanceChange, AppearanceSaving};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{ButtonElement, button, radio, radio_group, tab, tabs, theme};
use nsh_core::LiveRegion;
use nsh_core::element::{
    AccessibilityRole, Accessible, AnyElement, ComponentBuilder, Element, ElementRef, FontWeight,
    IntoElement, IntoReactive, ParentElement, Signal, StyleRefinement, Styled, computed, dynamic,
    effect, element_ref, px, scroll, text, view, when,
};
use nsh_core::geometry::Axis;

use super::erase::{Screen, row};
use super::shell::connections::{Input, Projection};
use crate::ui::theme::{LiveAppearance, Size};

#[path = "connections_view.rs"]
mod connections_view;
#[path = "settings_view/voice.rs"]
mod voice;

use connections_view::Mode;
pub(crate) use voice::{VoiceDisplay, VoicePress};

#[derive(Clone, Copy)]
pub(super) enum PreferencePress {
    Appearance(AppearanceChange),
    Voice(VoicePress),
}

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    pub(crate) screen: Signal<Screen>,
    pub(crate) appearance: LiveAppearance,
    pub(crate) shortcut: fn() -> AnyElement,
    pub(crate) connections: Signal<Projection>,
    pub(crate) copy_failed: Signal<Option<Instant>>,
}

impl Settings {
    pub(crate) fn new(shortcut: fn() -> AnyElement) -> Self {
        use nsh_core::element::signal;
        Self {
            screen: signal(Screen::default()),
            appearance: LiveAppearance::new(),
            shortcut,
            connections: signal(Projection::default()),
            copy_failed: signal(None),
        }
    }
}

pub(super) type SectionRefs = [ElementRef; SECTIONS.len()];

const SECTIONS: [(Section, Text); 6] = [
    (Section::General, Text::General),
    (Section::Appearance, Text::Appearance),
    (Section::Voice, Text::Voice),
    (Section::Connections, Text::Connections),
    (Section::Shortcut, Text::ShortcutSection),
    (Section::Privacy, Text::Privacy),
];

pub(super) fn section_refs() -> SectionRefs {
    SECTIONS.map(|_| element_ref())
}

pub(super) fn focus_section(refs: SectionRefs, section: Section) {
    if let Some((_, control)) = SECTIONS
        .into_iter()
        .zip(refs)
        .find(|((s, _), _)| *s == section)
    {
        control.focus();
    }
}

pub(super) fn content(
    settings: Settings,
    section: impl Fn() -> Section + Copy + 'static,
    sidebar: (impl IntoReactive<nsh_core::element::Length>, SectionRefs),
    select: impl Fn(Section) + Clone + 'static,
    preference: impl Fn(u64, PreferencePress) + Clone + 'static,
    (consent, erase): (
        Signal<Option<super::erase::Pending>>,
        impl Fn(u64, bool) + Clone + 'static,
    ),
    (visible, connect): (
        impl Fn() -> bool + Copy + 'static,
        impl Fn(Input) + Clone + 'static,
    ),
) -> impl IntoElement {
    let (width, refs) = sidebar;
    let Settings {
        screen,
        appearance,
        shortcut,
        ..
    } = settings;
    let selected_section = computed(section);
    let active = move || visible() && section() == Section::Connections;
    let connections = connections_view::Mount::new(active, connect.clone());
    let confirmation = connections.confirmation(settings.connections, active, connect.clone());
    let (delete, erase_confirmation) = super::erase::consent(screen, consent, visible, erase);
    let displayed_generation = computed(move || screen.with(|s| s.appearance_generation));
    let recheck_microphone = preference.clone();
    effect(move || {
        if visible()
            && section() == Section::Voice
            && let Some(generation) = displayed_generation.get()
        {
            recheck_microphone(
                generation,
                PreferencePress::Voice(VoicePress::RefreshMicrophone),
            );
        }
    });
    let strings = Strings::english();
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_row()
        .gap(px(12.0))
        .child(section_tabs(
            width,
            refs,
            move || selected_section.get(),
            select,
        ))
        .child(
            scroll()
                .flex_1()
                .min_w(px(0.0))
                .child(view().px(px(4.0)).pb(px(12.0)).child(dynamic(move || {
                    match selected_section.get() {
                        Section::General => {
                            let assistant = screen.with(|s| s.assistant.clone());
                            view()
                                .gap(px(8.0))
                                .child(heading(
                                    strings.get(Text::General),
                                    Size::TextTitle,
                                    Size::LeadingTitle,
                                ))
                                .child(muted(strings.get(Text::AssistantName)))
                                .child(body(assistant))
                                .into_element()
                        }
                        Section::Appearance => {
                            let generation = displayed_generation.get();
                            let preference = preference.clone();
                            appearance_section(screen, appearance, move |change| {
                                if let Some(generation) = generation {
                                    preference(generation, PreferencePress::Appearance(change));
                                }
                            })
                            .into_element()
                        }
                        Section::Voice => {
                            let generation = displayed_generation.get();
                            let preference = preference.clone();
                            voice::content(
                                screen,
                                move |press| {
                                    if visible()
                                        && section() == Section::Voice
                                        && let Some(generation) = generation
                                    {
                                        preference(generation, PreferencePress::Voice(press));
                                    }
                                },
                                Mode::Settings,
                            )
                            .into_element()
                        }
                        Section::Connections => connections
                            .section(settings, active, connect.clone(), Mode::Settings)
                            .into_element(),
                        Section::Shortcut => when(visible, shortcut).into_element(),
                        Section::Privacy => privacy(screen, delete).into_element(),
                    }
                }))),
        )
        .child(confirmation)
        .child(erase_confirmation)
}

fn section_tabs(
    width: impl IntoReactive<nsh_core::element::Length>,
    refs: SectionRefs,
    section: impl Fn() -> Section + Copy + 'static,
    select: impl Fn(Section) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    SECTIONS.into_iter().zip(refs).fold(
        tabs()
            .orientation(Some(Axis::Vertical))
            .accessibility_label(Some(strings.get(Text::Settings).into()))
            .flex_col()
            .flex_shrink_0()
            .w(width)
            .p(px(4.0))
            .gap(px(4.0)),
        |list, ((target, label), control)| {
            let label = strings.get(label);
            let select = select.clone();
            let selected = move || section() == target;
            list.child(
                tab()
                    .element_ref(&control)
                    .accessibility_label(Some(label.clone().into()))
                    .selected(selected)
                    .focusable(selected)
                    .on_press(move || select(target))
                    .focus_visible(focus_ring)
                    .rounded(|| px(length(Size::RadiusSm, 8.0)))
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(move || {
                        if selected() {
                            theme().secondary
                        } else {
                            theme().background.opacity(0.0)
                        }
                    })
                    .child(
                        view()
                            .accessibility_elements_hidden(true)
                            .child(body(label)),
                    ),
            )
        },
    )
}

pub(super) fn welcome_connections(
    settings: Settings,
    active: impl Fn() -> bool + Copy + 'static,
    send: impl Fn(Input) + Clone + 'static,
) -> impl IntoElement {
    connections_view::Mount::new(active, send.clone()).section(
        settings,
        active,
        send,
        Mode::Welcome,
    )
}

/// Welcome's Voice page: the shared rows without model setup or removal, checking the microphone
/// whenever it shows on a new settings view.
pub(super) fn welcome_voice(
    screen: Signal<Screen>,
    active: impl Fn() -> bool + 'static,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let shown = computed(move || {
        active()
            .then(|| screen.with(|s| s.welcome.generation))
            .flatten()
    });
    let recheck = press.clone();
    effect(move || {
        if shown.get().is_some() {
            recheck(VoicePress::RefreshMicrophone);
        }
    });
    voice::content(screen, press, Mode::Welcome)
}

pub(super) fn length(size: Size, fallback: f32) -> f32 {
    theme().number(size.token()).unwrap_or(fallback)
}

pub(super) fn body(content: String) -> impl IntoElement {
    text(content)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().foreground)
}

pub(super) fn muted(content: String) -> impl IntoElement {
    text(content)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().muted_foreground)
}

pub(super) fn heading(content: String, size: Size, leading: Size) -> impl IntoElement {
    text(content)
        .role(AccessibilityRole::Header)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(move || px(length(size, 20.0)))
        .line_height(move || px(length(leading, 26.0)))
        .text_color(|| theme().foreground)
}

/// How a button looks: the destructive commit is filled red, and its opener only red text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Plain,
    Primary,
    Danger,
    Destructive,
}

/// A button that never submits anything but its own press.
pub(super) fn action(
    label: String,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
    pressed: impl Fn() + 'static,
) -> ButtonElement {
    action_button(label, kind, disabled).on_press(pressed)
}

pub(super) fn action_button(
    label: String,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    let (dim_bg, dim_text) = (disabled.clone(), disabled.clone());
    button()
        .disabled(disabled)
        .px(px(14.0))
        .py(px(8.0))
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .focus_visible(focus_ring)
        .bg(move || match kind {
            _ if dim_bg() => theme().muted,
            Kind::Primary => theme().primary,
            Kind::Destructive => theme().destructive,
            Kind::Plain | Kind::Danger => theme().secondary,
        })
        .child(text(label).text_color(move || match kind {
            _ if dim_text() => theme().muted_foreground,
            Kind::Primary | Kind::Destructive => theme().primary_foreground,
            Kind::Danger => theme().destructive,
            Kind::Plain => theme().foreground,
        }))
}

/// The keyboard focus ring, drawn outside the control.
pub(super) fn focus_ring(style: StyleRefinement) -> StyleRefinement {
    style
        .ring(px(2.0))
        .ring_color(|| theme().ring)
        .ring_offset(px(2.0))
}

fn appearance_section(
    screen: Signal<Screen>,
    appearance: LiveAppearance,
    save: impl Fn(AppearanceChange) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let look = save.clone();
    let backdrop = save.clone();
    view()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(heading(
            strings.get(Text::Appearance),
            Size::TextTitle,
            Size::LeadingTitle,
        ))
        .child(appearance_choices(
            screen,
            Text::AppearanceLook,
            [
                (Look::MatchSystem, Text::AppearanceSystem),
                (Look::Dusk, Text::AppearanceDusk),
                (Look::Day, Text::AppearanceDay),
            ],
            move || appearance.saved.get().look,
            |saving| saving.look,
            move |choice| look(AppearanceChange::Look(choice)),
        ))
        .child(when(
            move || appearance.drawable.get() == Backdrop::Blurred,
            move || {
                let backdrop = backdrop.clone();
                appearance_choices(
                    screen,
                    Text::AppearanceBackdrop,
                    [
                        (Backdrop::Blurred, Text::AppearanceBlurred),
                        (Backdrop::Solid, Text::AppearanceSolid),
                    ],
                    move || appearance.saved.get().backdrop,
                    |saving| saving.backdrop,
                    move |choice| backdrop(AppearanceChange::Backdrop(choice)),
                )
            },
        ))
        .child(appearance_choices(
            screen,
            Text::AppearanceKumoRate,
            [
                (KumoRate::Balanced, Text::AppearanceKumoBalanced),
                (KumoRate::Uncapped, Text::AppearanceKumoUncapped),
            ],
            move || appearance.saved.get().kumo_rate,
            |saving| saving.kumo_rate,
            move |choice| save(AppearanceChange::KumoRate(choice)),
        ))
        .child(when(
            move || screen.with(|screen| screen.appearance_error),
            move || {
                view()
                    .accessibility_live_region(|| LiveRegion::Polite)
                    .child(body(Strings::english().get(Text::AppearanceNotSaved)))
            },
        ))
}

fn appearance_choices<T: Copy + Eq + 'static, const N: usize>(
    screen: Signal<Screen>,
    label: Text,
    choices: [(T, Text); N],
    selected: impl Fn() -> T + Copy + 'static,
    pending: fn(AppearanceSaving) -> bool,
    save: impl Fn(T) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let label = strings.get(label);
    let saving = move || screen.with(|screen| pending(screen.appearance_saving));
    let disabled = move || screen.with(|screen| screen.appearance_generation.is_none()) || saving();
    view()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                .child(body(label.clone()))
                .child(when(saving, move || {
                    view()
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .child(muted(Strings::english().get(Text::SettingsSaving)))
                })),
        )
        .child(
            radio_group()
                .accessibility_label(label)
                .flex_row()
                .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                .children(choices.into_iter().map(|(value, text)| {
                    let save = save.clone();
                    let checked = move || selected() == value;
                    radio()
                        .checked(checked)
                        .disabled(disabled)
                        .on_change(move |_: &bool| save(value))
                        .focus_visible(focus_ring)
                        .rounded(|| px(length(Size::RadiusSm, 8.0)))
                        .px(px(14.0))
                        .py(px(8.0))
                        .bg(move || {
                            if checked() {
                                theme().primary
                            } else if disabled() {
                                theme().muted
                            } else {
                                theme().secondary
                            }
                        })
                        .child(
                            nsh_core::element::text(strings.get(text)).text_color(move || {
                                if checked() {
                                    theme().primary_foreground
                                } else if disabled() {
                                    theme().muted_foreground
                                } else {
                                    theme().foreground
                                }
                            }),
                        )
                })),
        )
}

fn privacy(screen: Signal<Screen>, open: impl Fn() + 'static) -> impl IntoElement {
    let strings = Strings::english();
    let (status, link, assistant) =
        screen.with(|screen| (screen.status, screen.link, screen.assistant.clone()));
    let row_state = row(status, link);
    let gap = || px(length(Size::GapGroupHeader, 8.0));
    let erase_row = view()
        .gap(gap)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .child(body(strings.get(Text::EraseTitle)))
                        .child(muted(strings.get(Text::EraseRowHelp))),
                )
                .children(row_state.open.map(|enabled| {
                    action(
                        strings.get(Text::EraseOpen),
                        Kind::Danger,
                        move || !enabled,
                        open,
                    )
                    .accessibility_label(format!(
                        "{}, {}",
                        strings.get(Text::EraseTitle),
                        strings.get(Text::EraseOpen)
                    ))
                })),
        )
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .gap(gap)
                .children(
                    row_state
                        .lines
                        .into_iter()
                        .map(|line| body(strings.with_app(line))),
                ),
        );
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .child(heading(
            strings.get(Text::Privacy),
            Size::TextTitle,
            Size::LeadingTitle,
        ))
        .child(
            view()
                .gap(|| px(length(Size::GapCard, 6.0)))
                .child(muted(strings.get(Text::EraseGroup)))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_1()
                                .child(body(strings.with_names(Text::ClearChatTitle, &assistant))),
                        )
                        // shortcut: Clear's flow isn't built here, so its row is placed inert.
                        .child(action(
                            strings.get(Text::ClearChatOpen),
                            Kind::Plain,
                            || true,
                            || {},
                        )),
                )
                .child(erase_row),
        )
}
