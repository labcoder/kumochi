//! The shared Settings → Voice section. Reads observations and offers commands; it does no I/O.

use kumochi_protocol::message::{MicrophoneId, PartState, SpokenLanguage, SttUnload, UserError};
use kumochi_protocol::voice::VoicePart::{
    self, SpeechInput, SpokenReplies, SpokenRepliesGpu, SpokenRepliesMultilingual,
};

use super::{Settings, VoiceAction, VoiceIntent};
use crate::strings::Text;

/// Which model owners the host can start, independent of this connection's observations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceModels {
    pub speech_input: bool,
    pub spoken_replies: bool,
}

impl VoiceModels {
    pub const BOTH: Self = Self {
        speech_input: true,
        spoken_replies: true,
    };
    pub const NONE: Self = Self {
        speech_input: false,
        spoken_replies: false,
    };
}

#[derive(Clone, Copy, Default)]
pub struct VoiceHost<'a> {
    pub models: VoiceModels,
    /// A known loss of Internet reachability, not a lost brain link. Unknown is not a refusal.
    pub downloads_offline: bool,
    pub microphone: Microphone<'a>,
    /// The host can enqueue a local voice sample now, without interrupting other output.
    pub sample_available: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MicrophoneDevice {
    /// A stable host device ID, not its display name or position in the list.
    pub id: MicrophoneId,
    pub name: String,
}

/// What the system said of the app's microphone access when its devices were listed. Listing
/// devices never proves permission to open a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneAccess {
    Allowed,
    /// Never asked: Kumochi hasn't asked for access, and the system hasn't answered.
    Unasked,
    /// The check failed or couldn't say.
    Unverified,
}

#[derive(Clone, Copy, Default)]
pub enum Microphone<'a> {
    #[default]
    Unknown,
    Unsupported,
    Unavailable,
    Blocked {
        settings_available: bool,
    },
    Available {
        devices: &'a [MicrophoneDevice],
        /// `None` selects the system default.
        selected: Option<&'a MicrophoneId>,
        access: MicrophoneAccess,
    },
}

impl Microphone<'_> {
    pub fn notice(self) -> Option<Text> {
        match self {
            Self::Unsupported => Some(Text::VoiceMicrophoneUnsupported),
            Self::Unavailable => Some(Text::VoiceMicrophoneUnavailable),
            Self::Blocked { .. } => Some(Text::VoiceMicrophoneBlocked),
            Self::Unknown
            | Self::Available {
                access: MicrophoneAccess::Unverified,
                ..
            } => Some(Text::VoiceMicrophoneUnknown),
            Self::Available {
                access: MicrophoneAccess::Unasked,
                ..
            } => Some(Text::VoiceMicrophoneUnasked),
            Self::Available {
                access: MicrophoneAccess::Allowed,
                ..
            } => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VoicePlatformAction<'a> {
    SetMicrophone(Option<&'a MicrophoneId>),
    OpenMicrophonePrivacy,
    PlayKumoVoice,
}

pub struct VoicePreference<'a, T> {
    pub choice: Option<T>,
    pub pending: bool,
    pub error: Option<&'a UserError>,
    pub send_error: Option<Text>,
}

pub struct VoiceModel<'a> {
    pub supported: bool,
    /// Catalog file bytes, including all files required by this part, not RAM or a rounded label.
    pub installed_bytes: u64,
    /// The brain's current state, including checked byte progress while downloading.
    pub state: Option<PartState>,
    pub status: Text,
    /// The status as a one-line row says it: what was asked and isn't answered yet, or Paper's plain
    /// Installed for a ready model.
    pub line_status: Text,
    /// Read a fresh section at dispatch, then submit with `Save::Voice`.
    pub setup: Option<VoiceIntent>,
    pub remove: Option<VoiceIntent>,
    pub pending: bool,
    pub request_error: Option<&'a UserError>,
    pub failure: Option<UserError>,
    pub notice: Option<Text>,
}

/// The choice of language, and the voice for every language but English.
pub struct VoiceLanguages<'a> {
    pub language: VoicePreference<'a, SpokenLanguage>,
    /// The chosen language's voice isn't installed, so its answers stay text.
    pub voice_missing: bool,
    pub model: VoiceModel<'a>,
}

pub struct VoiceSection<'a> {
    pub link_notice: Option<Text>,
    pub use_voice: VoicePreference<'a, bool>,
    pub hearing_you: VoiceModel<'a>,
    pub microphone: Microphone<'a>,
    pub speak_answers: VoicePreference<'a, bool>,
    pub speak_restart_needed: bool,
    pub talking_back: VoiceModel<'a>,
    /// Only where the brain offers the other languages' voice.
    pub languages: Option<VoiceLanguages<'a>>,
    /// Only where the brain offers the graphics card's voice, beside the voice it stands in for.
    pub graphics_card: Option<VoiceModel<'a>>,
    pub can_play: bool,
    pub free_memory_when_idle: VoicePreference<'a, SttUnload>,
}

impl VoiceSection<'_> {
    /// Check a host action against fresh observations at dispatch, not the last rendered row.
    pub fn platform_action<'a>(
        &self,
        action: VoicePlatformAction<'a>,
    ) -> Option<VoicePlatformAction<'a>> {
        let offered = match (action, self.microphone) {
            (
                VoicePlatformAction::SetMicrophone(next),
                Microphone::Available {
                    devices, selected, ..
                },
            ) => next != selected && next.is_none_or(|id| devices.iter().any(|mic| &mic.id == id)),
            (
                VoicePlatformAction::OpenMicrophonePrivacy,
                Microphone::Blocked {
                    settings_available: true,
                },
            ) => true,
            (VoicePlatformAction::PlayKumoVoice, _) => self.can_play,
            _ => false,
        };
        offered.then_some(action)
    }
}

impl Settings {
    pub fn voice_section<'a>(&'a self, host: VoiceHost<'a>) -> VoiceSection<'a> {
        let hearing_you = self.voice_model(SpeechInput, host);
        let mut talking_back = self.voice_model(SpokenReplies, host);
        let mut languages = self
            .voice_part_state(SpokenRepliesMultilingual)
            .filter(|_| host.models.spoken_replies)
            .map(|_| self.voice_languages(host));
        let mut graphics_card = self
            .voice_part_state(SpokenRepliesGpu)
            .filter(|state| {
                host.models.spoken_replies
                    && (*state == PartState::Unavailable
                        || self.card_voice_can_speak()
                        || self.voice_setup_intent(SpokenRepliesGpu).is_some()
                        || self.voice_remove_intent(SpokenRepliesGpu).is_some())
            })
            .map(|_| self.voice_model(SpokenRepliesGpu, host));
        // One Cancel stops every setup, so only the first row that has one shows it.
        let cancels = |model: &VoiceModel<'_>| {
            model
                .setup
                .is_some_and(|intent| intent.action == VoiceAction::Cancel)
        };
        let mut cancelling = cancels(&hearing_you);
        for model in std::iter::once(&mut talking_back)
            .chain(languages.as_mut().map(|l| &mut l.model))
            .chain(&mut graphics_card)
        {
            if cancels(model) && std::mem::replace(&mut cancelling, true) {
                model.setup = None;
            }
        }
        let connected = self.view().is_some();
        let can_play = host.sample_available
            && host.models.spoken_replies
            && connected
            && self.voice_part_state(self.spoken_part()) == Some(PartState::Ready)
            && !self.voice_setup_pending(self.spoken_part())
            && !self.spoken_language_pending()
            && !self.talk_back_pending();
        VoiceSection {
            link_notice: (!connected).then_some(Text::SettingsOffline),
            use_voice: VoicePreference {
                choice: self.hold_to_talk_choice(),
                pending: self.hold_to_talk_pending(),
                error: self.hold_to_talk_error(),
                send_error: self.hold_to_talk_send_error,
            },
            hearing_you,
            microphone: host.microphone,
            speak_answers: VoicePreference {
                choice: self.talk_back_choice(),
                pending: self.talk_back_pending(),
                error: self.talk_back_error(),
                send_error: self.talk_back_send_error(),
            },
            speak_restart_needed: host.models.spoken_replies && self.talk_back_restart_needed(),
            talking_back,
            languages,
            graphics_card,
            can_play,
            free_memory_when_idle: VoicePreference {
                choice: self.stt_unload_choice(),
                pending: self.stt_unload_pending(),
                error: self.stt_unload_error(),
                send_error: self
                    .stt_unload_send_failed()
                    .then_some(Text::SettingsUnavailable),
            },
        }
    }

    fn voice_languages<'a>(&'a self, host: VoiceHost<'a>) -> VoiceLanguages<'a> {
        let choice = self.spoken_language_choice();
        let state =
            choice.and_then(|language| self.voice_part_state(VoicePart::speaking(language)));
        VoiceLanguages {
            language: VoicePreference {
                choice,
                pending: self.spoken_language_pending(),
                error: self.spoken_language_error(),
                send_error: self.spoken_language_send_error,
            },
            voice_missing: matches!(
                state,
                Some(
                    PartState::NotInstalled
                        | PartState::Failed {
                            installed: false,
                            ..
                        }
                )
            ),
            model: self.voice_model(SpokenRepliesMultilingual, host),
        }
    }

    fn voice_model(&self, part: VoicePart, host: VoiceHost<'_>) -> VoiceModel<'_> {
        let natives = match part {
            SpokenRepliesGpu => part.natives(),
            _ => &[],
        };
        let installed_bytes = part.files().map(|file| file.bytes).sum::<u64>()
            + natives.iter().map(|file| file.bytes).sum::<u64>();
        let unsupported = match part {
            SpeechInput if !host.models.speech_input => Some(Text::VoiceInputUnsupported),
            SpokenReplies if !host.models.spoken_replies => Some(Text::VoiceRepliesUnsupported),
            _ => None,
        };
        if let Some(status) = unsupported {
            return VoiceModel {
                supported: false,
                installed_bytes,
                state: None,
                status,
                line_status: status,
                setup: None,
                remove: None,
                pending: false,
                request_error: None,
                failure: None,
                notice: None,
            };
        }
        let setup = self.voice_setup_intent(part);
        let pending = self.voice_setup_pending(part);
        let offline = host.downloads_offline
            && setup.is_some_and(|intent| {
                matches!(intent.action, VoiceAction::Install | VoiceAction::Retry)
            });
        VoiceModel {
            supported: true,
            installed_bytes,
            state: self.voice_part_state(part),
            status: self.voice_status(part),
            line_status: self.voice_request(part).unwrap_or_else(|| {
                match self.voice_part_state(part) {
                    Some(PartState::Ready) => Text::VoiceInstalled,
                    _ => self.voice_status(part),
                }
            }),
            setup: setup.filter(|_| !pending && !offline),
            remove: (!pending).then(|| self.voice_remove_intent(part)).flatten(),
            pending,
            request_error: self.voice_setup_error(part),
            failure: self.voice_setup_failure(part),
            notice: if offline {
                Some(Text::VoiceDownloadOffline)
            } else {
                self.voice_setup_send_failed(part)
                    .then_some(Text::SettingsUnavailable)
            },
        }
    }
}

#[cfg(test)]
mod tests;
