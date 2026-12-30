//! The user's settings in `config.toml`, under `%APPDATA%\\<product>`.
//!
//! A change is staged as a [`Pending`] write and becomes the settings only once the file is
//! replaced, so a failed write leaves memory and disk as they were. A write whose outcome can't
//! be proved is shown with the screen off and stops every later write until a restart. Keys this build doesn't know
//! survive every write, so a later slice's settings outlive a downgrade. Nothing here logs a
//! value or the parser's diagnostics: both can hold names.

use std::io;
use std::path::{Path, PathBuf};

use crate::platform::{SessionLock, SettingsRead, SettingsWrite};
use crate::store::choice::StoredChoice;
use kumochi_protocol::constants::{CONFIG_FILE, DEFAULT_ASSISTANT_NAME};
use kumochi_protocol::message::{
    AccountView, AppearanceSettings, AssistantName, ConnectionKind, DEFAULT_WARN_ON_WORKING_QUIT,
    DockPosition, ErrorKey, HelpInstructions, MaxFrameRate, MicrophoneId, ModelChoice,
    OnboardingStep, RepoName, RunId, SettingsOp, SettingsView, ShellTuning, ShortcutChord,
    ShortcutView, SpokenLanguage, SttUnload, ThreadId, UserName,
};
use kumochi_protocol::update::Version;
use kumochi_protocol::voice::VoicePart;
use toml::{Table, Value};

use crate::connections::github::device::DefaultRepo;
use tuning::{
    ContextTuning, DrawingTuning, GitHubTuning, ModelTuning, OAuthTuning, RunTuning, TokenTuning,
    UpdateTuning,
};

pub(crate) mod local_server;
pub(crate) mod tuning;

const ASSISTANT_NAME: &str = "assistant_name";
const USER_NAME: &str = "user_name";
const ONBOARDED: &str = "onboarded";
const ONBOARDING_FROM: &str = "onboarding_from";
const MAX_FRAME_RATE: &str = "max_frame_rate";
const DEFAULT_MODEL: &str = "default_model";
const CLAUDE_CODE: &str = "claude_code";
const GITHUB: &str = "github";
const DEFAULT_ACCOUNT: &str = "default_account";
const DEFAULT_REPO: &str = "default_repo";
const DOCK_POSITION: &str = "dock_position";
const SHOW_IN_TASKBAR: &str = "show_in_taskbar";
const WARN_ON_WORKING_QUIT: &str = "warn_on_working_quit";
const AUTO_UPDATE: &str = "auto_update";
const UPDATE: &str = "update";
const SERIAL: &str = "serial";
const CHECKED: &str = "checked";
const NEWER: &str = "newer";
const TRIED: &str = "tried";
const TRIES: &str = "tries";
const HELP_INSTRUCTIONS: &str = "help_instructions";
const SHORTCUT: &str = "shortcut";
const APPEARANCE: &str = "appearance";
const LOOK: &str = "look";
const BACKDROP: &str = "backdrop";
const KUMO_RATE: &str = "kumo_rate";
const DOCK_WIDTH: &str = "dock_width";
const KUMO_STYLE: &str = "kumo_style";
const VOICE: &str = "voice";
const MICROPHONE: &str = "microphone";
const TALK_BACK: &str = "talk_back";
const STT_UNLOAD: &str = "stt_unload";
const HOLD_TO_TALK: &str = "hold_to_talk";
const SCREEN_HOLDS: &str = "screen_holds";
const SHOW_SCREEN: &str = "show_screen";
const INSTALLED: &str = "installed";
const REMOVING: &str = "removing";
const SPOKEN_LANGUAGE: &str = "spoken_language";

/// Why a settings change was refused.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ConfigError {
    /// The platform did not supply a settings folder candidate.
    #[error("the settings folder is unavailable")]
    NoHome,
    /// The file exists but can't be read or parsed; it's never overwritten.
    #[error("config.toml can't be read or parsed")]
    Unreadable,
    /// Writing the file failed; nothing changed.
    #[error("config.toml couldn't be written")]
    Write(#[source] io::Error),
    /// A write may have replaced the file without its durability, or that it's the one named,
    /// being proved, so nothing more is written until a restart reads the file again.
    #[error("config.toml may or may not have been written")]
    Unconfirmed,
    /// A repository default must belong to a positive GitHub account ID.
    #[error("github default account must be positive")]
    InvalidGitHubAccount,
    /// A voice install, remove or cancel, which this build refuses until its installer lands.
    #[error("voice can't be installed or removed yet")]
    VoiceUnavailable,
}

impl ConfigError {
    /// What the user is told.
    pub(crate) fn key(&self) -> ErrorKey {
        match self {
            Self::Unreadable => ErrorKey::ConfigUnreadable,
            Self::NoHome | Self::Write(_) | Self::Unconfirmed | Self::InvalidGitHubAccount => {
                ErrorKey::SettingsRefused
            }
            Self::VoiceUnavailable => ErrorKey::VoiceUnavailable,
        }
    }
}

/// The settings and the file they came from.
pub(crate) struct Config {
    path: Option<PathBuf>,
    /// `Err` when the file can't be written over: no home, or unreadable.
    table: Result<Table, Refusal>,
    view: SettingsView,
    /// `[tuning]`, read once: a change applies at the next start.
    github_tuning: GitHubTuning,
    model_tuning: ModelTuning,
    run_tuning: RunTuning,
    oauth_tuning: OAuthTuning,
    token_tuning: TokenTuning,
    drawing_tuning: DrawingTuning,
    context_tuning: ContextTuning,
    shell_tuning: ShellTuning,
    /// What an absent `onboarded` key reads as, fixed at start: true when the profile was
    /// already in use, or the file can't be written, so neither ever asks for onboarding.
    in_use: bool,
    /// A write's outcome wasn't proved, so nothing more is written until a restart.
    unconfirmed: bool,
}

#[derive(Clone, Copy, Debug)]
enum Refusal {
    NoHome,
    Unreadable,
}

/// The default a turn is sent under. Its thread may have no model of its own, so this decides who
/// reads its words, however long its write waits and whatever the default is by then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultIntent {
    /// It names another connection's model or none, or there's no settings folder.
    Other(Option<ModelChoice>),
    /// It's this choice of a model on this computer.
    Local(ModelChoice),
    /// It may name the local server but can't be used: the file couldn't be read, or the rest of
    /// a local default is malformed.
    Unknown,
}

impl DefaultIntent {
    /// The model it names, if it's one that can be used.
    pub(crate) fn choice(&self) -> Option<&ModelChoice> {
        match self {
            Self::Other(choice) => choice.as_ref(),
            Self::Local(choice) => Some(choice),
            Self::Unknown => None,
        }
    }
}

impl From<ModelChoice> for DefaultIntent {
    fn from(choice: ModelChoice) -> Self {
        if choice.connection == ConnectionKind::LocalChat {
            Self::Local(choice)
        } else {
            Self::Other(Some(choice))
        }
    }
}

/// A change staged for writing. [`Pending::write_for`] blocks, so it runs off the core loop.
pub(crate) struct Pending {
    path: PathBuf,
    table: Table,
    view: SettingsView,
}

/// What update answers left in `[update]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateState {
    /// The highest serial of an answer this profile accepted.
    pub(crate) serial: u64,
    /// When an answer was last read, in Unix seconds.
    pub(crate) checked: Option<u64>,
    /// The version the last answer offered this computer, if it offered one. Kept so a copy
    /// that restarts doesn't call itself up to date.
    pub(crate) newer: Option<Version>,
    /// The SHA-256 of the file an install was last started for, and how many times it was.
    pub(crate) tried: Option<(String, u8)>,
}

/// Only the table's shape: its values and the path can hold names.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("loaded", &self.table.is_ok())
            .field("keys", &self.table.as_ref().map_or(0, Table::len))
            .finish_non_exhaustive()
    }
}

/// Only the table's size: its values and the path can hold names.
impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("keys", &self.table.len())
            .finish_non_exhaustive()
    }
}

impl Config {
    /// The settings in `config.toml` under `dir`, or the defaults, with the store's main thread,
    /// which every view names. Only a missing file is writable as new; any other read or parse
    /// failure refuses every change until the user repairs or removes the file and restarts.
    pub(crate) fn load(dir: Option<PathBuf>, main_thread: ThreadId) -> Self {
        let Some(dir) = dir else {
            tracing::warn!("no settings folder; settings won't be saved");
            return Self::refusing(None, Refusal::NoHome, main_thread);
        };
        let path = dir.join(CONFIG_FILE);
        let table = match crate::platform::read_settings(&dir) {
            Ok(Some(text)) => {
                let Ok(table) = text.parse::<Table>() else {
                    tracing::warn!("config.toml doesn't parse; using defaults, not saving");
                    return Self::refusing(Some(path), Refusal::Unreadable, main_thread);
                };
                table
            }
            Ok(None) => Table::new(),
            Err(SettingsRead::Untrusted) => {
                tracing::warn!("the settings folder isn't trusted; using defaults, not saving");
                return Self::refusing(Some(path), Refusal::Unreadable, main_thread);
            }
            Err(SettingsRead::Read(kind)) => {
                tracing::warn!(kind = ?kind, "config.toml can't be read; not saving");
                return Self::refusing(Some(path), Refusal::Unreadable, main_thread);
            }
        };
        Self::read(Some(path), table, main_thread)
    }

    /// The settings in `text`, which the caller read through its own checked handle, or `None`
    /// when it doesn't parse. They're never saved.
    pub(crate) fn parse(text: &str, main_thread: ThreadId) -> Option<Self> {
        Some(Self::read(None, text.parse().ok()?, main_thread))
    }

    fn read(path: Option<PathBuf>, table: Table, main_thread: ThreadId) -> Self {
        let view = view_of(&table, main_thread, false);
        Self {
            path,
            github_tuning: GitHubTuning::from_table(&table),
            model_tuning: ModelTuning::from_table(&table),
            run_tuning: RunTuning::from_table(&table),
            oauth_tuning: OAuthTuning::from_table(&table),
            token_tuning: TokenTuning::from_table(&table),
            drawing_tuning: DrawingTuning::from_table(&table),
            context_tuning: ContextTuning::from_table(&table),
            shell_tuning: tuning::shell_tuning(&table),
            table: Ok(table),
            view,
            in_use: false,
            unconfirmed: false,
        }
    }

    fn refusing(path: Option<PathBuf>, refusal: Refusal, main_thread: ThreadId) -> Self {
        let mut view = view_of(&Table::new(), main_thread, true);
        // A file that can't be read may have turned screen holds off, or the screen's picture.
        view.screen_holds = false;
        view.show_screen = false;
        view.shortcut = ShortcutView::Unverified;
        Self {
            path,
            table: Err(refusal),
            view,
            github_tuning: GitHubTuning::default(),
            model_tuning: ModelTuning::default(),
            run_tuning: RunTuning::default(),
            oauth_tuning: OAuthTuning::default(),
            token_tuning: TokenTuning::default(),
            drawing_tuning: DrawingTuning::default(),
            context_tuning: ContextTuning::default(),
            shell_tuning: ShellTuning::default(),
            in_use: true,
            unconfirmed: false,
        }
    }

    /// Uses the legacy in-use test for unmarked profiles, and records a known fresh profile's
    /// unfinished onboarding before ordinary use can give it history. Called once at start.
    pub(crate) fn count_in_use(
        &mut self,
        account: &AccountView,
        high_water: RunId,
        profile: &SessionLock,
    ) {
        self.count_in_use_with(account, high_water, |pending| pending.write_for(profile));
    }

    fn count_in_use_with(
        &mut self,
        account: &AccountView,
        high_water: RunId,
        write: impl FnOnce(&Pending) -> Result<(), ConfigError>,
    ) {
        let Ok(table) = &self.table else {
            return;
        };
        self.in_use = matches!(account, AccountView::SignedIn { .. }) || high_water.0 > 0;
        self.view.onboarded = onboarded(table).unwrap_or(self.in_use);
        if !self.in_use
            && !table.contains_key(ONBOARDED)
            && matches!(account, AccountView::SignedOut { .. })
        {
            self.remember_onboarding_owed(write);
        }
    }

    fn remember_onboarding_owed(
        &mut self,
        write: impl FnOnce(&Pending) -> Result<(), ConfigError>,
    ) {
        let Ok((path, mut table)) = self.editable() else {
            tracing::warn!("unable to record that onboarding is owed");
            return;
        };
        table.insert(ONBOARDED.to_owned(), Value::Boolean(false));
        let view = view_of(&table, self.view.main_thread, self.in_use);
        let pending = Pending { path, table, view };
        match write(&pending) {
            Ok(()) => self.commit(pending),
            Err(ConfigError::Unconfirmed) => {
                self.unconfirmed(pending);
                tracing::warn!(
                    "onboarding write unconfirmed; refusing settings changes until restart"
                );
            }
            Err(_) => {
                self.table = Ok(pending.table);
                tracing::warn!("onboarding is owed, but could not be recorded");
            }
        }
    }

    /// The settings now.
    pub(crate) fn view(&self) -> &SettingsView {
        &self.view
    }

    /// Whether installing `part` turns talk-back on now, which only a user who never chose gets.
    pub(crate) fn turns_on_talk_back(&self, part: VoicePart) -> bool {
        part.turns_on_talk_back() && self.implicit_talk_back()
    }

    fn implicit_talk_back(&self) -> bool {
        self.table.as_ref().is_ok_and(|table| {
            table
                .get(VOICE)
                .and_then(Value::as_table)
                .is_none_or(|voice| !voice.contains_key(TALK_BACK))
        })
    }

    /// Whether the user's Off for show-screen is known to be on disk: a stored `false` under its own
    /// key, or under `screen_holds` when it has none. A file that can't be read, a value that isn't
    /// a boolean and a write whose outcome isn't known all read as off without being one.
    pub(crate) fn show_screen_saved_off(&self) -> bool {
        let Ok(table) = &self.table else {
            return false;
        };
        let voice = table.get(VOICE).and_then(Value::as_table);
        let stored = voice.and_then(|voice| voice.get(SHOW_SCREEN).or(voice.get(SCREEN_HOLDS)));
        !self.unconfirmed && stored.and_then(Value::as_bool) == Some(false)
    }

    pub(crate) fn queued_hold_preferences_known(&self) -> bool {
        let Ok(table) = &self.table else {
            return false;
        };
        match table.get(VOICE) {
            None => true,
            Some(Value::Table(voice)) => {
                let known = |key| voice.get(key).is_none_or(Value::is_bool);
                known(TALK_BACK)
                    && known(SHOW_SCREEN)
                    && (voice.contains_key(SHOW_SCREEN) || known(SCREEN_HOLDS))
            }
            Some(_) => false,
        }
    }

    pub(crate) fn github_tuning(&self) -> GitHubTuning {
        self.github_tuning
    }

    pub(crate) fn model_tuning(&self) -> ModelTuning {
        self.model_tuning
    }

    pub(crate) fn run_tuning(&self) -> RunTuning {
        self.run_tuning
    }

    pub(crate) fn oauth_tuning(&self) -> OAuthTuning {
        self.oauth_tuning
    }

    pub(crate) fn token_tuning(&self) -> TokenTuning {
        self.token_tuning
    }

    pub(crate) fn drawing_tuning(&self) -> DrawingTuning {
        self.drawing_tuning
    }

    pub(crate) fn context_tuning(&self) -> ContextTuning {
        self.context_tuning
    }

    pub(crate) fn shell_tuning(&self) -> ShellTuning {
        self.shell_tuning
    }

    pub(crate) fn default_choice(&self) -> StoredChoice {
        self.table
            .as_ref()
            .map_or(StoredChoice::Invalid, default_choice_of)
    }

    /// What `choice`, the default a run takes now, names. A file that couldn't be read may name the
    /// local server, so it's [`DefaultIntent::Unknown`], never a guess.
    pub(crate) fn local_intent(&self, choice: StoredChoice) -> DefaultIntent {
        if let StoredChoice::Valid {
            connection: connection @ ConnectionKind::LocalChat,
            model,
            effort: Some(effort),
        } = choice
        {
            return DefaultIntent::Local(ModelChoice {
                model,
                effort,
                connection,
            });
        }
        match &self.table {
            Err(Refusal::Unreadable) => DefaultIntent::Unknown,
            Ok(table)
                if table
                    .get(DEFAULT_MODEL)
                    .and_then(|value| value.get("connection"))
                    .and_then(Value::as_str)
                    == Some("LocalChat") =>
            {
                DefaultIntent::Unknown
            }
            Err(Refusal::NoHome) | Ok(_) => DefaultIntent::Other(choice.default_model()),
        }
    }

    /// `[claude_code] enabled`: on unless it's `false`. Anything else there, or a file that
    /// couldn't be read, turns it off, because it may have said so.
    pub(crate) fn claude_code_enabled(&self) -> bool {
        let Ok(table) = &self.table else {
            return false;
        };
        match table.get(CLAUDE_CODE) {
            None => true,
            Some(Value::Table(section)) => match section.get("enabled") {
                None => true,
                Some(Value::Boolean(enabled)) => *enabled,
                Some(_) => false,
            },
            Some(_) => false,
        }
    }

    /// `auto_update`: whether to check once a day for a newer version and download it. On unless
    /// it's `false`; anything else there, or a file that couldn't be read, turns it off, because
    /// it may have said so.
    pub(crate) fn auto_update(&self) -> bool {
        self.table
            .as_ref()
            .is_ok_and(|table| matches!(table.get(AUTO_UPDATE), None | Some(Value::Boolean(true))))
    }

    /// `[update]`, which only the brain writes. Nothing else of an answer is kept.
    pub(crate) fn update_state(&self) -> UpdateState {
        let update = self.table.as_ref().ok().and_then(|table| table.get(UPDATE));
        let number = |key| {
            let value = update?.get(key)?.as_integer()?;
            u64::try_from(value).ok()
        };
        UpdateState {
            serial: number(SERIAL).unwrap_or(0),
            checked: number(CHECKED),
            newer: update
                .and_then(|update| update.get(NEWER)?.as_str())
                .and_then(|version| Version::parse(version).ok()),
            tried: update
                .and_then(|update| update.get(TRIED)?.as_str())
                .zip(number(TRIES))
                .map(|(file, tries)| (file.to_owned(), u8::try_from(tries).unwrap_or(u8::MAX))),
        }
    }

    /// Stages what a read update answer leaves behind.
    ///
    /// # Errors
    /// As [`Config::stage`].
    pub(crate) fn stage_update(&self, state: &UpdateState) -> Result<Pending, ConfigError> {
        let (path, mut table) = self.editable()?;
        let mut update = Table::new();
        for (key, value) in [(SERIAL, Some(state.serial)), (CHECKED, state.checked)] {
            // TOML holds no integer above i64's, so a higher serial is kept as that one: still a
            // floor under every answer the profile accepted before.
            if let Some(value) = value {
                let value = i64::try_from(value).unwrap_or(i64::MAX);
                update.insert(key.to_owned(), Value::Integer(value));
            }
        }
        if let Some(newer) = &state.newer {
            update.insert(NEWER.to_owned(), Value::String(newer.to_string()));
        }
        if let Some((file, tries)) = &state.tried {
            update.insert(TRIED.to_owned(), Value::String(file.clone()));
            update.insert(TRIES.to_owned(), Value::Integer((*tries).into()));
        }
        table.insert(UPDATE.to_owned(), Value::Table(update));
        let view = view_of(&table, self.view.main_thread, self.in_use);
        Ok(Pending { path, table, view })
    }

    /// `[tuning.update]`, or the defaults when the file couldn't be read.
    pub(crate) fn update_tuning(&self) -> UpdateTuning {
        self.table
            .as_ref()
            .map_or_else(|_| UpdateTuning::default(), UpdateTuning::from_table)
    }

    /// The saved repository and its account, only when both values are valid.
    pub(crate) fn github_default(&self) -> Option<DefaultRepo> {
        let github = self.table.as_ref().ok()?.get(GITHUB)?.as_table()?;
        let account = github.get(DEFAULT_ACCOUNT)?.as_str()?;
        if !account.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let account = account.parse::<u64>().ok().filter(|id| *id != 0)?;
        let repo = RepoName::new(github.get(DEFAULT_REPO)?.as_str()?).ok()?;
        Some(DefaultRepo { account, repo })
    }

    /// Stages an account-bound repository default without publishing it.
    ///
    /// # Errors
    /// As [`Config::stage`], or [`ConfigError::InvalidGitHubAccount`] for account zero.
    pub(crate) fn stage_github_default(
        &self,
        default: &DefaultRepo,
    ) -> Result<Pending, ConfigError> {
        let (path, mut table) = self.editable()?;
        if default.account == 0 {
            return Err(ConfigError::InvalidGitHubAccount);
        }
        let github = table
            .entry(GITHUB)
            .or_insert_with(|| Value::Table(Table::new()));
        if !github.is_table() {
            *github = Value::Table(Table::new());
        }
        let github = github.as_table_mut().expect("the github key holds a table");
        github.insert(
            DEFAULT_ACCOUNT.to_owned(),
            Value::String(default.account.to_string()),
        );
        github.insert(
            DEFAULT_REPO.to_owned(),
            Value::String(default.repo.as_str().to_owned()),
        );
        let view = view_of(&table, self.view.main_thread, self.in_use);
        Ok(Pending { path, table, view })
    }

    /// Stages `op` on top of the current table, changing nothing yet.
    ///
    /// # Errors
    /// [`ConfigError::NoHome`] or [`ConfigError::Unreadable`] when the file can't be written.
    pub(crate) fn stage(&self, op: SettingsOp) -> Result<Pending, ConfigError> {
        let (path, mut table) = self.editable()?;
        match op {
            SettingsOp::SetAssistantName(name) => {
                table.insert(ASSISTANT_NAME.to_owned(), Value::String(name.into()));
            }
            SettingsOp::SetUserName(Some(name)) => {
                table.insert(USER_NAME.to_owned(), Value::String(name.into()));
            }
            SettingsOp::SetUserName(None) => {
                table.remove(USER_NAME);
            }
            SettingsOp::SetLook(look) => set_appearance(&mut table, LOOK, look),
            SettingsOp::SetBackdrop(backdrop) => set_appearance(&mut table, BACKDROP, backdrop),
            SettingsOp::SetKumoRate(rate) => set_appearance(&mut table, KUMO_RATE, rate),
            SettingsOp::SetDockWidth(width) => set_appearance(&mut table, DOCK_WIDTH, width),
            SettingsOp::SetKumoStyle(style) => set_appearance(&mut table, KUMO_STYLE, style),
            SettingsOp::FinishOnboarding => {
                table.insert(ONBOARDED.to_owned(), Value::Boolean(true));
                table.remove(ONBOARDING_FROM);
            }
            SettingsOp::CompleteOnboardingStep(step) => {
                if let Some(next) = step
                    .next()
                    .filter(|next| next.progress() > onboarding_from(&table).progress())
                {
                    let value = Value::try_from(next).expect("an onboarding step is a string");
                    table.insert(ONBOARDING_FROM.to_owned(), value);
                }
            }
            SettingsOp::SetMaxFrameRate(rate) => match rate.fps() {
                Some(fps) => {
                    table.insert(MAX_FRAME_RATE.to_owned(), Value::Integer(fps.into()));
                }
                None => {
                    table.remove(MAX_FRAME_RATE);
                }
            },
            SettingsOp::SetDefaultModel(choice) => {
                let value = Value::try_from(choice).expect("a model choice is two strings");
                table.insert(DEFAULT_MODEL.to_owned(), value);
            }
            SettingsOp::SetDockPosition(position) => {
                let value = Value::try_from(position)
                    .expect("a dock position is a string or an edge and integer");
                table.insert(DOCK_POSITION.to_owned(), value);
            }
            SettingsOp::SetTaskbar(shown) => {
                table.insert(SHOW_IN_TASKBAR.to_owned(), Value::Boolean(shown));
            }
            SettingsOp::SetWarnOnWorkingQuit(enabled) => {
                table.insert(WARN_ON_WORKING_QUIT.to_owned(), Value::Boolean(enabled));
            }
            SettingsOp::SetAutoUpdate(on) => {
                table.insert(AUTO_UPDATE.to_owned(), Value::Boolean(on));
            }
            SettingsOp::SetHelpInstructions(help) => set_help(&mut table, help),
            SettingsOp::SetLocalServer(server) => local_server::set(&mut table, server),
            SettingsOp::SetShortcut(Some(chord)) => {
                let value =
                    Value::try_from(chord).expect("a shortcut is a table of small integers");
                table.insert(SHORTCUT.to_owned(), value);
            }
            SettingsOp::SetShortcut(None) => {
                table.remove(SHORTCUT);
            }
            SettingsOp::SetMicrophone(id) => set_microphone(&mut table, id),
            SettingsOp::SetTalkBack(on) => {
                voice_mut(&mut table).insert(TALK_BACK.to_owned(), Value::Boolean(on));
            }
            SettingsOp::SetHoldToTalk(on) => {
                voice_mut(&mut table).insert(HOLD_TO_TALK.to_owned(), Value::Boolean(on));
            }
            SettingsOp::SetScreenHolds(on) => {
                voice_mut(&mut table).insert(SCREEN_HOLDS.to_owned(), Value::Boolean(on));
            }
            SettingsOp::SetShowScreen(on) => {
                voice_mut(&mut table).insert(SHOW_SCREEN.to_owned(), Value::Boolean(on));
            }
            SettingsOp::SetSttUnload(unload) => {
                voice_mut(&mut table).insert(STT_UNLOAD.to_owned(), stt_unload_value(unload));
            }
            SettingsOp::SetSpokenLanguage(language) => set_spoken_language(&mut table, language),
            SettingsOp::InstallVoice(_)
            | SettingsOp::LoadSpeechInput
            | SettingsOp::RemoveVoice(_)
            | SettingsOp::CancelVoiceInstall => return Err(ConfigError::VoiceUnavailable),
            // Taken before they're staged: neither writes anything.
            SettingsOp::CheckLocalServer
            | SettingsOp::ListLocalModels(_)
            | SettingsOp::CheckForUpdates => {}
        }
        let view = view_of(&table, self.view.main_thread, self.in_use);
        Ok(Pending { path, table, view })
    }

    /// The parts `[voice] removing` names, by their folder names: a removal that hasn't
    /// finished. A name this build doesn't know names nothing.
    pub(crate) fn removing(&self) -> Vec<VoicePart> {
        self.listed(REMOVING)
    }

    /// The parts `[voice] installed` names and `removing` doesn't: a removal wins.
    pub(crate) fn installed(&self) -> Vec<VoicePart> {
        let removing = self.removing();
        let mut installed = self.listed(INSTALLED);
        installed.retain(|part| !removing.contains(part));
        installed
    }

    fn listed(&self, key: &str) -> Vec<VoicePart> {
        let names = self
            .table
            .as_ref()
            .ok()
            .and_then(|table| table.get(VOICE))
            .and_then(Value::as_table)
            .and_then(|voice| voice.get(key))
            .and_then(Value::as_array);
        VoicePart::ALL
            .into_iter()
            .filter(|part| {
                names
                    .is_some_and(|names| names.iter().any(|name| name.as_str() == Some(part.dir())))
            })
            .collect()
    }

    /// Stages `part`'s removal as finished: it leaves `removing`, and every other name stays.
    ///
    /// # Errors
    /// As [`Config::stage`].
    pub(crate) fn stage_remove_done(&self, part: VoicePart) -> Result<Pending, ConfigError> {
        let (path, mut table) = self.editable()?;
        if let Some(names) = voice_mut(&mut table)
            .get_mut(REMOVING)
            .and_then(Value::as_array_mut)
        {
            names.retain(|name| name.as_str() != Some(part.dir()));
        }
        let view = view_of(&table, self.view.main_thread, self.in_use);
        Ok(Pending { path, table, view })
    }

    /// Stages `part`'s install: it joins `installed`, and every other name stays. The first
    /// install of a CPU voice also turns talk-back on, unless the user already chose.
    ///
    /// # Errors
    /// As [`Config::stage`].
    pub(crate) fn stage_activate(&self, part: VoicePart) -> Result<Pending, ConfigError> {
        let (path, mut table) = self.editable()?;
        let voice = voice_mut(&mut table);
        if self.turns_on_talk_back(part) {
            voice.insert(TALK_BACK.to_owned(), Value::Boolean(true));
        }
        listed_add(voice, INSTALLED, part);
        let view = view_of(&table, self.view.main_thread, self.in_use);
        Ok(Pending { path, table, view })
    }

    /// Stages `part`'s removal: it leaves `installed` and joins `removing` in one write, and
    /// every other name stays.
    ///
    /// # Errors
    /// As [`Config::stage`].
    pub(crate) fn stage_remove_intent(&self, part: VoicePart) -> Result<Pending, ConfigError> {
        let (path, mut table) = self.editable()?;
        let voice = voice_mut(&mut table);
        if let Some(names) = voice.get_mut(INSTALLED).and_then(Value::as_array_mut) {
            names.retain(|name| name.as_str() != Some(part.dir()));
        }
        listed_add(voice, REMOVING, part);
        let view = view_of(&table, self.view.main_thread, self.in_use);
        Ok(Pending { path, table, view })
    }

    /// The file's path and a copy of its table to change.
    fn editable(&self) -> Result<(PathBuf, Table), ConfigError> {
        if self.unconfirmed {
            return Err(ConfigError::Unconfirmed);
        }
        let table = match &self.table {
            Ok(table) => table.clone(),
            Err(Refusal::NoHome) => return Err(ConfigError::NoHome),
            Err(Refusal::Unreadable) => return Err(ConfigError::Unreadable),
        };
        Ok((self.path.clone().ok_or(ConfigError::NoHome)?, table))
    }

    /// Makes a written change the settings.
    pub(crate) fn commit(&mut self, pending: Pending) {
        self.view = pending.view;
        self.table = Ok(pending.table);
    }

    /// A write whose outcome isn't known: its change may be what the file now holds, so it's
    /// taken, with the screen kept off and appearance and quit warning unchanged. Nothing more
    /// is written until a restart.
    pub(crate) fn unconfirmed(&mut self, pending: Pending) {
        let appearance = self.view.appearance;
        let warn_on_working_quit = self.view.warn_on_working_quit;
        self.commit(pending);
        self.view.appearance = appearance;
        self.view.warn_on_working_quit = warn_on_working_quit;
        self.view.screen_holds = false;
        self.view.show_screen = false;
        self.view.shortcut = ShortcutView::Unverified;
        self.unconfirmed = true;
    }
}

fn stt_unload_value(unload: SttUnload) -> Value {
    Value::String(
        match unload {
            SttUnload::Kept => "kept",
            SttUnload::After15Min => "15m",
            SttUnload::After1Hour => "1h",
        }
        .to_owned(),
    )
}

impl Pending {
    /// Writes the whole table beside the file, then replaces it. Blocks until it's on disk.
    ///
    /// # Errors
    /// [`ConfigError::Write`] when any step fails and the old file is untouched;
    /// [`ConfigError::Unconfirmed`] when that isn't known.
    pub(crate) fn write_for(&self, profile: &SessionLock) -> Result<(), ConfigError> {
        self.write_with(|path, text| profile.write_settings(path, text))
    }

    #[cfg(test)]
    pub(crate) fn write(&self) -> Result<(), ConfigError> {
        self.write_with(crate::platform::write_settings)
    }

    fn write_with(
        &self,
        replace: impl FnOnce(&Path, &[u8]) -> Result<(), SettingsWrite>,
    ) -> Result<(), ConfigError> {
        let text = toml::to_string(&self.table)
            .map_err(|_| ConfigError::Write(io::Error::from(io::ErrorKind::InvalidData)))?;
        replace(&self.path, text.as_bytes()).map_err(|error| match error {
            SettingsWrite::Unchanged(error) => ConfigError::Write(error),
            SettingsWrite::Unconfirmed => ConfigError::Unconfirmed,
        })
    }
}

/// Saves one appearance choice, leaving the others as they are.
fn set_appearance(table: &mut Table, key: &str, choice: impl serde::Serialize) {
    let choice = Value::try_from(choice).expect("an appearance choice is a string");
    let value = table
        .entry(APPEARANCE)
        .or_insert_with(|| Value::Table(Table::new()));
    if !value.is_table() {
        *value = Value::Table(Table::new());
    }
    value
        .as_table_mut()
        .expect("appearance holds a table")
        .insert(key.to_owned(), choice);
}

fn appearance_of(table: &Table) -> AppearanceSettings {
    let Some(section) = table.get(APPEARANCE).and_then(Value::as_table) else {
        return AppearanceSettings::default();
    };
    let look = section
        .get(LOOK)
        .and_then(|value| value.clone().try_into().ok())
        .unwrap_or_default();
    let backdrop = section
        .get(BACKDROP)
        .and_then(|value| value.clone().try_into().ok())
        .unwrap_or_default();
    let kumo_rate = section
        .get(KUMO_RATE)
        .and_then(|value| value.clone().try_into().ok())
        .unwrap_or_default();
    let dock_width = section
        .get(DOCK_WIDTH)
        .and_then(|value| value.clone().try_into().ok())
        .unwrap_or_default();
    let kumo_style = section
        .get(KUMO_STYLE)
        .and_then(|value| value.clone().try_into().ok())
        .unwrap_or_default();
    AppearanceSettings {
        look,
        backdrop,
        kumo_rate,
        dock_width,
        kumo_style,
    }
}

/// Adds `part` to the voice table's `key` list once, starting a list where there's none.
fn listed_add(voice: &mut Table, key: &str, part: VoicePart) {
    let names = voice.entry(key).or_insert_with(|| Value::Array(Vec::new()));
    if !names.is_array() {
        *names = Value::Array(Vec::new());
    }
    let names = names.as_array_mut().expect("the list holds an array");
    if !names.iter().any(|name| name.as_str() == Some(part.dir())) {
        names.push(Value::String(part.dir().to_owned()));
    }
}

/// The `[voice]` table, made one if the key is absent or isn't a table.
fn voice_mut(table: &mut Table) -> &mut Table {
    let voice = table
        .entry(VOICE)
        .or_insert_with(|| Value::Table(Table::new()));
    if !voice.is_table() {
        *voice = Value::Table(Table::new());
    }
    voice.as_table_mut().expect("the voice key holds a table")
}

/// The settings a table holds. A known key with a bad value reads as its default, or as off for
/// an on/off key, and stays in the table untouched until the user sets that key.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "what an absent onboarded key reads as, fixed at start"
)]
fn view_of(table: &Table, main_thread: ThreadId, in_use: bool) -> SettingsView {
    let assistant_name = match table.get(ASSISTANT_NAME) {
        None => None,
        Some(Value::String(text)) => AssistantName::new(text)
            .ok()
            .or_else(|| invalid(ASSISTANT_NAME)),
        Some(_) => invalid(ASSISTANT_NAME),
    }
    .unwrap_or_else(|| {
        AssistantName::new(DEFAULT_ASSISTANT_NAME).expect("the default name is valid")
    });
    let user_name = match table.get(USER_NAME) {
        None => None,
        Some(Value::String(text)) => UserName::new(text).ok().or_else(|| invalid(USER_NAME)),
        Some(_) => invalid(USER_NAME),
    };
    let onboarded = onboarded(table).unwrap_or(in_use);
    let max_frame_rate = match table.get(MAX_FRAME_RATE) {
        None => MaxFrameRate::AUTOMATIC,
        Some(Value::Integer(fps)) => u16::try_from(*fps)
            .ok()
            .and_then(|fps| MaxFrameRate::cap(fps).ok())
            .or_else(|| invalid(MAX_FRAME_RATE))
            .unwrap_or_default(),
        Some(_) => invalid(MAX_FRAME_RATE).unwrap_or_default(),
    };
    let default_model = match default_choice_of(table) {
        choice @ StoredChoice::Valid { .. } => choice.display().ok().flatten(),
        _ if table.contains_key(DEFAULT_MODEL) => invalid(DEFAULT_MODEL),
        _ => None,
    };
    let dock_position = table
        .get(DOCK_POSITION)
        .and_then(|value| {
            value
                .clone()
                .try_into::<DockPosition>()
                .ok()
                .or_else(|| invalid(DOCK_POSITION))
        })
        .unwrap_or_default();
    let show_in_taskbar = stored_bool::<false>(table, SHOW_IN_TASKBAR);
    let warn_on_working_quit =
        stored_bool::<DEFAULT_WARN_ON_WORKING_QUIT>(table, WARN_ON_WORKING_QUIT);
    let help_instructions = help_instructions_of(table);
    let voice = match table.get(VOICE) {
        None => None,
        Some(Value::Table(voice)) => Some(voice),
        Some(_) => invalid(VOICE),
    };
    let talk_back = match voice.and_then(|voice| voice.get(TALK_BACK)) {
        None => false,
        Some(Value::Boolean(on)) => *on,
        Some(_) => invalid(TALK_BACK).unwrap_or(false),
    };
    let stt_unload = match voice.and_then(|voice| voice.get(STT_UNLOAD)) {
        None => SttUnload::Kept,
        Some(value) => match value.as_str() {
            Some("kept") => SttUnload::Kept,
            Some("15m") => SttUnload::After15Min,
            Some("1h") => SttUnload::After1Hour,
            _ => invalid(STT_UNLOAD).unwrap_or_default(),
        },
    };
    let hold_to_talk = match voice.and_then(|voice| voice.get(HOLD_TO_TALK)) {
        Some(Value::Boolean(on)) => *on,
        None => kumochi_protocol::message::DEFAULT_HOLD_TO_TALK,
        Some(_) => invalid(HOLD_TO_TALK).unwrap_or(false),
    };
    let screen_holds = match voice.and_then(|voice| voice.get(SCREEN_HOLDS)) {
        Some(Value::Boolean(on)) => *on,
        None => kumochi_protocol::message::DEFAULT_SCREEN_HOLDS,
        Some(_) => invalid(SCREEN_HOLDS).unwrap_or(false),
    };
    // Its own key. Without it the setting starts on, except for someone who refused the
    // window's picture, a stored off or a value that reads as one, who isn't switched to the
    // whole screen unasked.
    let show_screen = match voice.and_then(|voice| voice.get(SHOW_SCREEN)) {
        Some(Value::Boolean(on)) => *on,
        None => screen_holds && kumochi_protocol::message::DEFAULT_SHOW_SCREEN,
        Some(_) => invalid(SHOW_SCREEN).unwrap_or(false),
    };
    SettingsView {
        assistant_name,
        user_name,
        onboarded,
        onboarding_from: onboarding_from(table),
        main_thread,
        max_frame_rate,
        default_model,
        dock_position,
        show_in_taskbar,
        talk_back,
        stt_unload,
        hold_to_talk,
        screen_holds,
        show_screen,
        shortcut: shortcut_of(table),
        appearance: appearance_of(table),
        microphone: microphone_of(table),
        warn_on_working_quit,
        help_instructions,
        spoken_language: spoken_language_of(table),
    }
}

/// The language spoken replies use; an absent or unknown one is English.
fn spoken_language_of(table: &Table) -> SpokenLanguage {
    let Some(value) = table
        .get(VOICE)
        .and_then(Value::as_table)
        .and_then(|voice| voice.get(SPOKEN_LANGUAGE))
    else {
        return SpokenLanguage::default();
    };
    SpokenLanguage::ALL
        .into_iter()
        .find(|language| value.as_str() == Some(language.tag()))
        .or_else(|| invalid(SPOKEN_LANGUAGE))
        .unwrap_or_default()
}

/// The saved help instructions; an invalid value reads as none and stays until the user sets it.
fn help_instructions_of(table: &Table) -> Option<HelpInstructions> {
    match table.get(HELP_INSTRUCTIONS) {
        None => None,
        Some(Value::String(text)) => HelpInstructions::new(text)
            .ok()
            .or_else(|| invalid(HELP_INSTRUCTIONS)),
        Some(_) => invalid(HELP_INSTRUCTIONS),
    }
}

/// Saves the help instructions, or removes the key when there are none.
fn set_help(table: &mut Table, help: Option<HelpInstructions>) {
    match help {
        Some(help) => {
            table.insert(HELP_INSTRUCTIONS.to_owned(), Value::String(help.into()));
        }
        None => {
            table.remove(HELP_INSTRUCTIONS);
        }
    }
}

fn stored_bool<const DEFAULT: bool>(table: &Table, key: &str) -> bool {
    match table.get(key) {
        None => DEFAULT,
        Some(Value::Boolean(value)) => *value,
        Some(_) => invalid(key).unwrap_or(DEFAULT),
    }
}

fn set_spoken_language(table: &mut Table, language: SpokenLanguage) {
    let tag = Value::String(language.tag().to_owned());
    voice_mut(table).insert(SPOKEN_LANGUAGE.to_owned(), tag);
}

fn set_microphone(table: &mut Table, id: Option<MicrophoneId>) {
    let voice = voice_mut(table);
    if let Some(id) = id {
        voice.insert(MICROPHONE.to_owned(), Value::String(id.into()));
    } else {
        voice.remove(MICROPHONE);
    }
}

fn microphone_of(table: &Table) -> Option<MicrophoneId> {
    MicrophoneId::new(table.get(VOICE)?.as_table()?.get(MICROPHONE)?.as_str()?).ok()
}

fn shortcut_of(table: &Table) -> ShortcutView {
    let Some(value) = table.get(SHORTCUT) else {
        return ShortcutView::Default;
    };
    value
        .as_table()
        .filter(|fields| fields.len() <= 2 && fields.values().all(Value::is_integer))
        .and_then(|fields| fields.clone().try_into::<ShortcutChord>().ok())
        .map(ShortcutView::Custom)
        .or_else(|| invalid(SHORTCUT))
        .unwrap_or(ShortcutView::Invalid)
}

/// The `onboarded` key; none when it's absent or bad.
fn onboarded(table: &Table) -> Option<bool> {
    match table.get(ONBOARDED) {
        None => None,
        Some(Value::Boolean(done)) => Some(*done),
        Some(_) => invalid(ONBOARDED),
    }
}

/// The `onboarding_from` key; the first step when it's absent or bad.
fn onboarding_from(table: &Table) -> OnboardingStep {
    table
        .get(ONBOARDING_FROM)
        .and_then(|value| {
            (value.clone().try_into::<OnboardingStep>().ok()).or_else(|| invalid(ONBOARDING_FROM))
        })
        .unwrap_or_default()
}

fn default_choice_of(table: &Table) -> StoredChoice {
    let Some(value) = table.get(DEFAULT_MODEL) else {
        return StoredChoice::Absent;
    };
    let connection = match value.get("connection") {
        None => "chatgpt",
        Some(Value::String(kind)) => match kind.as_str() {
            "ChatGpt" => "chatgpt",
            "ClaudeCode" => "claude_code",
            "AnthropicKey" => "anthropic_key",
            "LocalChat" => "local_chat",
            _ => return StoredChoice::Invalid,
        },
        Some(_) => return StoredChoice::Invalid,
    };
    let effort = value
        .get("effort")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);
    match StoredChoice::decode(
        value.get("model").and_then(Value::as_str),
        effort.as_deref(),
        Some(connection),
    ) {
        // ChatGPT's own malformed intent reads as unset, as before, so its catalog repairs it.
        StoredChoice::Invalid if connection == "chatgpt" => StoredChoice::Absent,
        choice => choice,
    }
}

fn invalid<T>(key: &str) -> Option<T> {
    tracing::warn!(key, "invalid setting; using the default");
    None
}

#[cfg(test)]
mod tests;
