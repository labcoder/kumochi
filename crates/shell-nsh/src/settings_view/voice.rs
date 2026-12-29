//! The Voice rows shared by the standalone Settings window and the panel.

use kumochi_protocol::message::{ErrorKey, PartState, SpokenLanguage, SttUnload, UserError};
use kumochi_protocol::voice::VoicePart;
use kumochi_shell_core::button::Size as ButtonSize;
use kumochi_shell_core::settings::{
    SPOKEN_LANGUAGE_OPTIONS, STT_UNLOAD_OPTIONS, VoiceAction, VoiceIntent, VoiceModel,
    VoicePreference, VoiceSection,
};
use kumochi_shell_core::strings::Text;
use nsh_base::{TextViewLinkPressEvent, TextViewLinks, text_view, theme};
use nsh_core::element::{
    Accessible as _, Element, ElementRef, ElementTarget, IntoElement, ParentElement, Signal,
    Styled, computed, dynamic, element_ref, font_scale, px, signal, view, when,
};

use super::super::erase::Screen;
use super::super::shell::CheckView;
use super::super::shell::voice_settings::{
    MicrophoneView, Observation, SampleView, welcome_offers,
};
use super::{Mode, line};
use crate::platform::{Aids as _, Os};
use crate::ui::button::{Kind, action, action_button, compact, growing};
use crate::ui::dropdown::{dropdown, fitting_dropdown};
use crate::ui::setting::{
    Placement, action_strip, large_text, row, row_with_placement, saving_notes, title,
};
use crate::ui::switch::switch;
use crate::ui::text::{caption, link_classes, link_menu};
use crate::ui::theme::{Size as ThemeSize, length};
use crate::words::catalog;

const RUNTIME_GUIDE: &str =
    "https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoicePress {
    UseVoice(bool),
    SpeakAnswers(bool),
    Idle(SttUnload),
    Language(SpokenLanguage),
    Model(VoiceIntent),
    RefreshMicrophone,
    Microphone {
        revision: u64,
        item: Option<usize>,
    },
    MicrophonePrivacy(u64),
    PlaySample,
    StopSample,
    /// Welcome's microphone check.
    CheckMicrophone,
    StopCheck,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preference<T> {
    pub(crate) choice: Option<T>,
    pub(crate) read_only: bool,
    pub(crate) pending: bool,
    pub(crate) error: Option<UserError>,
    pub(crate) send_error: Option<Text>,
}

impl<T> From<VoicePreference<'_, T>> for Preference<T> {
    fn from(value: VoicePreference<'_, T>) -> Self {
        Self {
            choice: value.choice,
            read_only: false,
            pending: value.pending,
            error: value.error.cloned(),
            send_error: value.send_error,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Model {
    supported: bool,
    bytes: u64,
    state: Option<PartState>,
    status: Text,
    setup: Option<VoiceIntent>,
    remove: Option<VoiceIntent>,
    request_error: Option<UserError>,
    failure: Option<UserError>,
    notice: Option<Text>,
}

impl From<VoiceModel<'_>> for Model {
    fn from(value: VoiceModel<'_>) -> Self {
        Self {
            supported: value.supported,
            bytes: value.installed_bytes,
            state: value.state,
            status: value.line_status,
            setup: value.setup,
            remove: value.remove,
            request_error: value.request_error.cloned(),
            failure: value.failure,
            notice: value.notice,
        }
    }
}

/// The language choice, and the row of the voice for every language but English.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Languages {
    choice: Preference<SpokenLanguage>,
    pub(crate) voice_missing: bool,
    model: Model,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VoiceDisplay {
    link_notice: Option<Text>,
    use_voice: Preference<bool>,
    hearing_you: Model,
    pub(crate) microphone: MicrophoneView,
    speak_answers: Preference<bool>,
    speak_restart_needed: bool,
    talking_back: Model,
    pub(crate) languages: Option<Languages>,
    graphics_card: Option<Model>,
    sample: SampleView,
    can_play: bool,
    idle: Preference<SttUnload>,
    check: CheckView,
}

impl VoiceDisplay {
    pub(crate) fn models_available(&self) -> bool {
        self.hearing_you.supported || self.talking_back.supported
    }

    pub(crate) fn check(&self) -> CheckView {
        self.check
    }

    pub(crate) fn new(
        value: VoiceSection<'_>,
        microphone: MicrophoneView,
        sample: SampleView,
        check: CheckView,
    ) -> Self {
        let input_read_only = !value.hearing_you.supported;
        Self {
            link_notice: value.link_notice,
            use_voice: Preference {
                read_only: input_read_only,
                ..value.use_voice.into()
            },
            hearing_you: value.hearing_you.into(),
            microphone,
            speak_answers: Preference {
                read_only: !value.talking_back.supported,
                ..value.speak_answers.into()
            },
            speak_restart_needed: value.speak_restart_needed,
            talking_back: value.talking_back.into(),
            languages: value.languages.map(|languages| Languages {
                choice: languages.language.into(),
                voice_missing: languages.voice_missing,
                model: languages.model.into(),
            }),
            graphics_card: value.graphics_card.map(Into::into),
            sample,
            can_play: value.can_play,
            idle: Preference {
                read_only: input_read_only,
                ..value.free_memory_when_idle.into()
            },
            check,
        }
    }
}

#[cfg(test)]
impl VoiceDisplay {
    /// Both models installed and ready, beside one connected microphone: Paper's Voice page.
    pub(crate) fn installed(bytes: [u64; 2]) -> Self {
        Self::with_models(bytes, PartState::Ready)
    }

    /// Neither model installed yet, as a first visit finds the page.
    pub(crate) fn not_installed(bytes: [u64; 2]) -> Self {
        Self::with_models(bytes, PartState::NotInstalled)
    }

    /// [`installed`](Self::installed), with Spanish chosen and its voice not installed.
    pub(crate) fn with_languages() -> Self {
        let part = VoicePart::SpokenRepliesMultilingual;
        let mut shown = Self::installed([670_478_772, 65_051_089]);
        let model = Model {
            bytes: part.files().map(|file| file.bytes).sum(),
            state: Some(PartState::NotInstalled),
            status: Text::VoiceNotInstalled,
            setup: Some(VoiceIntent::for_tests(part, VoiceAction::Install)),
            remove: None,
            ..shown.talking_back.clone()
        };
        shown.languages = Some(Languages {
            choice: Preference {
                choice: Some(SpokenLanguage::Spanish),
                ..Preference::default()
            },
            voice_missing: true,
            model,
        });
        shown
    }

    /// [`with_languages`](Self::with_languages), with the graphics card's voice waiting for room.
    pub(crate) fn with_every_voice() -> Self {
        let part = VoicePart::SpokenRepliesGpu;
        let mut shown = Self::with_languages();
        shown.graphics_card = Some(Model {
            bytes: 1_478_865_696,
            state: Some(PartState::Unloaded),
            status: Text::VoiceGraphicsCardWaiting,
            remove: Some(VoiceIntent::for_tests(part, VoiceAction::Remove)),
            ..shown.talking_back.clone()
        });
        shown
    }

    /// Every setting of the page with its save where `idle`'s is.
    pub(crate) fn saves(&mut self, idle: Preference<SttUnload>) {
        for choice in [&mut self.use_voice, &mut self.speak_answers] {
            choice.pending = idle.pending;
            choice.error.clone_from(&idle.error);
        }
        self.microphone.saving = idle.pending;
        self.microphone.failed = idle.error.is_some();
        if let Some(languages) = &mut self.languages {
            languages.choice.pending = idle.pending;
            languages.choice.error.clone_from(&idle.error);
        }
        self.idle = idle;
    }

    fn with_models(bytes: [u64; 2], state: PartState) -> Self {
        use kumochi_protocol::message::MicrophoneId;
        use kumochi_shell_core::settings::MicrophoneDevice;
        let ready = state == PartState::Ready;
        let model = |installed_bytes, part| {
            let intent = |action| Some(VoiceIntent::for_tests(part, action));
            Model::from(VoiceModel {
                supported: true,
                installed_bytes,
                state: Some(state),
                status: if ready {
                    Text::VoiceReady
                } else {
                    Text::VoiceNotInstalled
                },
                line_status: if ready {
                    Text::VoiceInstalled
                } else {
                    Text::VoiceNotInstalled
                },
                setup: if ready {
                    None
                } else {
                    intent(VoiceAction::Install)
                },
                remove: if ready {
                    intent(VoiceAction::Remove)
                } else {
                    None
                },
                pending: false,
                request_error: None,
                failure: None,
                notice: None,
            })
        };
        let on = || Preference {
            choice: Some(true),
            ..Preference::default()
        };
        Self {
            link_notice: None,
            use_voice: on(),
            hearing_you: model(bytes[0], VoicePart::SpeechInput),
            microphone: MicrophoneView {
                observed: Observation::Available {
                    devices: std::sync::Arc::new([MicrophoneDevice {
                        id: MicrophoneId::new("usb").expect("a valid id"),
                        name: "USB".to_owned(),
                    }]),
                    access: kumochi_shell_core::settings::MicrophoneAccess::Allowed,
                },
                revision: 1,
                selected: None,
                busy: false,
                saving: false,
                refused: None,
                failed: false,
                captures: true,
                opens: 0,
            },
            speak_answers: on(),
            speak_restart_needed: false,
            talking_back: model(bytes[1], VoicePart::SpokenReplies),
            languages: None,
            graphics_card: None,
            sample: SampleView::default(),
            can_play: true,
            idle: Preference {
                choice: Some(SttUnload::Kept),
                ..Preference::default()
            },
            check: CheckView::default(),
        }
    }
}

pub(super) fn content(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
    mode: Mode,
) -> impl IntoElement {
    let strings = catalog();
    let listen = press.clone();
    let speak = press.clone();
    let hearing = press.clone();
    let talking = press.clone();
    let mic = press.clone();
    let check = press.clone();
    let sample = press.clone();
    let (choosing, others, on_card) = (press.clone(), press.clone(), press.clone());
    let offered = computed(move || {
        mode == Mode::Settings
            && screen.with(|s| s.voice.as_ref().is_some_and(|v| v.languages.is_some()))
    });
    let use_voice = move || {
        screen.with(|s| {
            s.voice
                .as_ref()
                .map_or_else(Preference::default, |v| v.use_voice.clone())
        })
    };
    let speak_answers = move || {
        screen.with(|s| {
            s.voice
                .as_ref()
                .map_or_else(Preference::default, |v| v.speak_answers.clone())
        })
    };
    view()
        .children((mode == Mode::Settings).then(|| title(strings.get(Text::Voice))))
        .child(line(move || {
            screen.with(|s| s.voice.as_ref().and_then(|v| v.link_notice).map(local))
        }))
        .child(toggle(
            local(Text::VoiceUse),
            line(move || (!use_voice().read_only).then(|| local(Text::VoiceUseHelp))),
            element_ref(),
            use_voice,
            move |on| listen(VoicePress::UseVoice(on)),
        ))
        .child(model(
            Text::VoiceHearingYou,
            Text::VoiceSpeechToText,
            Text::VoiceDefaultModel,
            screen,
            |v| Some(&v.hearing_you),
            hearing,
            mode,
        ))
        .child(microphone(screen, mic, mode))
        .children((mode == Mode::Welcome).then(|| microphone_check(screen, check)))
        .child(toggle(
            local(Text::SpeakAnswersAloud),
            view()
                .child(line(move || {
                    (!speak_answers().read_only).then(|| local(Text::SpeakAnswersHelp))
                }))
                .child(line(move || {
                    screen.with(|s| {
                        s.voice
                            .as_ref()
                            .is_some_and(|v| v.speak_restart_needed)
                            .then(|| local(Text::SpokenRepliesRestartToHear))
                    })
                })),
            element_ref(),
            speak_answers,
            move |on| speak(VoicePress::SpeakAnswers(on)),
        ))
        .child(when(
            move || offered.get(),
            move || language(screen, choosing.clone()),
        ))
        .child(model(
            Text::VoiceTalkingBack,
            Text::VoiceJuniperVoice,
            Text::VoiceSpokenRepliesName,
            screen,
            |v| Some(&v.talking_back),
            talking,
            mode,
        ))
        .child(when(
            move || offered.get(),
            move || other_languages(screen, others.clone()),
        ))
        .children((mode == Mode::Settings).then(|| graphics_card(screen, on_card)))
        .child(preview(screen, sample))
        .child(idle(screen, press))
        .children((mode == Mode::Settings).then(|| {
            view().pt(px(8.0)).child(line(move || {
                screen.with(|s| {
                    let voice = s.voice.as_ref()?;
                    Some(local(if voice.models_available() {
                        Text::VoiceLocalNote
                    } else {
                        Text::VoiceSavedOnly
                    }))
                })
            }))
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
    let named = computed(move || {
        let on_card = |v: &VoiceDisplay| v.graphics_card.as_ref()?.state;
        if screen.with(|s| on_card(s.voice.as_ref()?)) == Some(PartState::Ready) {
            return Text::VoiceLfm3Audio;
        }
        let language = screen.with(|s| s.voice.as_ref()?.languages.as_ref()?.choice.choice);
        match VoicePart::speaking(language.unwrap_or_default()) {
            VoicePart::SpokenRepliesMultilingual => Text::VoiceSupertonic,
            _ => Text::VoiceJuniper,
        }
    });
    let verb = move || {
        local(if status().0.active {
            Text::VoiceStopPreview
        } else {
            Text::VoicePlay
        })
    };
    let play = action_button(verb, Kind::Secondary, disabled)
        .accessibility_label(move || {
            let target = if status().0.active {
                Text::VoiceKumo
            } else {
                named.get()
            };
            Some(catalog().row_action(&local(target), &verb()).into())
        })
        .on_press(move || {
            press(if status().0.active {
                VoicePress::StopSample
            } else {
                VoicePress::PlaySample
            });
        });
    // shortcut: each language has one voice, so the dropdown offers only that one until more ship.
    let voice = dynamic(move || {
        dropdown(
            local(Text::VoiceKumo),
            vec![local(named.get())],
            None,
            || Some(0),
            move || screen.with(|s| s.voice.as_ref().is_none_or(|v| !v.talking_back.supported)),
            |_| {},
        )
    });
    row_with_placement(
        local(Text::VoiceKumo),
        line(move || status().0.failed.then(|| local(Text::VoicePreviewFailed))),
        Placement::Beside,
        |_| {
            view()
                .flex_row()
                .style_when(large_text, |style| {
                    style.flex_wrap().flex_shrink(1.0).min_w(px(0.0))
                })
                .gap(px(8.0))
                .child(play)
                .child(voice)
        },
    )
}

/// Welcome's microphone check, offered only while a microphone is available: a press opens it,
/// and Kumo's light follows what it hears.
fn microphone_check(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let read = move || {
        screen.with(|s| {
            let voice = s.voice.as_deref();
            let available = voice.is_some_and(|v| v.microphone.can_check());
            (
                voice.map_or_else(CheckView::default, |v| v.check),
                available,
            )
        })
    };
    when(
        move || read().1,
        move || {
            let press = press.clone();
            let button = action_button(
                move || {
                    local(if read().0.listening {
                        Text::OnboardingVoiceCheckStop
                    } else {
                        Text::OnboardingVoiceCheck
                    })
                },
                Kind::Secondary,
                || false,
            )
            .on_press(move || {
                press(if read().0.listening {
                    VoicePress::StopCheck
                } else {
                    VoicePress::CheckMicrophone
                });
            });
            let said = line(move || {
                let (check, _) = read();
                Some(if let Some(notice) = check.notice {
                    local(notice)
                } else if check.heard {
                    screen.with(|s| catalog().with_names(Text::OnboardingVoiceHeard, &s.assistant))
                } else {
                    local(Text::OnboardingVoiceCheckHelp)
                })
            });
            row(local(Text::OnboardingVoiceCheck), said, |_| button).style_when(
                || font_scale() > 1.0,
                |style| style.flex_col().items_stretch().gap(px(8.0)),
            )
        },
    )
}

fn microphone(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
    mode: Mode,
) -> impl IntoElement {
    let label = local(Text::VoiceMicrophone);
    let read = move || screen.with(|s| s.voice.as_ref().map(|v| v.microphone.clone()));
    let inventory = computed(move || read().map(|mic| (mic.revision, mic.observed)));
    let disabled = move || {
        read().is_none_or(|mic| mic.busy) || screen.with(|s| s.appearance_generation.is_none())
    };
    let notes = line(move || {
        let mic = read()?;
        let gone = match &mic.observed {
            Observation::Available { devices, .. } => mic
                .selected
                .as_ref()
                .is_some_and(|selected| devices.iter().all(|device| device.id != *selected)),
            _ => false,
        };
        let state = [
            mic.current().notice(),
            gone.then_some(Text::VoiceMicrophoneSelectedUnavailable),
            (mic.failed && !mic.chooses()).then_some(Text::VoiceMicrophoneActionFailed),
        ];
        let state: Vec<_> = state.into_iter().flatten().map(local).collect();
        Some(if state.is_empty() {
            local(Text::VoiceMicrophoneHelp)
        } else {
            state.join("\n")
        })
    });
    let status = move || {
        let mic = read()?;
        if mic.saving {
            return Some(local(Text::SettingsSaving));
        }
        if !mic.chooses() {
            return None;
        }
        let refused = mic.refused.map(|error| catalog().error(&error));
        let failed = || mic.failed.then(|| local(Text::VoiceMicrophoneActionFailed));
        refused.or_else(failed)
    };
    let notes = saving_notes(notes, status, []);
    let control = move |notes: ElementRef| {
        dynamic(move || match inventory.get() {
            Some((revision, Observation::Available { devices, .. })) => {
                let press = press.clone();
                let titles = std::iter::once(local(Text::VoiceMicrophoneDefault))
                    .chain(devices.iter().map(|device| device.name.clone()))
                    .collect();
                let ids: Vec<_> = devices.iter().map(|device| device.id.clone()).collect();
                fitting_dropdown(
                    label.clone(),
                    titles,
                    Some(local(Text::SettingsChoose)),
                    move || microphone_place(read()?.selected.as_ref(), &ids),
                    disabled,
                    move |place| {
                        press(VoicePress::Microphone {
                            revision,
                            item: microphone_item(place),
                        });
                    },
                )
                .flex_grow(1.0)
                .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
                .into_element()
            }
            Some((revision, Observation::Blocked)) => {
                let press = press.clone();
                action(
                    local(Os::MICROPHONE_SETTINGS),
                    Kind::Secondary,
                    disabled,
                    move || press(VoicePress::MicrophonePrivacy(revision)),
                )
                .into_element()
            }
            _ => view().into_element(),
        })
    };
    row_with_placement(
        local(Text::VoiceMicrophone),
        notes,
        Placement::Compact,
        control,
    )
    .style_when(
        move || mode == Mode::Welcome && font_scale() > 1.0,
        |style| style.flex_col().items_stretch().gap(px(8.0)),
    )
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
    catalog().get(text)
}

pub(super) fn feedback<T>(value: &Preference<T>) -> Option<String> {
    if value.pending {
        Some(local(Text::SettingsSaving))
    } else if let Some(error) = &value.error {
        Some(catalog().error(error))
    } else {
        value.send_error.map(local)
    }
}

pub(super) fn toggle(
    label: String,
    note: impl IntoElement,
    control: ElementRef,
    read: impl Fn() -> Preference<bool> + Copy + 'static,
    set: impl Fn(bool) + 'static,
) -> impl IntoElement {
    row(
        label.clone(),
        saving_notes(note, move || feedback(&read()), []),
        |notes| {
            switch(
                label,
                move || read().choice == Some(true),
                move || {
                    let state = read();
                    state.read_only || state.choice.is_none() || state.pending
                },
                set,
            )
            .element_ref(&control)
            .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
        },
    )
}

fn runtime_guide(message: &str) -> impl IntoElement {
    let package = local(Text::VoiceRuntimePackage);
    let linked = message.replacen(&package, &format!("[{package}]({RUNTIME_GUIDE})"), 1);
    let failed = signal(false);
    view()
        .child(
            text_view()
                .markdown(Some(linked.into()))
                .text_size(|| px(length(ThemeSize::TextCaption, 12.0)))
                .line_height(|| px(length(ThemeSize::LeadingCaption, 16.0)))
                .text_color(|| theme().muted_foreground)
                .links(TextViewLinks::Report)
                .classes(link_classes)
                .context_menu(Vec::from(link_menu(&catalog())))
                .on_link_press(move |_: &TextViewLinkPressEvent| {
                    super::launch(RUNTIME_GUIDE, failed);
                }),
        )
        .child(super::problem(move || failed.get(), Text::AboutOpenFailed))
}

/// A voice model's row: one line with what it does, its status and its size, which carries the
/// model's name for screen readers. Each model action includes that name in its accessible label.
fn model(
    label: Text,
    does: Text,
    name: Text,
    screen: Signal<Screen>,
    read: fn(&VoiceDisplay) -> Option<&Model>,
    press: impl Fn(VoicePress) + Clone + 'static,
    mode: Mode,
) -> impl IntoElement {
    let read_model = move || screen.with(|s| read(s.voice.as_deref()?).cloned());
    let downloading = computed(move || {
        read_model().is_some_and(|m| matches!(m.state, Some(PartState::Downloading { .. })))
    });
    let intents = computed(move || {
        read_model().map_or([None, None], |m| {
            [m.setup, m.remove]
                .map(|i| i.filter(|i| mode == Mode::Settings || welcome_offers(i.action)))
        })
    });
    let summary = computed(move || {
        read_model().map(|m| {
            if m.supported {
                catalog().voice_model_line(does, m.status, m.bytes)
            } else {
                local(m.status)
            }
        })
    });
    let note = computed(move || {
        let m = read_model()?;
        Some((m.request_error.or(m.failure), m.notice))
    });
    let notes = view()
        .child(dynamic(move || match summary.get() {
            Some(summary) => caption(summary)
                .accessibility_description(local(name))
                .into_element(),
            None => view().into_element(),
        }))
        .child(when(
            move || downloading.get(),
            move || {
                super::download_bar(local(label), move || {
                    percent(read_model().and_then(|m| m.state))
                })
            },
        ))
        .child(dynamic(move || match note.get() {
            Some((Some(error), _)) if error.key() == ErrorKey::VoiceRuntimeMissing => {
                runtime_guide(&catalog().error(&error)).into_element()
            }
            Some((Some(error), _)) => caption(catalog().error(&error)).into_element(),
            Some((None, Some(text))) => caption(local(text)).into_element(),
            _ => view().into_element(),
        }));
    let buttons = dynamic(move || {
        let press = press.clone();
        let [setup, remove] = intents.get();
        action_strip().children(setup.into_iter().chain(remove).map(move |intent| {
            let words = local(button_label(intent));
            let label = if intent.action == VoiceAction::Cancel {
                local(Text::VoiceCancelAccessible)
            } else {
                catalog().row_action(&local(name), &words)
            };
            let button = if intent.action == VoiceAction::Remove {
                growing(
                    compact(words, Kind::Secondary, || false),
                    ButtonSize::Compact,
                )
            } else {
                action_button(words, Kind::Secondary, || false)
            };
            let press = press.clone();
            button
                .accessibility_label(label)
                .on_press(move || press(VoicePress::Model(intent)))
        }))
    });
    row(local(label), notes, |_| buttons).style_when(
        move || intents.with(|intents| intents.iter().all(Option::is_some)) || font_scale() > 1.0,
        |s| s.flex_col().items_stretch().gap(px(8.0)),
    )
}

/// Install and Remove draw only the verb, so the model's line fits beside them.
fn button_label(intent: VoiceIntent) -> Text {
    match intent.action {
        VoiceAction::Install => Text::VoiceInstall,
        VoiceAction::Remove => Text::VoiceRemove,
        _ => intent.label(),
    }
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

/// The model row for the languages the English voice doesn't speak.
fn other_languages(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    model(
        Text::VoiceOtherLanguages,
        Text::VoiceOtherLanguagesSpoken,
        Text::VoiceSupertonicName,
        screen,
        |v| Some(&v.languages.as_ref()?.model),
        press,
        Mode::Settings,
    )
}

/// The model row for the voice that speaks from the graphics card while it has room, where offered.
fn graphics_card(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let offered = computed(move || {
        screen.with(|s| s.voice.as_ref().is_some_and(|v| v.graphics_card.is_some()))
    });
    when(
        move || offered.get(),
        move || {
            model(
                Text::VoiceGraphicsCard,
                Text::VoiceGraphicsCardDoes,
                Text::VoiceGraphicsCardName,
                screen,
                |v| v.graphics_card.as_ref(),
                press.clone(),
                Mode::Settings,
            )
        },
    )
}

fn language(
    screen: Signal<Screen>,
    press: impl Fn(VoicePress) + Clone + 'static,
) -> impl IntoElement {
    let read = move || {
        screen
            .with(|s| s.voice.as_ref()?.languages.clone())
            .map_or_else(Default::default, |v| (v.choice, v.voice_missing))
    };
    let label = local(Text::VoiceLanguage);
    let help = line(move || {
        Some(local(if read().1 {
            Text::VoiceLanguageMissing
        } else {
            Text::VoiceLanguageHelp
        }))
    });
    let kept = [Text::VoiceLanguageMissing, Text::VoiceLanguageHelp].map(local);
    let notes = saving_notes(help, move || feedback(&read().0), kept);
    row_with_placement(label.clone(), notes, Placement::Beside, |notes| {
        dropdown(
            label,
            SPOKEN_LANGUAGE_OPTIONS
                .into_iter()
                .map(|(_, title)| local(title))
                .collect(),
            None,
            move || {
                let choice = read().0.choice?;
                SPOKEN_LANGUAGE_OPTIONS
                    .iter()
                    .position(|(language, _)| *language == choice)
            },
            move || {
                let (state, _) = read();
                state.choice.is_none() || state.pending
            },
            move |place| {
                if let Some((language, _)) = SPOKEN_LANGUAGE_OPTIONS.get(place) {
                    press(VoicePress::Language(*language));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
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
    let help = line(move || (!read().read_only).then(|| local(Text::VoiceFreeMemoryHelp)));
    let notes = saving_notes(help, move || feedback(&read()), []);
    row_with_placement(label.clone(), notes, Placement::Beside, |notes| {
        dropdown(
            label,
            STT_UNLOAD_OPTIONS
                .into_iter()
                .map(|(_, title)| local(title))
                .collect(),
            None,
            move || {
                let choice = read().choice?;
                STT_UNLOAD_OPTIONS
                    .iter()
                    .position(|(policy, _)| *policy == choice)
            },
            move || {
                let state = read();
                state.read_only || state.choice.is_none() || state.pending
            },
            move |place| {
                if let Some((policy, _)) = STT_UNLOAD_OPTIONS.get(place) {
                    press(VoicePress::Idle(*policy));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

#[cfg(test)]
mod tests {
    use nsh_core::element::{Component, NoEvent, Root, Scope, element_ref, signal};
    use nsh_core::tailwind::state;
    use nsh_core::{AccessibilityRole, ApproxTextEngine, Core, MountItem, Points, Size};

    use std::sync::Arc;

    use kumochi_protocol::message::MicrophoneId;
    use kumochi_shell_core::settings::MicrophoneDevice;

    use super::*;
    use crate::ui::theme as tokens;

    /// Voice settings with a saved microphone that isn't connected.
    fn unplugged() -> Screen {
        let model = || Model {
            supported: true,
            bytes: 0,
            state: None,
            status: Text::VoiceNotInstalled,
            setup: None,
            remove: None,
            request_error: None,
            failure: None,
            notice: None,
        };
        let id = |id| MicrophoneId::new(id).expect("a valid id");
        Screen {
            appearance_generation: Some(1),
            voice: Some(Arc::new(VoiceDisplay {
                link_notice: None,
                use_voice: Preference::default(),
                hearing_you: model(),
                microphone: MicrophoneView {
                    observed: Observation::Available {
                        devices: Arc::new([MicrophoneDevice {
                            id: id("usb"),
                            name: "USB".to_owned(),
                        }]),
                        access: kumochi_shell_core::settings::MicrophoneAccess::Allowed,
                    },
                    revision: 1,
                    selected: Some(id("gone")),
                    busy: false,
                    saving: false,
                    refused: None,
                    failed: false,
                    captures: true,
                    opens: 0,
                },
                speak_answers: Preference::default(),
                speak_restart_needed: false,
                talking_back: model(),
                languages: None,
                graphics_card: None,
                sample: SampleView::default(),
                can_play: false,
                idle: Preference::default(),
                check: CheckView::default(),
            })),
            ..Screen::default()
        }
    }

    /// The switches beside the rows: off, on, and on but disabled.
    const SWITCHES: [&str; 3] = ["off", "on", "disabled"];

    /// The rows and controls under test, as the Voice page builds them.
    struct Rows;

    impl Component for Rows {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let saving = || Preference {
                choice: Some(true),
                read_only: false,
                pending: true,
                error: None,
                send_error: None,
            };
            let switches = [(false, false), (true, false), (true, true)].map(|(on, disabled)| {
                let label = SWITCHES[usize::from(on) + usize::from(disabled)];
                switch(label.to_owned(), move || on, move || disabled, |_| {})
            });
            let screen = signal(unplugged());
            view()
                .child(microphone(screen, |_| {}, Mode::Settings))
                .child(idle(screen, |_| {}))
                .child(toggle(
                    local(Text::SpeakAnswersAloud),
                    caption(local(Text::SpokenRepliesRestartToHear)),
                    element_ref(),
                    saving,
                    |_| {},
                ))
                .child(dropdown(
                    "Open".to_owned(),
                    vec!["One".to_owned()],
                    None,
                    || Some(0),
                    || false,
                    |_| {},
                ))
                .children(switches)
        }
    }

    fn mount() -> (Core<ApproxTextEngine>, Vec<MountItem>) {
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(tokens::tokens().expect("the theme reads"));
        core.mount_root(&Root::new::<Rows>(|| ()));
        let mut items = core.commit().map_or_default(|batch| batch.items);
        core.run_component_tasks();
        items.extend(core.commit().map_or_default(|batch| batch.items));
        (core, items)
    }

    /// The microphone's row where the system blocks it and its settings didn't open.
    struct Blocked;

    impl Component for Blocked {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let mut screen = unplugged();
            let voice = Arc::make_mut(screen.voice.as_mut().expect("offered"));
            voice.microphone.observed = Observation::Blocked;
            voice.microphone.failed = true;
            microphone(signal(screen), |_| {}, Mode::Settings)
        }
    }

    /// Settings that didn't open are no save's refusal: the row says so, under why it is blocked.
    #[test]
    fn blocked_microphone_settings_that_fail_to_open_say_so() {
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(tokens::tokens().expect("the theme reads"));
        core.mount_root(&Root::new::<Blocked>(|| ()));
        let items = core.commit().map_or_default(|batch| batch.items);
        text_id(
            &items,
            "Microphone access is blocked.\nThe microphone action could not be completed.",
        );
    }

    /// The control named `label`, with what screen readers hear of it.
    fn control<'a>(items: &'a [MountItem], label: &str) -> (u32, &'a nsh_core::Accessibility) {
        items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some(label) =>
                {
                    Some((*id, &props.accessibility))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{label:?} is mounted"))
    }

    fn parent(items: &[MountItem], of: u32) -> Option<u32> {
        items.iter().find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == of => Some(*parent),
            _ => None,
        })
    }

    fn text_id(items: &[MountItem], words: &str) -> u32 {
        items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if &*text.text == words => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{words:?} is shown"))
    }

    /// The texts inside `root`, in the order they were mounted.
    fn texts_under(items: &[MountItem], root: u32) -> Vec<&str> {
        items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { id, text, .. }
                    if !text.text.is_empty()
                        && std::iter::successors(Some(*id), |&id| parent(items, id))
                            .any(|id| id == root) =>
                {
                    Some(&*text.text)
                }
                _ => None,
            })
            .collect()
    }

    /// The last background `id` was given in `items`.
    fn fill(items: &[MountItem], of: u32) -> Option<u32> {
        items.iter().rev().find_map(|item| match item {
            MountItem::ViewStyle { id, style } if *id == of => Some(style.background_color.0),
            _ => None,
        })
    }

    /// `id`'s new background once the platform reports `states` on `of`, if it changed.
    fn fill_while(core: &mut Core<ApproxTextEngine>, of: u32, states: u16, id: u32) -> Option<u32> {
        core.set_states(of, states);
        fill(&core.commit().map_or_default(|batch| batch.items), id)
    }

    #[test]
    fn an_unplugged_microphone_asks_for_one_and_a_loading_choice_stays_blank() {
        let (_core, items) = mount();
        let choose = local(Text::SettingsChoose);
        let value = |(_, a): (u32, &nsh_core::Accessibility)| {
            a.value
                .as_ref()
                .and_then(|v| v.text.as_deref().map(str::to_owned))
        };
        let [microphone, idle] = [Text::VoiceMicrophone, Text::VoiceFreeMemory]
            .map(|label| control(&items, &local(label)));
        assert_eq!(
            [microphone.1.role, idle.1.role],
            [AccessibilityRole::Combobox; 2]
        );
        assert_eq!(
            [value(microphone), value(idle)],
            [Some(choose.clone()), None]
        );
        text_id(&items, &choose);
    }

    #[test]
    fn a_row_s_notes_describe_its_control() {
        let (_core, items) = mount();
        let (_, microphone) = control(&items, &local(Text::VoiceMicrophone));
        let notes = microphone
            .described_by
            .expect("the microphone dropdown names its notes");
        assert_eq!(
            texts_under(&items, notes),
            [local(Text::VoiceMicrophoneSelectedUnavailable)]
        );
        let (_, idle) = control(&items, &local(Text::VoiceFreeMemory));
        let notes = idle
            .described_by
            .expect("the idle dropdown names its notes");
        assert_eq!(
            parent(&items, notes),
            parent(&items, text_id(&items, &local(Text::VoiceFreeMemory))),
            "the notes sit under the row's label"
        );
        assert_eq!(
            texts_under(&items, notes),
            [local(Text::VoiceFreeMemoryHelp)]
        );
        let (_, speak) = control(&items, &local(Text::SpeakAnswersAloud));
        let notes = speak.described_by.expect("the switch names its notes");
        assert_eq!(
            texts_under(&items, notes),
            [
                local(Text::SpokenRepliesRestartToHear),
                local(Text::SettingsSaving)
            ]
        );
    }

    #[test]
    fn the_dropdown_trigger_and_the_switch_answer_the_pointer() {
        let (mut core, items) = mount();
        let (trigger, _) = control(&items, "Open");
        let rest = fill(&items, trigger).expect("the trigger has a fill");
        assert_eq!(rest & 0xff, 0, "the trigger rests clear");
        let hover = fill_while(&mut core, trigger, state::HOVERED, trigger);
        let press = fill_while(&mut core, trigger, state::HOVERED | state::PRESSED, trigger);
        assert_eq!(
            [hover.map(|c| c & 0xff), press.map(|c| c & 0xff)],
            [Some(15), Some(31)]
        );

        // The trigger's ink is `foreground`, opaque under its hover's alpha; the thumb is drawn in
        // `primary_foreground`.
        let foreground = hover.expect("the trigger's hover") | 0xff;
        let child = |root| {
            items
                .iter()
                .find_map(|item| match item {
                    MountItem::Insert { parent, child, .. } if *parent == root => Some(*child),
                    _ => None,
                })
                .expect("a part inside")
        };
        for (i, label) in SWITCHES.into_iter().enumerate() {
            let (root, _) = control(&items, label);
            let track = child(root);
            let rest = fill(&items, track).expect("the track has a fill");
            let hover = fill_while(&mut core, root, state::HOVERED, track).unwrap_or(rest);
            let press = fill_while(&mut core, root, state::HOVERED | state::PRESSED, track)
                .unwrap_or(hover);
            if i == 2 {
                assert_eq!(
                    [hover, press],
                    [rest, rest],
                    "a disabled switch stays at rest"
                );
                continue;
            }
            let ink = if i == 0 {
                foreground
            } else {
                fill(&items, child(track)).expect("the thumb's fill")
            };
            // Every colour channel stays between the fill and the ink, give or take rounding; each
            // far enough from the ink to show 6% of the way moves toward it, and further pressed.
            let channels = [24, 16, 8, 0].map(|shift| {
                [rest, hover, press, ink].map(|c| i32::try_from((c >> shift) & 0xff).unwrap_or(0))
            });
            for [rest, hover, press, ink] in channels {
                let (low, high) = (rest.min(ink) - 1, rest.max(ink) + 1);
                assert!(
                    (low..=high).contains(&hover) && (low..=high).contains(&press),
                    "switch {i}: {rest} -> {hover} -> {press} strays from {ink}"
                );
            }
            let telling: Vec<_> = channels
                .iter()
                .filter(|[rest, .., ink]| (ink - rest).abs() >= 40)
                .collect();
            assert!(
                !telling.is_empty(),
                "switch {i}: the ink differs from the track"
            );
            for (channel, &&[rest, hover, press, ink]) in telling.iter().enumerate() {
                let (toward, far) = ((ink - rest).signum(), (press - rest).abs());
                assert!(
                    (hover - rest).signum() == toward
                        && (press - rest).signum() == toward
                        && far > (hover - rest).abs()
                        && far <= (ink - rest).abs(),
                    "switch {i}, channel {channel}: {rest} -> {hover} -> {press} toward {ink}"
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn first_light_voice_names_the_build_limit_and_preserves_disabled_choices() {
        use crate::platform::shell::Shell;
        use nsh_core::Checked;

        struct FirstLight<const WELCOME: bool>;

        impl<const WELCOME: bool> Component for FirstLight<WELCOME> {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let mode = if WELCOME {
                    Mode::Welcome
                } else {
                    Mode::Settings
                };
                content(signal(Shell::first_light_voice_screen()), |_| {}, mode)
            }
        }

        for page in [
            Root::new::<FirstLight<false>>(|| ()),
            Root::new::<FirstLight<true>>(|| ()),
        ] {
            let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
            core.set_tokens(tokens::tokens().expect("the theme reads"));
            core.mount_root(&page);
            let mut items = core.commit().map_or_default(|batch| batch.items);
            core.run_component_tasks();
            items.extend(core.commit().map_or_default(|batch| batch.items));
            for words in [
                "Speech input isn’t available in this build.",
                "Spoken replies aren’t available in this build.",
            ] {
                text_id(&items, words);
            }
            // The Mac's microphone row is on: before its first read, it hasn't been checked.
            text_id(&items, "Microphone access could not be checked.");
            assert!(!items.iter().any(|item| matches!(
                item,
                MountItem::Text { text, .. } if &*text.text == "Microphone access isn’t available in this build."
            )));
            for key in [Text::VoiceUse, Text::SpeakAnswersAloud] {
                let (_, switch) = control(&items, &local(key));
                assert_eq!(switch.state.checked, Some(Checked::True));
                assert!(switch.state.disabled);
            }
            for key in [Text::VoiceFreeMemory, Text::VoiceKumo] {
                assert!(control(&items, &local(key)).1.state.disabled);
            }
        }
    }

    #[derive(Clone, PartialEq, nsh_core::element::Props)]
    struct PageProps {
        welcome: bool,
        selected_mic: Option<String>,
    }

    struct Page;

    impl Component for Page {
        type Props = PageProps;
        type Event = NoEvent;

        fn view(props: PageProps, _: Scope<NoEvent>) -> impl IntoElement {
            let mut voice = VoiceDisplay::installed([670_478_772, 65_051_089]);
            if let Some(name) = props.selected_mic {
                let Observation::Available { devices, .. } = &mut voice.microphone.observed else {
                    panic!("the fixture microphone is available");
                };
                let device = &mut Arc::make_mut(devices)[0];
                device.name = name;
                voice.microphone.selected = Some(device.id.clone());
            }
            let screen = signal(Screen {
                appearance_generation: Some(1),
                voice: Some(Arc::new(voice)),
                ..Screen::default()
            });
            let mode = if props.welcome {
                Mode::Welcome
            } else {
                Mode::Settings
            };
            content(screen, |_| {}, mode)
        }
    }

    fn mounted_voice(
        props: PageProps,
        size: (f32, f32, bool),
    ) -> (Core<ApproxTextEngine>, Vec<MountItem>) {
        mounted_page(&Root::new::<Page>(move || props.clone()), size)
    }

    fn mounted_page(
        page: &Root,
        (width, font_scale, rtl): (f32, f32, bool),
    ) -> (Core<ApproxTextEngine>, Vec<MountItem>) {
        let window = Size::new(Points(width), Points(656.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_tokens(tokens::tokens().expect("the theme reads"));
        core.set_font_scale(font_scale);
        core.set_environment(nsh_core::element::Environment {
            window,
            font_scale,
            rtl,
            ..Default::default()
        });
        core.mount_root(page);
        let mut items = core.commit().expect("the Voice rows mounted").items;
        core.run_component_tasks();
        items.extend(core.commit().map_or_default(|batch| batch.items));
        (core, items)
    }

    fn bounds(core: &Core<ApproxTextEngine>, id: u32) -> nsh_core::Bounds<Points> {
        let node = core.measure(id).expect("the control is laid out");
        nsh_core::Bounds::new(node.page, node.frame.size)
    }

    #[test]
    fn a_long_microphone_name_keeps_its_arrow_and_full_accessible_value() {
        use nsh_core::{EllipsizeMode, EventKind, EventPayload, PressEvent};

        const NAME: &str = "Headset Microphone (Realtek High Definition Audio)";
        for (welcome, narrow) in [(true, 304.0), (false, 332.0)] {
            for (width, scale) in [(384.0, 1.0), (384.0, 1.25), (narrow, 2.25)] {
                for rtl in [false, true] {
                    let (mut core, items) = mounted_voice(
                        PageProps {
                            welcome,
                            selected_mic: Some(NAME.into()),
                        },
                        (width, scale, rtl),
                    );
                    let (trigger, spoken) = control(&items, &local(Text::VoiceMicrophone));
                    assert_eq!(
                        spoken
                            .value
                            .as_ref()
                            .and_then(|value| value.text.as_deref()),
                        Some(NAME)
                    );
                    let button = bounds(&core, trigger);
                    let label = text_id(&items, NAME);
                    let arrow = items
                        .iter()
                        .find_map(|item| match item {
                            MountItem::Text { id, text, .. }
                                if &*text.text == "▾" && parent(&items, *id) == Some(trigger) =>
                            {
                                Some(bounds(&core, *id))
                            }
                            _ => None,
                        })
                        .expect("the microphone trigger has an arrow");
                    assert!(
                        button.origin.x >= Points::ZERO
                            && button.right() <= Points(width)
                            && arrow.origin.x >= button.origin.x
                            && arrow.right() <= button.right()
                            && arrow.size.width > Points::ZERO,
                        "{scale}× rtl={rtl}: trigger {button:?}, arrow {arrow:?} in {width}pt"
                    );
                    let selected = bounds(&core, label);
                    assert!(
                        selected.origin.x >= button.origin.x && selected.right() <= button.right()
                    );
                    assert!(
                        if rtl {
                            selected.origin.x >= arrow.right()
                        } else {
                            selected.right() <= arrow.origin.x
                        },
                        "the name and arrow do not overlap: {selected:?}, {arrow:?}"
                    );
                    assert!(items.iter().any(|item| matches!(item,
                        MountItem::Text { id, text, .. } if *id == label
                            && text.max_lines == 1 && text.ellipsize == EllipsizeMode::Tail
                    )));

                    assert!(core.component_event(
                        trigger,
                        EventKind::Press,
                        &EventPayload::Press(PressEvent::default()),
                    ));
                    core.run_component_tasks();
                    let opened = core.commit().expect("opening mounts the list").items;
                    assert!(opened.iter().any(|item| matches!(item,
                        MountItem::Text { text, .. } if &*text.text == NAME && text.max_lines == 0
                    )));
                }
            }
        }
    }

    #[test]
    fn voice_labels_stack_only_when_their_controls_need_the_room() {
        for (width, scale, stacked) in [
            (304.0, 1.0, false),
            (304.0, 2.25, true),
            (584.0, 2.25, false),
        ] {
            for rtl in [false, true] {
                let (core, items) = mounted_voice(
                    PageProps {
                        welcome: true,
                        selected_mic: Some("USB".into()),
                    },
                    (width, scale, rtl),
                );
                for name in [Text::VoiceKumo, Text::VoiceFreeMemory] {
                    let label = bounds(&core, text_id(&items, &local(name)));
                    let trigger = bounds(&core, control(&items, &local(name)).0);
                    if stacked {
                        assert!(
                            label.bottom() <= trigger.origin.y && label.size.width >= Points(160.0),
                            "{name:?} needs a full line above its picker: {label:?}, {trigger:?}"
                        );
                    } else {
                        assert!(
                            label.origin.y < trigger.bottom() && trigger.origin.y < label.bottom(),
                            "{name:?} should stay beside its picker at {width}pt and {scale}×"
                        );
                    }
                }
            }
        }
    }

    struct ModelRow<const RETRY: bool>;

    impl<const RETRY: bool> Component for ModelRow<RETRY> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            use kumochi_protocol::message::ErrorKey;
            use kumochi_protocol::voice::VoicePart;

            let mut voice = VoiceDisplay::installed([670_478_772, 65_051_089]);
            if RETRY {
                voice.talking_back.state = Some(PartState::Failed {
                    key: ErrorKey::VoiceStorage,
                    installed: true,
                });
                voice.talking_back.setup = Some(VoiceIntent::for_tests(
                    VoicePart::SpokenReplies,
                    VoiceAction::Retry,
                ));
            }
            let screen = signal(Screen {
                voice: Some(Arc::new(voice)),
                ..Screen::default()
            });
            model(
                Text::VoiceTalkingBack,
                Text::VoiceJuniperVoice,
                Text::VoiceSpokenRepliesName,
                screen,
                |voice| Some(&voice.talking_back),
                |_| {},
                Mode::Settings,
            )
        }
    }

    fn mounted_model_row<const RETRY: bool>(
        font_scale: f32,
    ) -> (Core<ApproxTextEngine>, Vec<MountItem>) {
        // The 520pt Settings window leaves 332pt for its content.
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(332.0), Points(480.0)));
        core.set_tokens(tokens::tokens().expect("the theme reads"));
        core.set_font_scale(font_scale);
        core.set_environment(nsh_core::element::Environment {
            font_scale,
            ..nsh_core::element::Environment::default()
        });
        core.set_tree_order_tracking(true);
        core.mount_root(&Root::new::<ModelRow<RETRY>>(|| ()));
        let items = core.commit().expect("the voice model row mounted").items;
        (core, items)
    }

    fn frame(items: &[MountItem], node: u32) -> nsh_core::Bounds<Points> {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == node => Some(*frame),
                _ => None,
            })
            .expect("the node is laid out")
    }

    #[test]
    fn voice_model_actions_stay_in_bounds_at_minimum_width_and_large_text() {
        let (core, items) = mounted_model_row::<true>(1.4);
        let order = items
            .iter()
            .find_map(|item| match item {
                MountItem::TreeOrder(order) => Some(order),
                _ => None,
            })
            .expect("tab traversal order");
        let mut labels = Vec::new();
        for node in order {
            let props = items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if id == node && props.accessibility.role == AccessibilityRole::Button =>
                {
                    Some(props)
                }
                _ => None,
            });
            let Some(props) = props else { continue };
            let words = texts_under(&items, *node);
            assert!(props.focus_stop(core.listens(*node, nsh_core::EventKind::Press)));
            for (child, parent) in std::iter::successors(Some(*node), |&id| parent(&items, id))
                .zip(std::iter::successors(parent(&items, *node), |&id| {
                    parent(&items, id)
                }))
                .take_while(|(_, parent)| *parent != nsh_core::ROOT_ID)
            {
                let child = frame(&items, child);
                let parent = frame(&items, parent);
                assert!(
                    child.origin.x >= Points::ZERO
                        && child.origin.y >= Points::ZERO
                        && child.right() <= parent.size.width
                        && child.bottom() <= parent.size.height,
                    "{words:?}: {child:?} outside {parent:?}"
                );
            }
            labels.extend(words);
        }
        assert_eq!(labels, ["Retry spoken replies setup", "Remove"]);
    }

    #[test]
    fn a_single_voice_model_action_stays_beside_its_label_until_text_grows() {
        for (font_scale, stacked) in [(1.0, false), (1.4, true)] {
            let (_, items) = mounted_model_row::<false>(font_scale);
            let bounds = |words: &str| {
                let node = text_id(&items, words);
                let mut bounds = frame(&items, node);
                for ancestor in
                    std::iter::successors(parent(&items, node), |&id| parent(&items, id))
                        .take_while(|id| *id != nsh_core::ROOT_ID)
                {
                    let origin = frame(&items, ancestor).origin;
                    bounds.origin.x += origin.x;
                    bounds.origin.y += origin.y;
                }
                bounds
            };
            let label = bounds(&local(Text::VoiceTalkingBack));
            let remove = bounds(&local(Text::VoiceRemove));
            if stacked {
                assert!(remove.origin.y >= label.bottom(), "at {font_scale}×");
            } else {
                assert!(
                    remove.origin.x >= label.right()
                        && remove.origin.y < label.bottom()
                        && label.origin.y < remove.bottom(),
                    "at {font_scale}×: {remove:?} is not beside {label:?}"
                );
            }
        }
    }

    fn mounted_runtime_guide() -> (Core<ApproxTextEngine>, Vec<MountItem>) {
        use nsh_core::element::Environment;

        struct Missing;
        impl Component for Missing {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let mut voice = VoiceDisplay::with_every_voice();
                let gpu = voice.graphics_card.as_mut().unwrap();
                gpu.failure = Some(ErrorKey::VoiceRuntimeMissing.into());
                let screen = signal(Screen {
                    voice: Some(Arc::new(voice)),
                    ..Screen::default()
                });
                graphics_card(screen, |_| {})
            }
        }
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(332.0), Points(480.0)));
        core.set_tokens(tokens::tokens().unwrap());
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            ..Environment::default()
        });
        core.mount_root(&Root::new::<Missing>(|| ()));
        let mut items = core.commit().unwrap().items;
        core.run_component_tasks();
        items.extend(core.commit().map_or_default(|batch| batch.items));
        (core, items)
    }

    fn runtime_message(items: &[MountItem]) -> &nsh_core::AttributedText {
        let message = "This needs the Microsoft Visual C++ Redistributable (x64). Install it, then try again.";
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { text, .. } if &*text.text == message => Some(text.as_ref()),
                _ => None,
            })
            .expect("the complete message without markup")
    }

    #[test]
    fn the_graphics_card_runtime_message_links_only_the_package_name_to_microsoft() {
        use nsh_core::{EventKind, EventPayload, PressEvent};

        let (mut core, mut items) = mounted_runtime_guide();
        let text = runtime_message(&items);
        assert_eq!(text.links.len(), 1);
        assert_eq!(text.link_href(0), Some(RUNTIME_GUIDE));
        let link = text.links[0];
        assert!(link.focus_stop);
        let range = usize::try_from(link.start).unwrap()..usize::try_from(link.end).unwrap();
        assert_eq!(&text.text[range], local(Text::VoiceRuntimePackage));
        let mut opens = Vec::new();
        core.take_url_opens(&mut opens);
        assert_eq!(opens.len(), 0);
        assert!(core.component_event(
            link.node,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default())
        ));
        core.run_component_tasks();
        core.take_url_opens(&mut opens);
        assert_eq!(opens.len(), 1);
        assert_eq!(opens[0].1, RUNTIME_GUIDE);
        core.answer_open_url(opens[0].0, false);
        core.run_component_tasks();
        items.extend(core.commit().unwrap().items);
        let failure = text_id(&items, &local(Text::AboutOpenFailed));
        let mut path = Vec::new();
        core.key_path(failure, &mut path);
        assert!(
            items.iter().any(|item| matches!(item,
                MountItem::ViewProps { id, props } if path.contains(id)
                    && props.accessibility.live_region == nsh_core::LiveRegion::Polite
            )),
            "a failed open is announced"
        );
    }

    #[test]
    fn the_runtime_guide_shows_keyboard_focus_on_the_package_name() {
        let (mut core, mut items) = mounted_runtime_guide();
        let link = runtime_message(&items).links[0];
        let style = |items: &[MountItem]| {
            runtime_message(items)
                .spans
                .iter()
                .find(|span| span.start <= link.start && link.start < span.end)
                .unwrap()
                .style
        };
        let resting = style(&items);
        assert_eq!(resting.background, None);
        assert_eq!(resting.decoration_color, Some(resting.color));
        core.set_input_modality(nsh_core::platform::InputModality::Keyboard);
        core.set_states(link.node, state::FOCUSED);
        core.run_component_tasks();
        items.extend(core.commit().map_or_default(|batch| batch.items));
        let focused = style(&items);
        assert_eq!(focused.background.map(|b| b.color), Some(resting.color));
        assert_ne!(focused.color, resting.color);
        assert_eq!(focused.color.0, 0xFFFF_FFFF);
    }

    #[test]
    fn the_runtime_guide_menu_offers_only_open_and_copy_link() {
        use nsh_core::desktop::{DesktopCommand, MenuItem};
        use nsh_core::{Command, ContextMenuEvent, EventKind, EventPayload};

        let (mut core, items) = mounted_runtime_guide();
        let link = runtime_message(&items).links[0];
        assert!(core.component_event(
            link.node,
            EventKind::ContextMenu,
            &EventPayload::ContextMenu(ContextMenuEvent::default())
        ));
        let batch = core.commit().unwrap();
        let menu = batch.items.iter().find_map(|item| {
            if let MountItem::Command {
                command: Command::Desktop(command),
                ..
            } = item
                && let DesktopCommand::PopupMenu { items, .. } = command.as_ref()
            {
                Some(&items[..])
            } else {
                None
            }
        });
        let Some([MenuItem::Action(open), MenuItem::Action(copy)]) = menu else {
            panic!("the guide offers two link actions");
        };
        assert_eq!(
            [open.label.as_str(), copy.label.as_str()],
            [local(Text::ChatOpenLink), local(Text::ChatCopyLink)]
        );
    }

    #[test]
    fn voice_actions_name_their_targets_without_changing_the_drawn_words() {
        struct Voices<const PLAYING: bool>;

        impl<const PLAYING: bool> Component for Voices<PLAYING> {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let mut voice = VoiceDisplay::with_every_voice();
                let languages = voice.languages.as_mut().unwrap();
                if PLAYING {
                    languages.model.state = Some(PartState::Ready);
                    languages.model.setup = None;
                    voice.hearing_you.state = Some(PartState::Downloading { done: 1, total: 2 });
                    voice.hearing_you.setup = Some(VoiceIntent::for_tests(
                        VoicePart::SpeechInput,
                        VoiceAction::Cancel,
                    ));
                    voice.hearing_you.remove = None;
                    voice.sample.active = true;
                } else {
                    languages.choice.choice = Some(SpokenLanguage::English);
                }
                let gpu = voice.graphics_card.as_mut().unwrap();
                gpu.state = Some(PartState::Failed {
                    key: ErrorKey::VoiceStorage,
                    installed: true,
                });
                gpu.setup = Some(VoiceIntent::for_tests(
                    VoicePart::SpokenRepliesGpu,
                    VoiceAction::Retry,
                ));
                let screen = signal(Screen {
                    voice: Some(Arc::new(voice)),
                    ..Screen::default()
                });
                content(screen, |_| {}, Mode::Settings)
            }
        }

        let mount = |page: &Root| mounted_page(page, (584.0, 1.0, false)).1;
        let items = mount(&Root::of::<Voices<false>>());
        let description = |words: &str| {
            let id = text_id(&items, words);
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id: of, props } if *of == id => props
                    .accessibility
                    .description
                    .as_deref()
                    .map(str::to_owned),
                _ => None,
            })
        };
        for (label, line, name) in [
            (
                Text::VoiceHearingYou,
                "Speech to text · Installed · 670 MB",
                "Parakeet TDT 0.6B v3 · int8",
            ),
            (
                Text::VoiceTalkingBack,
                "Juniper’s voice · Installed · 65 MB",
                "Phonon 31M (Q8) · Juniper",
            ),
        ] {
            let row = parent(&items, text_id(&items, &local(label))).expect("the label's column");
            let shown = texts_under(&items, row);
            assert_eq!(shown, [local(label).as_str(), line], "{line}");
            assert_eq!(description(line).as_deref(), Some(name));
        }
        let assert_button = |items: &[MountItem], name: &str, drawn: &str| {
            let (id, accessibility) = control(items, name);
            assert_eq!(accessibility.role, AccessibilityRole::Button, "{name}");
            assert_eq!(texts_under(items, id), [drawn], "{name}");
        };
        for (name, drawn) in [
            ("Parakeet TDT 0.6B v3 · int8, Remove", "Remove"),
            ("Phonon 31M (Q8) · Juniper, Remove", "Remove"),
            ("Supertonic 3 (int8), Install", "Install"),
            ("LFM3-Audio 2B (Q4_K_M), Retry setup", "Retry setup"),
            ("LFM3-Audio 2B (Q4_K_M), Remove", "Remove"),
            ("Juniper, Play", "Play"),
        ] {
            assert_button(&items, name, drawn);
        }
        assert!(
            items.iter().all(|item| !matches!(
                item,
                MountItem::Text { text, .. } if text.text.contains("Parakeet") || text.text.contains("Phonon")
            )),
            "the model names are not shown"
        );

        let items = mount(&Root::of::<Voices<true>>());
        assert_button(&items, "Kumo’s voice, Stop", "Stop");
        assert_button(
            &items,
            &local(Text::VoiceCancelAccessible),
            "Cancel voice setup",
        );
    }

    /// Welcome's check row over the unplugged screen while the check listens, having heard or not,
    /// with an assistant's name.
    struct CheckRow<const HEARD: bool>;

    impl<const HEARD: bool> Component for CheckRow<HEARD> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let mut screen = unplugged();
            screen.assistant = "Juniper".to_owned();
            if let Some(voice) = screen.voice.as_mut() {
                Arc::make_mut(voice).check = CheckView {
                    listening: true,
                    heard: HEARD,
                    notice: None,
                };
            }
            microphone_check(signal(screen), |_| {})
        }
    }

    /// The texts the check row shows, with motion reduced or not.
    fn check_texts<const HEARD: bool, const REDUCED: bool>() -> Vec<String> {
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(tokens::tokens().expect("the theme reads"));
        core.set_environment(nsh_core::element::Environment {
            reduce_motion: REDUCED,
            ..nsh_core::element::Environment::default()
        });
        core.mount_root(&Root::new::<CheckRow<HEARD>>(|| ()));
        let items = core.commit().map_or_default(|batch| batch.items);
        items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } => Some(text.text.clone()),
                _ => None,
            })
            .collect()
    }

    /// "{assistant} hears you" shows once the check heard, whether or not motion is reduced, since
    /// reduced motion stills Kumo's light. Mutation: the row never says it heard.
    #[test]
    fn the_check_row_says_it_hears_you_in_either_motion() {
        let rows = [
            (
                false,
                check_texts::<false, false>(),
                check_texts::<true, false>(),
            ),
            (
                true,
                check_texts::<false, true>(),
                check_texts::<true, true>(),
            ),
        ];
        for (reduce_motion, quiet, heard) in rows {
            let stop = local(Text::OnboardingVoiceCheckStop);
            assert!(quiet.contains(&stop), "reduced {reduce_motion}: {quiet:?}");
            assert!(quiet.iter().any(|line| line.contains("your microphone")));
            assert!(
                !quiet.iter().any(|text| text.contains("hears you")),
                "reduced {reduce_motion}: {quiet:?}"
            );
            assert!(
                heard.contains(&"Juniper hears you".to_owned()),
                "reduced {reduce_motion}: {heard:?}"
            );
        }
    }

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
