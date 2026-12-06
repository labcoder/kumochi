//! The settings pump's endpoint observation and confirmed, profile-local choice.

use std::fmt;
use std::sync::Arc;

use kumochi_protocol::message::{
    ControlToBrain, MicrophoneId, VoicePreviewAction, VoicePreviewState,
};
use kumochi_shell_core::presence::wanted::Generation;
use kumochi_shell_core::settings::{
    Microphone, MicrophoneDevice, Save, VoiceHost, VoicePlatformAction,
};

use super::{Next, Owed, Shell};
use crate::platform::erase::Page;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) enum Observation {
    #[default]
    Unknown,
    Unavailable,
    Blocked,
    Available {
        devices: Arc<[MicrophoneDevice]>,
        access_unverified: bool,
    },
}

impl fmt::Debug for Observation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("Unknown"),
            Self::Unavailable => f.write_str("Unavailable"),
            Self::Blocked => f.write_str("Blocked"),
            Self::Available { devices, .. } => {
                f.debug_tuple("Available").field(&devices.len()).finish()
            }
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct MicrophoneView {
    pub(crate) observed: Observation,
    pub(crate) revision: u64,
    pub(crate) selected: Option<MicrophoneId>,
    pub(crate) busy: bool,
    pub(crate) failed: bool,
}

impl MicrophoneView {
    pub(crate) fn current(&self) -> Microphone<'_> {
        match &self.observed {
            Observation::Unknown => Microphone::Unknown,
            Observation::Unavailable => Microphone::Unavailable,
            Observation::Blocked => Microphone::Blocked {
                windows_settings_available: true,
            },
            Observation::Available {
                devices,
                access_unverified,
            } => Microphone::Available {
                devices,
                selected: self.selected.as_ref(),
                access_unverified: *access_unverified,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Work {
    Observe(u64),
    Privacy(u64),
}

#[derive(Clone, Copy)]
pub(crate) enum PrivacyLaunch {
    Opened,
    Unavailable,
}

#[derive(Clone, Copy)]
pub(super) enum MicPress {
    Refresh,
    Select { revision: u64, item: Option<usize> },
    Privacy(u64),
}

enum Action {
    Refresh,
    Select(Option<MicrophoneId>),
    Privacy,
}

struct Check {
    ticket: u64,
    admission: Admission,
    action: Action,
}

#[derive(Clone, Copy)]
pub(super) enum SettingsHost {
    App(u64),
    Panel(u64),
    Window(Generation),
}

#[derive(Clone, Copy)]
pub(super) struct Admission {
    pub(super) host: SettingsHost,
    pub(super) generation: u64,
}

#[derive(Default)]
pub(super) struct Devices {
    observed: Observation,
    ticket: u64,
    revision: u64,
    pending: Option<Check>,
    refresh: Option<Admission>,
    launching: Option<(u64, Admission)>,
    failed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SampleView {
    pub(crate) active: bool,
    pub(crate) stopping: bool,
    pub(crate) failed: bool,
}

#[derive(Debug, Default)]
pub(super) struct Sample {
    request: u32,
    view: SampleView,
}

impl fmt::Debug for Devices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Devices")
            .field("observed", &self.observed)
            .field("pending", &self.pending.is_some())
            .finish_non_exhaustive()
    }
}

impl Shell {
    pub(super) fn voice_admitted(&self, admission: Admission) -> bool {
        !self.quit
            && !self.inert()
            && self.prefs.view_generation() == Some(admission.generation)
            && match admission.host {
                SettingsHost::App(opening) => {
                    self.page == Page::Settings && self.opening == Some(opening)
                }
                SettingsHost::Panel(opening) => self
                    .panel()
                    .is_some_and(|panel| panel.activated && panel.opening.id() == opening),
                SettingsHost::Window(generation) => self.window_admitted(generation),
            }
    }

    pub(super) fn sample_view(&self) -> SampleView {
        self.sample.view
    }

    pub(super) fn sample_available(&self) -> bool {
        !self.sample.view.active
            && self.runs.stoppable().is_none()
            && self.session.as_ref().is_some_and(|session| {
                session.open() && self.prefs.view_generation() == Some(session.generation())
            })
    }

    pub(super) fn play_sample(&mut self) {
        if self
            .prefs
            .voice_section(VoiceHost {
                sample_available: self.sample_available(),
                ..Default::default()
            })
            .platform_action(VoicePlatformAction::PlayKumoVoice)
            .is_none()
        {
            return;
        }
        let Some(request) = self.sample.request.checked_add(1) else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let sent = self.link.send_control(
            session,
            ControlToBrain::VoicePreview {
                request,
                action: VoicePreviewAction::Play,
            },
        );
        self.sample.request = request;
        self.sample.view = SampleView {
            active: sent,
            stopping: false,
            failed: !sent,
        };
    }

    pub(super) fn stop_sample(&mut self) -> bool {
        if !self.sample.view.active {
            return false;
        }
        if !self.sample.view.stopping
            && let Some(session) = self.session.as_ref()
        {
            let stopped = self.link.send_control(
                session,
                ControlToBrain::VoicePreview {
                    request: self.sample.request,
                    action: VoicePreviewAction::Stop,
                },
            );
            self.sample.view.stopping = stopped;
            self.sample.view.failed = !stopped;
        }
        true
    }

    pub(super) fn sample_heard(&mut self, request: u32, state: VoicePreviewState) {
        if self.sample.view.active && self.sample.request == request {
            match state {
                VoicePreviewState::Started(_) => {}
                VoicePreviewState::Finished | VoicePreviewState::Unavailable => {
                    self.sample.view = SampleView {
                        failed: state == VoicePreviewState::Unavailable,
                        ..SampleView::default()
                    };
                }
            }
        }
    }

    pub(super) fn sample_disconnected(&mut self) {
        self.sample.view = SampleView::default();
    }

    pub(super) fn microphone_view(&self) -> MicrophoneView {
        MicrophoneView {
            observed: self.devices.observed.clone(),
            revision: self.devices.revision,
            selected: self.prefs.view().and_then(|view| view.microphone.clone()),
            busy: self.microphone_busy(),
            failed: self.devices.failed || self.prefs.microphone_not_saved(),
        }
    }

    fn microphone_busy(&self) -> bool {
        self.devices.pending.is_some()
            || self.devices.launching.is_some()
            || self.prefs.microphone_saving()
    }

    pub(super) fn settle_microphone(&mut self) {
        if !self.microphone_busy()
            && let Some(admission) = self.devices.refresh.take()
            && self.voice_admitted(admission)
        {
            self.microphone_pressed(admission, MicPress::Refresh);
        }
    }

    pub(super) fn microphone_pressed(&mut self, admission: Admission, press: MicPress) {
        if self.microphone_busy() {
            if matches!(press, MicPress::Refresh) {
                self.devices.refresh = Some(admission);
            }
            return;
        }
        let view = self.microphone_view();
        let action = match press {
            MicPress::Refresh => {
                self.devices.refresh = None;
                Action::Refresh
            }
            MicPress::Privacy(revision)
                if revision == view.revision && view.observed == Observation::Blocked =>
            {
                Action::Privacy
            }
            MicPress::Select { revision, item } if revision == view.revision => {
                let Observation::Available { devices, .. } = &view.observed else {
                    return;
                };
                let id = match item {
                    Some(i) => match devices.get(i) {
                        Some(device) => Some(device.id.clone()),
                        None => return,
                    },
                    None => None,
                };
                if id == view.selected {
                    return;
                }
                Action::Select(id)
            }
            _ => return,
        };
        self.devices.ticket += 1;
        let ticket = self.devices.ticket;
        self.devices.pending = Some(Check {
            ticket,
            admission,
            action,
        });
        self.devices.failed = false;
        self.owed
            .push(Owed::Next(Next::Microphone(Work::Observe(ticket))));
    }

    pub(super) fn microphone_observed(&mut self, ticket: u64, observed: Observation) {
        if self
            .devices
            .pending
            .as_ref()
            .is_none_or(|check| check.ticket != ticket)
        {
            return;
        }
        let Some(check) = self.devices.pending.take() else {
            return;
        };
        if !self.voice_admitted(check.admission) {
            return;
        }
        let Some(session) = self
            .session
            .as_ref()
            .filter(|session| session.open() && session.generation() == check.admission.generation)
        else {
            return;
        };
        if self.devices.observed != observed {
            self.devices.observed = observed;
            self.devices.revision += 1;
        }
        let view = self.microphone_view();
        let section = self
            .prefs
            .voice_section(kumochi_shell_core::settings::VoiceHost {
                microphone: view.current(),
                ..Default::default()
            });
        match check.action {
            Action::Refresh => {}
            Action::Select(id) => {
                let offered =
                    section.platform_action(VoicePlatformAction::SetMicrophone(id.as_ref()));
                if offered.is_some() {
                    self.devices.failed = self
                        .prefs
                        .apply_save(Save::Microphone(id), Some((&self.link, session)))
                        .result
                        != Ok(true);
                } else {
                    self.devices.failed = true;
                }
            }
            Action::Privacy => {
                if section
                    .platform_action(VoicePlatformAction::OpenMicrophonePrivacy)
                    .is_some()
                {
                    self.devices.launching = Some((ticket, check.admission));
                    self.owed
                        .push(Owed::Next(Next::Microphone(Work::Privacy(ticket))));
                } else {
                    self.devices.failed = true;
                }
            }
        }
    }

    pub(super) fn microphone_privacy_result(&mut self, ticket: u64, result: PrivacyLaunch) {
        if let Some((_, admission)) = self.devices.launching.filter(|(id, _)| *id == ticket) {
            self.devices.launching = None;
            if self.voice_admitted(admission) {
                self.devices.failed = matches!(result, PrivacyLaunch::Unavailable);
            }
        }
    }
}
