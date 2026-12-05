use std::fmt;

use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::runs::Notice;
use kumochi_shell_core::settings::Error;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{ButtonElement, SelectEntry, SelectEvent, SelectItem, button, input, select, theme};
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, ComponentBuilder, Element, Interactive, IntoElement, KeyEvent, ParentElement,
    Signal, Styled, computed, dynamic, element_ref, px, signal, text, view,
};
use nsh_core::geometry::{Bounds, Points};

use super::erase::{Press, Screen, body, focus_ring, heading, length, muted};
use crate::ui::theme::Size;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Detail {
    pub(crate) generation: Option<u64>,
    pub(crate) notice: Option<Notice>,
    pub(crate) saving: bool,
    pub(crate) editing: bool,
    pub(crate) error: Option<Error>,
}

pub(crate) enum WelcomeInput {
    Continue,
    Back,
    Name(String),
    SaveName,
}

impl fmt::Debug for WelcomeInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Continue => "Continue",
            Self::Back => "Back",
            Self::Name(_) => "Name",
            Self::SaveName => "SaveName",
        })
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Primary,
    Secondary,
}

fn action(
    label: String,
    kind: Kind,
    disabled: impl Fn() -> bool + 'static,
    pressed: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .disabled(disabled)
        .on_press(pressed)
        .min_h(px(36.0))
        .px(px(14.0))
        .py(px(8.0))
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .bg(move || match kind {
            Kind::Primary => theme().primary,
            Kind::Secondary => theme().secondary,
        })
        .hover(|s| s.opacity(0.90))
        .active(|s| s.opacity(0.80))
        .disabled_style(|s| s.opacity(0.56))
        .focus_visible(focus_ring)
        .child(text(label).text_color(move || match kind {
            Kind::Primary => theme().primary_foreground,
            Kind::Secondary => theme().secondary_foreground,
        }))
}

pub(super) fn welcome(
    step: Welcome,
    screen: Signal<Screen>,
    tell: impl Fn(Press) + Clone + 'static,
    onboard: impl Fn(u64, u64, WelcomeInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let window = screen.with(|screen| screen.window);
    let send = move |input| {
        if let Some(generation) = screen.with(|screen| screen.welcome.generation) {
            onboard(window, generation, input);
        }
    };
    let finish_later = move || tell(Press::Close { window });
    let escape = finish_later.clone();
    let offline = move || screen.with(|screen| screen.welcome.generation.is_none());
    let dropdown_open = signal(false);
    let notice = screen.with(|screen| screen.welcome.notice);
    let title = match step {
        Welcome::Language => strings.with_app(Text::OnboardingTitle),
        Welcome::Greeting => {
            screen.with(|screen| strings.with_names(Text::OnboardingGreeting, &screen.assistant))
        }
    };
    let nav = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0));
    let later = action(
        strings.get(Text::OnboardingClose),
        Kind::Secondary,
        || false,
        finish_later,
    );
    let dots = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .children((0..7).map(|i| {
            let current = i == u8::from(step == Welcome::Greeting);
            view()
                .w(px(if current { 16.0 } else { 6.0 }))
                .h(px(6.0))
                .rounded_full()
                .bg(move || {
                    if current {
                        theme().primary
                    } else {
                        theme().border
                    }
                })
        }));
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .on_key_down(move |event: &KeyEvent| {
            if event.key == "Escape" && !event.repeat && !dropdown_open.get_untracked() {
                escape();
            }
        })
        .child(dots)
        .children((step == Welcome::Greeting).then(crate::ui::kumo::view::welcome_face))
        .child(heading(title, Size::TextDisplay, Size::LeadingDisplay))
        .child(match step {
            Welcome::Language => language(&strings, notice, dropdown_open).into_element(),
            Welcome::Greeting => greeting(&strings, screen, send.clone()).into_element(),
        })
        .child(match step {
            Welcome::Language => {
                let next = element_ref();
                let focused = signal(false);
                nav.child(later).child(
                    action(
                        strings.get(Text::OnboardingContinue),
                        Kind::Primary,
                        offline,
                        move || send(WelcomeInput::Continue),
                    )
                    .element_ref(&next)
                    .accessibility_hint(
                        notice.map(|notice| strings.get(receipt_text(notice)).into()),
                    )
                    .on_layout(move |_: &Bounds<Points>| {
                        if !focused.get_untracked() && !offline() {
                            focused.set(true);
                            next.focus();
                        }
                    }),
                )
            }
            Welcome::Greeting => nav
                .child(action(
                    strings.get(Text::OnboardingBack),
                    Kind::Secondary,
                    offline,
                    move || {
                        send(WelcomeInput::Back);
                    },
                ))
                .child(later),
        })
}

fn receipt_text(notice: Notice) -> Text {
    if notice.remote_confirmed {
        Text::EraseComplete
    } else {
        Text::EraseCompleteUnconfirmed
    }
}

fn language(strings: &Strings, notice: Option<Notice>, open: Signal<bool>) -> impl IntoElement {
    let label = strings.get(Text::OnboardingLanguage);
    let english = strings.get(Text::OnboardingEnglish);
    let lines = notice.map(|notice| {
        view()
            .accessibility_live_region(|| LiveRegion::Polite)
            .gap(px(8.0))
            .child(body(strings.get(receipt_text(notice))))
            .children((notice.others > 0).then(|| muted(strings.erase_others_left(notice.others))))
    });
    view()
        .gap(px(12.0))
        .children(lines)
        .child(body(label.clone()))
        .child(
            select()
                .items(vec![SelectItem::new("en", english.clone())])
                .value(Some("en".into()))
                .accessibility_label(label)
                .on_open_change(move |event: &SelectEvent| {
                    if let SelectEvent::OpenChange(shown, _) = event {
                        open.set(*shown);
                    }
                })
                .offset(px(4.0))
                .popup_style(|s| {
                    s.p_1()
                        .rounded_md()
                        .border_1()
                        .border_color(|| theme().border)
                        .bg(|| theme().popover)
                        .shadow_md()
                })
                .item_class("rounded-md focus:bg-accent selected:font-medium")
                .render_item(|item: &SelectEntry| {
                    view().px_2().py_1p5().child(body(item.title.to_string()))
                })
                .trigger(
                    view()
                        .min_h(px(40.0))
                        .px(px(12.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .rounded_md()
                        .border_1()
                        .border_color(|| theme().input)
                        .focus_visible(focus_ring)
                        .child(body(english))
                        .child(muted("⌄".to_owned())),
                ),
        )
}

fn greeting(
    strings: &Strings,
    screen: Signal<Screen>,
    send: impl Fn(WelcomeInput) + Clone + 'static,
) -> impl IntoElement {
    let online = move || screen.with(|screen| screen.welcome.generation.is_some());
    let name = computed(move || screen.with(|screen| screen.assistant.clone()));
    let change = send.clone();
    let submit = send.clone();
    let feedback = computed(move || {
        screen.with(|screen| {
            let detail = &screen.welcome;
            (
                detail.saving,
                detail.error.clone(),
                detail.generation.is_some(),
            )
        })
    });
    let label = strings.get(Text::AssistantName);
    let help = element_ref();
    view()
        .gap(px(8.0))
        .child(body(label.clone()))
        .child(
            input()
                .label(label)
                .accessibility_described_by(move || Some(help))
                .auto_focus(true)
                .readonly(move || !online())
                .value(move || name.get())
                .on_change(move |value: &str| change(WelcomeInput::Name(value.to_owned())))
                .on_submit(move |_: &str| submit(WelcomeInput::SaveName))
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded_md()
                .border_1()
                .border_color(|| theme().input)
                .focus_visible(focus_ring),
        )
        .child(
            view()
                .element_ref(&help)
                .child(muted(strings.get(Text::OnboardingGreetingHelp))),
        )
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(dynamic(move || {
                    let strings = Strings::english();
                    let (saving, error, online) = feedback.get();
                    let line = if saving {
                        Some(strings.get(Text::SettingsSaving))
                    } else if !online {
                        Some(strings.get(Text::SettingsOffline))
                    } else {
                        error.map(|error| error.field_text(&strings))
                    };
                    view().children(line.map(muted))
                })),
        )
        .child(view().flex_row().child(action(
            strings.get(Text::SaveRename),
            Kind::Primary,
            move || {
                screen.with(|screen| !online() || !screen.welcome.editing || screen.welcome.saving)
            },
            move || send(WelcomeInput::SaveName),
        )))
}
