//! Settings drafts and ordered save answers, independent of the UI and transport.

use std::collections::VecDeque;
use std::fmt;

use kumochi_protocol::message::{
    AssistantName, ConnectionKind, DockPosition, ErrorKey, HelpError, HelpInstructions,
    MaxFrameRate, MicrophoneId, ModelChoice, ModelInfo, ModelSlug, NameError, OnboardingStep,
    SettingsOp, SettingsView, SpokenLanguage, SttUnload, UpdateView, UserError, UserName,
    VoiceView,
};
use kumochi_protocol::voice::VoicePart;

use crate::chat_notice::Source;
use crate::input::shortcut::binding::{Binding, Listener, Write as ShortcutWrite};
use crate::strings::{Strings, Text};

mod dock;
mod local;
mod model;
mod options;
mod saves;
mod voice;
mod voice_section;
pub use local::{Download, LocalPress, LocalRow, LocalSection, LocalStatus, LocalSuggestion};
pub use options::DockPositionPicker;
pub use saves::{AfterSave, AppearanceChange, BeforeSave, Save, SaveOutcome};

/// One flag per appearance choice: which are saving, or which a save of was refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent flag per choice, each saved alone"
)]
pub struct AppearanceFields {
    pub look: bool,
    pub backdrop: bool,
    pub kumo_rate: bool,
    pub dock_width: bool,
    pub kumo_style: bool,
}

impl AppearanceFields {
    /// These flags with `change`'s field set.
    fn with(mut self, change: AppearanceChange) -> Self {
        match change {
            AppearanceChange::Look(_) => self.look = true,
            AppearanceChange::Backdrop(_) => self.backdrop = true,
            AppearanceChange::KumoRate(_) => self.kumo_rate = true,
            AppearanceChange::DockWidth(_) => self.dock_width = true,
            AppearanceChange::KumoStyle(_) => self.kumo_style = true,
        }
        self
    }
}
use voice::VoiceFeedback;
pub use voice::{SPOKEN_LANGUAGE_OPTIONS, STT_UNLOAD_OPTIONS, VoiceAction, VoiceIntent};
pub use voice_section::{
    Microphone, MicrophoneAccess, MicrophoneDevice, VoiceHost, VoiceModel, VoiceModels,
    VoicePlatformAction, VoicePreference, VoiceSection,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Assistant,
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Answer,
    Unsolicited,
    SpokenRepliesDefaulted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarChoice {
    Hidden,
    Shown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarApplication {
    Applied,
    Refused,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug)]
enum Draft {
    Reset,
    Preserve,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Validation(NameError),
    #[error("{0}")]
    Help(HelpError),
    #[error("the brain refused the settings change")]
    Brain(UserError),
    #[error("the brain is offline")]
    Offline,
}

impl Error {
    pub fn field_text(&self, strings: &Strings) -> String {
        match self {
            Self::Validation(NameError::Empty) => strings.get(Text::RenameEmpty),
            Self::Validation(NameError::TooLong) => strings.get(Text::RenameNameTooLong),
            Self::Validation(NameError::NotOneLine) => strings.get(Text::RenameOneLine),
            Self::Help(error) => strings.help_error(*error),
            Self::Brain(error) => strings.error(error),
            Self::Offline => strings.get(Text::SettingsUnavailable),
        }
    }
}

#[derive(Default)]
pub struct FieldState {
    pub saving: bool,
    pub error: Option<Error>,
    /// How many edits of this field were saved. One refused never counts, even where the settings
    /// that come back hold its text.
    pub saves: u32,
    value: String,
    authoritative: String,
}

impl fmt::Debug for FieldState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldState")
            .field("saving", &self.saving)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub(crate) failed: bool,
    pub(crate) field: Field,
}

/// The ordered answer to one shell's request to stop warning on a working-task quit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuitWarningAnswer {
    pub request: u64,
    pub saved: bool,
}

/// What a queued settings operation changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Name(Field),
    /// The frame rate has no draft; the rate is kept so a quick second choice compares to it.
    FrameRate(MaxFrameRate),
    Appearance(AppearanceChange),
    Dock(DockPosition),
    Taskbar(TaskbarChoice),
    Shortcut(ShortcutWrite),
    Microphone,
    SttUnload(SttUnload),
    SpokenLanguage(SpokenLanguage),
    HoldToTalk(bool),
    TalkBack(bool),
    ShowScreen(bool),
    QuitWarning(Option<u64>),
    Voice(VoicePart, VoiceAction),
    /// The default model; the choice itself is `Settings::model_queued`.
    Model,
    /// `FinishOnboarding`: no field and no draft.
    Onboarding,
    /// `CompleteOnboardingStep`: no field, and never counted as the finish.
    OnboardingStep,
    /// The help box, which has a draft of its own rather than a name [`Field`].
    Help,
    /// The model server on this computer, saved or removed.
    LocalServer,
    /// A check of that server or a read of its list, which saves nothing.
    LocalRead,
    /// The update switch, or a pressed check for a newer version.
    Update,
}

impl Slot {
    fn same_setting(self, other: Self) -> bool {
        match (self, other) {
            (Self::Voice(left, _), Self::Voice(right, _)) => left == right,
            (Self::Name(one), Self::Name(other)) => one == other,
            (Self::Appearance(one), Self::Appearance(other)) => one.same_field(other),
            (Self::FrameRate(_), Self::FrameRate(_))
            | (Self::Dock(_), Self::Dock(_))
            | (Self::Taskbar(_), Self::Taskbar(_))
            | (Self::Shortcut(_), Self::Shortcut(_))
            | (Self::Microphone, Self::Microphone)
            | (Self::SttUnload(_), Self::SttUnload(_))
            | (Self::SpokenLanguage(_), Self::SpokenLanguage(_))
            | (Self::HoldToTalk(_), Self::HoldToTalk(_))
            | (Self::TalkBack(_), Self::TalkBack(_))
            | (Self::ShowScreen(_), Self::ShowScreen(_))
            | (Self::QuitWarning(_), Self::QuitWarning(_))
            | (Self::Model, Self::Model)
            | (Self::Onboarding, Self::Onboarding)
            | (Self::OnboardingStep, Self::OnboardingStep)
            | (Self::Help, Self::Help)
            | (Self::LocalServer, Self::LocalServer)
            | (Self::Update, Self::Update) => true,
            _ => false,
        }
    }

    fn field(self) -> Option<Field> {
        match self {
            Self::Name(field) => Some(field),
            Self::FrameRate(_)
            | Self::Appearance(_)
            | Self::Dock(_)
            | Self::Taskbar(_)
            | Self::Shortcut(_)
            | Self::Microphone
            | Self::SttUnload(_)
            | Self::SpokenLanguage(_)
            | Self::HoldToTalk(_)
            | Self::TalkBack(_)
            | Self::ShowScreen(_)
            | Self::QuitWarning(_)
            | Self::Voice(..)
            | Self::Model
            | Self::Onboarding
            | Self::OnboardingStep
            | Self::Help
            | Self::LocalServer
            | Self::LocalRead
            | Self::Update => None,
        }
    }
}

#[derive(Debug)]
struct Pending {
    slot: Slot,
    failed: bool,
    reset_draft: bool,
}

struct TaskbarRefusal {
    generation: Option<u64>,
    saved: TaskbarChoice,
    error: UserError,
}

#[derive(Clone, Copy, Debug)]
enum DockIntent {
    Unsent(DockPosition),
    Replay(DockPosition),
}

impl DockIntent {
    fn position(self) -> DockPosition {
        match self {
            Self::Unsent(position) | Self::Replay(position) => position,
        }
    }
}

#[derive(Default)]
pub struct Settings {
    pub accounts: crate::accounts::Accounts,
    pub claude: crate::claude_accounts::ClaudeAccounts,
    pub github: crate::github_connections::GitHubConnections,
    pub key_paste: crate::key_paste::KeyPaste,
    pub shortcut: Binding,
    pub native_taskbar_notice: Option<Text>,
    view: Option<SettingsView>,
    view_generation: Option<u64>,
    /// Where this copy stands with updates; none unless its brain says it updates itself.
    update: Option<UpdateView>,
    notice: Option<UserError>,
    notice_slot: Option<Slot>,
    /// Why the last save of the microphone, the frame rate cap and each appearance setting was
    /// refused, until one is kept.
    refusals: Vec<(Slot, UserError)>,
    taskbar_refusal: Option<TaskbarRefusal>,
    assistant: FieldState,
    user: FieldState,
    /// The help box's draft, saved like a name but bounded as free text.
    help: FieldState,
    pending: VecDeque<Pending>,
    quit_warning_answer: Option<QuitWarningAnswer>,
    quit_warning_error: Option<UserError>,
    offline_position: Option<DockIntent>,
    voice: Option<(u64, VoiceView)>,
    voice_feedback: [VoiceFeedback; VoicePart::COUNT],
    stt_error: Option<UserError>,
    stt_send_failed: bool,
    hold_to_talk_send_error: Option<Text>,
    talk_back_send_error: Option<Text>,
    spoken_language_send_error: Option<Text>,
    show_screen_send_error: Option<Text>,
    talk_back_default: voice::TalkBackDefault,
    appearance_send_failed: Option<AppearanceChange>,
    /// Each catalog on offer, in picker order.
    models: Vec<(ConnectionKind, Vec<ModelInfo>)>,
    /// Each connection's models that take an image, where the brain has said; unknown elsewhere.
    image_models: Vec<(ConnectionKind, Vec<ModelSlug>)>,
    /// The newest default model sent and not yet answered.
    model_queued: Option<ModelChoice>,
    local: local::Local,
    next_download: u64,
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Settings")
            .field("online", &self.view.is_some())
            .field("assistant", &self.assistant)
            .field("user", &self.user)
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl Settings {
    pub fn receive(
        &mut self,
        current: Option<u64>,
        generation: u64,
        view: SettingsView,
        update: Update,
    ) -> bool {
        if current != Some(generation) {
            return false;
        }
        for field in [Field::Assistant, Field::User] {
            let state = self.field_mut(field);
            if state.error == Some(Error::Offline) {
                state.error = None;
            }
        }
        if self.help.error == Some(Error::Offline) {
            self.help.error = None;
        }
        self.view_generation = Some(generation);
        let _completion = self.set_view(view, update);
        true
    }

    /// Keeps the help box's saved text current, leaving an unsaved draft or a save in flight.
    fn sync_help(&mut self, view: &SettingsView) {
        let sync = !self.help.saving && !self.help_editing();
        view.help_instructions
            .as_ref()
            .map_or("", HelpInstructions::as_str)
            .clone_into(&mut self.help.authoritative);
        if sync {
            self.help.value.clone_from(&self.help.authoritative);
        }
    }

    /// Settles an answered help save; true when `pending` was the help box's. A refused save keeps
    /// the draft so it can be retried, and only a saved one or Esc restores the saved text.
    fn settle_help(&mut self, pending: &Pending) -> bool {
        if pending.slot != Slot::Help {
            return false;
        }
        let state = &mut self.help;
        state.saving = false;
        if !pending.failed {
            state.saves = state.saves.wrapping_add(1);
        }
        if pending.reset_draft && !pending.failed {
            state.value.clone_from(&state.authoritative);
        }
        if !pending.failed && (pending.reset_draft || matches!(state.error, Some(Error::Brain(_))))
        {
            state.error = None;
        }
        true
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one ordered pass over every field a view can change"
    )]
    pub fn set_view(&mut self, view: SettingsView, update: Update) -> Option<Completion> {
        let sync_assistant = !self.assistant.saving && !self.editing(Field::Assistant);
        let sync_user = !self.user.saving && !self.editing(Field::User);
        view.assistant_name
            .as_str()
            .clone_into(&mut self.assistant.authoritative);
        view.user_name
            .as_ref()
            .map_or("", UserName::as_str)
            .clone_into(&mut self.user.authoritative);
        if sync_assistant {
            self.assistant
                .value
                .clone_from(&self.assistant.authoritative);
        }
        if sync_user {
            self.user.value.clone_from(&self.user.authoritative);
        }
        self.sync_help(&view);
        if view.hold_to_talk {
            let feedback = &mut self.voice_feedback[voice::part_index(VoicePart::SpeechInput)];
            if feedback.error.as_ref().map(UserError::key) == Some(ErrorKey::HoldToTalkOff) {
                feedback.error = None;
            }
            if self.notice_slot == Some(Slot::Voice(VoicePart::SpeechInput, VoiceAction::Reload))
                && self.notice.as_ref().map(UserError::key) == Some(ErrorKey::HoldToTalkOff)
            {
                self.clear_primary_notice();
            }
        }
        if !view.talk_back {
            self.talk_back_default = voice::TalkBackDefault::None;
        } else if update == Update::SpokenRepliesDefaulted {
            self.talk_back_default = if self.voice_setup_in_progress() {
                voice::TalkBackDefault::Installing
            } else {
                voice::TalkBackDefault::Deferred
            };
        }
        if let Some(pair) = self.view_generation {
            match (update, self.pending.front()) {
                (
                    Update::Answer,
                    Some(Pending {
                        slot: Slot::Shortcut(write),
                        failed,
                        ..
                    }),
                ) => self.shortcut.saved(
                    pair,
                    *write,
                    if *failed {
                        Err(view.shortcut)
                    } else {
                        Ok(view.shortcut)
                    },
                ),
                _ => self.shortcut.authoritative(pair, view.shortcut),
            }
        }
        let suppress_warning = !view.warn_on_working_quit;
        self.view = Some(view);
        if let Some(refusal) = &self.taskbar_refusal
            && (refusal.generation != self.view_generation
                || self.saved_taskbar_choice() != Some(refusal.saved))
        {
            self.taskbar_refusal = None;
        }
        if update != Update::Answer {
            return None;
        }
        let pending = self.pending.pop_front()?;
        if !pending.failed && pending.slot == Slot::LocalServer {
            self.local.untold = true;
        }
        if !pending.failed && matches!(pending.slot, Slot::Taskbar(_)) {
            self.taskbar_refusal = None;
        }
        if let Slot::QuitWarning(Some(request)) = pending.slot {
            let saved = !pending.failed && suppress_warning;
            self.quit_warning_answer = Some(QuitWarningAnswer { request, saved });
            if saved {
                self.quit_warning_error = None;
            }
        }
        if !pending.failed && matches!(pending.slot, Slot::SttUnload(_)) {
            self.stt_error = None;
        }
        if !pending.failed
            && let Slot::Voice(part, _) = pending.slot
        {
            self.voice_feedback[voice::part_index(part)].error = None;
        }
        if pending.slot == Slot::Model && !self.pending.iter().any(|left| left.slot == Slot::Model)
        {
            self.model_queued = None;
        }
        if !pending.failed {
            self.forget_refusal(pending.slot);
        }
        if !pending.failed
            && self
                .notice_slot
                .is_some_and(|slot| slot.same_setting(pending.slot))
        {
            self.clear_primary_notice();
        }
        if self.settle_help(&pending) {
            return None;
        }
        let field = pending.slot.field()?;
        let state = self.field_mut(field);
        state.saving = false;
        // An inline rename answers here too, with this field's own text still the old name.
        if !pending.failed && state.value.trim() == state.authoritative {
            state.saves = state.saves.wrapping_add(1);
        }
        if pending.reset_draft {
            state.value.clone_from(&state.authoritative);
        }
        if !pending.failed && (pending.reset_draft || matches!(state.error, Some(Error::Brain(_))))
        {
            state.error = None;
        }
        Some(Completion {
            failed: pending.failed,
            field,
        })
    }

    pub fn view(&self) -> Option<&SettingsView> {
        self.view.as_ref()
    }

    /// Where this copy stands with updates, when it updates itself.
    pub fn update(&self) -> Option<&UpdateView> {
        self.update.as_ref()
    }

    pub fn set_update(&mut self, view: UpdateView) {
        self.update = Some(view);
    }

    /// The link generation that supplied the current settings view.
    pub fn view_generation(&self) -> Option<u64> {
        self.view_generation
    }

    pub fn take_quit_warning_answer(&mut self) -> Option<QuitWarningAnswer> {
        self.quit_warning_answer.take()
    }

    pub fn quit_warning_pending(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::QuitWarning(_)))
    }

    pub fn quit_warning_error(&self) -> Option<&UserError> {
        self.quit_warning_error.as_ref()
    }

    pub fn notice(&self) -> Option<&UserError> {
        self.notice
            .as_ref()
            .or_else(|| self.taskbar_refusal.as_ref().map(|refusal| &refusal.error))
    }

    /// The appearance choices whose save was refused, by the link or the brain.
    pub fn appearance_not_saved(&self) -> AppearanceFields {
        let refused = self.refusals.iter().filter_map(|(slot, _)| match slot {
            Slot::Appearance(change) => Some(*change),
            _ => None,
        });
        refused
            .chain(self.appearance_send_failed)
            .fold(AppearanceFields::default(), AppearanceFields::with)
    }

    pub fn microphone_saving(&self) -> bool {
        self.pending.iter().any(|p| p.slot == Slot::Microphone)
    }

    pub fn microphone_error(&self) -> Option<&UserError> {
        self.refusal(|slot| slot == Slot::Microphone)
    }

    pub fn kumo_rate_error(&self) -> Option<&UserError> {
        self.refusal(|slot| matches!(slot, Slot::Appearance(AppearanceChange::KumoRate(_))))
    }

    fn refusal(&self, of: impl Fn(Slot) -> bool) -> Option<&UserError> {
        let found = self.refusals.iter().find(|(slot, _)| of(*slot));
        found.map(|(_, error)| error)
    }

    fn forget_refusal(&mut self, of: Slot) {
        self.refusals.retain(|(slot, _)| !slot.same_setting(of));
    }

    fn send_microphone(
        &mut self,
        id: Option<MicrophoneId>,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if self.microphone_saving() || self.view.as_ref().is_none_or(|v| v.microphone == id) {
            return false;
        }
        if !send(SettingsOp::SetMicrophone(id)) {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::Microphone,
            failed: false,
            reset_draft: false,
        });
        true
    }

    pub fn appearance_saving(&self) -> AppearanceFields {
        self.pending
            .iter()
            .filter_map(|pending| match pending.slot {
                Slot::Appearance(change) => Some(change),
                _ => None,
            })
            .fold(AppearanceFields::default(), AppearanceFields::with)
    }

    pub fn dock_notice(&self) -> Option<Text> {
        if [&self.assistant, &self.user]
            .iter()
            .any(|state| matches!(state.error, Some(Error::Validation(_) | Error::Offline)))
        {
            return Some(Text::SettingsNotSaved);
        }
        self.notice().map(|error| {
            if settings_error(error.key()) {
                Text::DockError
            } else {
                Text::DockBrainError
            }
        })
    }

    pub fn dock_position_notice(&self) -> Option<Text> {
        matches!(self.notice_slot, Some(Slot::Dock(_))).then_some(Text::DockError)
    }

    pub fn clear_notice(&mut self) {
        self.clear_primary_notice();
        self.taskbar_refusal = None;
    }

    fn clear_primary_notice(&mut self) {
        self.notice = None;
        self.notice_slot = None;
    }

    /// A recovered account answers a renewal that couldn't be confirmed: that notice goes.
    /// Returns whether it went.
    pub fn clear_renewal_notice(&mut self) -> bool {
        let renewal =
            self.notice.as_ref().map(UserError::key) == Some(ErrorKey::RenewalUnconfirmed);
        if renewal {
            self.clear_primary_notice();
        }
        renewal
    }

    pub fn field(&self, field: Field) -> &FieldState {
        match field {
            Field::Assistant => &self.assistant,
            Field::User => &self.user,
        }
    }

    /// Saving and error lines under either name, using the same text in Settings and onboarding.
    pub fn field_status(
        &self,
        field: Field,
        strings: &Strings,
    ) -> (Option<String>, Option<String>) {
        let state = self.field(field);
        let error = state.error.as_ref().map(|error| {
            if *error == Error::Offline && self.view().is_none() {
                strings.get(Text::SettingsOffline)
            } else {
                error.field_text(strings)
            }
        });
        (
            state.saving.then(|| strings.get(Text::SettingsSaving)),
            error,
        )
    }

    fn field_mut(&mut self, field: Field) -> &mut FieldState {
        match field {
            Field::Assistant => &mut self.assistant,
            Field::User => &mut self.user,
        }
    }

    pub fn value(&self, field: Field) -> &str {
        &self.field(field).value
    }

    pub fn editing(&self, field: Field) -> bool {
        let state = self.field(field);
        state.value != state.authoritative
    }

    pub fn change(&mut self, field: Field, value: &str) {
        let state = self.field_mut(field);
        if state.value == value {
            return;
        }
        value.clone_into(&mut state.value);
        state.error = None;
        for pending in &mut self.pending {
            if pending.slot == Slot::Name(field) {
                pending.reset_draft = false;
            }
        }
    }

    pub fn cancel(&mut self, field: Field) {
        if self.field(field).saving {
            return;
        }
        let value = self.field(field).authoritative.clone();
        self.change(field, &value);
    }

    pub fn save(&mut self, field: Field, send: impl FnOnce(SettingsOp) -> bool) -> bool {
        if self.field(field).saving {
            return false;
        }
        let value = self.value(field);
        let op = match field {
            Field::Assistant => AssistantName::new(value).map(SettingsOp::SetAssistantName),
            Field::User if value.trim().is_empty() => Ok(SettingsOp::SetUserName(None)),
            Field::User => UserName::new(value).map(|name| SettingsOp::SetUserName(Some(name))),
        };
        match op {
            Ok(_) if value.trim() == self.field(field).authoritative => {
                let state = self.field_mut(field);
                state.value.clone_from(&state.authoritative);
                false
            }
            Ok(op) => {
                let queued = self.send(field, op, Draft::Reset, send);
                if !queued {
                    self.field_mut(field).error = Some(Error::Offline);
                }
                queued
            }
            Err(error) => {
                self.field_mut(field).error = Some(Error::Validation(error));
                false
            }
        }
    }

    /// Inline Kumo renames share the settings FIFO without replacing an unrelated draft.
    pub fn send_assistant(
        &mut self,
        name: AssistantName,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if name.as_str() == self.assistant.authoritative {
            return false;
        }
        self.send(
            Field::Assistant,
            SettingsOp::SetAssistantName(name),
            if self.editing(Field::Assistant) {
                Draft::Preserve
            } else {
                Draft::Reset
            },
            send,
        )
    }

    /// The help box's draft.
    pub fn help_value(&self) -> &str {
        &self.help.value
    }

    /// Whether the help box holds text the saved instructions don't.
    pub fn help_editing(&self) -> bool {
        self.help.value != self.help.authoritative
    }

    /// How many help edits were saved, as [`FieldState::saves`].
    pub fn help_saves(&self) -> u32 {
        self.help.saves
    }

    /// Whether a help save is out and unanswered.
    pub fn help_saving(&self) -> bool {
        self.help.saving
    }

    pub fn help_error(&self) -> Option<&Error> {
        self.help.error.as_ref()
    }

    /// Saving and error lines under the help box, as [`Self::field_status`] for a name.
    pub fn help_status(&self, strings: &Strings) -> (Option<String>, Option<String>) {
        let error = self.help_error().map(|error| error.field_text(strings));
        (
            self.help.saving.then(|| strings.get(Text::SettingsSaving)),
            error,
        )
    }

    /// Updates the help box's draft, clearing its error and keeping a queued save's draft.
    pub fn change_help(&mut self, value: &str) {
        if self.help.value == value {
            return;
        }
        value.clone_into(&mut self.help.value);
        self.help.error = None;
        for pending in &mut self.pending {
            if pending.slot == Slot::Help {
                pending.reset_draft = false;
            }
        }
    }

    /// Drops the help box's draft back to the saved instructions, unless a save is out.
    pub fn cancel_help(&mut self) {
        if self.help.saving {
            return;
        }
        let value = self.help.authoritative.clone();
        self.change_help(&value);
    }

    /// Saves the help box's draft through [`HelpInstructions`]' one rule, or clears the
    /// instructions when the draft is blank.
    ///
    /// # Errors
    /// False when it's already saved, a save is out, the text breaks its rule (its error is
    /// set), or the brain is offline.
    pub fn save_help(&mut self, send: impl FnOnce(SettingsOp) -> bool) -> bool {
        if self.help.saving {
            return false;
        }
        // The raw draft goes through the rule, so a control character trimming would hide is
        // refused, never read as an empty box.
        let op = match HelpInstructions::new(&self.help.value) {
            Ok(help) if help.as_str() == self.help.authoritative => {
                self.help.value.clone_from(&self.help.authoritative);
                return false;
            }
            Ok(help) => SettingsOp::SetHelpInstructions(Some(help)),
            Err(HelpError::Empty) if self.help.authoritative.is_empty() => {
                self.help.value.clear();
                return false;
            }
            Err(HelpError::Empty) => SettingsOp::SetHelpInstructions(None),
            Err(error) => {
                self.help.error = Some(Error::Help(error));
                return false;
            }
        };
        if self.view.is_none() || !send(op) {
            self.help.error = Some(Error::Offline);
            return false;
        }
        self.help.saving = true;
        self.pending.push_back(Pending {
            slot: Slot::Help,
            failed: false,
            reset_draft: true,
        });
        true
    }

    /// The newest frame rate cap the user chose: the last one queued, else the saved one.
    pub fn max_frame_rate_choice(&self) -> Option<MaxFrameRate> {
        let queued = self
            .pending
            .iter()
            .rev()
            .find_map(|pending| match pending.slot {
                Slot::FrameRate(rate) => Some(rate),
                Slot::Name(_)
                | Slot::Appearance(_)
                | Slot::Dock(_)
                | Slot::Taskbar(_)
                | Slot::Shortcut(_)
                | Slot::Microphone
                | Slot::SttUnload(_)
                | Slot::SpokenLanguage(_)
                | Slot::HoldToTalk(_)
                | Slot::TalkBack(_)
                | Slot::ShowScreen(_)
                | Slot::QuitWarning(_)
                | Slot::Voice(..)
                | Slot::Model
                | Slot::Onboarding
                | Slot::OnboardingStep
                | Slot::Help
                | Slot::LocalServer
                | Slot::LocalRead
                | Slot::Update => None,
            });
        queued.or(self.view.as_ref().map(|view| view.max_frame_rate))
    }

    pub fn frame_rate_saving(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::FrameRate(_)))
    }

    pub fn frame_rate_error(&self) -> Option<&UserError> {
        self.refusal(|slot| matches!(slot, Slot::FrameRate(_)))
    }

    /// Sends a new frame rate cap unless it's the newest one, queued or saved. It shows once the
    /// brain answers.
    pub fn send_max_frame_rate(
        &mut self,
        rate: MaxFrameRate,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if self
            .max_frame_rate_choice()
            .is_none_or(|newest| newest == rate)
        {
            return false;
        }
        let slot = Slot::FrameRate(rate);
        if !send(SettingsOp::SetMaxFrameRate(rate)) {
            self.forget_refusal(slot);
            self.refusals.push((slot, ErrorKey::SettingsRefused.into()));
            return false;
        }
        self.pending.push_back(Pending {
            slot,
            failed: false,
            reset_draft: false,
        });
        true
    }

    fn send_appearance(
        &mut self,
        change: AppearanceChange,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        let Some(saved) = self.view().map(|view| view.appearance) else {
            return false;
        };
        let (saved, op) = match change {
            AppearanceChange::Look(look) => (
                AppearanceChange::Look(saved.look),
                SettingsOp::SetLook(look),
            ),
            AppearanceChange::Backdrop(backdrop) => (
                AppearanceChange::Backdrop(saved.backdrop),
                SettingsOp::SetBackdrop(backdrop),
            ),
            AppearanceChange::KumoRate(rate) => (
                AppearanceChange::KumoRate(saved.kumo_rate),
                SettingsOp::SetKumoRate(rate),
            ),
            AppearanceChange::DockWidth(width) => (
                AppearanceChange::DockWidth(saved.dock_width),
                SettingsOp::SetDockWidth(width),
            ),
            AppearanceChange::KumoStyle(style) => (
                AppearanceChange::KumoStyle(saved.kumo_style),
                SettingsOp::SetKumoStyle(style),
            ),
        };
        let latest = self
            .pending
            .iter()
            .rev()
            .find_map(|pending| match pending.slot {
                Slot::Appearance(queued) if !pending.failed && queued.same_field(change) => {
                    Some(queued)
                }
                _ => None,
            });
        if latest.unwrap_or(saved) == change {
            return false;
        }
        self.appearance_send_failed = (!send(op)).then_some(change);
        if self.appearance_send_failed.is_some() {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::Appearance(change),
            failed: false,
            reset_draft: false,
        });
        true
    }

    pub fn saved_taskbar_choice(&self) -> Option<TaskbarChoice> {
        self.view.as_ref().map(|view| {
            if view.show_in_taskbar {
                TaskbarChoice::Shown
            } else {
                TaskbarChoice::Hidden
            }
        })
    }

    pub fn taskbar_choice(&self) -> Option<TaskbarChoice> {
        let saved = self.saved_taskbar_choice()?;
        self.pending
            .iter()
            .rev()
            .find_map(|pending| match (pending.slot, pending.failed) {
                (Slot::Taskbar(choice), false) => Some(choice),
                _ => None,
            })
            .or(Some(saved))
    }

    pub fn taskbar_saving(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending.slot, Slot::Taskbar(_)))
    }

    pub fn taskbar_save_notice(&self) -> Option<&UserError> {
        let refusal = self.taskbar_refusal.as_ref()?;
        (refusal.generation == Some(self.view_generation?)
            && self.taskbar_choice() == Some(refusal.saved))
        .then_some(&refusal.error)
    }

    pub fn apply_taskbar(&mut self, apply: impl FnOnce(TaskbarChoice) -> bool) {
        if let Some(choice) = self.taskbar_choice() {
            let result = if apply(choice) {
                TaskbarApplication::Applied
            } else {
                TaskbarApplication::Refused
            };
            self.taskbar_applied(choice, result);
        }
    }

    /// Records the native outcome after the host has matched it to its current attempt.
    pub fn taskbar_applied(&mut self, choice: TaskbarChoice, result: TaskbarApplication) {
        self.native_taskbar_notice = match (choice, result) {
            (_, TaskbarApplication::Applied) => None,
            (_, TaskbarApplication::Unconfirmed) => Some(Text::TaskbarUnconfirmed),
            (TaskbarChoice::Shown, TaskbarApplication::Refused) => Some(Text::TaskbarAddFailed),
            (TaskbarChoice::Hidden, TaskbarApplication::Refused) => Some(Text::TaskbarRemoveFailed),
        };
    }

    pub fn send_taskbar(
        &mut self,
        choice: TaskbarChoice,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> Result<bool, Text> {
        let Some(newest) = self.taskbar_choice() else {
            return Err(Text::SettingsUnavailable);
        };
        if newest == choice {
            return Ok(false);
        }
        if !send(SettingsOp::SetTaskbar(choice == TaskbarChoice::Shown)) {
            return Err(Text::SettingsUnavailable);
        }
        self.pending.push_back(Pending {
            slot: Slot::Taskbar(choice),
            failed: false,
            reset_draft: false,
        });
        Ok(true)
    }

    /// Resolves a native handover check and sends only its checked write on the same pair.
    pub fn check_shortcut(
        &mut self,
        serial: u64,
        listener: Listener,
        send: impl FnOnce(u64, SettingsOp) -> bool,
    ) {
        let Some(write) = self.shortcut.checked(serial, listener) else {
            return;
        };
        if self.view_generation == Some(write.pair())
            && send(write.pair(), SettingsOp::SetShortcut(write.value()))
        {
            self.pending.push_back(Pending {
                slot: Slot::Shortcut(write),
                failed: false,
                reset_draft: false,
            });
        } else {
            self.shortcut.not_sent(write);
        }
    }

    /// Queues `FinishOnboarding` in the ordered answer queue, so the brain's one answer to it
    /// completes it and no other change. False when offline, when one is already queued, or when
    /// the send fails.
    pub fn finish_onboarding(&mut self, send: impl FnOnce(SettingsOp) -> bool) -> bool {
        if self.view.is_none() || self.finishing() || !send(SettingsOp::FinishOnboarding) {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::Onboarding,
            failed: false,
            reset_draft: false,
        });
        true
    }

    /// Queues `CompleteOnboardingStep` in the ordered answer queue, apart from the finish. False
    /// when offline or the send fails.
    pub fn complete_onboarding_step(
        &mut self,
        step: OnboardingStep,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if self.view.is_none() || !send(SettingsOp::CompleteOnboardingStep(step)) {
            return false;
        }
        self.pending.push_back(Pending {
            slot: Slot::OnboardingStep,
            failed: false,
            reset_draft: false,
        });
        true
    }

    /// Whether a `FinishOnboarding` is queued and unanswered.
    pub fn finishing(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| pending.slot == Slot::Onboarding)
    }

    /// The brain's refusal of the last `FinishOnboarding`, until another change clears it.
    pub fn finish_refusal(&self) -> Option<&UserError> {
        self.notice
            .as_ref()
            .filter(|_| self.notice_slot == Some(Slot::Onboarding))
    }

    pub fn rename_refusal(&self) -> Text {
        if self.assistant.saving {
            Text::RenameBusy
        } else if self.view.is_none() {
            Text::TurnOffline
        } else {
            Text::SettingsUnavailable
        }
    }

    fn send(
        &mut self,
        field: Field,
        op: SettingsOp,
        draft: Draft,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if self.field(field).saving {
            return false;
        }
        if self.view.is_none() || !send(op) {
            return false;
        }
        self.field_mut(field).saving = true;
        self.pending.push_back(Pending {
            slot: Slot::Name(field),
            failed: false,
            reset_draft: matches!(draft, Draft::Reset),
        });
        true
    }

    /// Apply a link error and return its notice source and any dock rollback.
    pub fn link_error(
        &mut self,
        error: &UserError,
        source: Source,
    ) -> (Source, Option<DockPosition>) {
        self.accounts.error(error);
        let (field, restore) = if source == Source::Account {
            self.error_and_restore_dock(error.clone())
        } else {
            (self.error(error.clone()), None)
        };
        let source = match error.key() {
            ErrorKey::SettingsRefused | ErrorKey::ConfigUnreadable | ErrorKey::HoldToTalkOff => {
                Source::Settings(field)
            }
            _ => source,
        };
        (source, restore)
    }

    pub fn error(&mut self, error: UserError) -> Option<Field> {
        if error.key() == ErrorKey::RenewalUnconfirmed
            && (self.notice_slot.is_some() || self.taskbar_refusal.is_some())
        {
            return None;
        }
        if self.pending.front().map(|pending| pending.slot) == Some(Slot::LocalRead)
            && (settings_error(error.key()) || error.key() == ErrorKey::LocalOff)
        {
            self.local_unread(error);
            return None;
        }
        let failed = self
            .pending
            .front_mut()
            .filter(|pending| {
                settings_error(error.key())
                    || pending.slot == Slot::LocalServer && error.key() == ErrorKey::LocalOff
            })
            .map(|pending| {
                pending.failed = true;
                pending.slot
            });
        // A step that isn't remembered only shows again next launch, so it raises no notice.
        if failed == Some(Slot::OnboardingStep) {
            return None;
        }
        if matches!(failed, Some(Slot::Taskbar(_))) {
            self.taskbar_refusal = Some(TaskbarRefusal {
                generation: self.view_generation,
                saved: self.saved_taskbar_choice()?,
                error,
            });
            if self.notice_slot.is_none() {
                self.clear_primary_notice();
            }
            return None;
        }
        self.notice = Some(error.clone());
        self.notice_slot = failed;
        let slot = failed?;
        if matches!(
            slot,
            Slot::Microphone | Slot::FrameRate(_) | Slot::Appearance(_)
        ) {
            self.forget_refusal(slot);
            self.refusals.push((slot, error.clone()));
        }
        if slot == Slot::QuitWarning(None) {
            self.quit_warning_error = Some(error.clone());
        }
        if matches!(slot, Slot::SttUnload(_)) {
            self.stt_error = Some(error.clone());
        }
        if let Slot::Voice(part, _) = slot {
            self.voice_feedback[voice::part_index(part)].error = Some(error.clone());
        }
        if slot == Slot::Help {
            self.help.error = Some(Error::Brain(error));
            return None;
        }
        let field = slot.field()?;
        self.field_mut(field).error = Some(Error::Brain(error));
        Some(field)
    }

    pub fn disconnected(&mut self) {
        if self.offline_position.is_none() {
            self.offline_position = self.pending.iter().rev().find_map(|pending| {
                match (pending.slot, pending.failed) {
                    (Slot::Dock(position), false) => Some(DockIntent::Replay(position)),
                    _ => None,
                }
            });
        }
        self.view = None;
        self.view_generation = None;
        self.update = None;
        self.taskbar_refusal = None;
        self.shortcut.disconnected();
        self.voice = None;
        self.voice_feedback = Default::default();
        self.stt_send_failed = false;
        self.hold_to_talk_send_error = None;
        self.talk_back_send_error = None;
        self.spoken_language_send_error = None;
        self.show_screen_send_error = None;
        self.talk_back_default = voice::TalkBackDefault::None;
        self.appearance_send_failed = None;
        self.refusals.clear();
        self.pending.clear();
        if self
            .notice_slot
            .is_some_and(|slot| matches!(slot, Slot::ShowScreen(_)))
        {
            self.clear_notice();
        }
        self.quit_warning_answer = None;
        self.quit_warning_error = None;
        self.models.clear();
        self.image_models.clear();
        self.model_queued = None;
        self.local_disconnected();
        self.assistant.saving = false;
        self.user.saving = false;
        self.help.saving = false;
    }
}

fn settings_error(key: ErrorKey) -> bool {
    matches!(
        key,
        ErrorKey::SettingsRefused
            | ErrorKey::ConfigUnreadable
            | ErrorKey::VoiceUnavailable
            | ErrorKey::HoldToTalkOff
    )
}

#[cfg(test)]
mod position_tests;

#[cfg(test)]
mod taskbar_tests;

#[cfg(test)]
mod session_tests;

#[cfg(test)]
mod followup_tests;

#[cfg(test)]
mod onboarding_tests;

#[cfg(test)]
mod model_tests;

#[cfg(test)]
mod tests;
