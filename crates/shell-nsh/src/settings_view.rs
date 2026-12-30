//! Shared Settings sections. Hosts choose the destination, authenticate saves and handle Delete.

use std::rc::Rc;
use std::time::Instant;

use kumochi_protocol::message::{Backdrop, DockWidth, KumoRate, KumoStyle, Look};
use kumochi_shell_core::grants::Grant;
use kumochi_shell_core::presence::navigation::{Row, Section};
use kumochi_shell_core::runs::Models;
use kumochi_shell_core::settings::{AppearanceChange, AppearanceFields, LocalPress};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_base::{progress, radio_group, tabs, theme};
use nsh_core::LiveRegion;
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    Accessible, AnyElement, Element, ElementRef, ElementTarget, IntoElement, IntoReactive,
    ParentElement, Signal, Stored, Styled, View, computed, dynamic, effect, element_ref, open_url,
    px, scroll, signal, spawn, view, when,
};
use nsh_core::geometry::{Axis, relative};
use nsh_core::{RevealOptions, ScrollAlignment};

use super::erase::Screen;
use super::shell::chat::pick::PickInput;
use super::shell::connections::{Input, Projection};
use crate::platform::grants_view;
use crate::platform::shell::GrantPress;
use crate::platform::shell::tray::QuitAction;
use crate::ui::dropdown::dropdown;
use crate::ui::kumo::view::about_face;
use crate::ui::question::on_section_key;
use crate::ui::radio::card;
use crate::ui::setting::{self, title};
use crate::ui::tab::section_tab;
use crate::ui::text::{body, caption, muted};
use crate::ui::theme::{LiveAppearance, Size, draws, effective, length};

#[path = "settings_view/about.rs"]
mod about;
#[cfg(test)]
#[path = "settings_view/about_tests.rs"]
mod about_tests;
#[path = "connections_view.rs"]
mod connections_view;
#[path = "settings_view/general.rs"]
mod general;
#[path = "settings_view/local.rs"]
mod local;
#[path = "settings_view/models.rs"]
mod models;
#[path = "settings_view/preview.rs"]
mod preview;
#[path = "settings_view/privacy.rs"]
mod privacy;
#[path = "settings_view/voice.rs"]
mod voice;

use crate::words::catalog;
pub(crate) use about::{AboutDisplay, Document};
use connections_view::Mode;
pub(crate) use general::{
    FieldEscape, GeneralDisplay, GeneralPress, HelpInput, LoginBusy, LoginDisplay, NameInput,
    TaskbarDisplay, TaskbarSaveNotice, TextField,
};
#[cfg(test)]
pub(crate) use general::{FrameRateDisplay, NameDisplay};
pub(crate) use privacy::{PrivacyDisplay, PrivacyPress};
#[cfg(test)]
pub(crate) use voice::Preference;
pub(crate) use voice::{VoiceDisplay, VoicePress};

#[derive(Clone)]
pub(super) enum PreferencePress {
    Appearance(AppearanceChange),
    Voice(VoicePress),
    General(GeneralPress),
    Privacy(PrivacyPress),
    /// A press on a permission row.
    Grant(GrantPress),
    Pick(PickInput),
    Local(LocalPress),
    Open(Document),
}

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    pub(crate) screen: Signal<Screen>,
    pub(crate) reports: Option<fn(Signal<bool>)>,
    pub(crate) checked_panics: Stored<Option<u64>>,
    pub(crate) appearance: LiveAppearance,
    /// The shortcut section, told where its permission row's presses go.
    pub(crate) shortcut: fn(Rc<dyn Fn(GrantPress)>) -> AnyElement,
    pub(crate) connections: Signal<Projection>,
    pub(crate) copy_failed: Signal<Option<Instant>>,
    /// What the gate's owner hears: the pending hold's level, or Welcome's microphone check's.
    pub(crate) heard: Signal<VoiceLevel>,
    /// The count of allowed attempts a permission row last announced, shared by both Settings
    /// hosts so a handover between them says each once.
    pub(crate) announced: Stored<u64>,
}

impl Settings {
    pub(crate) fn new(shortcut: fn(Rc<dyn Fn(GrantPress)>) -> AnyElement) -> Self {
        use nsh_core::element::signal;
        Self {
            screen: signal(Screen::default()),
            reports: kumochi_protocol::constants::REPORTS_ENABLED.then_some(claim_panics),
            checked_panics: nsh_core::element::stored(None),
            appearance: LiveAppearance::new(),
            shortcut,
            connections: signal(Projection::default()),
            copy_failed: signal(None),
            heard: nsh_core::element::signal_with(
                VoiceLevel::default(),
                nsh_core::element::SignalEquals::Never,
            ),
            announced: nsh_core::element::stored(0),
        }
    }
}

fn claim_panics(shown: Signal<bool>) {
    use kumochi_shell_core::{logging, platform};
    use nsh_core::element::blocking;

    if !cfg!(test) {
        drop(spawn(async move {
            if let Ok(true) = blocking(|| logging::claim_panics(platform::profile_folder())).await {
                shown.set(true);
            }
        }));
    }
}

pub(super) type SectionRefs = [ElementRef; SECTIONS.len()];

/// The controls a Settings row names, by row.
#[derive(Clone, Copy)]
struct RowRefs {
    show_screen: ElementRef,
    report: ElementRef,
}

impl RowRefs {
    fn new() -> Self {
        Self {
            show_screen: element_ref(),
            report: element_ref(),
        }
    }

    fn get(self, row: Row) -> ElementRef {
        match row {
            Row::ShowScreen => self.show_screen,
            Row::ReportProblem => self.report,
        }
    }
}

const SECTIONS: [(Section, Text); 8] = [
    (Section::General, Text::General),
    (Section::Appearance, Text::Appearance),
    (Section::Connections, Text::Connections),
    (Section::Models, Text::Models),
    (Section::Voice, Text::Voice),
    (Section::Shortcut, Text::ShortcutSection),
    (Section::Privacy, Text::Privacy),
    (Section::About, Text::About),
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

#[expect(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "one arm per Settings section, and one input per part the shell wires"
)]
pub(super) fn content(
    settings: Settings,
    section: impl Fn() -> Section + Copy + 'static,
    row: Signal<Option<Row>>,
    sidebar: (impl IntoReactive<nsh_core::element::Length>, SectionRefs),
    select: impl Fn(Section) + Clone + 'static,
    preference: impl Fn(u64, PreferencePress) + Clone + 'static,
    erase: impl Fn(u64, Models) + Clone + 'static,
    (visible, connect): (
        impl Fn() -> bool + Copy + 'static,
        impl Fn(Input) + Clone + 'static,
    ),
) -> impl IntoElement {
    let (width, refs) = sidebar;
    let rows = RowRefs::new();
    effect(move || {
        let Some(target) = row.get() else {
            return;
        };
        if !visible() || section() != target.section() {
            return;
        }
        let control = rows.get(target);
        nsh_core::element::after_render(move || {
            control.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
            control.focus();
        });
        row.set(None);
    });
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
    let (delete, erase_confirmation) = super::erase::consent(screen, visible, erase);
    let (clear, clear_confirmation) = privacy::consent(screen, visible, preference.clone());
    let displayed_generation = computed(move || screen.with(|s| s.appearance_generation));
    let editing = signal(None::<TextField>);
    let page = element_ref();
    // Ctrl+Tab and Ctrl+Shift+Tab step through the sections, wrapping, to the one then focused.
    for (keys, step) in [("ctrl+tab", 1), ("ctrl+shift+tab", SECTIONS.len() - 1)] {
        let select = select.clone();
        let preference = preference.clone();
        on_section_key(keys, move |_| {
            // The working-task quit question is its own window, so no newer binding holds these.
            let quitting = screen.with_untracked(|s| s.general.quit_action != QuitAction::Quit);
            if !visible() || quitting {
                return;
            }
            // Leaving takes the field in use away before its blur can save it.
            let left = editing.get_untracked();
            editing.set(None);
            if let Some(field) = left
                && let Some(generation) = displayed_generation.get_untracked()
            {
                let save = match field {
                    TextField::Name(field) => GeneralPress::Name(field, NameInput::Save),
                    TextField::Help => GeneralPress::Help(HelpInput::Save),
                };
                preference(generation, PreferencePress::General(save));
            }
            let at = SECTIONS.iter().position(|(shown, _)| *shown == section());
            let (next, _) = SECTIONS[(at.unwrap_or_default() + step) % SECTIONS.len()];
            select(next);
            focus_section(refs, next);
        });
    }
    let recheck_microphone = preference.clone();
    refresh_microphone(
        screen,
        move || {
            (visible() && section() == Section::Voice)
                .then(|| displayed_generation.get())
                .flatten()
        },
        move |generation| {
            recheck_microphone(
                generation,
                PreferencePress::Voice(VoicePress::RefreshMicrophone),
            );
        },
    );
    // Going to a section, by the sidebar or a link from elsewhere such as Chat's Open Connections,
    // shows its top, since every section scrolls in one kept page. It also ends a permission handoff
    // the one left began; losing focus doesn't.
    let leave = preference.clone();
    let shown_section = std::cell::Cell::new(None);
    effect(move || {
        let now = selected_section.get();
        if shown_section
            .replace(Some(now))
            .is_none_or(|was| was == now)
        {
            return;
        }
        page.scroll_to_offset(px(0.0), false);
        if let Some(generation) = displayed_generation.get_untracked() {
            leave(generation, PreferencePress::Grant(GrantPress::Dismissed));
        }
    });
    let login_offered = computed(move || screen.with(|s| s.general.login.offered));
    let read_login = preference.clone();
    effect(move || {
        if visible()
            && section() == Section::General
            && login_offered.get()
            && let Some(generation) = displayed_generation.get()
        {
            read_login(
                generation,
                PreferencePress::General(GeneralPress::ReadLogin),
            );
        }
    });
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
                .element_ref(&page)
                .keep_content_mounted()
                .flex_1()
                .min_w(px(0.0))
                .child(view().px(px(4.0)).pb(px(12.0)).child(dynamic(move || {
                    match selected_section.get() {
                        Section::General => {
                            let generation = displayed_generation.get();
                            let window = current_window();
                            let focus_general = move || {
                                if visible()
                                    && section() == Section::General
                                    && window
                                        .state()
                                        .is_some_and(|s| s.visible && s.focused && !s.minimized)
                                {
                                    focus_section(refs, Section::General);
                                }
                            };
                            general::content(
                                screen,
                                move || visible() && section() == Section::General,
                                appearance,
                                generation,
                                preference.clone(),
                                (editing, focus_general),
                            )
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
                        Section::Models => models::content(
                            screen,
                            move || visible() && section() == Section::Models,
                            displayed_generation.get(),
                            preference.clone(),
                        )
                        .into_element(),
                        Section::Shortcut => {
                            let generation = displayed_generation.get();
                            let preference = preference.clone();
                            let ask: Rc<dyn Fn(GrantPress)> = Rc::new(move |press| {
                                if let Some(generation) = generation {
                                    preference(generation, PreferencePress::Grant(press));
                                }
                            });
                            when(visible, move || shortcut(Rc::clone(&ask))).into_element()
                        }
                        Section::About => {
                            about_section(settings, rows.report, visible, preference.clone())
                        }
                        Section::Privacy => {
                            let generation = displayed_generation.get();
                            let preference = preference.clone();
                            let granting = preference.clone();
                            let ask = generation.map(|generation| -> Rc<dyn Fn(GrantPress)> {
                                Rc::new(move |press| {
                                    granting(generation, PreferencePress::Grant(press));
                                })
                            });
                            let announced = settings.announced;
                            privacy::content(
                                screen,
                                move |press| {
                                    if let Some(generation) = generation {
                                        preference(generation, PreferencePress::Privacy(press));
                                    }
                                },
                                (clear, delete),
                                when(visible, move || {
                                    grants_view::rows(
                                        screen,
                                        ask.clone(),
                                        announced,
                                        grants_view::SETTINGS,
                                    )
                                }),
                                rows.show_screen,
                            )
                            .into_element()
                        }
                    }
                }))),
        )
        .child(confirmation)
        .child(erase_confirmation)
        .child(clear_confirmation)
}

fn section_tabs(
    width: impl IntoReactive<nsh_core::element::Length>,
    refs: SectionRefs,
    section: impl Fn() -> Section + Copy + 'static,
    select: impl Fn(Section) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let sections = SECTIONS.into_iter().zip(refs).fold(
        tabs()
            .orientation(Some(Axis::Vertical))
            .accessibility_label(Some(strings.get(Text::Settings).into()))
            .flex_col()
            .flex_shrink_0()
            .w_full()
            .p(px(4.0))
            .gap(px(4.0)),
        |list, ((target, label), control)| {
            let select = select.clone();
            list.child(
                section_tab(strings.get(label), move || section() == target)
                    .element_ref(&control)
                    .on_press(move || select(target)),
            )
        },
    );
    scroll()
        .keep_content_mounted()
        // Wider than `width` where larger text needs it: a name never breaks inside a word.
        .min_w(width)
        .min_h(px(0.0))
        .flex_shrink_0()
        .child(sections)
}

pub(super) fn welcome_connections(
    settings: Settings,
    active: impl Fn() -> bool + Copy + 'static,
    send: impl Fn(Input) + Clone + 'static,
) -> impl IntoElement {
    let window = current_window();
    let visible = computed(move || window.state().is_some_and(|s| s.visible && !s.minimized));
    connections_view::Mount::new(active, send.clone()).section(
        settings,
        move || active() && visible.get(),
        send,
        Mode::Welcome,
    )
}

/// Voice reads its own inventory on entry, on a change to the microphone grant and on return
/// from System Settings. A grant alone says nothing about the device. While it shows, focused or
/// not, a start that opens the saved microphone or fails to has it read again.
fn refresh_microphone(
    screen: Signal<Screen>,
    shown: impl Fn() -> Option<u64> + 'static,
    refresh: impl Fn(u64) + 'static,
) {
    let window = current_window();
    let shown = computed(shown);
    let watch = computed(move || {
        let generation = shown.get()?;
        let grant = screen.with(|s| {
            s.grants
                .rows
                .iter()
                .find(|row| row.grant == Grant::Microphone)
                .map(|row| (row.state.seen, row.state.failed))
        });
        if grant.is_some() && window.state().is_some_and(|state| !state.focused) {
            return None;
        }
        Some((generation, grant))
    });
    let refresh = Rc::new(refresh);
    let entered = Rc::clone(&refresh);
    effect(move || {
        if let Some((generation, _)) = watch.get() {
            entered(generation);
        }
    });
    let opens = computed(move || {
        let opens = screen.with(|s| s.voice.as_ref().map(|v| v.microphone.opens));
        shown.get().zip(opens)
    });
    let last = std::cell::Cell::new(None);
    effect(move || {
        let now = opens.get();
        if let (Some((was, before)), Some((generation, opens))) = (last.replace(now), now)
            && was == generation
            && before != opens
        {
            refresh(generation);
        }
    });
}

/// Welcome's Voice page: the shared rows without model setup or removal.
pub(super) fn welcome_voice(
    screen: Signal<Screen>,
    active: impl Fn() -> bool + 'static,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let recheck = press.clone();
    refresh_microphone(
        screen,
        move || {
            active()
                .then(|| screen.with(|s| s.welcome.generation))
                .flatten()
        },
        move |_| recheck(VoicePress::RefreshMicrophone),
    );
    voice::content(screen, press, Mode::Welcome)
}

fn appearance_section(
    screen: Signal<Screen>,
    appearance: LiveAppearance,
    save: impl Fn(AppearanceChange) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let look = save.clone();
    let backdrop = save.clone();
    let style = save.clone();
    let width = save;
    view()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(title(strings.get(Text::Appearance)))
        .child(appearance_choices(
            screen,
            Text::AppearanceLook,
            caption(strings.get(Text::AppearanceLookHelp)),
            [
                (Look::MatchSystem, Text::AppearanceSystem),
                (Look::Dusk, Text::AppearanceDusk),
                (Look::Day, Text::AppearanceDay),
            ]
            .map(|(look, text)| (look, text, preview::look(look))),
            move || appearance.saved.get().look,
            |saving| saving.look,
            move |choice| look(AppearanceChange::Look(choice)),
        ))
        .child(dynamic(move || {
            let drawable = appearance.drawable.get();
            let listed = backdrops(drawable);
            let backdrop = backdrop.clone();
            (listed.len() > 1).then(|| {
                view()
                    .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                    .child(appearance_choices(
                        screen,
                        Text::AppearanceBackdrop,
                        caption(catalog().get(Text::AppearanceBackdropHelp)),
                        listed
                            .into_iter()
                            .map(|(backdrop, text)| (backdrop, text, preview::backdrop(backdrop))),
                        move || effective(appearance.saved.get().backdrop, drawable),
                        |saving| saving.backdrop,
                        move |choice| backdrop(AppearanceChange::Backdrop(choice)),
                    ))
                    .child(caption(catalog().get(Text::AppearanceBackdropNote)))
            })
        }))
        .child(appearance_choices(
            screen,
            Text::AppearanceWidth,
            caption(move || {
                let assistant = screen.with(|s| s.general.assistant_saved.clone());
                catalog().with_names(Text::AppearanceWidthHelp, &assistant)
            }),
            [
                (DockWidth::Small, Text::AppearanceWidthSmall),
                (DockWidth::Medium, Text::AppearanceWidthMedium),
                (DockWidth::Large, Text::AppearanceWidthLarge),
            ]
            .map(|(width, text)| (width, text, preview::width(width))),
            move || appearance.saved.get().dock_width,
            |saving| saving.dock_width,
            move |choice| width(AppearanceChange::DockWidth(choice)),
        ))
        .child(not_saved(screen, |refused| {
            refused.look || refused.backdrop || refused.dock_width
        }))
        .child(kumo_style(screen, appearance, move |choice| {
            style(AppearanceChange::KumoStyle(choice));
        }))
}

fn kumo_style(
    screen: Signal<Screen>,
    appearance: LiveAppearance,
    save: impl Fn(KumoStyle) + 'static,
) -> impl IntoElement {
    const CHOICES: [(KumoStyle, Text); 6] = [
        (KumoStyle::Current, Text::AppearanceKumoCurrent),
        (KumoStyle::Relief, Text::AppearanceKumoRelief),
        (KumoStyle::Solid, Text::AppearanceKumoSolid),
        (KumoStyle::Cotton, Text::AppearanceKumoCotton),
        (KumoStyle::CottonOutline, Text::AppearanceKumoCottonOutline),
        (KumoStyle::Skylight, Text::AppearanceKumoSkylight),
    ];
    let strings = catalog();
    let label = strings.get(Text::AppearanceKumoStyle);
    let saving = move || screen.with(|screen| screen.appearance_saving.kumo_style);
    let notes = setting::saving_notes(
        view(),
        move || {
            if saving() {
                Some(catalog().get(Text::SettingsSaving))
            } else if screen.with(|screen| screen.appearance_error.kumo_style) {
                Some(catalog().get(Text::SettingsRowNotSaved))
            } else {
                None
            }
        },
        [],
    );
    setting::wrapping_row(label.clone(), notes, move |notes| {
        dropdown(
            label,
            CHOICES.map(|(_, text)| strings.get(text)).to_vec(),
            None,
            move || {
                let saved = appearance.saved.get().kumo_style;
                CHOICES.iter().position(|(style, _)| *style == saved)
            },
            move || screen.with(|screen| screen.appearance_generation.is_none()) || saving(),
            move |place| {
                if let Some((style, _)) = CHOICES.get(place) {
                    save(*style);
                }
            },
        )
        .max_w(relative(1.0))
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

/// The backdrops a system that draws up to `drawable` lists, richest first, with their names.
fn backdrops(drawable: Backdrop) -> Vec<(Backdrop, Text)> {
    [
        (Backdrop::Glass, Text::AppearanceGlass),
        (Backdrop::Blurred, Text::AppearanceBlurred),
        (Backdrop::Solid, Text::AppearanceSolid),
    ]
    .into_iter()
    .filter(|(backdrop, _)| draws(drawable, *backdrop))
    .collect()
}

/// The refusal of a save of the choices `mine` picks, said where they are made.
fn not_saved(screen: Signal<Screen>, mine: fn(AppearanceFields) -> bool) -> impl IntoElement {
    when(
        move || screen.with(|screen| mine(screen.appearance_error)),
        move || {
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(body(catalog().get(Text::AppearanceNotSaved)))
        },
    )
}

fn problem(shown: impl Fn() -> bool + 'static, message: Text) -> impl IntoElement {
    view()
        .accessibility_live_region(|| LiveRegion::Polite)
        .child(when(shown, move || caption(catalog().get(message))))
}

fn launch(url: impl Into<String>, failed: Signal<bool>) {
    failed.set(false);
    let opened = open_url(url);
    drop(spawn(async move {
        if !opened.await {
            failed.set(true);
        }
    }));
}

fn web(label: Text, url: &'static str, failed: Signal<bool>) -> impl IntoElement {
    use crate::ui::button::{Kind, action};

    action(
        catalog().get(label),
        Kind::Link,
        || false,
        move || launch(url, failed),
    )
}

fn download_bar(label: String, percent: impl Fn() -> f32 + 'static) -> impl IntoElement {
    progress()
        .accessibility_label(Some(label.into()))
        .mt(px(4.0))
        .value(percent)
        .track_style(|s| s.h(px(4.0)).bg(|| theme().muted))
        .indicator_style(|s| s.h(px(4.0)).bg(|| theme().primary))
}

/// A muted caption line that shows only while `read` has one.
fn line(read: impl Fn() -> Option<String> + 'static) -> impl IntoElement {
    let line = computed(read);
    dynamic(move || match line.get() {
        Some(text) => caption(text).into_element(),
        None => view().into_element(),
    })
}

/// Kumo's frame rate, a General row as Paper places it, saved with the appearance.
fn frame_rate(
    screen: Signal<Screen>,
    appearance: LiveAppearance,
    save: impl Fn(AppearanceChange) + 'static,
) -> impl IntoElement {
    const RATES: [(KumoRate, Text); 2] = [
        (KumoRate::Balanced, Text::AppearanceKumoBalanced),
        (KumoRate::Uncapped, Text::AppearanceKumoUncapped),
    ];
    let strings = catalog();
    let label = strings.get(Text::AppearanceKumoRate);
    let saving = move || screen.with(|screen| screen.appearance_saving.kumo_rate);
    let status = move || {
        let strings = catalog();
        if saving() {
            return Some(strings.get(Text::SettingsSaving));
        }
        screen.with(|screen| {
            let unsent = screen.appearance_error.kumo_rate;
            let refused = screen.general.rate_error.as_ref();
            refused
                .map(|error| strings.error(error))
                .or_else(|| unsent.then(|| strings.get(Text::AppearanceNotSaved)))
        })
    };
    let help = caption(strings.get(Text::AppearanceKumoRateHelp));
    let notes = setting::saving_notes(help, status, []);
    setting::row(label.clone(), notes, move |notes| {
        dropdown(
            label,
            RATES.map(|(_, text)| strings.get(text)).to_vec(),
            None,
            move || {
                let saved = appearance.saved.get().kumo_rate;
                RATES.iter().position(|(rate, _)| *rate == saved)
            },
            move || screen.with(|screen| screen.appearance_generation.is_none()) || saving(),
            move |place| {
                if let Some((rate, _)) = RATES.get(place) {
                    save(AppearanceChange::KumoRate(*rate));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

fn appearance_choices<T: Copy + Eq + 'static>(
    screen: Signal<Screen>,
    label: Text,
    help: nsh_core::element::Text,
    choices: impl IntoIterator<Item = (T, Text, View)>,
    selected: impl Fn() -> T + Copy + 'static,
    pending: fn(AppearanceFields) -> bool,
    save: impl Fn(T) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(label);
    let saving = move || screen.with(|screen| pending(screen.appearance_saving));
    let disabled = move || screen.with(|screen| screen.appearance_generation.is_none()) || saving();
    view()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                .child(body(label.clone()).flex_shrink(1.0))
                .child(when(saving, move || {
                    view()
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .child(muted(catalog().get(Text::SettingsSaving)))
                })),
        )
        .child(help)
        .child(
            radio_group()
                .accessibility_label(label)
                .flex_row()
                .flex_wrap()
                .gap(px(12.0))
                .children(choices.into_iter().map(|(value, text, picture)| {
                    let save = save.clone();
                    card(
                        strings.get(text),
                        picture,
                        move || selected() == value,
                        disabled,
                        move || save(value),
                    )
                })),
        )
}

/// About's document and folder presses go under the settings view shown.
fn about_section(
    settings: Settings,
    report: ElementRef,
    visible: impl Fn() -> bool + Copy + 'static,
    preference: impl Fn(u64, PreferencePress) + Clone + 'static,
) -> AnyElement {
    let screen = settings.screen;
    let kumo = about_face(visible, settings.appearance.saved, settings.heard);
    about::content(
        screen,
        settings.reports.map(|_| report),
        visible,
        kumo,
        move |press| {
            if let Some(generation) = screen.with_untracked(|s| s.appearance_generation) {
                preference(generation, press);
            }
        },
    )
    .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_lists_the_backdrops_it_draws_richest_first() {
        let names = |drawable| -> Vec<Text> {
            backdrops(drawable)
                .into_iter()
                .map(|(_, text)| text)
                .collect()
        };
        assert_eq!(names(Backdrop::Solid), [Text::AppearanceSolid]);
        assert_eq!(
            names(Backdrop::Blurred),
            [Text::AppearanceBlurred, Text::AppearanceSolid]
        );
        assert_eq!(
            names(Backdrop::Glass),
            [
                Text::AppearanceGlass,
                Text::AppearanceBlurred,
                Text::AppearanceSolid
            ]
        );
    }
}
