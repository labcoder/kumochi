//! Delete everything in the pump: shell-core's `Runs` keeps the erase's status, this decides the
//! app window's page from it, and the platform's `DELETE_EVERYTHING` keeps a confirmation from
//! going out where the brain can't erase yet.

use std::time::Instant;

use kumochi_shell_core::custody::Veto;
use kumochi_shell_core::escape::Panel as EscapePanel;
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::onboarding::{Leave, NameAdvance, Welcome};
use kumochi_shell_core::runs::{EraseStatus, EraseUpdate, Models};
use kumochi_shell_core::settings::{AppearanceChange, Field, Save, VoiceHost};

use super::{Act, Next, Offer, Owed, Shell};
use crate::platform::erase::{Page, Press, Screen, inert};
use crate::platform::settings_view::{GeneralDisplay, PrivacyDisplay, VoiceDisplay, VoicePress};
use crate::platform::{Host as _, Os};
use crate::ui::theme::draws;

impl Shell {
    /// Tells `Runs` what the link said of the erase, ahead of the event's own handling. A new
    /// connection, or none, ends the opening a confirmation was made under.
    pub(super) fn erase_heard(&mut self, event: &LinkEvent) {
        match event {
            LinkEvent::Connected(session) => {
                Os::shader_profile(None);
                self.opening = None;
                let mut runs = self.chat.runs_mut();
                runs.met(session.incarnation());
                runs.connected(session.generation());
            }
            LinkEvent::State(_) => {
                Os::shader_profile(None);
                self.opening = None;
                self.chat.runs_mut().disconnected();
            }
            &LinkEvent::ProfileErase {
                generation,
                request,
                state,
                maintenance,
            } => {
                // `Runs` keeps what the answer changed; the page reads it from there. A refusal
                // reads in the host that asked, or in the app window once that host has closed.
                let requesting = self.erase_status() == EraseStatus::Requesting;
                let update =
                    (self.chat.runs_mut()).profile_erased(generation, request, state, maintenance);
                if matches!(update, Some(EraseUpdate::Restarting)) {
                    Os::shader_profile(None);
                    self.chat.veto(Veto::Erase);
                }
                let answered = update.is_some();
                if answered && matches!(self.erase_status(), EraseStatus::Refused(_)) {
                    Os::shader_profile(self.prefs.view_generation());
                    if requesting {
                        self.sync_taskbar();
                    }
                    if self.page == Page::Hidden
                        && self.panel().is_none()
                        && self.popout().is_none()
                    {
                        self.show(Page::Refused);
                    }
                }
            }
            _ => {}
        }
    }

    /// An accepted ordinary settings snapshot from `generation` opens the profile and, when the
    /// connection has none, an erase opening for whichever Settings host shows the confirmation.
    pub(super) fn profile_opened(&mut self, generation: u64) {
        if self.prefs.view_generation() == Some(generation) {
            self.chat.runs_mut().profile_opened(generation);
            if !self.inert() {
                Os::shader_profile(Some(generation));
            }
            if self.opening.is_none() {
                self.issue_opening();
            }
        }
    }

    /// A Settings host's visit began: a dialog made in an earlier visit, in any host, confirms
    /// nothing now.
    pub(super) fn host_visited(&mut self) {
        if self.opening.is_some() && !self.inert() {
            self.issue_opening();
        }
    }

    /// A fresh opening: a confirmation made under an older one sends nothing.
    pub(super) fn issue_opening(&mut self) {
        self.openings += 1;
        self.opening = Some(self.openings);
        self.clear_said = None;
        self.folder_failed = false;
        self.about.failed = false;
    }

    pub(super) fn erase_status(&self) -> EraseStatus {
        self.chat.runs().erase_status(self.connections.key_paste())
    }

    /// While an erase is asked or owed, nothing else of the profile answers: no typing panel,
    /// shortcut, hold or dock move.
    pub(super) fn inert(&self) -> bool {
        inert(self.erase_status())
    }

    /// The link failed while the maintenance page shows: the page offers its Retry, and the shell
    /// waits for the user as it does for the tray's.
    pub(super) fn offer_on_page(&mut self) -> bool {
        if self.page != Page::Maintenance {
            return false;
        }
        self.offers += 1;
        self.offer = Offer::Shown(self.offers);
        self.owed.push(Owed::Act(Act::Waiting));
        true
    }

    pub(super) fn appearance_pressed(&mut self, generation: u64, change: AppearanceChange) {
        if self.prefs.view_generation() == Some(generation)
            && !self.inert()
            && match change {
                AppearanceChange::Backdrop(choice) => draws(self.drawable, choice),
                AppearanceChange::Look(_)
                | AppearanceChange::KumoRate(_)
                | AppearanceChange::DockWidth(_)
                | AppearanceChange::KumoStyle(_) => true,
            }
            && let Some(session) = self
                .session
                .as_ref()
                .filter(|s| s.open() && s.generation() == generation)
        {
            self.prefs
                .apply_save(Save::Appearance(change), Some((&self.link, session)));
        }
    }

    /// Welcome has its own window; a replaced window's late Close must not dismiss it.
    pub(super) fn show(&mut self, page: Page) {
        // Maintenance owns the profile: a typing panel shown or asked is refused, the pop-out is
        // hidden and a hovered peek is left.
        if page == Page::Maintenance && self.page != page {
            self.withdraw_profile_surfaces(Instant::now());
        }
        if self.page != page {
            self.welcome_name_advance = NameAdvance::default();
            if self.page == Page::Welcome(Welcome::Voice) {
                self.left_welcome_voice();
            }
            if self.page == Page::Welcome(Welcome::Connect) {
                self.connections_welcome(Leave::HandOverSignIns);
            }
            if let Page::Welcome(step) = self.page
                && super::grants::grants_in_welcome(step)
            {
                self.grant_welcome_left();
            }
        }
        if page != Page::Hidden
            && (self.page == Page::Hidden
                || matches!(self.page, Page::Welcome(_)) != matches!(page, Page::Welcome(_)))
        {
            self.window += 1;
        }
        self.page = page;
    }

    pub(super) fn erase_pressed(&mut self, press: Press, now: Instant) {
        if self.quit {
            return;
        }
        let Self {
            chat,
            link,
            session,
            ..
        } = self;
        let send = |message| {
            session
                .as_ref()
                .is_some_and(|s| link.send_control(s, message))
        };
        match press {
            Press::Connections { host, input } => {
                self.connections_input(host, input, now);
            }
            Press::WelcomeVoice {
                window,
                generation,
                press,
            } => self.voice_settings_pressed(
                super::voice_settings::SettingsHost::Welcome(window),
                generation,
                press,
            ),
            Press::FinishLater { window } => self.finish_later(window, now),
            Press::WelcomeEscape { window } => {
                if self.window == window
                    && matches!(self.page, Page::Welcome(_))
                    && self.escape(EscapePanel::Onboarding, now)
                {
                    self.finish_later(window, now);
                }
            }
            Press::TryAgain { offer, models } => {
                let _refused = chat.runs_mut().try_again(offer, models, send);
            }
            // Closing the maintenance page, or a page nothing shows, ends the shell on the bounded
            // quit, and the erase stays owed for the next shell.
            Press::Close { window } | Press::Unshown { window } if window == self.window => {
                match self.page {
                    Page::Maintenance => {
                        if let Some(act) = self.ask_quit() {
                            self.owed.push(Owed::Act(act));
                        }
                    }
                    Page::Refused => self.page = Page::Hidden,
                    Page::Welcome(_) => self.dismiss_welcome(now),
                    Page::Hidden => {}
                }
            }
            // About an app window the page has since left.
            Press::Close { .. } | Press::Unshown { .. } => {}
        }
    }

    /// Welcome's Finish later, or an Esc the order lets close it: not while finishing is saving.
    fn finish_later(&mut self, window: u64, now: Instant) {
        if self.window == window && matches!(self.page, Page::Welcome(_)) && !self.prefs.finishing()
        {
            self.dismiss_welcome(now);
        }
    }

    /// One send per opening, from the admitted Settings host whose dialog it was, and only where
    /// the platform erases; the next consent needs a new opening. The host stays up and its row
    /// reads the request; only maintenance withdraws it.
    pub(super) fn confirm_erase(&mut self, opening: u64, models: Models) {
        if self.quit || !self.delete_everything || self.opening != Some(opening) {
            return;
        }
        self.connections.retire_key();
        let Self {
            chat,
            link,
            session,
            connections,
            ..
        } = self;
        let send = |message| {
            session.as_ref().is_some_and(|s| {
                Os::shader_profile(None);
                let sent = link.send_control(s, message);
                if !sent {
                    Os::shader_profile(Some(s.generation()));
                }
                sent
            })
        };
        // A refusal is the status the row reads next, never a log line.
        if chat
            .runs_mut()
            .confirm_erase(models, connections.key_paste(), send)
            .is_ok()
        {
            self.grant_end_open(kumochi_shell_core::grants::End::Invalid);
        }
        self.issue_opening();
    }

    /// The page the erase status asks for, and the screen handed to the root when it changed.
    pub(super) fn erase_screen(&mut self) {
        if self.quit {
            return;
        }
        let models = self.settings_chip();
        let status = self.erase_status();
        self.show(match status {
            EraseStatus::Maintenance(_) => Page::Maintenance,
            _ if self.page == Page::Maintenance => Page::Hidden,
            EraseStatus::Refused(_) => self.page,
            _ if self.page == Page::Refused => Page::Hidden,
            _ => self.page,
        });
        self.settle_microphone();
        if self.page == Page::Hidden
            && self.screen.page == Page::Hidden
            && self.panel().is_none()
            && self.popout().is_none()
            && inert(self.screen.status) == inert(status)
        {
            return;
        }
        let retry = match self.offer {
            Offer::Shown(id) if self.page == Page::Maintenance => Some(id),
            _ => None,
        };
        let assistant = self.prefs.value(Field::Assistant);
        let (welcome, welcome_name) = self.welcome_detail();
        let appearance_generation = self.prefs.view_generation().filter(|_| !self.inert());
        let appearance_saving = self.prefs.appearance_saving();
        let appearance_error = self.prefs.appearance_not_saved();
        let voice = self.voice_display();
        let general = self.general_display();
        let local = self.local_chat.then(|| self.prefs.local_section());
        let (privacy, grants) = (self.privacy_display(), self.grants_display());
        let old = &self.screen;
        if old.page == self.page
            && old.status == status
            && (old.link, old.retry, old.offered) == (self.linked, retry, self.delete_everything)
            && old.opening == self.opening
            && old.window == self.window
            && old.assistant == assistant
            && old.welcome == welcome
            && old.welcome_name == welcome_name
            && old.appearance_generation == appearance_generation
            && old.appearance_saving == appearance_saving
            && old.appearance_error == appearance_error
            && old.voice.as_deref() == Some(&voice)
            && *old.general == general
            && *old.models == models
            && old.local.as_deref() == local.as_ref()
            && (&*old.privacy, &*old.grants) == (&privacy, &grants)
            && old.about == self.about
            && old.update.as_deref() == self.prefs.update()
        {
            return;
        }
        let screen = Screen {
            page: self.page,
            status,
            link: self.linked,
            retry,
            offered: self.delete_everything,
            opening: self.opening,
            window: self.window,
            assistant: assistant.to_owned(),
            welcome,
            welcome_name: welcome_name.to_owned(),
            appearance_generation,
            appearance_saving,
            appearance_error,
            voice: Some(std::sync::Arc::new(voice)),
            general: std::sync::Arc::new(general),
            models: std::sync::Arc::new(models),
            local: local.map(std::sync::Arc::new),
            privacy: std::sync::Arc::new(privacy),
            grants: std::sync::Arc::new(grants),
            about: self.about,
            update: self.prefs.update().cloned().map(std::sync::Arc::new),
        };
        self.screen = screen.clone();
        self.owed.push(Owed::Next(Next::Screen(Box::new(screen))));
    }

    fn general_display(&self) -> GeneralDisplay {
        crate::words::with_catalog(|words| GeneralDisplay {
            login: self.login,
            taskbar: self.taskbar_display(),
            position_failed: self.placing.failed(),
            ..GeneralDisplay::new(&self.prefs, words, self.tray.quit_action())
        })
    }

    fn privacy_display(&self) -> PrivacyDisplay {
        let runs = self.chat.runs();
        PrivacyDisplay {
            screen_hold_wired: self.screen_hold_wired() && self.voice_models.speech_input,
            screen_recipient: self
                .current_offer()
                .filter(|_| self.screen_hold_shows())
                .and_then(|_| Some(runs.screen_holds()?.for_hold().ok()?.model.clone())),
            folder_failed: self.folder_failed,
            ..PrivacyDisplay::new(&self.prefs, &runs, self.clear_said)
        }
    }

    fn voice_display(&self) -> VoiceDisplay {
        let microphone = self.microphone_view();
        VoiceDisplay::new(
            self.prefs.voice_section(VoiceHost {
                microphone: microphone.current(),
                sample_available: self.sample_available(),
                ..self.voice_host()
            }),
            microphone.clone(),
            self.sample_view(),
            self.check_view(),
        )
    }

    pub(super) fn voice_settings_pressed(
        &mut self,
        host: super::voice_settings::SettingsHost,
        generation: u64,
        press: VoicePress,
    ) {
        use super::voice_settings::{Admission, MicPress, SettingsHost};
        let admission = Admission { host, generation };
        if !self.settings_admitted(admission) {
            return;
        }
        match press {
            VoicePress::RefreshMicrophone => {
                self.microphone_pressed(admission, MicPress::Refresh);
                return;
            }
            VoicePress::Microphone { revision, item } => {
                self.microphone_pressed(admission, MicPress::Select { revision, item });
                return;
            }
            VoicePress::MicrophonePrivacy(revision) => {
                self.microphone_pressed(admission, MicPress::Privacy(revision));
                return;
            }
            VoicePress::PlaySample if self.voice_models.spoken_replies => {
                self.check_end();
                self.play_sample();
                return;
            }
            VoicePress::StopSample => {
                self.stop_sample();
                return;
            }
            VoicePress::CheckMicrophone
                if matches!(host, SettingsHost::Welcome(_))
                    && self.microphone_view().can_check() =>
            {
                self.check_pressed();
                return;
            }
            VoicePress::StopCheck => {
                self.check_end();
                return;
            }
            _ => {}
        }
        let section = self.prefs.voice_section(self.voice_host());
        let save = match press {
            VoicePress::UseVoice(on)
                if section.hearing_you.supported && !section.use_voice.pending =>
            {
                Save::HoldToTalk(on)
            }
            VoicePress::SpeakAnswers(on)
                if section.talking_back.supported && !section.speak_answers.pending =>
            {
                Save::TalkBack(on)
            }
            VoicePress::Idle(policy)
                if section.hearing_you.supported && !section.free_memory_when_idle.pending =>
            {
                Save::SttUnload(policy)
            }
            VoicePress::Language(language)
                if section
                    .languages
                    .as_ref()
                    .is_some_and(|languages| !languages.language.pending) =>
            {
                Save::SpokenLanguage(language)
            }
            VoicePress::Model(intent)
                if host.offers(intent.action)
                    && [&section.hearing_you, &section.talking_back]
                        .into_iter()
                        .chain(section.languages.as_ref().map(|languages| &languages.model))
                        .chain(&section.graphics_card)
                        .any(|model| [model.setup, model.remove].contains(&Some(intent))) =>
            {
                Save::Voice(intent)
            }
            _ => return,
        };
        let pair = self.session.as_ref().map(|session| (&self.link, session));
        self.prefs.apply_save(save, pair);
    }
}
