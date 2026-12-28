use kumochi_protocol::message::{
    CardVoice, ErrorKey, PartState, SpokenLanguage, SttUnload, UserError, VoiceView,
};
use kumochi_protocol::voice::VoicePart::{
    self, SpeechInput, SpokenReplies, SpokenRepliesGpu, SpokenRepliesMultilingual,
};

use super::{Pending, Settings, SettingsOp, Slot, VoiceModels};
use crate::link::output::Denied;
use crate::strings::Text;

pub const STT_UNLOAD_OPTIONS: [(SttUnload, Text); 3] = [
    (SttUnload::Kept, Text::VoiceKept),
    (SttUnload::After15Min, Text::Voice15Minutes),
    (SttUnload::After1Hour, Text::Voice1Hour),
];

/// The languages spoken replies can use, each named in itself.
pub const SPOKEN_LANGUAGE_OPTIONS: [(SpokenLanguage, Text); 4] = [
    (SpokenLanguage::English, Text::VoiceEnglish),
    (SpokenLanguage::Spanish, Text::VoiceSpanish),
    (SpokenLanguage::French, Text::VoiceFrench),
    (
        SpokenLanguage::BrazilianPortuguese,
        Text::VoiceBrazilianPortuguese,
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceAction {
    Install,
    Retry,
    Reload,
    Cancel,
    Remove,
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum TalkBackDefault {
    #[default]
    None,
    Installing,
    Deferred,
}

impl VoiceIntent {
    /// An intent the shell's views offer, for their tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests(part: VoicePart, action: VoiceAction) -> Self {
        Self {
            generation: 0,
            part,
            action,
        }
    }

    pub fn label(self) -> Text {
        match (self.part, self.action) {
            (
                SpokenReplies | SpokenRepliesGpu | SpokenRepliesMultilingual,
                VoiceAction::Install,
            ) => Text::SpokenRepliesInstall,
            (SpokenReplies | SpokenRepliesMultilingual, VoiceAction::Retry) => {
                Text::SpokenRepliesRetry
            }
            (SpeechInput, VoiceAction::Install) => Text::VoiceInstallModel,
            (SpeechInput | SpokenRepliesGpu, VoiceAction::Retry) => Text::VoiceRetryModel,
            (_, VoiceAction::Reload) => Text::VoiceLoadModel,
            (_, VoiceAction::Cancel) => Text::VoiceCancelSetup,
            (_, VoiceAction::Remove) => Text::VoiceRemoveModel,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceIntent {
    generation: u64,
    pub(super) part: VoicePart,
    pub action: VoiceAction,
}

#[derive(Default)]
pub(super) struct VoiceFeedback {
    pub(super) error: Option<UserError>,
    send_failed: bool,
}

pub(super) const fn part_index(part: VoicePart) -> usize {
    match part {
        SpeechInput => 0,
        SpokenReplies => 1,
        SpokenRepliesGpu => 2,
        SpokenRepliesMultilingual => 3,
    }
}

impl Settings {
    /// Why a hold would be refused now, or `None` when it may begin. A `host` that can't start
    /// speech input answers first, with Settings' sentence for it: no setting or brain state
    /// changes that, so neither is asked.
    pub fn hold_to_talk_notice(&self, host: VoiceModels) -> Option<Text> {
        if !host.speech_input {
            return Some(Text::VoiceInputUnsupported);
        }
        if !self.hold_to_talk_enabled() {
            return Some(if self.view.is_some() {
                Text::HoldDisabled
            } else {
                Text::VoiceStatusUnknown
            });
        }
        match self.voice_part_state(SpeechInput) {
            Some(PartState::Ready | PartState::Loading | PartState::Unloaded) => None,
            _ => Some(self.speech_input_status()),
        }
    }

    pub(crate) fn hold_to_talk_enabled(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.hold_to_talk)
            && self.hold_to_talk_choice() != Some(false)
    }

    /// `hold_to_talk_enabled`, for the shell's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_to_talk_enabled_for_tests(&self) -> bool {
        self.hold_to_talk_enabled()
    }

    pub fn hold_to_talk_choice(&self) -> Option<bool> {
        let saved = self.view.as_ref()?.hold_to_talk;
        self.pending
            .iter()
            .find_map(|pending| match (pending.slot, pending.failed) {
                (Slot::HoldToTalk(on), false) => Some(on),
                _ => None,
            })
            .or(Some(saved))
    }

    pub fn hold_to_talk_pending(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::HoldToTalk(_)))
    }

    pub fn hold_to_talk_error(&self) -> Option<&UserError> {
        self.notice_slot
            .filter(|slot| matches!(slot, Slot::HoldToTalk(_)))
            .and(self.notice.as_ref())
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the checkbox and wire setter carry this boolean unchanged"
    )]
    pub fn send_hold_to_talk(&mut self, on: bool, send: impl FnOnce(SettingsOp) -> bool) -> bool {
        if self.hold_to_talk_pending() || self.hold_to_talk_choice().is_none_or(|old| old == on) {
            return false;
        }
        self.hold_to_talk_send_error =
            (!send(SettingsOp::SetHoldToTalk(on))).then_some(Text::SettingsUnavailable);
        if self.hold_to_talk_send_error.is_some() {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::HoldToTalk(on),
            failed: false,
            reset_draft: false,
        });
        true
    }

    pub fn talk_back_choice(&self) -> Option<bool> {
        let saved = self.view.as_ref()?.talk_back;
        self.pending
            .iter()
            .find_map(|pending| match (pending.slot, pending.failed) {
                (Slot::TalkBack(on), false) => Some(on),
                _ => None,
            })
            .or(Some(saved))
    }

    pub fn talk_back_pending(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::TalkBack(_)))
    }

    pub fn talk_back_error(&self) -> Option<&UserError> {
        self.notice_slot
            .filter(|slot| matches!(slot, Slot::TalkBack(_)))
            .and(self.notice.as_ref())
    }

    pub fn talk_back_send_error(&self) -> Option<Text> {
        self.talk_back_send_error
    }

    pub fn talk_back_restart_needed(&self) -> bool {
        self.talk_back_default == TalkBackDefault::Deferred
            && self.voice_part_state(self.spoken_part()) == Some(PartState::Ready)
            && !self.voice_setup_in_progress()
    }

    pub(super) fn voice_setup_in_progress(&self) -> bool {
        self.pending.iter().any(|pending| {
            matches!(
                pending.slot,
                Slot::Voice(_, VoiceAction::Install | VoiceAction::Retry)
            )
        }) || VoicePart::ALL.into_iter().any(|part| {
            matches!(
                self.voice_part_state(part),
                Some(PartState::Verifying | PartState::Downloading { .. } | PartState::Loading)
            )
        })
    }

    /// Releases the first install's automatic offer once, on a voice report.
    /// The Install answer comes before its first report and cannot settle the install.
    pub fn finish_talk_back_setup(&mut self) -> bool {
        if self.talk_back_default != TalkBackDefault::Installing || self.voice_setup_in_progress() {
            return false;
        }
        self.talk_back_default = TalkBackDefault::Deferred;
        true
    }

    /// The part whose voice speaks answers: the saved language's, or English while the brain doesn't
    /// offer that one.
    pub(super) fn spoken_part(&self) -> VoicePart {
        let saved = VoicePart::speaking(
            self.view
                .as_ref()
                .map_or_default(|view| view.spoken_language),
        );
        match self.voice_part_state(saved) {
            Some(_) => saved,
            None => SpokenReplies,
        }
    }

    /// The graphics card's voice as the brain last reported it.
    fn card_voice(&self) -> Option<CardVoice> {
        self.voice.as_ref()?.1.gpu
    }

    /// Whether the graphics card's voice, once installed, would speak: this computer can run it, and
    /// the saved language's own voice, which it speaks beside, is installed.
    pub(super) fn card_voice_can_speak(&self) -> bool {
        let beside = matches!(
            self.voice_part_state(self.spoken_part()),
            Some(
                PartState::Loading
                    | PartState::Ready
                    | PartState::Unloaded
                    | PartState::Failed {
                        installed: true,
                        ..
                    }
            )
        );
        beside && self.card_voice().is_some_and(|card| card.setup)
    }

    pub fn spoken_language_choice(&self) -> Option<SpokenLanguage> {
        let saved = self.view.as_ref()?.spoken_language;
        self.pending
            .iter()
            .find_map(|pending| match (pending.slot, pending.failed) {
                (Slot::SpokenLanguage(language), false) => Some(language),
                _ => None,
            })
            .or(Some(saved))
    }

    pub fn spoken_language_pending(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::SpokenLanguage(_)))
    }

    pub fn spoken_language_error(&self) -> Option<&UserError> {
        self.notice_slot
            .filter(|slot| matches!(slot, Slot::SpokenLanguage(_)))
            .and(self.notice.as_ref())
    }

    pub fn send_spoken_language(
        &mut self,
        language: SpokenLanguage,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if self.spoken_language_pending()
            || self
                .spoken_language_choice()
                .is_none_or(|current| current == language)
        {
            return false;
        }
        self.spoken_language_send_error =
            (!send(SettingsOp::SetSpokenLanguage(language))).then_some(Text::SettingsUnavailable);
        if self.spoken_language_send_error.is_some() {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::SpokenLanguage(language),
            failed: false,
            reset_draft: false,
        });
        true
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the checkbox and wire setter carry this boolean unchanged"
    )]
    pub fn send_talk_back(&mut self, on: bool, send: impl FnOnce() -> Result<(), Denied>) -> bool {
        if self.talk_back_pending() || self.talk_back_choice().is_none_or(|old| old == on) {
            return false;
        }
        self.talk_back_send_error = send().err().map(|denied| match denied {
            Denied::Busy => Text::TalkBackBusy,
            _ => Text::SettingsUnavailable,
        });
        if self.talk_back_send_error.is_some() {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::TalkBack(on),
            failed: false,
            reset_draft: false,
        });
        true
    }

    /// Saves On again, as the checkbox would, for a pair that opened Off before Spoken Replies set
    /// the default, so its answer reconnects in the saved mode. A busy pair sends nothing and
    /// shows no error; the restart note stays.
    pub fn send_deferred_talk_back(&mut self, send: impl FnOnce() -> Result<(), Denied>) -> bool {
        if self.talk_back_default != TalkBackDefault::Deferred
            || self.talk_back_pending()
            || send().is_err()
        {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::TalkBack(true),
            failed: false,
            reset_draft: false,
        });
        true
    }

    /// Whether a hold also sends the model the screen: the choice in flight, else the saved one.
    pub fn show_screen_choice(&self) -> Option<bool> {
        let saved = self.view.as_ref()?.show_screen;
        self.pending
            .iter()
            .find_map(|pending| match (pending.slot, pending.failed) {
                (Slot::ShowScreen(on), false) => Some(on),
                _ => None,
            })
            .or(Some(saved))
    }

    pub fn show_screen_pending(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::ShowScreen(_)))
    }

    pub fn show_screen_error(&self) -> Option<&UserError> {
        self.notice_slot
            .filter(|slot| matches!(slot, Slot::ShowScreen(_)))
            .and(self.notice.as_ref())
    }

    /// A Show screen press the link couldn't take, until the next accepted one or a disconnect.
    pub fn show_screen_send_error(&self) -> Option<Text> {
        self.show_screen_send_error
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the checkbox and wire setter carry this boolean unchanged"
    )]
    pub fn send_show_screen(&mut self, on: bool, send: impl FnOnce(SettingsOp) -> bool) -> bool {
        if self.show_screen_pending() || self.show_screen_choice().is_none_or(|old| old == on) {
            return false;
        }
        if self
            .notice_slot
            .is_some_and(|slot| slot.same_setting(Slot::ShowScreen(on)))
        {
            self.clear_primary_notice();
        }
        self.show_screen_send_error =
            (!send(SettingsOp::SetShowScreen(on))).then_some(Text::SettingsUnavailable);
        if self.show_screen_send_error.is_some() {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::ShowScreen(on),
            failed: false,
            reset_draft: false,
        });
        true
    }

    pub fn receive_voice(
        &mut self,
        current: Option<u64>,
        generation: u64,
        view: VoiceView,
    ) -> bool {
        if current != Some(generation) {
            return false;
        }
        self.voice = Some((generation, view));
        true
    }

    pub(super) fn voice_part_state(&self, part: VoicePart) -> Option<PartState> {
        let (_, view) = self.voice?;
        match part {
            SpeechInput => Some(view.speech_input),
            SpokenReplies => Some(view.spoken_replies),
            SpokenRepliesMultilingual => view.multilingual,
            SpokenRepliesGpu => view.gpu.map(|card| card.state),
        }
    }

    /// Whether the brain reported `part` ready on this exact session.
    pub fn voice_ready(&self, generation: u64, part: VoicePart) -> bool {
        self.voice.is_some_and(|(current, _)| current == generation)
            && self.voice_part_state(part) == Some(PartState::Ready)
    }

    /// The speech input state reported on this exact session, before or after its settings.
    pub fn speech_input(&self, generation: u64) -> Option<PartState> {
        let (pair, voice) = self.voice?;
        (pair == generation).then_some(voice.speech_input)
    }

    pub fn voice_setup_intent(&self, part: VoicePart) -> Option<VoiceIntent> {
        self.view.as_ref()?;
        let action = match self.voice_part_state(part)? {
            PartState::NotInstalled => VoiceAction::Install,
            PartState::Unloaded if part == SpeechInput => VoiceAction::Reload,
            PartState::Failed {
                key: ErrorKey::UnsupportedPlatform | ErrorKey::VoiceUnavailable,
                ..
            }
            | PartState::Ready
            | PartState::Unloaded
            | PartState::Unavailable => return None,
            PartState::Failed { .. } => VoiceAction::Retry,
            PartState::Verifying | PartState::Downloading { .. } | PartState::Loading => {
                VoiceAction::Cancel
            }
        };
        if part == SpokenRepliesGpu && action != VoiceAction::Cancel && !self.card_voice_can_speak()
        {
            return None;
        }
        Some(VoiceIntent {
            generation: self.voice?.0,
            part,
            action,
        })
    }

    pub(super) fn voice_remove_intent(&self, part: VoicePart) -> Option<VoiceIntent> {
        self.view.as_ref()?;
        match self.voice_part_state(part)? {
            PartState::Ready | PartState::Unloaded => {}
            PartState::Failed { key, installed }
                if key == ErrorKey::VoiceStorage
                    || installed && key != ErrorKey::UnsupportedPlatform => {}
            PartState::NotInstalled | PartState::Failed { .. }
                if part == SpokenRepliesGpu && self.card_voice().is_some_and(|card| card.files) => {
            }
            _ => return None,
        }
        Some(VoiceIntent {
            generation: self.voice?.0,
            part,
            action: VoiceAction::Remove,
        })
    }

    pub fn voice_setup_pending(&self, part: VoicePart) -> bool {
        self.pending.iter().any(|pending| {
            matches!(pending.slot, Slot::Voice(queued, action)
                if queued == part || action == VoiceAction::Cancel)
        })
    }

    /// What was asked of `part` and isn't answered yet. A cancel goes to every setup, so it counts for
    /// each part that has one.
    pub(super) fn voice_request(&self, part: VoicePart) -> Option<Text> {
        self.pending.iter().find_map(|pending| match pending.slot {
            Slot::Voice(_, VoiceAction::Cancel) => matches!(
                self.voice_part_state(part),
                Some(PartState::Verifying | PartState::Downloading { .. } | PartState::Loading)
            )
            .then_some(Text::VoiceCancelling),
            Slot::Voice(queued, action) if queued == part => Some(match action {
                VoiceAction::Remove => Text::VoiceRemoving,
                VoiceAction::Reload => Text::VoiceReloading,
                VoiceAction::Install | VoiceAction::Retry | VoiceAction::Cancel => {
                    Text::VoiceStarting
                }
            }),
            _ => None,
        })
    }

    pub fn voice_setup_error(&self, part: VoicePart) -> Option<&UserError> {
        self.voice_feedback[part_index(part)].error.as_ref()
    }

    pub fn voice_setup_send_failed(&self, part: VoicePart) -> bool {
        self.voice_feedback[part_index(part)].send_failed
    }

    pub fn voice_setup_failure(&self, part: VoicePart) -> Option<UserError> {
        match self.voice_part_state(part)? {
            PartState::Failed {
                key: ErrorKey::VoiceUnavailable,
                ..
            } => None,
            PartState::Failed { key, .. } => Some(key.into()),
            _ => None,
        }
    }

    pub fn send_voice_setup(
        &mut self,
        intent: VoiceIntent,
        current: Option<u64>,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        let offered = match intent.action {
            VoiceAction::Remove => self.voice_remove_intent(intent.part),
            _ => self.voice_setup_intent(intent.part),
        };
        if offered != Some(intent) || self.voice_setup_pending(intent.part) {
            return false;
        }
        let feedback = &mut self.voice_feedback[part_index(intent.part)];
        if current != Some(intent.generation) {
            feedback.send_failed |= current.is_none();
            return false;
        }
        let op = match intent.action {
            VoiceAction::Install | VoiceAction::Retry => SettingsOp::InstallVoice(intent.part),
            VoiceAction::Reload => SettingsOp::LoadSpeechInput,
            VoiceAction::Cancel => SettingsOp::CancelVoiceInstall,
            VoiceAction::Remove => SettingsOp::RemoveVoice(intent.part),
        };
        feedback.send_failed = !send(op);
        if feedback.send_failed {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::Voice(intent.part, intent.action),
            failed: false,
            reset_draft: false,
        });
        true
    }

    pub fn speech_input_status(&self) -> Text {
        self.voice_status(SpeechInput)
    }

    pub fn voice_status(&self, part: VoicePart) -> Text {
        if part == SpokenRepliesGpu
            && self
                .card_voice()
                .is_some_and(|card| !card.setup && card.state != PartState::Unavailable)
        {
            return Text::VoiceGraphicsCardUnfit;
        }
        match (part, self.voice_part_state(part)) {
            (_, Some(PartState::NotInstalled)) => Text::VoiceNotInstalled,
            (_, Some(PartState::Ready)) => Text::VoiceReady,
            // It unloads only for want of room on the card, and spoken replies go on without it.
            (SpokenRepliesGpu, Some(PartState::Unloaded)) => Text::VoiceGraphicsCardWaiting,
            (
                SpokenRepliesGpu,
                Some(
                    PartState::Unavailable
                    | PartState::Failed {
                        key: ErrorKey::VoiceUnavailable,
                        ..
                    },
                ),
            ) => Text::VoiceGraphicsCardRestart,
            (SpokenRepliesGpu, Some(PartState::Failed { installed, .. })) => {
                if installed {
                    Text::VoiceGraphicsCardFailed
                } else {
                    Text::VoiceNotInstalled
                }
            }
            (_, Some(PartState::Unloaded)) => Text::VoiceUnloaded,
            (SpeechInput, None) => Text::VoiceStatusUnknown,
            (SpeechInput, Some(PartState::Verifying)) => Text::VoiceVerifying,
            (SpeechInput, Some(PartState::Downloading { .. })) => Text::VoiceDownloading,
            (SpeechInput, Some(PartState::Loading)) => Text::VoiceLoading,
            (
                SpeechInput,
                Some(
                    PartState::Unavailable
                    | PartState::Failed {
                        key: ErrorKey::VoiceUnavailable,
                        ..
                    },
                ),
            ) => Text::VoiceRestartRequired,
            (
                SpeechInput,
                Some(PartState::Failed {
                    installed: true, ..
                }),
            ) => Text::VoiceInstalledFailed,
            (
                SpeechInput,
                Some(PartState::Failed {
                    installed: false, ..
                }),
            ) => Text::VoiceNotInstalledFailed,
            (SpokenReplies | SpokenRepliesGpu | SpokenRepliesMultilingual, None) => {
                Text::SpokenRepliesUnknown
            }
            (
                SpokenReplies | SpokenRepliesGpu | SpokenRepliesMultilingual,
                Some(PartState::Verifying),
            ) => Text::SpokenRepliesVerifying,
            (
                SpokenReplies | SpokenRepliesGpu | SpokenRepliesMultilingual,
                Some(PartState::Downloading { .. }),
            ) => Text::SpokenRepliesDownloading,
            (
                SpokenReplies | SpokenRepliesGpu | SpokenRepliesMultilingual,
                Some(PartState::Loading),
            ) => Text::SpokenRepliesLoading,
            (
                SpokenReplies | SpokenRepliesMultilingual,
                Some(
                    PartState::Unavailable
                    | PartState::Failed {
                        key: ErrorKey::VoiceUnavailable,
                        ..
                    },
                ),
            ) => Text::SpokenRepliesRestartRequired,
            (
                SpokenReplies | SpokenRepliesMultilingual,
                Some(PartState::Failed {
                    installed: true, ..
                }),
            ) => Text::SpokenRepliesInstalledFailed,
            (
                SpokenReplies | SpokenRepliesMultilingual,
                Some(PartState::Failed {
                    installed: false, ..
                }),
            ) => Text::SpokenRepliesNotInstalledFailed,
        }
    }

    pub fn stt_unload_choice(&self) -> Option<SttUnload> {
        let saved = self.view.as_ref()?.stt_unload;
        self.pending
            .iter()
            .find_map(|pending| match (pending.slot, pending.failed) {
                (Slot::SttUnload(policy), false) => Some(policy),
                _ => None,
            })
            .or(Some(saved))
    }

    pub fn stt_unload_index(&self) -> Option<usize> {
        let choice = self.stt_unload_choice()?;
        STT_UNLOAD_OPTIONS
            .iter()
            .position(|(policy, _)| *policy == choice)
    }

    pub fn stt_unload_pending(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::SttUnload(_)))
    }

    pub fn stt_unload_error(&self) -> Option<&UserError> {
        self.stt_error.as_ref()
    }

    pub fn stt_unload_send_failed(&self) -> bool {
        self.stt_send_failed
    }

    pub fn send_stt_unload(
        &mut self,
        policy: SttUnload,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if self.stt_unload_pending()
            || self
                .stt_unload_choice()
                .is_none_or(|current| current == policy)
        {
            return false;
        }
        if !send(SettingsOp::SetSttUnload(policy)) {
            self.stt_send_failed = true;
            return false;
        }
        self.stt_send_failed = false;
        self.pending.push_back(Pending {
            slot: Slot::SttUnload(policy),
            failed: false,
            reset_draft: false,
        });
        true
    }
}

#[cfg(test)]
pub(super) mod tests;
