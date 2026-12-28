//! The settings pump's endpoint observation and confirmed, profile-local choice.

use std::fmt;
use std::sync::Arc;

use kumochi_protocol::message::{
    ControlToBrain, MicrophoneId, RunId, UserError, VoicePreviewAction, VoicePreviewState,
};
use kumochi_shell_core::grants::Grant;
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::platform::microphone::MicOwner;
use kumochi_shell_core::presence::wanted::Generation;
use kumochi_shell_core::settings::{
    Microphone, MicrophoneAccess, MicrophoneDevice, Save, VoiceAction, VoiceHost,
    VoicePlatformAction,
};

use super::{Act, Next, Owed, Shell};
use crate::platform::erase::Page;
use crate::platform::{Aids as _, Grants as _, Os};
use kumochi_shell_core::link::{LinkHandle, Session};

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) enum Observation {
    #[default]
    Unknown,
    Unsupported,
    Unavailable,
    Blocked,
    Available {
        devices: Arc<[MicrophoneDevice]>,
        access: MicrophoneAccess,
    },
}

impl fmt::Debug for Observation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("Unknown"),
            Self::Unsupported => f.write_str("Unsupported"),
            Self::Unavailable => f.write_str("Unavailable"),
            Self::Blocked => f.write_str("Blocked"),
            Self::Available { devices, .. } => {
                f.debug_tuple("Available").field(&devices.len()).finish()
            }
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "four separate facts")]
pub(crate) struct MicrophoneView {
    pub(crate) observed: Observation,
    pub(crate) revision: u64,
    pub(crate) selected: Option<MicrophoneId>,
    pub(crate) busy: bool,
    /// The choice waits to be saved.
    pub(crate) saving: bool,
    /// Why the brain refused the choice.
    pub(crate) refused: Option<UserError>,
    pub(crate) failed: bool,
    /// This system's capture can run a check; listing a microphone doesn't prove it.
    pub(crate) captures: bool,
    /// Grows as a start opens a saved microphone or fails to, for the row to list them again.
    pub(crate) opens: u64,
}

impl MicrophoneView {
    pub(crate) fn can_check(&self) -> bool {
        let Observation::Available { access, .. } = self.observed else {
            return false;
        };
        self.captures
            && match access {
                MicrophoneAccess::Allowed => true,
                MicrophoneAccess::Unasked => false,
                MicrophoneAccess::Unverified => !Os::GATED.contains(&Grant::Microphone),
            }
    }

    /// Whether the row offers its devices, so that what failed was a save.
    pub(crate) fn chooses(&self) -> bool {
        matches!(self.observed, Observation::Available { .. })
    }

    pub(crate) fn current(&self) -> Microphone<'_> {
        match &self.observed {
            Observation::Unknown => Microphone::Unknown,
            Observation::Unsupported => Microphone::Unsupported,
            Observation::Unavailable => Microphone::Unavailable,
            Observation::Blocked => Microphone::Blocked {
                settings_available: true,
            },
            Observation::Available { devices, access } => Microphone::Available {
                devices,
                selected: self.selected.as_ref(),
                access: *access,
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

#[derive(Clone, Copy, Debug)]
pub(super) enum SettingsHost {
    Panel(u64),
    Window(Generation),
    Welcome(u64),
}

impl SettingsHost {
    pub(super) fn offers(self, action: VoiceAction) -> bool {
        !matches!(self, Self::Welcome(_)) || welcome_offers(action)
    }
}

/// Welcome neither fetches nor deletes model files: setup, retry and removal stay in Settings.
pub(crate) fn welcome_offers(action: VoiceAction) -> bool {
    matches!(action, VoiceAction::Reload | VoiceAction::Cancel)
}

#[derive(Clone, Copy, Debug)]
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
    captures: bool,
    opens: u64,
}

impl Devices {
    pub(super) fn for_host() -> Self {
        Self::with::<{ Os::MICROPHONES }, { MicOwner::CAPTURES }>()
    }

    pub(super) fn with<const AVAILABLE: bool, const CAPTURES: bool>() -> Self {
        Self {
            observed: if AVAILABLE {
                Observation::Unknown
            } else {
                Observation::Unsupported
            },
            captures: CAPTURES,
            ..Self::default()
        }
    }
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
    /// Samples name their speech here instead of in `RunState`.
    last_started: Option<(u32, RunId)>,
    submitting: Option<VoicePreviewAction>,
    view: SampleView,
}

impl Sample {
    pub(super) fn last_run(&self) -> RunId {
        self.last_started.map_or_default(|(_, run)| run)
    }

    pub(super) fn active_run(&self) -> Option<RunId> {
        let (request, run) = self.last_started?;
        (self.view.active && self.request == request).then_some(run)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreviewCommand {
    request: u32,
    action: VoicePreviewAction,
}

#[derive(Clone, Copy)]
pub(crate) struct PreviewReceipt {
    generation: u64,
    command: PreviewCommand,
    delivered: bool,
}

impl PreviewCommand {
    pub(crate) fn submit(self, link: &LinkHandle, session: &Session) -> PreviewReceipt {
        PreviewReceipt {
            generation: session.generation(),
            command: self,
            delivered: link.send_control(
                session,
                ControlToBrain::VoicePreview {
                    request: self.request,
                    action: self.action,
                },
            ),
        }
    }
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
    /// Only a link that can reconnect can switch to the saved default without quitting.
    pub(super) fn offer_deferred_talk_back(&mut self, generation: u64) {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|session| session.generation() == generation)
        else {
            return;
        };
        let Self { prefs, link, .. } = self;
        if link.retries() {
            let _offered = prefs.send_deferred_talk_back(|| link.send_talk_back(session, true));
        }
    }

    pub(super) fn voice_host(&self) -> VoiceHost<'static> {
        VoiceHost {
            models: self.voice_models,
            ..VoiceHost::default()
        }
    }

    pub(super) fn settings_admitted(&self, admission: Admission) -> bool {
        !self.quit
            && !self.inert()
            && self.prefs.view_generation() == Some(admission.generation)
            && match admission.host {
                SettingsHost::Panel(opening) => self
                    .panel()
                    .is_some_and(|panel| panel.activated && panel.opening.id() == opening),
                SettingsHost::Window(generation) => self.window_admitted(generation),
                SettingsHost::Welcome(window) => {
                    self.page == Page::Welcome(Welcome::Voice) && self.window == window
                }
            }
    }

    /// Every way off Welcome's Voice page ends its sample and retires its microphone work, since a
    /// later visit shares the window and would otherwise admit it.
    pub(super) fn left_welcome_voice(&mut self) {
        let welcome = |admission: &Admission| matches!(admission.host, SettingsHost::Welcome(_));
        self.stop_sample();
        self.check_end();
        if self
            .devices
            .pending
            .as_ref()
            .is_some_and(|check| welcome(&check.admission))
        {
            self.devices.pending = None;
        }
        if self.devices.refresh.as_ref().is_some_and(welcome) {
            self.devices.refresh = None;
        }
        if self
            .devices
            .launching
            .as_ref()
            .is_some_and(|(_, a)| welcome(a))
        {
            self.devices.launching = None;
        }
    }

    pub(super) fn sample_view(&self) -> SampleView {
        self.sample.view
    }

    /// A voice sample playing, as a started one would be.
    #[cfg(test)]
    pub(super) fn sample_plays(&mut self) {
        self.sample.view.active = true;
    }

    pub(super) fn sample_available(&self) -> bool {
        !self.sample.view.active
            && self.chat.runs_mut().stoppable().is_none()
            && self.session.as_ref().is_some_and(|session| {
                session.open()
                    && self.prefs.view_generation() == Some(session.generation())
                    && !matches!(self.link.voice_preview_available(session), Ok(false))
            })
    }

    pub(super) fn play_sample(&mut self) {
        if self
            .prefs
            .voice_section(VoiceHost {
                sample_available: self.sample_available(),
                ..self.voice_host()
            })
            .platform_action(VoicePlatformAction::PlayKumoVoice)
            .is_none()
        {
            return;
        }
        let Some(request) = self.sample.request.checked_add(1) else {
            return;
        };
        self.sample.request = request;
        self.sample.view = SampleView {
            active: true,
            ..SampleView::default()
        };
        self.submit_preview(VoicePreviewAction::Play);
    }

    pub(super) fn stop_sample(&mut self) -> bool {
        if !self.sample.view.active {
            return false;
        }
        if !self.sample.view.stopping {
            self.sample.view.stopping = true;
            if self.sample.submitting.is_none() {
                self.submit_preview(VoicePreviewAction::Stop);
            }
        }
        true
    }

    fn submit_preview(&mut self, action: VoicePreviewAction) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.sample.submitting = Some(action);
        self.owed.push(Owed::Act(Act::Preview(
            self.link.clone(),
            session,
            PreviewCommand {
                request: self.sample.request,
                action,
            },
        )));
    }

    pub(super) fn preview_submitted(&mut self, receipt: PreviewReceipt) {
        let PreviewCommand { request, action } = receipt.command;
        if self.sample.request != request
            || self.sample.submitting != Some(action)
            || self.session.as_ref().map(Session::generation) != Some(receipt.generation)
        {
            return;
        }
        self.sample.submitting = None;
        match (action, receipt.delivered) {
            (VoicePreviewAction::Play, true) if self.sample.view.stopping => {
                self.submit_preview(VoicePreviewAction::Stop);
            }
            (VoicePreviewAction::Play, false) => {
                self.sample.view = SampleView {
                    failed: true,
                    ..SampleView::default()
                };
            }
            (VoicePreviewAction::Stop, false) => self.sample.view.failed = true,
            _ => {}
        }
    }

    pub(super) fn sample_heard(&mut self, request: u32, state: VoicePreviewState) {
        if self.sample.view.active && self.sample.request == request {
            match state {
                VoicePreviewState::Started(run) => self.sample.last_started = Some((request, run)),
                VoicePreviewState::Finished | VoicePreviewState::Unavailable => {
                    self.sample.submitting = None;
                    self.sample.view = SampleView {
                        failed: state == VoicePreviewState::Unavailable,
                        ..SampleView::default()
                    };
                }
            }
        }
    }

    pub(super) fn sample_disconnected(&mut self) {
        self.sample.last_started = None;
        self.sample.submitting = None;
        self.sample.view = SampleView::default();
    }

    /// The saved microphone as the brain last confirmed it: none for the system default.
    pub(super) fn saved_microphone(&self) -> Option<MicrophoneId> {
        self.prefs.view()?.microphone.clone()
    }

    pub(super) fn microphone_view(&self) -> MicrophoneView {
        MicrophoneView {
            observed: self.devices.observed.clone(),
            revision: self.devices.revision,
            selected: self.saved_microphone(),
            busy: self.microphone_busy(),
            saving: self.prefs.microphone_saving(),
            refused: self.prefs.microphone_error().cloned(),
            failed: self.devices.failed,
            captures: self.devices.captures,
            opens: self.devices.opens,
        }
    }

    /// A start opened the saved microphone or failed to: a row on show may be out of date.
    pub(super) fn microphone_opened(&mut self) {
        if self.saved_microphone().is_some() {
            self.devices.opens += 1;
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
            && self.settings_admitted(admission)
        {
            self.microphone_pressed(admission, MicPress::Refresh);
        }
    }

    pub(super) fn microphone_pressed(&mut self, admission: Admission, press: MicPress) {
        if self.devices.observed == Observation::Unsupported {
            return;
        }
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
        if !self.settings_admitted(check.admission) {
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
        let section = self.prefs.voice_section(VoiceHost {
            microphone: view.current(),
            ..self.voice_host()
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
        if !view.can_check() {
            self.check_end();
        }
    }

    pub(super) fn microphone_privacy_result(&mut self, ticket: u64, result: PrivacyLaunch) {
        if let Some((_, admission)) = self.devices.launching.filter(|(id, _)| *id == ticket) {
            self.devices.launching = None;
            if self.settings_admitted(admission) {
                self.devices.failed = matches!(result, PrivacyLaunch::Unavailable);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{DockPosition, Incarnation, PartState, SettingsOp, VoiceView};
    use kumochi_shell_core::link::LinkEvent;

    use super::super::tests::{controls, recording, settings_at};
    use super::*;

    /// Mutation: let a listed microphone alone offer the check.
    #[test]
    fn a_listed_microphone_offers_a_check_only_where_capture_runs() {
        let mut shell = Shell::new(LinkHandle::detached());
        let listed = |shell: &mut Shell, devices: Devices| {
            shell.devices = devices;
            shell.devices.observed = Observation::Available {
                devices: Arc::new([]),
                access: MicrophoneAccess::Allowed,
            };
            shell.microphone_view().can_check()
        };
        assert!(!listed(&mut shell, Devices::with::<true, false>()));
        assert!(listed(&mut shell, Devices::with::<true, true>()));
    }

    #[test]
    fn unasked_access_cannot_check_but_windows_unverified_still_can() {
        for (access, offered) in [
            (MicrophoneAccess::Unasked, false),
            #[cfg(target_os = "macos")]
            (MicrophoneAccess::Unverified, false),
            #[cfg(windows)]
            (MicrophoneAccess::Unverified, true),
        ] {
            let view = MicrophoneView {
                observed: Observation::Available {
                    devices: Arc::new([]),
                    access,
                },
                captures: true,
                ..MicrophoneView::default()
            };
            assert_eq!(view.can_check(), offered);
        }
    }

    fn with_english_ready(state: PartState) -> LinkEvent {
        LinkEvent::Voice {
            generation: 7,
            view: VoiceView {
                speech_input: PartState::Ready,
                spoken_replies: PartState::Ready,
                multilingual: Some(state),
                gpu: None,
            },
        }
    }

    #[test]
    fn the_first_voice_waits_for_the_last_install_before_switching_once() {
        for last in [
            PartState::Ready,
            PartState::NotInstalled,
            PartState::Failed {
                key: kumochi_protocol::message::ErrorKey::VoiceLoad,
                installed: false,
            },
        ] {
            let (link, heard) = recording();
            let mut shell = Shell::new(link);
            shell.apply(LinkEvent::Connected(Session::detached(7, Incarnation(1))));
            let on = ControlToBrain::Settings(SettingsOp::SetTalkBack(true));
            shell.apply(with_english_ready(PartState::Downloading {
                done: 1,
                total: 2,
            }));
            shell.apply(defaulted());
            assert!(!controls(&heard).contains(&on));
            assert!(!shell.prefs.talk_back_restart_needed());
            shell.apply(with_english_ready(PartState::Loading));
            assert!(!controls(&heard).contains(&on));
            shell.apply(with_english_ready(last));
            shell.apply(with_english_ready(last));
            assert_eq!(
                controls(&heard).iter().filter(|sent| **sent == on).count(),
                1
            );
        }
    }

    #[test]
    fn an_install_answer_is_not_the_installs_final_voice_report() {
        use kumochi_protocol::voice::VoicePart;

        let (link, heard) = recording();
        let mut shell = Shell::new(link);
        shell.apply(LinkEvent::Connected(Session::detached(7, Incarnation(1))));
        shell.apply(settings_at(7, DockPosition::Center));
        shell.apply(with_english_ready(PartState::NotInstalled));
        let intent = shell
            .prefs
            .voice_setup_intent(VoicePart::SpokenRepliesMultilingual)
            .expect("multilingual can be installed");
        assert!(shell.prefs.send_voice_setup(intent, Some(7), |_| true));
        shell.apply(defaulted());
        assert!(!shell.prefs.talk_back_restart_needed());
        let LinkEvent::SpokenRepliesDefaulted { generation, view } = defaulted() else {
            unreachable!()
        };
        shell.apply(LinkEvent::Settings {
            generation,
            view,
            answer: true,
        });
        assert!(!shell.prefs.talk_back_restart_needed());
        shell.apply(with_english_ready(PartState::Verifying));
        let on = ControlToBrain::Settings(SettingsOp::SetTalkBack(true));
        assert!(!controls(&heard).contains(&on));
        shell.apply(with_english_ready(PartState::Ready));
        assert!(controls(&heard).contains(&on));
    }

    fn defaulted() -> LinkEvent {
        let LinkEvent::Settings { mut view, .. } = settings_at(7, DockPosition::Center) else {
            unreachable!()
        };
        view.talk_back = true;
        LinkEvent::SpokenRepliesDefaulted {
            generation: 7,
            view,
        }
    }

    #[test]
    fn a_capped_link_keeps_the_first_voice_saved_without_ending_the_pair() {
        let mut link = LinkHandle::detached_without_retry();
        let heard = link.record_controls();
        let mut shell = Shell::new(link);
        shell.apply(LinkEvent::Connected(Session::detached(7, Incarnation(1))));
        shell.apply(with_english_ready(PartState::Ready));
        shell.apply(defaulted());
        assert_eq!(shell.prefs.talk_back_choice(), Some(true));
        assert!(shell.prefs.talk_back_restart_needed());
        assert!(
            !controls(&heard).contains(&ControlToBrain::Settings(SettingsOp::SetTalkBack(true)))
        );
    }

    #[test]
    fn the_first_install_asks_for_talk_back_once_and_never_retries_it() {
        let (link, heard) = super::super::tests::recording();
        let mut shell = Shell::new(link);
        shell.apply(LinkEvent::Connected(Session::detached(7, Incarnation(1))));
        let LinkEvent::Settings {
            view: mut saved, ..
        } = super::super::tests::settings_at(7, DockPosition::Center)
        else {
            unreachable!()
        };
        let ready = || LinkEvent::Voice {
            generation: 7,
            view: VoiceView {
                speech_input: PartState::Ready,
                spoken_replies: PartState::Ready,
                multilingual: None,
                gpu: None,
            },
        };
        shell.apply(LinkEvent::Settings {
            generation: 7,
            view: saved.clone(),
            answer: false,
        });
        shell.apply(ready());
        let talk_back = ControlToBrain::Settings(SettingsOp::SetTalkBack(true));
        assert!(
            !super::super::tests::controls(&heard).contains(&talk_back),
            "an Off pair without the default asks for nothing"
        );

        saved.talk_back = true;
        shell.apply(LinkEvent::SpokenRepliesDefaulted {
            generation: 7,
            view: saved.clone(),
        });
        assert_eq!(
            super::super::tests::controls(&heard)
                .iter()
                .filter(|sent| **sent == talk_back)
                .count(),
            1,
            "the idle pair saves On so its answer reconnects it speaking"
        );
        assert!(shell.prefs.talk_back_pending());

        shell.apply(LinkEvent::Settings {
            generation: 7,
            view: saved.clone(),
            answer: true,
        });
        assert!(!shell.prefs.talk_back_pending(), "the save is settled");
        shell.apply(ready());
        shell.apply(LinkEvent::Settings {
            generation: 7,
            view: saved,
            answer: false,
        });
        shell.apply(ready());
        assert!(
            !super::super::tests::controls(&heard).contains(&talk_back),
            "only the default's snapshot asks"
        );
    }

    #[test]
    fn scoped_gate_voice_settings_cannot_probe_or_open_system_settings() {
        let mut shell = Shell::new(LinkHandle::detached());
        shell.devices = Devices::with::<false, true>();
        let admission = Admission {
            host: SettingsHost::Panel(1),
            generation: 1,
        };
        shell.owed.clear();
        shell.microphone_pressed(admission, MicPress::Refresh);
        shell.microphone_pressed(admission, MicPress::Privacy(0));
        assert!(shell.owed.is_empty());
        assert_eq!(shell.microphone_view().observed, Observation::Unsupported);
    }

    #[test]
    fn leaving_welcome_voice_stops_its_sample() {
        let mut shell = Shell::new(LinkHandle::detached());
        shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        shell.page = Page::Welcome(Welcome::Voice);
        shell.sample.request = 1;
        shell.sample.view.active = true;
        shell.owed.clear();
        shell.show(Page::Welcome(Welcome::Shortcut));
        assert!(shell.sample_view().stopping);
        assert!(matches!(
            shell.owed.pop(),
            Some(Owed::Act(Act::Preview(_, _, command))) if command == PreviewCommand {
                request: 1,
                action: VoicePreviewAction::Stop,
            }
        ));
    }

    #[test]
    fn preview_stop_waits_for_the_off_engine_play_submission() {
        let mut shell = Shell::new(LinkHandle::detached());
        shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        shell.apply(super::super::tests::settings_at(1, DockPosition::Center));
        shell.apply(LinkEvent::Voice {
            generation: 1,
            view: VoiceView {
                speech_input: PartState::NotInstalled,
                spoken_replies: PartState::Ready,
                multilingual: None,
                gpu: None,
            },
        });
        shell.owed.clear();
        shell.sample.request = 1;
        shell.sample.view.active = true;
        shell.submit_preview(VoicePreviewAction::Play);
        let ask = |shell: &mut Shell| match shell.owed.pop() {
            Some(Owed::Act(Act::Preview(_, _, command))) => command,
            _ => panic!("the pump owes one off-engine preview submission"),
        };
        let play = ask(&mut shell);
        assert_eq!(
            play,
            PreviewCommand {
                request: 1,
                action: VoicePreviewAction::Play
            }
        );
        assert!(shell.stop_sample());
        assert!(shell.owed.is_empty(), "Stop cannot overtake Play");
        assert!(shell.sample_view().stopping);
        shell.preview_submitted(PreviewReceipt {
            generation: 1,
            command: play,
            delivered: true,
        });
        let stop = ask(&mut shell);
        assert_eq!(
            stop,
            PreviewCommand {
                request: 1,
                action: VoicePreviewAction::Stop
            }
        );
        shell.sample_heard(1, VoicePreviewState::Finished);
        shell.preview_submitted(PreviewReceipt {
            generation: 1,
            command: stop,
            delivered: false,
        });
        assert_eq!(shell.sample_view(), SampleView::default());
    }
}
