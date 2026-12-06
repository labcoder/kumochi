//! The Voice rows shared by the standalone Settings window and the panel.

use kumochi_protocol::message::{PartState, SttUnload, UserError};
use kumochi_shell_core::settings::{
    STT_UNLOAD_OPTIONS, VoiceIntent, VoiceModel, VoicePreference, VoiceSection,
};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{checkbox, progress, radio, radio_group, theme};
use nsh_core::element::{
    Accessible, ComponentBuilder, IntoElement, ParentElement, Signal, Styled, computed, dynamic,
    px, text, view, when,
};
use nsh_core::geometry::Axis;

use super::super::erase::Screen;
use super::{Kind, action, body, focus_ring, heading, length, muted};
use crate::ui::theme::Size;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoicePress {
    UseVoice(bool),
    SpeakAnswers(bool),
    Idle(SttUnload),
    Model(VoiceIntent),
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
    microphone_notice: Option<Text>,
    speak_answers: Preference<bool>,
    speak_restart_needed: bool,
    talking_back: Model,
    idle: Preference<SttUnload>,
}

impl From<VoiceSection<'_>> for VoiceDisplay {
    fn from(value: VoiceSection<'_>) -> Self {
        Self {
            link_notice: value.link_notice,
            use_voice: value.use_voice.into(),
            hearing_you: value.hearing_you.into(),
            microphone_notice: value.microphone.notice(),
            speak_answers: value.speak_answers.into(),
            speak_restart_needed: value.speak_restart_needed,
            talking_back: value.talking_back.into(),
            idle: value.free_memory_when_idle.into(),
        }
    }
}

pub(super) fn content(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let listen = press.clone();
    let speak = press.clone();
    let hearing = press.clone();
    let talking = press.clone();
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .child(heading(
            strings.get(Text::Voice),
            Size::TextTitle,
            Size::LeadingTitle,
        ))
        .child(line(move || {
            screen.with(|s| s.voice.as_ref().and_then(|v| v.link_notice).map(local))
        }))
        .child(toggle(
            Text::VoiceUse,
            move || {
                screen.with(|s| {
                    s.voice
                        .as_ref()
                        .map(|v| v.use_voice.clone())
                        .unwrap_or_default()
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
        ))
        .child(
            view()
                .gap(px(4.0))
                .child(body(strings.get(Text::VoiceMicrophone)))
                .child(line(move || {
                    screen.with(|s| {
                        s.voice
                            .as_ref()
                            .and_then(|v| v.microphone_notice)
                            .map(local)
                    })
                })),
        )
        .child(toggle(
            Text::SpeakAnswersAloud,
            move || {
                screen.with(|s| {
                    s.voice
                        .as_ref()
                        .map(|v| v.speak_answers.clone())
                        .unwrap_or_default()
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
        ))
        .child(idle(screen, press))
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
) -> impl IntoElement {
    let read_model = move || screen.with(|s| s.voice.as_ref().map(|v| read(v).clone()));
    let downloading = computed(move || {
        read_model().is_some_and(|m| matches!(m.state, Some(PartState::Downloading { .. })))
    });
    let intents = computed(move || read_model().map_or([None, None], |m| [m.setup, m.remove]));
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
            read_model().and_then(|m| {
                m.request_error
                    .as_ref()
                    .or(m.failure.as_ref())
                    .map(|error| Strings::english().error(error))
                    .or_else(|| m.notice.map(local))
                    .or_else(|| m.pending.then(|| local(Text::VoiceRequestPending)))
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
    let read =
        move || screen.with(|s| s.voice.as_ref().map(|v| v.idle.clone()).unwrap_or_default());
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
                    radio()
                        .checked(move || read().choice == Some(policy))
                        .disabled(move || {
                            let state = read();
                            state.choice.is_none() || state.pending
                        })
                        .focus_visible(focus_ring)
                        .px(px(10.0))
                        .py(px(6.0))
                        .bg(move || {
                            if read().choice == Some(policy) {
                                theme().primary
                            } else {
                                theme().secondary
                            }
                        })
                        .on_change(move |_: &bool| press(VoicePress::Idle(policy)))
                        .child(text(local(label)).text_color(move || {
                            if read().choice == Some(policy) {
                                theme().primary_foreground
                            } else {
                                theme().foreground
                            }
                        }))
                })),
        )
        .child(line(move || feedback(&read())))
}
