use std::fmt;
use std::rc::Rc;

use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::runs::Notice;
use kumochi_shell_core::settings::Error;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{SelectEvent, SelectItem, select, theme};
use nsh_core::LiveRegion;
use nsh_core::element::{
    AccessibilityRole, Accessible, ComponentBuilder, Element, Interactive, IntoElement, KeyEvent,
    ParentElement, Signal, Styled, computed, dynamic, element_ref, px, scroll, signal, view,
};
use nsh_core::geometry::{Bounds, Points};
use nsh_core::keymap::Modifiers;

use super::erase::{Press, Screen};
use super::settings_view::Settings;
use crate::platform::shell::connections::Host;
use crate::ui::button::{Kind, action};
use crate::ui::control::focus_ring;
use crate::ui::text::{body, heading, muted};
use crate::ui::theme::length;
use crate::ui::theme::{Size, text_input};

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Detail {
    pub(crate) generation: Option<u64>,
    pub(crate) notice: Option<Notice>,
    pub(crate) saving: bool,
    pub(crate) error: Option<Error>,
    pub(crate) finish_error: bool,
}

pub(crate) enum WelcomeInput {
    Continue,
    Back,
    Name(String),
    SaveName,
    Finish,
}

impl fmt::Debug for WelcomeInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Continue => "Continue",
            Self::Back => "Back",
            Self::Name(_) => "Name",
            Self::SaveName => "SaveName",
            Self::Finish => "Finish",
        })
    }
}

pub(super) fn welcome(
    step: Welcome,
    window: u64,
    settings: Settings,
    tell: impl Fn(Press) + Clone + 'static,
    onboard: impl Fn(u64, u64, Welcome, WelcomeInput) + Clone + 'static,
) -> impl IntoElement {
    let screen = settings.screen;
    let strings = Rc::new(Strings::english());
    let send = move |input| {
        if let Some(generation) = screen.with_untracked(|s| {
            (s.page == super::erase::Page::Welcome(step))
                .then_some(s.welcome.generation)
                .flatten()
        }) {
            onboard(window, generation, step, input);
        }
    };
    let connect = tell.clone();
    let voice = tell.clone();
    let finish_later = move || tell(Press::FinishLater { window });
    let escape = finish_later.clone();
    let field_escape = escape.clone();
    let dropdown_open = signal(false);
    let notice = computed(move || screen.with(|s| s.welcome.notice)).get();
    view()
        .flex_1()
        .min_h(px(0.0))
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .on_key_down(move |event: &KeyEvent| {
            if event.key == "Escape"
                && !event.repeat
                && !event.default_prevented
                && event.modifiers == Modifiers::default()
                && !dropdown_open.get_untracked()
            {
                escape();
            }
        })
        .child(progress_dots(step, &strings))
        .children((step != Welcome::Language).then(crate::ui::kumo::view::welcome_face))
        .child(title(step, screen, Rc::clone(&strings)))
        .child(
            scroll().flex_1().min_h(px(0.0)).child(match step {
                Welcome::Language => language(&strings, notice, dropdown_open).into_element(),
                Welcome::Greeting | Welcome::YourName => {
                    name_field(&strings, screen, step, send.clone(), field_escape).into_element()
                }
                Welcome::Connect => view()
                    .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                    .child(muted(strings.get(Text::OnboardingConnectHelp)))
                    .child(super::settings_view::welcome_connections(
                        settings,
                        move || {
                            screen.with(|s| {
                                s.window == window
                                    && s.page == super::erase::Page::Welcome(Welcome::Connect)
                            })
                        },
                        move |input| {
                            connect(Press::Connections {
                                host: Host::Welcome(window),
                                input,
                            });
                        },
                    ))
                    .into_element(),
                Welcome::Shortcut => view()
                    .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                    .child((settings.shortcut)())
                    .child(
                        view()
                            .gap(|| px(length(Size::GapCard, 6.0)))
                            .p(|| px(length(Size::PadPanel, 20.0)))
                            .rounded(|| px(length(Size::RadiusCard, 12.0)))
                            .bg(|| theme().muted)
                            .child(body(strings.get(Text::OnboardingScreenNotice)))
                            .child(muted(strings.get(Text::OnboardingScreenUnavailable))),
                    )
                    .into_element(),
                Welcome::Voice => {
                    voice_page(Rc::clone(&strings), screen, window, voice).into_element()
                }
                Welcome::Ready => view()
                    .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                    .child(body(strings.get(Text::OnboardingReadyHelp)))
                    .child(nsh_core::element::when(
                        move || screen.with(|s| s.welcome.finish_error),
                        || {
                            view()
                                .accessibility_live_region(|| LiveRegion::Polite)
                                .child(muted(Strings::english().get(Text::OnboardingSaveRefused)))
                        },
                    ))
                    .into_element(),
            }),
        )
        .child(navigation(
            step,
            screen,
            notice,
            send,
            finish_later,
            &strings,
        ))
}

fn voice_page(
    strings: Rc<Strings>,
    screen: Signal<Screen>,
    window: u64,
    tell: impl Fn(Press) + Clone + 'static,
) -> impl IntoElement {
    let shown = move |s: &Screen| {
        s.window == window && s.page == super::erase::Page::Welcome(Welcome::Voice)
    };
    view()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(dynamic(move || {
            muted(screen.with(|s| strings.with_names(Text::OnboardingVoiceHelp, &s.assistant)))
        }))
        .child(super::settings_view::welcome_voice(
            screen,
            move || screen.with(shown),
            move |press| {
                if let Some(generation) =
                    screen.with_untracked(|s| shown(s).then_some(s.welcome.generation).flatten())
                {
                    tell(Press::WelcomeVoice {
                        window,
                        generation,
                        press,
                    });
                }
            },
        ))
}

fn title(step: Welcome, screen: Signal<Screen>, strings: Rc<Strings>) -> impl IntoElement {
    dynamic(move || {
        let title = match step {
            Welcome::Language => strings.with_app(Text::OnboardingTitle),
            Welcome::Greeting => screen
                .with(|screen| strings.with_names(Text::OnboardingGreeting, &screen.assistant)),
            Welcome::YourName => strings.get(Text::OnboardingYourName),
            Welcome::Connect => strings.get(Text::OnboardingConnect),
            Welcome::Shortcut => strings.get(Text::OnboardingShortcut),
            Welcome::Voice => strings.get(Text::OnboardingVoice),
            Welcome::Ready => strings.get(Text::OnboardingReady),
        };
        heading(title, Size::TextDisplay, Size::LeadingDisplay)
    })
}

fn navigation(
    step: Welcome,
    screen: Signal<Screen>,
    notice: Option<Notice>,
    send: impl Fn(WelcomeInput) + Clone + 'static,
    finish_later: impl Fn() + 'static,
    strings: &Strings,
) -> impl IntoElement {
    let offline = move || screen.with(|s| s.welcome.generation.is_none());
    let ready = step == Welcome::Ready;
    let finishing = move || ready && screen.with(|s| s.welcome.saving);
    let blocked = move || offline() || finishing();
    let label = if ready {
        Text::OnboardingFinish
    } else {
        Text::OnboardingContinue
    };
    let next = element_ref();
    let defer = element_ref();
    let focused = signal(false);
    let go = send.clone();
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .children(step.previous().map(|_| {
            action(
                strings.get(Text::OnboardingBack),
                Kind::Plain,
                blocked,
                move || {
                    send(WelcomeInput::Back);
                },
            )
        }))
        .child(
            action(
                strings.get(Text::OnboardingClose),
                Kind::Plain,
                finishing,
                finish_later,
            )
            .element_ref(&defer),
        )
        .child(
            action(strings.get(label), Kind::Primary, blocked, move || {
                go(if ready {
                    WelcomeInput::Finish
                } else {
                    WelcomeInput::Continue
                });
            })
            .element_ref(&next)
            .accessibility_hint(notice.map(|notice| strings.get(receipt_text(notice)).into()))
            .on_layout(move |_: &Bounds<Points>| {
                if step.field().is_none() && !focused.get_untracked() {
                    focused.set(true);
                    if blocked() {
                        defer.focus();
                    } else {
                        next.focus();
                    }
                }
            }),
        )
}

fn progress_dots(step: Welcome, strings: &Strings) -> impl IntoElement {
    let total = Welcome::Ready.recorded().progress() + 1;
    let current = step.recorded().progress();
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .role(AccessibilityRole::Group)
        .label(strings.onboarding_progress(current + 1, total))
        .children((0..total).map(|i| {
            let current = i == current;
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
        }))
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
                .popup_class("p-1 rounded-md border border-border bg-popover shadow-md")
                .item_class("px-2 py-1.5 rounded-md focus:bg-accent selected:font-medium")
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

fn name_field(
    strings: &Rc<Strings>,
    screen: Signal<Screen>,
    step: Welcome,
    send: impl Fn(WelcomeInput) + Clone + 'static,
    dismiss: impl Fn() + 'static,
) -> impl IntoElement {
    let editable =
        move || screen.with(|screen| screen.welcome.generation.is_some() && !screen.welcome.saving);
    let name = computed(move || screen.with(|screen| screen.welcome_name.clone()));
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
    let label = if step == Welcome::Greeting {
        strings.get(Text::AssistantName)
    } else {
        strings.get(Text::OnboardingYourName)
    };
    let help_strings = Rc::clone(strings);
    let assistant = computed(move || screen.with(|s| s.assistant.clone()));
    let help = dynamic(move || {
        muted(if step == Welcome::Greeting {
            help_strings.get(Text::OnboardingGreetingHelp)
        } else {
            help_strings.with_names(Text::OnboardingUserHelp, &assistant.get())
        })
    });
    let strings = Rc::clone(strings);
    view()
        .gap(px(8.0))
        .child(body(label.clone()))
        .child(
            text_input()
                .label(label)
                .auto_focus(true)
                .readonly(move || !editable())
                .value(move || name.get())
                .on_change(move |value: &str| change(WelcomeInput::Name(value.to_owned())))
                .on_submit(move |_: &str| submit(WelcomeInput::SaveName))
                .on_blur(move || send(WelcomeInput::SaveName))
                .on_key_press(move |key: &str| {
                    if key == "Escape" {
                        dismiss();
                    }
                })
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded_md()
                .border_1()
                .border_color(|| theme().input)
                .focus_visible(focus_ring),
        )
        .child(help)
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(dynamic(move || {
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
}
