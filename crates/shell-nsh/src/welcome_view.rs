use std::fmt;
use std::rc::Rc;

use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::runs::Notice;
use kumochi_shell_core::settings::Error;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{SelectEvent, SelectItem, select, theme};
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, ComponentBuilder, Element, Interactive, IntoElement, KeyEvent, ParentElement,
    Signal, Styled, computed, dynamic, element_ref, px, signal, view,
};
use nsh_core::geometry::{Bounds, Points};

use super::erase::{Press, Screen};
use super::settings_view::{Kind, action, body, focus_ring, heading, length, muted};
use crate::ui::theme::{Size, text_input};

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Detail {
    pub(crate) generation: Option<u64>,
    pub(crate) notice: Option<Notice>,
    pub(crate) saving: bool,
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

pub(super) fn welcome(
    step: Welcome,
    window: u64,
    screen: Signal<Screen>,
    tell: impl Fn(Press) + Clone + 'static,
    onboard: impl Fn(u64, u64, WelcomeInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = Rc::new(Strings::english());
    let send = move |input| {
        if let Some(generation) = screen.with(|screen| screen.welcome.generation) {
            onboard(window, generation, input);
        }
    };
    let finish_later = move || tell(Press::Close { window });
    let escape = finish_later.clone();
    let field_escape = escape.clone();
    let offline = move || screen.with(|screen| screen.welcome.generation.is_none());
    let dropdown_open = signal(false);
    let notice = computed(move || screen.with(|screen| screen.welcome.notice));
    let title = match step {
        Welcome::Language => heading(
            strings.with_app(Text::OnboardingTitle),
            Size::TextDisplay,
            Size::LeadingDisplay,
        )
        .into_element(),
        Welcome::Greeting => {
            let strings = Rc::clone(&strings);
            dynamic(move || {
                let title = screen
                    .with(|screen| strings.with_names(Text::OnboardingGreeting, &screen.assistant));
                heading(title, Size::TextDisplay, Size::LeadingDisplay)
            })
            .into_element()
        }
    };
    let nav = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0));
    let later = action(
        strings.get(Text::OnboardingClose),
        Kind::Plain,
        || false,
        finish_later,
    );
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .on_key_down(move |event: &KeyEvent| {
            if event.key == "Escape" && !event.repeat && !dropdown_open.get_untracked() {
                escape();
            }
        })
        .child(progress_dots(step))
        .children((step == Welcome::Greeting).then(crate::ui::kumo::view::welcome_face))
        .child(title)
        .child(match step {
            Welcome::Language => language(&strings, notice.get(), dropdown_open).into_element(),
            Welcome::Greeting => {
                greeting(&strings, screen, send.clone(), field_escape).into_element()
            }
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
                        notice
                            .get()
                            .map(|notice| strings.get(receipt_text(notice)).into()),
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
                    Kind::Plain,
                    offline,
                    move || {
                        send(WelcomeInput::Back);
                    },
                ))
                .child(later),
        })
}

fn progress_dots(step: Welcome) -> impl IntoElement {
    view()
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

fn greeting(
    strings: &Rc<Strings>,
    screen: Signal<Screen>,
    send: impl Fn(WelcomeInput) + Clone + 'static,
    dismiss: impl Fn() + 'static,
) -> impl IntoElement {
    let editable =
        move || screen.with(|screen| screen.welcome.generation.is_some() && !screen.welcome.saving);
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
        .child(muted(strings.get(Text::OnboardingGreetingHelp)))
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
