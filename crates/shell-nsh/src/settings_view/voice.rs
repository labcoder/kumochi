//! The Voice rows shared by the standalone Settings window and the panel.

use kumochi_protocol::message::{PartState, SttUnload, UserError};
use kumochi_shell_core::settings::{
    STT_UNLOAD_OPTIONS, VoiceIntent, VoiceModel, VoicePreference, VoiceSection,
};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{button, checkbox, progress, radio, radio_group, theme};
use nsh_core::element::{
    ComponentBuilder, IntoElement, ParentElement, Signal, Styled, computed, dynamic, px, text,
    view, when,
};
use nsh_core::geometry::Axis;

use super::super::erase::Screen;
use super::super::shell::voice_settings::{
    MicrophoneView, Observation, SampleView, welcome_offers,
};
use super::Mode;
use crate::ui::button::{Kind, action};
use crate::ui::control::{Pressable, focus_ring};
use crate::ui::text::{body, heading, muted};
use crate::ui::theme::Size;
use crate::ui::theme::length;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoicePress {
    UseVoice(bool),
    SpeakAnswers(bool),
    Idle(SttUnload),
    Model(VoiceIntent),
    RefreshMicrophone,
    Microphone { revision: u64, item: Option<usize> },
    MicrophonePrivacy(u64),
    PlaySample,
    StopSample,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Preference<T> {
    choice: Option<T>,
    pending: bool,
    error: Option<UserError>,
    send_error: Option<Text>,
}

impl<T> From<VoicePreference<'_, T>> for Preference<T> {
    fn from(value: VoicePreference<'_, T>) -> Self {
        Self {
            choice: value.choice,
            pending: value.pending,
            error: value.error.cloned(),
            send_error: value.send_error,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Model {
    state: Option<PartState>,
    status: Text,
    setup: Option<VoiceIntent>,
    remove: Option<VoiceIntent>,
    pending: bool,
    request_error: Option<UserError>,
    failure: Option<UserError>,
    notice: Option<Text>,
}

impl From<VoiceModel<'_>> for Model {
    fn from(value: VoiceModel<'_>) -> Self {
        Self {
            state: value.state,
            status: value.status,
            setup: value.setup,
            remove: value.remove,
            pending: value.pending,
            request_error: value.request_error.cloned(),
            failure: value.failure,
            notice: value.notice,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VoiceDisplay {
    link_notice: Option<Text>,
    use_voice: Preference<bool>,
    hearing_you: Model,
    microphone: MicrophoneView,
    speak_answers: Preference<bool>,
    speak_restart_needed: bool,
    talking_back: Model,
    sample: SampleView,
    can_play: bool,
    idle: Preference<SttUnload>,
}

impl VoiceDisplay {
    pub(crate) fn new(
        value: VoiceSection<'_>,
        microphone: MicrophoneView,
        sample: SampleView,
    ) -> Self {
        Self {
            link_notice: value.link_notice,
            use_voice: value.use_voice.into(),
            hearing_you: value.hearing_you.into(),
            microphone,
            speak_answers: value.speak_answers.into(),
            speak_restart_needed: value.speak_restart_needed,
            talking_back: value.talking_back.into(),
            sample,
            can_play: value.can_play,
            idle: value.free_memory_when_idle.into(),
        }
    }

    pub(crate) fn sample_active(&self) -> bool {
        self.sample.active
    }
}

pub(super) fn content(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
    mode: Mode,
) -> impl IntoElement {
    let strings = Strings::english();
    let listen = press.clone();
    let speak = press.clone();
    let hearing = press.clone();
    let talking = press.clone();
    let mic = press.clone();
    let sample = press.clone();
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .children((mode == Mode::Settings).then(|| {
            heading(
                strings.get(Text::Voice),
                Size::TextTitle,
                Size::LeadingTitle,
            )
        }))
        .child(line(move || {
            screen.with(|s| s.voice.as_ref().and_then(|v| v.link_notice).map(local))
        }))
        .child(toggle(
            Text::VoiceUse,
            move || {
                screen.with(|s| {
                    s.voice
                        .as_ref()
                        .map_or_else(Preference::default, |v| v.use_voice.clone())
                })
            },
            move |on| listen(VoicePress::UseVoice(on)),
        ))
        .child(model(
            Text::VoiceHearingYou,
            Text::VoiceDefaultModel,
            screen,
            |v| &v.hearing_you,
            hearing,
            mode,
        ))
        .child(microphone(screen, mic))
        .child(toggle(
            Text::SpeakAnswersAloud,
            move || {
                screen.with(|s| {
                    s.voice
                        .as_ref()
                        .map_or_else(Preference::default, |v| v.speak_answers.clone())
                })
            },
            move |on| speak(VoicePress::SpeakAnswers(on)),
        ))
        .child(line(move || {
            screen.with(|s| {
                s.voice
                    .as_ref()
                    .is_some_and(|v| v.speak_restart_needed)
                    .then(|| local(Text::SpokenRepliesRestartToHear))
            })
        }))
        .child(model(
            Text::VoiceTalkingBack,
            Text::SpokenRepliesModel,
            screen,
            |v| &v.talking_back,
            talking,
            mode,
        ))
        .child(preview(screen, sample))
        .child(idle(screen, press))
}

fn preview(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let status = move || {
        screen.with(|s| {
            s.voice
                .as_ref()
                .map_or_else(<(SampleView, bool)>::default, |v| (v.sample, v.can_play))
        })
    };
    let disabled = move || {
        let (sample, can_play) = status();
        if sample.active {
            sample.stopping
        } else {
            !can_play
        }
    };
    view()
        .gap(px(6.0))
        .child(body(local(Text::VoiceKumo)))
        .child(
            view()
                .gap(px(8.0))
                .child(muted(local(Text::VoiceJuniper)))
                .child(
                    button()
                        .disabled(disabled)
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(|| px(length(Size::RadiusSm, 8.0)))
                        .pressable(
                            move || {
                                if disabled() {
                                    theme().muted
                                } else {
                                    theme().secondary
                                }
                            },
                            || theme().foreground,
                        )
                        .on_press(move || {
                            press(if status().0.active {
                                VoicePress::StopSample
                            } else {
                                VoicePress::PlaySample
                            });
                        })
                        .child(
                            text(move || {
                                local(if status().0.active {
                                    Text::VoiceStopPreview
                                } else {
                                    Text::VoicePlay
                                })
                            })
                            .text_color(move || {
                                if disabled() {
                                    theme().muted_foreground
                                } else {
                                    theme().foreground
                                }
                            }),
                        ),
                ),
        )
        .child(line(move || {
            status().0.failed.then(|| local(Text::VoicePreviewFailed))
        }))
}

fn microphone(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let label = local(Text::VoiceMicrophone);
    let read = move || screen.with(|s| s.voice.as_ref().map(|v| v.microphone.clone()));
    let inventory = computed(move || read().map(|mic| (mic.revision, mic.observed)));
    let disabled = move || {
        read().is_none_or(|mic| mic.busy) || screen.with(|s| s.appearance_generation.is_none())
    };
    view()
        .gap(px(6.0))
        .child(body(label.clone()))
        .child(line(move || read()?.current().notice().map(local)))
        .child(line(move || {
            read()?
                .failed
                .then(|| local(Text::VoiceMicrophoneActionFailed))
        }))
        .child(line(move || {
            let mic = read()?;
            if let (Some(selected), Observation::Available { devices, .. }) =
                (mic.selected, mic.observed)
                && !devices.iter().any(|device| device.id == selected)
            {
                return Some(local(Text::VoiceMicrophoneSelectedUnavailable));
            }
            None
        }))
        .child(dynamic(move || match inventory.get() {
            Some((revision, Observation::Available { devices, .. })) => {
                let options = std::iter::once((None, local(Text::VoiceMicrophoneDefault), None))
                    .chain(devices.iter().enumerate().map(|(i, device)| {
                        (Some(i), device.name.clone(), Some(device.id.clone()))
                    }));
                radio_group()
                    .accessibility_label(label.clone())
                    .axis(Some(Axis::Vertical))
                    .flex_col()
                    .gap(px(6.0))
                    .children(options.map(|(item, label, id)| {
                        let press = press.clone();
                        let checked = move || read().is_some_and(|mic| mic.selected == id);
                        let checked_fill = checked.clone();
                        let checked_text = checked.clone();
                        let ink = move || {
                            if checked_text() {
                                theme().primary_foreground
                            } else {
                                theme().foreground
                            }
                        };
                        radio()
                            .checked(checked)
                            .disabled(disabled)
                            .px(px(10.0))
                            .py(px(6.0))
                            .pressable(
                                move || {
                                    if checked_fill() {
                                        theme().primary
                                    } else {
                                        theme().secondary
                                    }
                                },
                                ink.clone(),
                            )
                            .on_change(move |_: &bool| {
                                press(VoicePress::Microphone { revision, item });
                            })
                            .child(text(label).text_color(ink))
                    }))
                    .into_element()
            }
            Some((revision, Observation::Blocked)) => {
                let press = press.clone();
                action(
                    local(Text::VoiceMicrophoneOpenWindowsSettings),
                    Kind::Plain,
                    disabled,
                    move || press(VoicePress::MicrophonePrivacy(revision)),
                )
                .into_element()
            }
            _ => view().into_element(),
        }))
}

fn local(text: Text) -> String {
    Strings::english().get(text)
}

fn line(read: impl Fn() -> Option<String> + 'static) -> impl IntoElement {
    let line = computed(read);
    dynamic(move || match line.get() {
        Some(text) => muted(text).into_element(),
        None => view().into_element(),
    })
}

fn feedback<T>(value: &Preference<T>) -> Option<String> {
    if value.pending {
        Some(local(Text::SettingsSaving))
    } else if let Some(error) = &value.error {
        Some(Strings::english().error(error))
    } else {
        value.send_error.map(local)
    }
}

fn toggle(
    label: Text,
    read: impl Fn() -> Preference<bool> + Copy + 'static,
    set: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let checked = move || read().choice == Some(true);
    view()
        .gap(px(4.0))
        .child(
            checkbox()
                .checked(checked)
                .disabled(move || {
                    let state = read();
                    state.choice.is_none() || state.pending
                })
                .on_change(move |next: &bool| set(*next))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .focus_visible(focus_ring)
                .indicator_style(|s| {
                    s.size(px(18.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .border_2()
                        .border_color(|| theme().input)
                        .checked(|s| s.bg(|| theme().primary).border_color(|| theme().primary))
                })
                .indicator(
                    text(move || if checked() { "✓" } else { "" })
                        .text_color(|| theme().primary_foreground),
                )
                .child(body(local(label))),
        )
        .child(line(move || feedback(&read())))
}

fn model(
    label: Text,
    details: Text,
    screen: Signal<Screen>,
    read: fn(&VoiceDisplay) -> &Model,
    press: impl Fn(VoicePress) + Clone + 'static,
    mode: Mode,
) -> impl IntoElement {
    let read_model = move || screen.with(|s| s.voice.as_ref().map(|v| read(v).clone()));
    let downloading = computed(move || {
        read_model().is_some_and(|m| matches!(m.state, Some(PartState::Downloading { .. })))
    });
    let intents = computed(move || {
        read_model().map_or([None, None], |m| {
            [m.setup, m.remove]
                .map(|i| i.filter(|i| mode == Mode::Settings || welcome_offers(i.action)))
        })
    });
    view()
        .gap(px(6.0))
        .child(heading(local(label), Size::TextBody, Size::LeadingBody))
        .child(muted(local(details)))
        .child(line(move || read_model().map(|m| local(m.status))))
        .child(when(
            move || downloading.get(),
            move || {
                progress()
                    .accessibility_label(Some(local(label).into()))
                    .value(move || percent(read_model().and_then(|m| m.state)))
                    .track_style(|s| s.h(px(4.0)).bg(|| theme().muted))
                    .indicator_style(|s| s.h(px(4.0)).bg(|| theme().primary))
            },
        ))
        .child(dynamic(move || {
            let press = press.clone();
            view()
                .flex_row()
                .gap(px(8.0))
                .children(intents.get().into_iter().flatten().map(move |intent| {
                    let press = press.clone();
                    action(
                        local(intent.label()),
                        Kind::Plain,
                        || false,
                        move || press(VoicePress::Model(intent)),
                    )
                }))
        }))
        .child(line(move || {
            read_model()?
                .pending
                .then(|| local(Text::VoiceRequestPending))
        }))
        .child(line(move || {
            read_model().and_then(|m| {
                m.request_error
                    .as_ref()
                    .or(m.failure.as_ref())
                    .map(|error| Strings::english().error(error))
                    .or_else(|| m.notice.map(local))
            })
        }))
}

fn percent(state: Option<PartState>) -> f32 {
    let Some(PartState::Downloading { done, total }) = state else {
        return 0.0;
    };
    let progress = (100 * u128::from(done.min(total)))
        .checked_div(u128::from(total))
        .unwrap_or(0);
    f32::from(u8::try_from(progress).unwrap_or(100))
}

fn idle(screen: Signal<Screen>, press: impl Fn(VoicePress) + Clone + 'static) -> impl IntoElement {
    let read = move || {
        screen.with(|s| {
            s.voice
                .as_ref()
                .map_or_else(Preference::default, |v| v.idle.clone())
        })
    };
    let label = local(Text::VoiceFreeMemory);
    view()
        .gap(px(6.0))
        .child(body(label.clone()))
        .child(
            radio_group()
                .accessibility_label(label)
                .axis(Some(Axis::Vertical))
                .flex_col()
                .gap(px(6.0))
                .children(STT_UNLOAD_OPTIONS.into_iter().map(move |(policy, label)| {
                    let press = press.clone();
                    let ink = move || {
                        if read().choice == Some(policy) {
                            theme().primary_foreground
                        } else {
                            theme().foreground
                        }
                    };
                    radio()
                        .checked(move || read().choice == Some(policy))
                        .disabled(move || {
                            let state = read();
                            state.choice.is_none() || state.pending
                        })
                        .px(px(10.0))
                        .py(px(6.0))
                        .pressable(
                            move || {
                                if read().choice == Some(policy) {
                                    theme().primary
                                } else {
                                    theme().secondary
                                }
                            },
                            ink,
                        )
                        .on_change(move |_: &bool| press(VoicePress::Idle(policy)))
                        .child(text(local(label)).text_color(ink))
                })),
        )
        .child(line(move || feedback(&read())))
}
