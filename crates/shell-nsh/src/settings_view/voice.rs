//! The Voice rows shared by the standalone Settings window and the panel.

use kumochi_protocol::message::{PartState, SttUnload, UserError};
use kumochi_shell_core::settings::{
    STT_UNLOAD_OPTIONS, VoiceIntent, VoiceModel, VoicePreference, VoiceSection,
};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{progress, theme};
use nsh_core::element::{
    IntoElement, ParentElement, Signal, Styled, computed, dynamic, px, view, when,
};

use super::super::erase::Screen;
use super::super::shell::voice_settings::{
    MicrophoneView, Observation, SampleView, welcome_offers,
};
use super::Mode;
use crate::ui::button::{Kind, action, action_button, compact};
use crate::ui::dropdown::dropdown;
use crate::ui::setting::{row, title};
use crate::ui::switch::switch;
use crate::ui::text::muted;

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
        .gap(px(4.0))
        .children((mode == Mode::Settings).then(|| title(strings.get(Text::Voice))))
        .child(line(move || {
            screen.with(|s| s.voice.as_ref().and_then(|v| v.link_notice).map(local))
        }))
        .child(toggle(
            Text::VoiceUse,
            muted(local(Text::VoiceUseHelp)),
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
            view()
                .child(muted(local(Text::SpeakAnswersHelp)))
                .child(line(move || {
                    screen.with(|s| {
                        s.voice
                            .as_ref()
                            .is_some_and(|v| v.speak_restart_needed)
                            .then(|| local(Text::SpokenRepliesRestartToHear))
                    })
                })),
            move || {
                screen.with(|s| {
                    s.voice
                        .as_ref()
                        .map_or_else(Preference::default, |v| v.speak_answers.clone())
                })
            },
            move |on| speak(VoicePress::SpeakAnswers(on)),
        ))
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
        .children((mode == Mode::Settings).then(|| {
            view()
                .pt(px(16.0))
                .child(muted(local(Text::VoiceLocalNote)))
        }))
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
    let play = action_button(
        move || {
            local(if status().0.active {
                Text::VoiceStopPreview
            } else {
                Text::VoicePlay
            })
        },
        Kind::Secondary,
        disabled,
    )
    .on_press(move || {
        press(if status().0.active {
            VoicePress::StopSample
        } else {
            VoicePress::PlaySample
        });
    });
    // shortcut: Juniper is the one voice, so its dropdown offers only itself until more ship.
    let voice = dropdown(
        local(Text::VoiceKumo),
        vec![local(Text::VoiceJuniper)],
        || Some(0),
        || false,
        |_| {},
    );
    row(
        local(Text::VoiceKumo),
        line(move || status().0.failed.then(|| local(Text::VoicePreviewFailed))),
        view().flex_row().gap(px(8.0)).child(play).child(voice),
    )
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
    let notes = view()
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
        }));
    let control = dynamic(move || match inventory.get() {
        Some((revision, Observation::Available { devices, .. })) => {
            let press = press.clone();
            let titles = std::iter::once(local(Text::VoiceMicrophoneDefault))
                .chain(devices.iter().map(|device| device.name.clone()))
                .collect();
            let ids: Vec<_> = devices.iter().map(|device| device.id.clone()).collect();
            dropdown(
                label.clone(),
                titles,
                move || microphone_place(read()?.selected.as_ref(), &ids),
                disabled,
                move |place| {
                    press(VoicePress::Microphone {
                        revision,
                        item: microphone_item(place),
                    });
                },
            )
            .into_element()
        }
        Some((revision, Observation::Blocked)) => {
            let press = press.clone();
            action(
                local(Text::VoiceMicrophoneOpenWindowsSettings),
                Kind::Secondary,
                disabled,
                move || press(VoicePress::MicrophonePrivacy(revision)),
            )
            .into_element()
        }
        _ => view().into_element(),
    });
    row(local(Text::VoiceMicrophone), notes, control)
}

/// Where the saved microphone sits in its dropdown: the system default first, then each device.
/// A saved device that isn't connected has no place.
fn microphone_place<T: PartialEq>(selected: Option<&T>, devices: &[T]) -> Option<usize> {
    match selected {
        None => Some(0),
        Some(id) => devices
            .iter()
            .position(|device| device == id)
            .map(|i| i + 1),
    }
}

/// The device a place in the microphone dropdown names: none for the system default.
fn microphone_item(place: usize) -> Option<usize> {
    place.checked_sub(1)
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
    note: impl IntoElement,
    read: impl Fn() -> Preference<bool> + Copy + 'static,
    set: impl Fn(bool) + 'static,
) -> impl IntoElement {
    row(
        local(label),
        view().child(note).child(line(move || feedback(&read()))),
        switch(
            local(label),
            move || read().choice == Some(true),
            move || {
                let state = read();
                state.choice.is_none() || state.pending
            },
            set,
        ),
    )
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
    let notes = view()
        .gap(px(2.0))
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
        }));
    let buttons = dynamic(move || {
        let press = press.clone();
        let [setup, remove] = intents.get();
        view().flex_row().gap(px(8.0)).children(
            setup
                .map(|intent| {
                    (
                        intent,
                        action_button(local(intent.label()), Kind::Secondary, || false),
                    )
                })
                .into_iter()
                .chain(remove.map(|intent| {
                    (
                        intent,
                        compact(local(intent.label()), Kind::Secondary, || false),
                    )
                }))
                .map(move |(intent, button)| {
                    let press = press.clone();
                    button.on_press(move || press(VoicePress::Model(intent)))
                }),
        )
    });
    row(local(label), notes, buttons)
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
    row(
        label.clone(),
        view()
            .child(muted(local(Text::VoiceFreeMemoryHelp)))
            .child(line(move || feedback(&read()))),
        dropdown(
            label,
            STT_UNLOAD_OPTIONS
                .into_iter()
                .map(|(_, title)| local(title))
                .collect(),
            move || {
                let choice = read().choice?;
                STT_UNLOAD_OPTIONS
                    .iter()
                    .position(|(policy, _)| *policy == choice)
            },
            move || {
                let state = read();
                state.choice.is_none() || state.pending
            },
            move |place| {
                if let Some((policy, _)) = STT_UNLOAD_OPTIONS.get(place) {
                    press(VoicePress::Idle(*policy));
                }
            },
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::{microphone_item, microphone_place};

    #[test]
    fn the_saved_microphone_sits_after_the_system_default() {
        let devices = ["usb".to_owned(), "headset".to_owned()];
        assert_eq!(microphone_place(None, &devices), Some(0));
        assert_eq!(microphone_place(Some(&"usb".to_owned()), &devices), Some(1));
        assert_eq!(
            microphone_place(Some(&"headset".to_owned()), &devices),
            Some(2)
        );
        assert_eq!(microphone_place(Some(&"gone".to_owned()), &devices), None);
    }

    #[test]
    fn choosing_a_place_names_the_device_it_shows() {
        let devices = ["usb".to_owned(), "headset".to_owned()];
        assert_eq!(microphone_item(0), None);
        for (i, id) in devices.iter().enumerate() {
            let place = microphone_place(Some(id), &devices).expect("a connected device");
            assert_eq!(microphone_item(place), Some(i));
        }
    }
}
