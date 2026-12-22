use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use kumochi_shell_core::button::RING;
use kumochi_shell_core::onboarding::{Welcome, WelcomePages};
use kumochi_shell_core::runs::Notice;
use kumochi_shell_core::settings::Error;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{SelectEvent, theme};
use nsh_core::element::{
    AccessibilityRole, Accessible, ComponentBuilder, Element, ElementRef, Input, Interactive,
    IntoElement, ParentElement, Scroll, ScrollEvent, Scrollable, Signal, Stored, Styled, computed,
    dynamic, element_ref, pixel_ratio, px, reduce_motion, scroll, signal, stored, view,
};
use nsh_core::geometry::{Bounds, Length, Points, point};
use nsh_core::{LiveRegion, RevealOptions, ScrollAlignment};

use super::erase::{Press, Screen};
use super::settings_view::Settings;
use crate::platform::shell::GrantPress;
use crate::platform::shell::connections::Host;
use crate::ui::button::{Kind, action, compact};
use crate::ui::control::focus_ring;
use crate::ui::dropdown::dropdown;
use crate::ui::text::{body, heading, muted};
use crate::ui::theme::{Size, length, text_input};
use crate::words::catalog;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Detail {
    pub(crate) generation: Option<u64>,
    pub(crate) pages: WelcomePages,
    pub(crate) notice: Option<Notice>,
    pub(crate) saving: bool,
    pub(crate) error: Option<Error>,
    pub(crate) finish_error: bool,
    /// Kumo is leaving Ready for the dock, which lies this way: across then down, each -1, 0 or 1.
    pub(crate) leaving: Option<[i8; 2]>,
}

pub(crate) enum WelcomeInput {
    Continue,
    Back,
    Name(String),
    SaveName,
    Finish,
    /// A press on a Welcome permission row.
    Grant(GrantPress),
}

impl fmt::Debug for WelcomeInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Continue => "Continue",
            Self::Back => "Back",
            Self::Name(_) => "Name",
            Self::SaveName => "SaveName",
            Self::Finish => "Finish",
            Self::Grant(_) => "Grant",
        })
    }
}

pub(super) fn welcome(
    step: Welcome,
    window: u64,
    settings: Settings,
    tell: impl Fn(Press) + Clone + 'static,
    onboard: impl Fn(u64, u64, Welcome, WelcomeInput) + Clone + 'static,
    list_open: Rc<Cell<bool>>,
) -> impl IntoElement {
    let screen = settings.screen;
    let pages = screen.with_untracked(|s| s.welcome.pages);
    let strings = catalog();
    let grant_onboard = onboard.clone();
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
    let escape_tell = tell.clone();
    let finish_later = move || tell(Press::FinishLater { window });
    let field_escape = move || escape_tell(Press::WelcomeEscape { window });
    let notice = computed(move || screen.with(|s| s.welcome.notice)).get();
    let footer = navigation(
        (pages, step),
        screen,
        notice,
        send.clone(),
        finish_later,
        &strings,
    );
    if step == Welcome::Greeting {
        return greeting(settings, pages, &strings, send, field_escape, footer);
    }
    let page = element_ref();
    // Where the page last said it was. A scroll sent back there without a glide stops it in
    // place: the scroller has no other way to end a glide, and clamps a place it no longer has.
    let at = Rc::new(Cell::new(Points::ZERO));
    let said = Rc::clone(&at);
    let stay = move || page.scroll_to(point(Points::ZERO, at.get()), false);
    let scroller = scroll()
        .element_ref(&page)
        .on_scroll(move |event: &ScrollEvent| said.set(event.offset.y))
        .flex_1()
        .min_h(px(0.0));
    view()
        .flex_1()
        .min_h(px(0.0))
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .children(progress_dots(pages, step, &strings))
        .children((step != Welcome::Language).then(|| face(step, settings)))
        .child(title(step, screen, Rc::clone(&strings)))
        .child(
            scroller.child(match step {
                Welcome::Language => language(&strings, notice, list_open).into_element(),
                Welcome::Greeting | Welcome::YourName => {
                    name_field(&strings, screen, step, send, field_escape, None).into_element()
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
                Welcome::Permissions => permissions_page(settings, window, grant_onboard, &strings),
                Welcome::Shortcut => view()
                    .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                    .child({
                        let onboard = grant_onboard;
                        let generation = computed(move || screen.with(|s| s.welcome.generation));
                        dynamic(move || {
                            let drawn = generation.get();
                            let onboard = onboard.clone();
                            (settings.shortcut)(Rc::new(move |press| {
                                if let Some(generation) = drawn {
                                    onboard(window, generation, step, WelcomeInput::Grant(press));
                                }
                            }))
                        })
                    })
                    .child(screen_disclosure(screen, &strings))
                    .into_element(),
                Welcome::Voice => {
                    voice_page(Rc::clone(&strings), screen, window, voice).into_element()
                }
                Welcome::Ready => ready_page(screen, stay, &strings).into_element(),
            }),
        )
        .child(footer)
}

fn greeting(
    settings: Settings,
    pages: WelcomePages,
    strings: &Rc<Strings>,
    send: impl Fn(WelcomeInput) + Clone + 'static,
    dismiss: impl Fn() + 'static,
    footer: impl IntoElement,
) -> nsh_core::element::View {
    let step = Welcome::Greeting;
    let body = GreetingBody::new();
    let group_gap = || px(length(Size::GapGroup, 20.0));
    let spacer = || view().h(group_gap).flex_shrink(1.0);
    view()
        .flex_1()
        .min_h(px(0.0))
        .children(progress_dots(pages, step, strings))
        .child(spacer())
        .child(face(step, settings))
        .child(spacer())
        .child(
            body.viewport(scroll().flex_1()).child(
                view()
                    .gap(group_gap)
                    .px(greeting_focus_gutter)
                    .child(title(step, settings.screen, Rc::clone(strings)))
                    .child(name_field(
                        strings,
                        settings.screen,
                        step,
                        send,
                        dismiss,
                        Some(body),
                    )),
            ),
        )
        .child(spacer())
        .child(footer)
}

/// The short tour's tips, in order.
const TOUR: [Text; 3] = [Text::TourHome, Text::TourMore, Text::TourShortcut];

/// Ready's body: the short tour, which stays on the page for as long as it is wanted, and a
/// refused finish's line. The footer's Finish is the way past the tour. `stay` stops the page
/// where it is.
fn ready_page(
    screen: Signal<Screen>,
    stay: impl Fn() + 'static,
    strings: &Strings,
) -> impl IntoElement {
    let touring = signal(false);
    let tour = element_ref();
    let gap = || px(length(Size::GapGroupHeader, 8.0));
    view()
        .child(body(strings.get(Text::OnboardingReadyHelp)))
        .child(
            // The tour's own gap above it: revealed with the button, it keeps the focus ring
            // in view.
            view()
                .element_ref(&tour)
                .pt(gap)
                .child(
                    view().items_start().child(
                        action(
                            strings.get(Text::OnboardingTour),
                            Kind::Secondary,
                            || false,
                            move || {
                                let open = !touring.get_untracked();
                                touring.set(open);
                                if open {
                                    // At large text the tips open below what shows of the page.
                                    // The button keeps the focus, so it stays in view with as
                                    // much of them as fits below it.
                                    tour.reveal(
                                        RevealOptions::default()
                                            .vertical(ScrollAlignment::Nearest)
                                            .animated(!reduce_motion()),
                                    );
                                } else {
                                    // A glide still on its way to them would run on past the
                                    // shorter page's end.
                                    stay();
                                }
                            },
                        )
                        .expanded(move || Some(touring.get())),
                    ),
                )
                // The tips are one text, mounted empty and filled on the press: a screen reader is
                // told of a text that changes in a live region, not of a new one, and of several
                // polite changes at once it keeps only the last.
                .child(
                    view()
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .overflow_hidden()
                        .h(move || {
                            if touring.get() {
                                Length::Auto
                            } else {
                                px(0.0).into()
                            }
                        })
                        .child(view().pt(gap).child({
                            let tips = TOUR.map(|tip| strings.get(tip)).join("\n");
                            body(move || {
                                if touring.get() {
                                    tips.clone()
                                } else {
                                    String::new()
                                }
                            })
                        })),
                ),
        )
        .child(nsh_core::element::when(
            move || screen.with(|s| s.welcome.finish_error),
            move || {
                view()
                    .pt(gap)
                    .accessibility_live_region(|| LiveRegion::Polite)
                    .child(muted(catalog().get(Text::OnboardingSaveRefused)))
            },
        ))
}

fn permissions_page(
    settings: Settings,
    window: u64,
    onboard: impl Fn(u64, u64, Welcome, WelcomeInput) + Clone + 'static,
    strings: &Strings,
) -> nsh_core::element::AnyElement {
    let screen = settings.screen;
    let generation = computed(move || screen.with(|s| s.welcome.generation));
    view()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(muted(strings.get(Text::OnboardingPermissionsHelp)))
        .child(dynamic(move || {
            let ask = generation
                .get()
                .map(|generation| -> Rc<dyn Fn(GrantPress)> {
                    let onboard = onboard.clone();
                    Rc::new(move |press| {
                        onboard(
                            window,
                            generation,
                            Welcome::Permissions,
                            WelcomeInput::Grant(press),
                        );
                    })
                });
            super::grants_view::rows(screen, ask, settings.announced)
        }))
        .into_element()
}

fn screen_disclosure(screen: Signal<Screen>, strings: &Rc<Strings>) -> nsh_core::element::View {
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .p(|| px(length(Size::PadPanel, 20.0)))
        .rounded(|| px(length(Size::RadiusCard, 12.0)))
        .bg(|| theme().muted)
        .child(body(strings.get(Text::OnboardingScreenNotice)))
        .child(muted({
            let strings = Rc::clone(strings);
            move || screen.with(|s| s.privacy.screen_help(&strings))
        }))
        .child(muted(strings.get(Text::OnboardingScreenPrivacy)))
}

/// Kumo above the step: on Voice, listening while the microphone check does.
fn face(step: Welcome, settings: Settings) -> nsh_core::element::View {
    use crate::ui::kumo::view::{leaving_face, listening_face, welcome_face};
    let screen = settings.screen;
    if step == Welcome::Ready {
        let leaving = computed(move || screen.with(|s| s.welcome.leaving));
        return leaving_face(step, move || leaving.get());
    }
    if step != Welcome::Voice {
        return welcome_face(step);
    }
    let listening = move || screen.with(|s| s.voice.as_ref().is_some_and(|v| v.check().listening));
    listening_face(listening, settings.heard, settings.appearance.saved)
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
            muted(screen.with(|s| {
                if s.voice.as_ref().is_some_and(|v| v.models_available()) {
                    strings.with_names(Text::OnboardingVoiceHelp, &s.assistant)
                } else {
                    strings.get(Text::OnboardingVoiceUnavailable)
                }
            }))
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
            Welcome::Permissions => strings.get(Text::OnboardingPermissions),
            Welcome::Shortcut => strings.get(Text::OnboardingShortcut),
            Welcome::Voice => strings.get(Text::OnboardingVoice),
            Welcome::Ready => strings.get(Text::OnboardingReady),
        };
        heading(title, Size::TextDisplay, Size::LeadingDisplay)
    })
}

fn navigation(
    (pages, step): (WelcomePages, Welcome),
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
        .style_when(move || step == Welcome::Greeting, Styled::flex_wrap)
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .children(pages.previous(step).map(|_| {
            action(
                strings.get(Text::OnboardingBack),
                Kind::Link,
                blocked,
                move || {
                    send(WelcomeInput::Back);
                },
            )
        }))
        .child(
            compact(strings.get(Text::OnboardingClose), Kind::Link, finishing)
                .on_press(finish_later)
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
            .accessibility_hint(notice.map(|_| strings.get(Text::EraseComplete).into()))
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

fn progress_dots(
    pages: WelcomePages,
    step: Welcome,
    strings: &Strings,
) -> Option<impl IntoElement> {
    let (current, total) = pages.progress(step)?;
    Some(
        view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .role(AccessibilityRole::Group)
            .label(strings.onboarding_progress(current, total))
            .children((1..=total).map(|i| {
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
            })),
    )
}

fn language(strings: &Strings, notice: Option<Notice>, open: Rc<Cell<bool>>) -> impl IntoElement {
    let label = strings.get(Text::OnboardingLanguage);
    let english = strings.get(Text::OnboardingEnglish);
    let lines = notice.map(|notice| {
        view()
            .accessibility_live_region(|| LiveRegion::Polite)
            .gap(px(8.0))
            .child(body(strings.get(Text::EraseComplete)))
            .children((notice.others > 0).then(|| muted(strings.erase_others_left(notice.others))))
    });
    view()
        .gap(px(12.0))
        .children(lines)
        .child(body(label.clone()))
        .child(
            dropdown(label, vec![english], None, || Some(0), || false, |_| {}).on_open_change(
                move |event: &SelectEvent| {
                    if let SelectEvent::OpenChange(shown, _) = event {
                        open.set(*shown);
                    }
                },
            ),
        )
}

const NAME_FIELD_MIN_HEIGHT: f32 = 40.0;
const NATIVE_FOCUS_REVEAL_MAX_MARGIN: f32 = 16.0;

fn outward_clearance(points: f32) -> Points {
    let ratio = pixel_ratio();
    px((points * ratio).ceil() / ratio)
}

fn greeting_focus_gutter() -> Points {
    outward_clearance(2.0 * RING)
}

#[derive(Clone, Copy)]
struct GreetingBody {
    editor: ElementRef,
    focused: Stored<bool>,
    padded_height: Signal<Points>,
}

impl GreetingBody {
    fn new() -> Self {
        let body = Self {
            editor: element_ref(),
            focused: stored(false),
            padded_height: signal(Points::ZERO),
        };
        body.editor.on_focus_in(move || {
            body.focused.replace(true);
        });
        body.editor.on_focus_out(move || {
            body.focused.replace(false);
        });
        body
    }

    fn reveal(self) {
        self.editor.reveal(
            RevealOptions::default()
                .vertical(ScrollAlignment::Nearest)
                .animated(false),
        );
    }

    fn reflow(self) {
        if self.focused.get() {
            self.reveal();
        }
    }

    fn viewport(self, scroll: Scroll) -> Scroll {
        let height = stored(Points::ZERO);
        // shortcut: A quick edit during native focus reveal can leave the editor's edge clipped
        // once the old destination arrives; repair reflow, not the platform's pending scroll.
        scroll
            .min_h(move || {
                let gutter = greeting_focus_gutter();
                let margin = outward_clearance(NATIVE_FOCUS_REVEAL_MAX_MARGIN);
                (self.padded_height.get() + margin - gutter)
                    .max(px(NAME_FIELD_MIN_HEIGHT) + margin + gutter)
            })
            .mx(|| -greeting_focus_gutter())
            .on_layout(move |bounds: &Bounds<Points>| {
                let previous = height.replace(bounds.size.height);
                if previous == Points::ZERO && bounds.size.height > Points::ZERO {
                    self.reveal();
                } else if previous != bounds.size.height {
                    self.reflow();
                }
            })
    }

    fn editor(self, input: Input) -> impl IntoElement {
        view()
            .py(greeting_focus_gutter)
            .my(|| -greeting_focus_gutter())
            .element_ref(&self.editor)
            .on_layout(move |bounds: &Bounds<Points>| {
                let measured = bounds.size.height;
                let reserved = self.padded_height.get_untracked();
                // Snapping both edges can change the measured height by one pixel during reflow.
                if measured > reserved || ((reserved - measured).0 * pixel_ratio()).round() > 1.0 {
                    self.padded_height.set(measured);
                }
                self.reflow();
            })
            .child(input)
    }
}

fn name_field(
    strings: &Rc<Strings>,
    screen: Signal<Screen>,
    step: Welcome,
    send: impl Fn(WelcomeInput) + Clone + 'static,
    dismiss: impl Fn() + 'static,
    greeting: Option<GreetingBody>,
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
    let input = text_input()
        .label(label.clone())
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
        .min_h(px(NAME_FIELD_MIN_HEIGHT))
        .px(px(12.0))
        .rounded_md()
        .border_1()
        .border_color(|| theme().input)
        .focus_visible(focus_ring);
    let field = view()
        .gap(px(8.0))
        .child(body(label))
        .child(match greeting {
            Some(greeting) => greeting.editor(input).into_element(),
            None => input.into_element(),
        })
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
        );
    if let Some(greeting) = greeting {
        let top = stored(None);
        field.on_layout(move |bounds: &Bounds<Points>| {
            if top
                .replace(Some(bounds.origin.y))
                .is_some_and(|previous| previous != bounds.origin.y)
            {
                greeting.reflow();
            }
        })
    } else {
        field
    }
}
