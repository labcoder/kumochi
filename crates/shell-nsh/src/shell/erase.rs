//! Delete everything in the pump: shell-core's `Runs` keeps the erase's status, this decides the
//! app window's page from it, and one switch keeps a confirmation from ever going out.

use std::time::Instant;

use kumochi_shell_core::key_paste::KeyPaste;
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::onboarding::{NameAdvance, Welcome};
use kumochi_shell_core::presence::navigation::{Section, SettingsTarget};
use kumochi_shell_core::runs::EraseStatus;
use kumochi_shell_core::settings::{AppearanceChange, Field, Save, VoiceHost};

use super::{Act, Next, Offer, Owed, Shell};
use crate::platform::erase::{Page, Press, Screen};
use crate::platform::settings_view::{VoiceDisplay, VoicePress};
use crate::platform::welcome_view::Detail;
use crate::ui::theme::Backdrop;

/// Delete everything stays off until the native complete-erase run passes (OSC-917): while this
/// is false no build sends a confirmation, though the row and its dialog show. Activation changes
/// this and `erase_is_off_in_the_shipped_shell` together, on purpose.
pub(super) const OFFERED: bool = false;

/// Whether this shell takes a confirmation at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Consent {
    Off,
    On,
}

impl Consent {
    pub(super) const SHIPPED: Self = if OFFERED { Self::On } else { Self::Off };
}

impl Shell {
    /// Tells `Runs` what the link said of the erase, ahead of the event's own handling. A new
    /// connection, or none, ends the opening a confirmation was made under.
    pub(super) fn erase_heard(&mut self, event: &LinkEvent) {
        match event {
            LinkEvent::Connected(session) => {
                self.opening = None;
                let mut runs = self.chat.runs_mut();
                runs.met(session.incarnation());
                runs.connected(session.generation());
            }
            LinkEvent::State(_) => {
                self.opening = None;
                self.chat.runs_mut().disconnected();
            }
            &LinkEvent::ProfileErase {
                generation,
                request,
                state,
                maintenance,
            } => {
                // `Runs` keeps what the answer changed; the page reads it from there.
                let _status_kept =
                    self.chat
                        .runs_mut()
                        .profile_erased(generation, request, state, maintenance);
            }
            _ => {}
        }
    }

    /// An accepted ordinary settings snapshot from `generation` opens the profile and, when the
    /// connection has none, an erase opening for whichever Settings host shows the confirmation.
    pub(super) fn profile_opened(&mut self, generation: u64) {
        if self.prefs.view_generation() == Some(generation) {
            self.chat.runs_mut().profile_opened(generation);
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
    fn issue_opening(&mut self) {
        self.openings += 1;
        self.opening = Some(self.openings);
    }

    pub(super) fn erase_status(&self) -> EraseStatus {
        self.chat.runs().erase_status(&KeyPaste::default())
    }

    /// While an erase is asked or owed, nothing else of the profile answers: no typing panel,
    /// shortcut, hold or dock move.
    pub(super) fn inert(&self) -> bool {
        matches!(
            self.erase_status(),
            EraseStatus::Requesting | EraseStatus::Maintenance(_)
        )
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

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "OSC-1456 removes the Settings-only app page it opens"
        )
    )]
    pub(super) fn open_settings(&mut self, mut target: Option<SettingsTarget>) {
        if self.quit {
            return;
        }
        match self.page {
            Page::Hidden if self.inert() => return,
            Page::Welcome(_) => return,
            Page::Hidden => {
                self.show(Page::Settings);
                if self.opening.is_none() {
                    self.issue_opening();
                }
                target.get_or_insert(SettingsTarget::Section(Section::default()));
            }
            Page::Maintenance | Page::Refused => target = None,
            Page::Settings => {}
        }
        self.owed.push(Owed::Next(Next::RaiseApp {
            window: self.window,
            target,
        }));
    }

    pub(super) fn appearance_pressed(&mut self, generation: u64, change: AppearanceChange) {
        if self.prefs.view_generation() == Some(generation)
            && !self.inert()
            && (change != AppearanceChange::Backdrop(Backdrop::Blurred)
                || self.drawable == Backdrop::Blurred)
            && let Some(session) = self
                .session
                .as_ref()
                .filter(|s| s.open() && s.generation() == generation)
        {
            self.prefs
                .apply_save(Save::Appearance(change), Some((&self.link, session)));
        }
    }

    /// Welcome has its own size and opening; a replaced window's late Close must not dismiss it.
    pub(super) fn show(&mut self, page: Page) {
        if self.page != page {
            self.welcome_name_advance = NameAdvance::default();
            if self.page == Page::Welcome(Welcome::Voice) {
                self.left_welcome_voice();
            }
        }
        if page != Page::Hidden
            && (self.page == Page::Hidden
                || matches!(self.page, Page::Welcome(_)) != matches!(page, Page::Welcome(_)))
        {
            self.window += 1;
            // A dialog made before this window, in any host, confirms nothing now.
            if self.opening.is_some() {
                self.issue_opening();
            }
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
            Press::FinishLater { window } => {
                if self.window == window
                    && matches!(self.page, Page::Welcome(_))
                    && !self.prefs.finishing()
                {
                    self.dismiss_welcome();
                }
            }
            Press::Appearance { opening, change } => {
                if self.page == Page::Settings
                    && self.opening == Some(opening)
                    && let Some(generation) = self.prefs.view_generation()
                {
                    self.appearance_pressed(generation, change);
                }
            }
            Press::Voice {
                opening,
                generation,
                press,
            } => self.voice_settings_pressed(
                super::voice_settings::SettingsHost::App(opening),
                generation,
                press,
            ),
            Press::Close { window } if window == self.window => match self.page {
                Page::Settings | Page::Refused => self.page = Page::Hidden,
                Page::Welcome(_) => self.dismiss_welcome(),
                Page::Hidden | Page::Maintenance => {}
            },
            Press::Confirm {
                opening,
                remove_models,
            } if self.page == Page::Settings => self.confirm_erase(opening, remove_models),
            Press::TryAgain { offer } => {
                let _refused = chat.runs_mut().try_again(offer, send);
            }
            // Nothing shows the page, so nothing could ever answer it: the shell ends on the
            // bounded quit, and the erase stays owed for the next shell.
            Press::Unshown { window } if window == self.window => match self.page {
                Page::Maintenance => {
                    if let Some(act) = self.ask_quit() {
                        self.owed.push(Owed::Act(act));
                    }
                }
                Page::Settings | Page::Refused => self.page = Page::Hidden,
                Page::Welcome(_) => self.dismiss_welcome(),
                Page::Hidden => {}
            },
            // About an app window the page has since left, or a Settings it no longer shows.
            Press::Close { .. } | Press::Unshown { .. } | Press::Confirm { .. } => {}
        }
    }

    /// One send per opening, from the admitted Settings host whose dialog it was, and only one this
    /// build may make; the next consent needs a new opening. The host stays up and its row reads
    /// the request; only maintenance withdraws it.
    #[expect(clippy::fn_params_excessive_bools, reason = "the checkbox's one bit")]
    pub(super) fn confirm_erase(&mut self, opening: u64, remove_models: bool) {
        if self.quit || self.consent != Consent::On || self.opening != Some(opening) {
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
        // A refusal is the status the row reads next, never a log line.
        let _refused = chat
            .runs_mut()
            .confirm_erase(remove_models, &KeyPaste::default(), send);
        self.issue_opening();
        self.refusal_owed = self.erase_status() == EraseStatus::Requesting;
    }

    /// The page the erase status asks for, and the screen handed to the root when it changed.
    pub(super) fn erase_screen(&mut self) {
        if self.quit {
            return;
        }
        let status = self.erase_status();
        // The profile is the erase's now: a typing panel shown or asked is refused, the pop-out
        // is hidden and a hovered peek is left.
        if matches!(status, EraseStatus::Maintenance(_)) && self.page != Page::Maintenance {
            self.withdraw_profile_surfaces(Instant::now());
        }
        // A refusal reads in the host that asked; once that host has closed, the app window
        // shows it, once.
        if status != EraseStatus::Requesting && std::mem::take(&mut self.refusal_owed) {
            let shown_elsewhere = self.panel().is_some() || self.popout().is_some();
            if matches!(status, EraseStatus::Refused(_))
                && self.page == Page::Hidden
                && !shown_elsewhere
            {
                self.show(Page::Refused);
            }
        }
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
        {
            return;
        }
        let retry = match self.offer {
            Offer::Shown(id) if self.page == Page::Maintenance => Some(id),
            _ => None,
        };
        let assistant = self.prefs.value(Field::Assistant);
        let mut welcome_name = "";
        let welcome = match self.page {
            Page::Welcome(step) => {
                let mut detail = Detail {
                    generation: self.prefs.view_generation(),
                    ..Detail::default()
                };
                if step == Welcome::Language {
                    detail.notice = self.chat.runs().erase_notice();
                }
                if let Some(field) = step.field() {
                    let name = self.prefs.field(field);
                    detail.saving = name.saving;
                    detail.error.clone_from(&name.error);
                    welcome_name = self.prefs.value(field);
                }
                if step == Welcome::Ready {
                    detail.saving = self.prefs.finishing();
                    detail.finish_error = self.welcome_finish
                        == super::welcome::FinishOffer::Unsent
                        || self.prefs.finish_refusal().is_some();
                }
                detail
            }
            _ => Detail::default(),
        };
        let appearance_generation = self.prefs.view_generation().filter(|_| !self.inert());
        let appearance_saving = self.prefs.appearance_saving();
        let appearance_error = self.prefs.appearance_not_saved();
        let microphone = self.microphone_view();
        let voice = VoiceDisplay::new(
            self.prefs.voice_section(VoiceHost {
                microphone: microphone.current(),
                sample_available: self.sample_available(),
                ..Default::default()
            }),
            microphone.clone(),
            self.sample_view(),
        );
        let old = &self.screen;
        if old.page == self.page
            && old.status == status
            && old.link == self.linked
            && old.retry == retry
            && old.opening == self.opening
            && old.window == self.window
            && old.assistant == assistant
            && old.welcome == welcome
            && old.welcome_name == welcome_name
            && old.appearance_generation == appearance_generation
            && old.appearance_saving == appearance_saving
            && old.appearance_error == appearance_error
            && old.voice.as_deref() == Some(&voice)
        {
            return;
        }
        let screen = Screen {
            page: self.page,
            status,
            link: self.linked,
            retry,
            offered: self.consent == Consent::On,
            opening: self.opening,
            window: self.window,
            assistant: assistant.to_owned(),
            welcome,
            welcome_name: welcome_name.to_owned(),
            appearance_generation,
            appearance_saving,
            appearance_error,
            voice: Some(std::sync::Arc::new(voice)),
        };
        self.screen = screen.clone();
        self.owed.push(Owed::Next(Next::Screen(screen)));
    }

    pub(super) fn voice_settings_pressed(
        &mut self,
        host: super::voice_settings::SettingsHost,
        generation: u64,
        press: VoicePress,
    ) {
        use super::voice_settings::{Admission, MicPress};
        let admission = Admission { host, generation };
        if !self.voice_admitted(admission) {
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
            VoicePress::PlaySample => {
                self.play_sample();
                return;
            }
            VoicePress::StopSample => {
                self.stop_sample();
                return;
            }
            _ => {}
        }
        let section = self.prefs.voice_section(VoiceHost::default());
        let save = match press {
            VoicePress::UseVoice(on) if !section.use_voice.pending => Save::HoldToTalk(on),
            VoicePress::SpeakAnswers(on) if !section.speak_answers.pending => Save::TalkBack(on),
            VoicePress::Idle(policy) if !section.free_memory_when_idle.pending => {
                Save::SttUnload(policy)
            }
            VoicePress::Model(intent)
                if host.offers(intent.action)
                    && [
                        section.hearing_you.setup,
                        section.hearing_you.remove,
                        section.talking_back.setup,
                        section.talking_back.remove,
                    ]
                    .contains(&Some(intent)) =>
            {
                Save::Voice(intent)
            }
            _ => return,
        };
        let pair = self.session.as_ref().map(|session| (&self.link, session));
        self.prefs.apply_save(save, pair);
    }
}
