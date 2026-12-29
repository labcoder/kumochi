//! Settings save dispatch and the native work that surrounds a save.

use kumochi_protocol::message::{
    AssistantName, Backdrop, ConnectionKind, ControlToBrain, DockPosition, DockWidth, ErrorKey,
    KumoRate, KumoStyle, Look, MaxFrameRate, MicrophoneId, ModelSlug, SpokenLanguage, SttUnload,
};
use kumochi_protocol::voice::VoicePart;

use super::{
    Field, LocalPress, Pending, Settings, SettingsOp, SettingsView, Slot, TaskbarChoice, Update,
    VoiceAction, VoiceIntent,
};
use crate::link::{LinkHandle, Session, output::Denied};
use crate::strings::Text;

/// The host's save request, before transport and reply handling.
pub enum Save {
    Name(Field),
    RenameAssistant(AssistantName),
    DefaultModel(ConnectionKind, ModelSlug),
    FrameRate(MaxFrameRate),
    DockPosition(DockPosition),
    Taskbar(TaskbarChoice),
    HoldToTalk(bool),
    TalkBack(bool),
    ShowScreen(bool),
    WarnOnWorkingQuit(bool),
    SuppressQuitWarning(u64),
    SttUnload(SttUnload),
    SpokenLanguage(SpokenLanguage),
    Voice(VoiceIntent),
    Microphone(Option<MicrophoneId>),
    /// Save one choice without changing the other appearance settings.
    Appearance(AppearanceChange),
    /// The model server on this computer.
    Local(LocalPress),
    /// Check once a day for a newer version and download it, or do neither.
    AutoUpdate(bool),
    CheckForUpdates,
}

#[derive(Clone, Copy)]
enum QuitWarningWrite {
    General(bool),
    Dialog(u64),
}

/// One independent appearance preference to save in the brain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceChange {
    /// Set the palette.
    Look(Look),
    /// Set the requested material.
    Backdrop(Backdrop),
    /// Set the frame pacing policy for Kumo.
    KumoRate(KumoRate),
    /// Set how wide the peek and the docked panel are.
    DockWidth(DockWidth),
    /// Set how Kumo is drawn.
    KumoStyle(KumoStyle),
}

impl AppearanceChange {
    pub(super) fn same_field(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeforeSave {
    RevokeScreenOffer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterSave {
    CancelVoice,
    FollowAndCancelVoice,
    RefreshScreenOffer { clear_marks: bool },
    SyncTaskbar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveOutcome {
    /// Whether the setting was queued, or the immediate refusal the caller should show.
    pub result: Result<bool, Text>,
    pub notify: bool,
    pub after: Option<AfterSave>,
}

impl Save {
    /// Work the host does before offering the save to the current session.
    pub fn before(&self) -> Option<BeforeSave> {
        match self {
            Self::ShowScreen(false) => Some(BeforeSave::RevokeScreenOffer),
            _ => None,
        }
    }
}

type Pair<'a> = Option<(&'a LinkHandle, &'a Session)>;

fn send(pair: Pair<'_>, op: SettingsOp) -> bool {
    pair.is_some_and(|(link, session)| link.send_control(session, ControlToBrain::Settings(op)))
}

impl Settings {
    pub fn apply_save(&mut self, save: Save, pair: Pair<'_>) -> SaveOutcome {
        use AfterSave::{CancelVoice, FollowAndCancelVoice, RefreshScreenOffer, SyncTaskbar};

        let send = |op| send(pair, op);
        let rename = matches!(save, Save::RenameAssistant(_));
        let always_notify = !matches!(save, Save::DefaultModel(..) | Save::FrameRate(_));
        let mut after = None;
        let queued = match save {
            Save::Name(field) => self.save(field, send),
            Save::RenameAssistant(name) => self.send_assistant(name, send),
            Save::DefaultModel(connection, model) => {
                self.send_default_model(connection, model, send)
            }
            Save::FrameRate(rate) => self.send_max_frame_rate(rate, send),
            Save::Appearance(change) => self.send_appearance(change, send),
            Save::DockPosition(position) => self.send_dock_position(position, send),
            Save::Taskbar(choice) => {
                let result = self.send_taskbar(choice, send);
                let queued = result == Ok(true);
                return SaveOutcome {
                    result,
                    notify: queued,
                    after: queued.then_some(SyncTaskbar),
                };
            }
            Save::HoldToTalk(on) => {
                let queued = self.send_hold_to_talk(on, send);
                after = (queued && !on).then_some(FollowAndCancelVoice);
                queued
            }
            Save::TalkBack(on) => self.send_talk_back(on, || {
                pair.map_or(Err(Denied::Stale), |(link, session)| {
                    link.send_talk_back(session, on)
                })
            }),
            Save::ShowScreen(on) => {
                after = Some(RefreshScreenOffer { clear_marks: !on });
                self.send_show_screen(on, send)
            }
            Save::SttUnload(policy) => self.send_stt_unload(policy, send),
            Save::SpokenLanguage(language) => self.send_spoken_language(language, send),
            Save::WarnOnWorkingQuit(on) => {
                self.send_quit_warning(QuitWarningWrite::General(on), send)
            }
            Save::SuppressQuitWarning(request) => {
                self.send_quit_warning(QuitWarningWrite::Dialog(request), send)
            }
            Save::Microphone(id) => self.send_microphone(id, send),
            Save::AutoUpdate(on) => self.send_update(SettingsOp::SetAutoUpdate(on), send),
            Save::CheckForUpdates => self.send_update(SettingsOp::CheckForUpdates, send),
            Save::Local(press) => self.press_local(press, send, |request| {
                pair.is_some_and(|(link, session)| {
                    link.send_control(session, ControlToBrain::Ollama(request))
                })
            }),
            Save::Voice(intent) => {
                let queued = self.send_voice_setup(
                    intent,
                    pair.map(|(_, session)| session.generation()),
                    send,
                );
                let changes_input = if intent.action == VoiceAction::Cancel {
                    self.voice_setup_intent(VoicePart::SpeechInput)
                        .is_some_and(|input| input.action == VoiceAction::Cancel)
                } else {
                    intent.part == VoicePart::SpeechInput
                };
                after = (queued && changes_input).then_some(CancelVoice);
                queued
            }
        };
        SaveOutcome {
            result: if rename && !queued {
                Err(self.rename_refusal())
            } else {
                Ok(queued)
            },
            notify: always_notify || queued,
            after,
        }
    }

    /// The update switch when it would change something, or a check while the switch is on. A
    /// check pressed while the daily one is asking is sent too: the brain joins the two, so that
    /// one says when it got no answer. One at a time, and only in a copy that updates itself.
    fn send_update(&mut self, op: SettingsOp, send: impl FnOnce(SettingsOp) -> bool) -> bool {
        let wanted = self.update.as_ref().is_some_and(|update| match op {
            SettingsOp::SetAutoUpdate(on) => update.automatic != on,
            _ => update.automatic,
        });
        let waiting = self
            .pending
            .iter()
            .any(|pending| pending.slot == Slot::Update);
        if !wanted || waiting || !send(op) {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::Update,
            failed: false,
            reset_draft: false,
        });
        true
    }

    fn send_quit_warning(
        &mut self,
        write: QuitWarningWrite,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        let (on, quit_request) = match write {
            QuitWarningWrite::General(on) => {
                if self.quit_warning_pending()
                    || self
                        .view()
                        .is_none_or(|view| view.warn_on_working_quit == on)
                {
                    return false;
                }
                (on, None)
            }
            QuitWarningWrite::Dialog(request) => (false, Some(request)),
        };
        let queued = send(SettingsOp::SetWarnOnWorkingQuit(on));
        if quit_request.is_none() {
            self.quit_warning_error = (!queued).then(|| ErrorKey::SettingsRefused.into());
        }
        if queued {
            self.pending.push_back(Pending {
                slot: Slot::QuitWarning(quit_request),
                failed: false,
                reset_draft: false,
            });
        }
        queued
    }

    /// A current settings view can repay an offline dock move before the host redraws it.
    pub fn receive_and_replay_dock(
        &mut self,
        pair: Pair<'_>,
        generation: u64,
        view: SettingsView,
        update: Update,
    ) -> bool {
        if !self.receive(
            pair.map(|(_, session)| session.generation()),
            generation,
            view,
            update,
        ) {
            return false;
        }
        self.flush_offline_position(|op| send(pair, op));
        true
    }
}
