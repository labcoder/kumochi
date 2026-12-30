//! The user's settings as they travel between shell and brain. Names carry user content, so
//! their `Debug` prints only a length.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use super::{
    LocalServer, LoopbackAddress, ModelChoice, ShortcutChord, ShortcutView, SpokenLanguage,
    ThreadId,
};
use crate::voice::VoicePart;

/// The longest name, in Unicode scalar values.
pub const MAX_NAME_CHARS: usize = 24;

/// Why a name or a thread title was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    /// Nothing but whitespace.
    #[error("the text is empty")]
    Empty,
    /// More characters than its kind allows: [`MAX_NAME_CHARS`] for a name.
    #[error("the text is too long")]
    TooLong,
    /// A control character or a line break: names and titles go into requests and one-line rows.
    #[error("the text isn't one line")]
    NotOneLine,
}

/// The shared rule: trimmed, 1–`max` scalar values, one line, no control characters.
pub(super) fn checked(text: &str, max: usize) -> Result<String, NameError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(NameError::Empty);
    }
    if text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(NameError::NotOneLine);
    }
    if text.chars().count() > max {
        return Err(NameError::TooLong);
    }
    Ok(text.to_owned())
}

/// A checked text type: built only through [`checked`] with `$max`, on decode too, and with a
/// `Debug` that prints only its length.
macro_rules! name {
    ($(#[$doc:meta])* $name:ident, $max:expr) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Checks `text` against the name rule, trimming it first.
            ///
            /// # Errors
            /// [`NameError`] says which part of the rule it breaks.
            pub fn new(text: &str) -> Result<Self, NameError> {
                checked(text, $max).map(Self)
            }

            /// The name's text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = NameError;

            fn try_from(text: String) -> Result<Self, NameError> {
                Self::new(&text)
            }
        }

        impl From<$name> for String {
            fn from(name: $name) -> String {
                name.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}(len={})", stringify!($name), self.0.chars().count())
            }
        }
    };
}

name! {
    /// What the assistant is called, in every request and on Kumo's row.
    AssistantName, MAX_NAME_CHARS
}

name! {
    /// What the assistant calls the user. Optional: unset is `None`, never an empty name.
    UserName, MAX_NAME_CHARS
}

name! {
    /// The saved opaque capture endpoint identifier, with content redacted from diagnostics.
    MicrophoneId, 1024
}

/// The most characters the help instructions may hold.
///
/// [guess] A page of text: long enough for a language, a tone and a few rules, short enough
/// that every request of every round carries it without crowding the conversation's bound.
pub const MAX_HELP_CHARS: usize = 2000;

/// Why help instructions were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HelpError {
    /// Nothing but whitespace.
    #[error("the text is empty")]
    Empty,
    /// More characters than [`MAX_HELP_CHARS`].
    #[error("the text is too long")]
    TooLong,
    /// A control character other than a line break or tab.
    #[error("the text has a control character")]
    Control,
}

/// What the person wrote about how the assistant should help them ("How Kumo should help" in
/// Settings): free text, several lines allowed, at most [`MAX_HELP_CHARS`] characters. It joins
/// every model request's instructions, and its `Debug` prints only a length, since it's the
/// person's own words.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HelpInstructions(String);

impl HelpInstructions {
    /// Checks `text`: `\r\n` and `\r` become line breaks, every other control character
    /// besides `\n` and `\t` is refused (even one trimming would hide), then the text is
    /// trimmed, not empty, and at most [`MAX_HELP_CHARS`] characters.
    ///
    /// # Errors
    /// [`HelpError`] says which part of the rule it breaks.
    pub fn new(text: &str) -> Result<Self, HelpError> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(HelpError::Control);
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(HelpError::Empty);
        }
        if text.chars().count() > MAX_HELP_CHARS {
            return Err(HelpError::TooLong);
        }
        Ok(Self(text.to_owned()))
    }

    /// The instructions' text, trimmed as they were built.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for HelpInstructions {
    type Error = HelpError;

    fn try_from(text: String) -> Result<Self, HelpError> {
        Self::new(&text)
    }
}

impl From<HelpInstructions> for String {
    fn from(help: HelpInstructions) -> String {
        help.0
    }
}

impl fmt::Debug for HelpInstructions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HelpInstructions(len={})", self.0.chars().count())
    }
}

/// An edge of the work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    /// The upper horizontal edge.
    Top,
    /// The lower horizontal edge.
    Bottom,
    /// The left vertical edge.
    Left,
    /// The right vertical edge.
    Right,
}

/// The dock's alignment within the screen's work area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockPosition {
    /// Top edge, left aligned.
    TopLeft,
    /// Top edge, centered.
    #[default]
    TopCenter,
    /// Top edge, right aligned.
    TopRight,
    /// Middle, left aligned.
    MiddleLeft,
    /// Center of the work area.
    Center,
    /// Middle, right aligned.
    MiddleRight,
    /// Bottom edge, left aligned.
    BottomLeft,
    /// Bottom edge, centered.
    BottomCenter,
    /// Bottom edge, right aligned.
    BottomRight,
    /// A point along an edge: 0–1000 from left to right or top to bottom.
    Along {
        /// The edge the dock rests on.
        edge: DockEdge,
        /// Thousandths of the usable span.
        permille: Permille,
    },
}

/// Thousandths of a span: 0 to 1000, the denominator included. It is made once, checked, at the
/// wire and config boundary, so everything past it can rely on the range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Permille(u16);

impl Permille {
    /// The whole span: the far end of an along-edge place.
    pub const MAX: Self = Self(1000);
    /// The middle of the span.
    pub const MID: Self = Self(500);
    /// The near end.
    pub const ZERO: Self = Self(0);

    /// `value` as a place, if it is within the span.
    #[must_use]
    pub const fn new(value: u16) -> Option<Self> {
        if value <= Self::MAX.0 {
            Some(Self(value))
        } else {
            None
        }
    }

    /// The thousandths.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Permille {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u16::deserialize(deserializer)?;
        Self::new(value).ok_or_else(|| {
            serde::de::Error::invalid_value(
                serde::de::Unexpected::Unsigned(u64::from(value)),
                &"a permille of at most 1000",
            )
        })
    }
}

impl DockPosition {
    /// The nine named positions in the tray menu's row-major order.
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::Center,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];
}

/// First-run onboarding steps. Wire positions are append-only; see [`OnboardingStep::progress`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingStep {
    /// The welcome, with the assistant's name.
    #[default]
    Welcome,
    /// What the assistant calls the user.
    YourName,
    /// Connecting accounts.
    Accounts,
    /// The shortcut.
    Shortcut,
    /// The `NativeShell` finish page.
    Ready,
    /// The language page, used when recording that the person left it.
    Language,
    /// The `NativeShell` introduction after choosing a language.
    Greeting,
    /// The `NativeShell` voice choices, between connecting accounts and the shortcut.
    Voice,
    /// The `NativeShell` permissions page after connecting accounts.
    Permissions,
}

impl OnboardingStep {
    /// The step after this one; none after the last.
    #[must_use]
    pub fn next(self) -> Option<Self> {
        match self {
            Self::Welcome | Self::Greeting => Some(Self::YourName),
            Self::YourName => Some(Self::Accounts),
            Self::Accounts => Some(Self::Permissions),
            Self::Permissions => Some(Self::Voice),
            Self::Voice => Some(Self::Shortcut),
            Self::Shortcut => Some(Self::Ready),
            Self::Ready => None,
            Self::Language => Some(Self::Greeting),
        }
    }

    /// Progress order, independent of the append-only wire positions.
    #[must_use]
    pub const fn progress(self) -> u8 {
        match self {
            Self::Welcome | Self::Language => 0,
            Self::Greeting => 1,
            Self::YourName => 2,
            Self::Accounts => 3,
            Self::Permissions => 4,
            Self::Voice => 5,
            Self::Shortcut => 6,
            Self::Ready => 7,
        }
    }
}

/// The palette choice, independent of the system's current theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    /// Follow the system's light or dark appearance.
    #[default]
    MatchSystem,
    /// Use the dark palette.
    Dusk,
    /// Use the light palette.
    Day,
}

/// The requested material, independent of what a particular system can draw. The default is the
/// richest, which each system lowers to what it can draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    /// Tint the system blur where available.
    Blurred,
    /// Draw the opaque surface.
    Solid,
    /// Lightly tint the system's glass where available (macOS 26 and later).
    #[default]
    Glass,
}

/// How often the `NativeShell` Kumo may step an animation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KumoRate {
    /// Every display refresh in focus while animating; ambient, every second refresh or fewer, near
    /// 30 frames a second where the display allows.
    #[default]
    Balanced,
    /// Every display refresh while animating.
    Uncapped,
}

/// How wide the dock's peek and panel are in `NativeShell`, before the text size and the display's
/// limits. The shell keeps the widths themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockWidth {
    /// The narrowest choice.
    Small,
    /// The usual width.
    #[default]
    Medium,
    /// The widest choice.
    Large,
}

/// How `NativeShell` draws Kumo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KumoStyle {
    /// Keep the existing look.
    #[default]
    Current,
    /// Draw the relief look.
    Relief,
    /// Draw the solid look.
    Solid,
    /// Draw the cotton look.
    Cotton,
    /// Draw the cotton look with an outline.
    CottonOutline,
    /// Draw the skylight look.
    Skylight,
}

/// The saved `NativeShell` appearance choices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppearanceSettings {
    /// Which palette to use.
    pub look: Look,
    /// Which material to request.
    pub backdrop: Backdrop,
    /// The pacing policy for animated Kumo.
    pub kumo_rate: KumoRate,
    /// How wide the peek and the docked panel are.
    pub dock_width: DockWidth,
    /// How Kumo is drawn.
    pub kumo_style: KumoStyle,
}

/// A settings change, shell to brain. Each one is answered by exactly one
/// [`super::ControlToShell::Settings`] with `answer` set, in order, while its connection lasts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingsOp {
    /// Rename the assistant.
    SetAssistantName(AssistantName),
    /// Set or clear the user's name.
    SetUserName(Option<UserName>),
    /// Onboarding is done; it doesn't show again.
    FinishOnboarding,
    /// Cap how often Kumo draws.
    SetMaxFrameRate(MaxFrameRate),
    /// Set the model a thread with no choice runs on. Only the brain sends it today, from the
    /// catalog (design §6).
    SetDefaultModel(ModelChoice),
    /// Move the dock within the work area.
    SetDockPosition(DockPosition),
    /// Also show the app in the taskbar.
    SetTaskbar(bool),
    /// Speak replies aloud.
    SetTalkBack(bool),
    /// When an idle speech-input model is unloaded.
    SetSttUnload(SttUnload),
    /// Download, check and load a voice part for installation or repair.
    InstallVoice(VoicePart),
    /// Unload and delete a voice part. Refused like `InstallVoice` until then.
    RemoveVoice(VoicePart),
    /// Stop the install in progress. Refused like `InstallVoice` until then.
    CancelVoiceInstall,
    /// Allow deliberate held speech input.
    SetHoldToTalk(bool),
    /// An onboarding step was completed, so the next launch starts after it. The last step is
    /// completed only by [`Self::FinishOnboarding`]: completing it here changes nothing.
    CompleteOnboardingStep(OnboardingStep),
    /// Let a hold also show the model the window under the pointer.
    SetScreenHolds(bool),
    /// Let a hold also show the model a picture of the screen, taken when it's released.
    SetShowScreen(bool),
    /// Load already installed speech input, without verifying or fetching files for an install.
    LoadSpeechInput,
    /// Save a checked shortcut override or remove it to restore the default setting.
    SetShortcut(Option<ShortcutChord>),
    /// Choose the `NativeShell` palette.
    SetLook(Look),
    /// Choose the `NativeShell` backdrop material.
    SetBackdrop(Backdrop),
    /// Choose how often `NativeShell` can step Kumo while it animates.
    SetKumoRate(KumoRate),
    /// Choose a profile-local capture endpoint, or follow the system default.
    SetMicrophone(Option<MicrophoneId>),
    /// Save whether quitting while work is active requires a warning.
    SetWarnOnWorkingQuit(bool),
    /// Save the person's own instructions for how the assistant should help them, or clear
    /// them. An older brain ends the connection on this tag (an unknown variant), and every
    /// later change with it.
    SetHelpInstructions(Option<HelpInstructions>),
    /// Save the model server on this computer and check it, or remove it. Appended.
    SetLocalServer(Option<LocalServer>),
    /// Check the saved model server again; it saves nothing. Appended.
    CheckLocalServer,
    /// Read which models the server at this address lists; it saves nothing. A newer one takes its
    /// place, and the last is answered with [`super::ControlToShell::LocalModels`]. Appended.
    ListLocalModels(LoopbackAddress),
    /// Choose the language spoken replies use, from the next reply. Appended.
    SetSpokenLanguage(SpokenLanguage),
    /// Choose how wide the peek and the docked panel are. Appended.
    SetDockWidth(DockWidth),
    /// Check once a day for a newer version and download it, or do neither. Appended.
    SetAutoUpdate(bool),
    /// Check for a newer version now; it saves nothing. Refused while the daily check is switched
    /// off. Appended.
    CheckForUpdates,
    /// Choose how `NativeShell` draws Kumo. Appended.
    SetKumoStyle(KumoStyle),
}

impl SettingsOp {
    /// Whether this change can end an active hold's consent: the settings a hold's admission
    /// depends on. Every operation is listed, so a new one is a compile error until classified.
    #[must_use]
    pub const fn changes_hold_consent(&self) -> bool {
        match self {
            Self::SetTalkBack(_)
            | Self::SetShowScreen(_)
            | Self::SetScreenHolds(_)
            | Self::SetLocalServer(_) => true,
            Self::InstallVoice(part) => part.turns_on_talk_back(),
            Self::SetAssistantName(_)
            | Self::SetUserName(_)
            | Self::FinishOnboarding
            | Self::SetMaxFrameRate(_)
            | Self::SetDefaultModel(_)
            | Self::SetDockPosition(_)
            | Self::SetTaskbar(_)
            | Self::SetSttUnload(_)
            | Self::RemoveVoice(_)
            | Self::CancelVoiceInstall
            | Self::SetHoldToTalk(_)
            | Self::CompleteOnboardingStep(_)
            | Self::LoadSpeechInput
            | Self::SetShortcut(_)
            | Self::SetLook(_)
            | Self::SetBackdrop(_)
            | Self::SetKumoRate(_)
            | Self::SetMicrophone(_)
            | Self::SetWarnOnWorkingQuit(_)
            | Self::SetHelpInstructions(_)
            | Self::CheckLocalServer
            | Self::ListLocalModels(_)
            | Self::SetSpokenLanguage(_)
            | Self::SetDockWidth(_)
            | Self::SetAutoUpdate(_)
            | Self::CheckForUpdates
            | Self::SetKumoStyle(_) => false,
        }
    }
}

/// The initial held-speech choice, also used by older settings files without the key.
pub const DEFAULT_HOLD_TO_TALK: bool = true;

/// The initial screen-hold choice, also used by older settings files without the key.
pub const DEFAULT_SCREEN_HOLDS: bool = true;

/// The initial show-screen choice, also used by settings files without the key, unless they
/// store a refusal of the older screen-hold choice.
pub const DEFAULT_SHOW_SCREEN: bool = true;

/// The working-quit warning is enabled until the user opts out.
pub const DEFAULT_WARN_ON_WORKING_QUIT: bool = true;

/// When an idle speech-input model is unloaded to free its memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SttUnload {
    /// Kept loaded.
    #[default]
    Kept,
    /// Unloaded after 15 idle minutes.
    After15Min,
    /// Unloaded after an idle hour.
    After1Hour,
}

/// The settings as the brain holds them: once per connection before `Scenes`, and after
/// every [`SettingsOp`], applied or refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each boolean is an independent persisted preference"
)]
pub struct SettingsView {
    /// The assistant's name.
    pub assistant_name: AssistantName,
    /// The user's name, if set.
    pub user_name: Option<UserName>,
    /// Onboarding isn't owed: `config.toml` says it finished, or it has no `onboarded` key and
    /// the profile was already in use when the brain started. True when the file can't be read.
    pub onboarded: bool,
    /// The main thread, Kumo's, which the shell labels with `assistant_name`.
    pub main_thread: ThreadId,
    /// The most frames a second Kumo draws.
    pub max_frame_rate: MaxFrameRate,
    /// The model a thread with no choice runs on; unset until a catalog has been read.
    pub default_model: Option<ModelChoice>,
    /// The dock's saved work-area alignment.
    pub dock_position: DockPosition,
    /// Whether the app also appears in the taskbar.
    pub show_in_taskbar: bool,
    /// Whether replies are spoken aloud.
    pub talk_back: bool,
    /// When an idle speech-input model is unloaded.
    pub stt_unload: SttUnload,
    /// Whether deliberate held speech input is enabled.
    pub hold_to_talk: bool,
    /// The first onboarding step not yet completed.
    pub onboarding_from: OnboardingStep,
    /// Whether a hold may also show the model the window under the pointer.
    pub screen_holds: bool,
    /// Whether a hold may also show the model a picture of the screen, taken when it's released.
    pub show_screen: bool,
    /// The shortcut choice as saved, independent of the live input binding.
    pub shortcut: ShortcutView,
    /// How `NativeShell` should look, before applying platform capability.
    pub appearance: AppearanceSettings,
    /// The saved capture endpoint, independently of its current availability.
    pub microphone: Option<MicrophoneId>,
    /// Whether the shell warns before quitting while work is active.
    pub warn_on_working_quit: bool,
    /// The person's own instructions for how the assistant should help them; empty is none.
    /// Appended last so an older shell reads it as trailing bytes and refuses the view, never
    /// misreads an earlier field.
    pub help_instructions: Option<HelpInstructions>,
    /// The language spoken replies use. Appended.
    pub spoken_language: SpokenLanguage,
}

/// The most frames a second Kumo draws. The shell paces to the display, so the rate it runs at
/// can be lower (docs/development/frame-rate.md).
/// Automatic (the default) picks 60 or 72, whichever the display's refresh divides more evenly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Option<u16>", into = "Option<u16>")]
pub struct MaxFrameRate(Option<u16>);

/// A frame rate cap that isn't one of [`MaxFrameRate::CAPS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0} isn't a frame rate cap")]
pub struct NotACap(pub u16);

impl MaxFrameRate {
    /// The caps a user can pick besides Automatic.
    pub const CAPS: [u16; 5] = [30, 60, 72, 120, 144];

    /// Automatic: 60 or 72 by display.
    pub const AUTOMATIC: Self = Self(None);

    /// A cap in frames a second.
    ///
    /// # Errors
    /// [`NotACap`] unless `fps` is one of [`MaxFrameRate::CAPS`].
    pub fn cap(fps: u16) -> Result<Self, NotACap> {
        if Self::CAPS.contains(&fps) {
            Ok(Self(Some(fps)))
        } else {
            Err(NotACap(fps))
        }
    }

    /// The cap the user picked, or `None` for Automatic.
    #[must_use]
    pub fn fps(self) -> Option<u16> {
        self.0
    }
}

impl TryFrom<Option<u16>> for MaxFrameRate {
    type Error = NotACap;

    fn try_from(fps: Option<u16>) -> Result<Self, NotACap> {
        fps.map_or(Ok(Self::AUTOMATIC), Self::cap)
    }
}

impl From<MaxFrameRate> for Option<u16> {
    fn from(rate: MaxFrameRate) -> Self {
        rate.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AssistantName, DockEdge, DockPosition, MAX_NAME_CHARS, MaxFrameRate, NameError, NotACap,
        Permille, SettingsOp, SettingsView, SpokenLanguage, SttUnload, ThreadId, UserName,
    };
    use crate::voice::VoicePart;

    const fn place(value: u16) -> Permille {
        match Permille::new(value) {
            Some(permille) => permille,
            None => panic!("a test permille is within the span"),
        }
    }

    const ALONG_POSITIONS: [(DockPosition, &[u8]); 4] = [
        (
            DockPosition::Along {
                edge: DockEdge::Top,
                permille: place(0),
            },
            &[5, 9, 0, 0],
        ),
        (
            DockPosition::Along {
                edge: DockEdge::Bottom,
                permille: place(237),
            },
            &[5, 9, 1, 237, 1],
        ),
        (
            DockPosition::Along {
                edge: DockEdge::Left,
                permille: place(500),
            },
            &[5, 9, 2, 244, 3],
        ),
        (
            DockPosition::Along {
                edge: DockEdge::Right,
                permille: place(1000),
            },
            &[5, 9, 3, 232, 7],
        ),
    ];

    fn view() -> SettingsView {
        SettingsView {
            assistant_name: AssistantName::new("Sentinelname").expect("valid"),
            user_name: Some(UserName::new("Sentineluser").expect("valid")),
            onboarded: true,
            onboarding_from: crate::message::OnboardingStep::Welcome,
            main_thread: ThreadId(1),
            max_frame_rate: MaxFrameRate::AUTOMATIC,
            default_model: None,
            dock_position: DockPosition::TopCenter,
            show_in_taskbar: false,
            talk_back: false,
            stt_unload: SttUnload::Kept,
            hold_to_talk: crate::message::DEFAULT_HOLD_TO_TALK,
            screen_holds: crate::message::DEFAULT_SCREEN_HOLDS,
            show_screen: crate::message::DEFAULT_SHOW_SCREEN,
            shortcut: crate::message::ShortcutView::Default,
            appearance: crate::message::AppearanceSettings::default(),
            microphone: None,
            warn_on_working_quit: super::DEFAULT_WARN_ON_WORKING_QUIT,
            help_instructions: None,
            spoken_language: crate::message::SpokenLanguage::English,
        }
    }

    #[test]
    fn shortcut_ops_keep_their_wire_shape_and_reject_unchecked_parts() {
        use super::ShortcutChord;
        use crate::frame::{self, FrameError, Pipe};
        use crate::message::ControlToBrain;

        let chord = ShortcutChord::new(2, Some(24)).expect("right Ctrl and F24");
        for (op, payload) in [
            (SettingsOp::SetShortcut(None), &[17, 0][..]),
            (SettingsOp::SetShortcut(Some(chord)), &[17, 1, 2, 1, 24]),
        ] {
            assert_eq!(postcard::to_allocvec(&op).expect("encodes"), payload);
            assert_eq!(frame::decode::<SettingsOp>(payload).expect("decodes"), op);
            let message = ControlToBrain::Settings(op);
            let actual = frame::encode(&message, Pipe::Control).unwrap();
            assert_eq!(&actual[frame::HEADER_LEN..], [&[6][..], payload].concat());
            assert_eq!(
                frame::read(&mut actual.as_slice(), Pipe::Control).unwrap(),
                Some(message)
            );
        }
        for payload in [
            &[17, 1, 9, 0][..],
            &[17, 1, 17, 1, 6],
            &[17, 1, 2, 1, 25],
            &[17, 1, 2, 1],
            &[17, 1, 2, 1, 24, 1],
        ] {
            assert!(matches!(
                frame::decode::<SettingsOp>(payload),
                Err(FrameError::Malformed(_))
            ));
        }
    }

    fn wire_view() -> SettingsView {
        SettingsView {
            assistant_name: AssistantName::new("K").unwrap(),
            user_name: None,
            talk_back: true,
            hold_to_talk: true,
            screen_holds: false,
            show_screen: false,
            ..view()
        }
    }

    #[test]
    fn settings_and_notices_keep_field_order_before_the_reply_flag() {
        use super::{ShortcutChord, ShortcutView};
        use crate::frame::{self, Pipe};
        use crate::message::ControlToShell;

        let chord = ShortcutChord::new(2, Some(24)).unwrap();
        for (view, prefix, tail) in [
            (
                wire_view(),
                [1, b'K', 0, 1, 1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0],
                &[0, 0, 2, 0, 1, 0, 0, 1, 0, 0][..],
            ),
            (
                SettingsView {
                    show_in_taskbar: true,
                    hold_to_talk: false,
                    screen_holds: true,
                    shortcut: ShortcutView::Custom(chord),
                    appearance: super::AppearanceSettings {
                        look: super::Look::Dusk,
                        backdrop: super::Backdrop::Solid,
                        kumo_rate: super::KumoRate::Uncapped,
                        dock_width: super::DockWidth::Large,
                        kumo_style: super::KumoStyle::CottonOutline,
                    },
                    microphone: Some(super::MicrophoneId::new("{a}").unwrap()),
                    warn_on_working_quit: false,
                    help_instructions: Some(super::HelpInstructions::new("Hola\ny tu").unwrap()),
                    spoken_language: SpokenLanguage::BrazilianPortuguese,
                    ..wire_view()
                },
                [1, b'K', 0, 1, 1, 0, 0, 1, 1, 1, 0, 0, 0, 1, 0],
                &[
                    1, 2, 1, 24, 1, 1, 1, 2, 4, 1, 3, b'{', b'a', b'}', 0, 1, 9, b'H', b'o', b'l',
                    b'a', 10, b'y', b' ', b't', b'u', 3,
                ],
            ),
            (
                SettingsView {
                    show_in_taskbar: true,
                    talk_back: false,
                    hold_to_talk: false,
                    show_screen: true,
                    shortcut: ShortcutView::Invalid,
                    appearance: super::AppearanceSettings {
                        look: super::Look::Day,
                        backdrop: super::Backdrop::Blurred,
                        kumo_rate: super::KumoRate::Balanced,
                        dock_width: super::DockWidth::Small,
                        kumo_style: super::KumoStyle::Relief,
                    },
                    ..wire_view()
                },
                [1, b'K', 0, 1, 1, 0, 0, 1, 1, 0, 0, 0, 0, 0, 1],
                &[2, 2, 0, 0, 0, 1, 0, 1, 0, 0],
            ),
            (
                SettingsView {
                    shortcut: ShortcutView::Unverified,
                    ..wire_view()
                },
                [1, b'K', 0, 1, 1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0],
                &[3, 0, 2, 0, 1, 0, 0, 1, 0, 0],
            ),
        ] {
            for (tag, suffix, message) in [
                (
                    7,
                    &[0][..],
                    ControlToShell::Settings {
                        view: view.clone(),
                        answer: false,
                    },
                ),
                (
                    7,
                    &[1][..],
                    ControlToShell::Settings {
                        view: view.clone(),
                        answer: true,
                    },
                ),
                (37, &[][..], ControlToShell::SpokenRepliesDefaulted(view)),
            ] {
                let expected = [&[tag][..], &prefix, tail, suffix].concat();
                let bytes = frame::encode(&message, Pipe::Control).unwrap();
                assert_eq!(&bytes[frame::HEADER_LEN..], expected);
                assert_eq!(
                    frame::read(&mut bytes.as_slice(), Pipe::Control).unwrap(),
                    Some(message)
                );
            }
        }
    }

    #[test]
    fn microphone_operation_is_append_only_bounded_and_redacted() {
        use super::{MicrophoneId, NameError, SettingsOp};

        let id = MicrophoneId::new("device-marker").unwrap();
        let op = SettingsOp::SetMicrophone(Some(id));
        assert_eq!(
            postcard::to_allocvec(&op).unwrap(),
            [&[21, 1, 13][..], b"device-marker"].concat()
        );
        assert_eq!(
            postcard::from_bytes::<SettingsOp>(&[21, 0]).unwrap(),
            SettingsOp::SetMicrophone(None)
        );
        assert!(postcard::from_bytes::<SettingsOp>(&[21, 1, 1]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[21, 1, 0]).is_err());
        assert_eq!(MicrophoneId::new(""), Err(NameError::Empty));
        assert_eq!(MicrophoneId::new("a\0b"), Err(NameError::NotOneLine));
        assert_eq!(
            MicrophoneId::new(&"x".repeat(1024)).unwrap().as_str().len(),
            1024
        );
        assert_eq!(
            MicrophoneId::new(&"x".repeat(1025)),
            Err(NameError::TooLong)
        );
        assert_eq!(
            format!("{op:?}"),
            "SetMicrophone(Some(MicrophoneId(len=13)))"
        );
    }

    #[test]
    fn appearance_and_quit_warning_operations_keep_their_tags() {
        for (op, expected) in [
            (SettingsOp::SetLook(super::Look::MatchSystem), [18, 0]),
            (SettingsOp::SetLook(super::Look::Dusk), [18, 1]),
            (SettingsOp::SetLook(super::Look::Day), [18, 2]),
            (SettingsOp::SetBackdrop(super::Backdrop::Blurred), [19, 0]),
            (SettingsOp::SetBackdrop(super::Backdrop::Solid), [19, 1]),
            (SettingsOp::SetBackdrop(super::Backdrop::Glass), [19, 2]),
            (SettingsOp::SetKumoRate(super::KumoRate::Balanced), [20, 0]),
            (SettingsOp::SetKumoRate(super::KumoRate::Uncapped), [20, 1]),
            (SettingsOp::SetWarnOnWorkingQuit(false), [22, 0]),
            (SettingsOp::SetWarnOnWorkingQuit(true), [22, 1]),
            (SettingsOp::SetDockWidth(super::DockWidth::Small), [28, 0]),
            (SettingsOp::SetDockWidth(super::DockWidth::Medium), [28, 1]),
            (SettingsOp::SetDockWidth(super::DockWidth::Large), [28, 2]),
            (SettingsOp::SetKumoStyle(super::KumoStyle::Current), [31, 0]),
            (SettingsOp::SetKumoStyle(super::KumoStyle::Relief), [31, 1]),
            (SettingsOp::SetKumoStyle(super::KumoStyle::Solid), [31, 2]),
            (SettingsOp::SetKumoStyle(super::KumoStyle::Cotton), [31, 3]),
            (
                SettingsOp::SetKumoStyle(super::KumoStyle::CottonOutline),
                [31, 4],
            ),
            (
                SettingsOp::SetKumoStyle(super::KumoStyle::Skylight),
                [31, 5],
            ),
        ] {
            assert_eq!(postcard::to_allocvec(&op).unwrap(), expected);
            assert_eq!(postcard::from_bytes::<SettingsOp>(&expected).unwrap(), op);
        }
        assert!(postcard::from_bytes::<SettingsOp>(&[22]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[22, 2]).is_err());
    }

    #[test]
    fn help_instructions_are_appended_bounded_and_redacted() {
        use super::{HelpError, HelpInstructions, MAX_HELP_CHARS, SettingsOp};

        assert_eq!(
            postcard::to_allocvec(&SettingsOp::SetHelpInstructions(None)).unwrap(),
            [23, 0]
        );
        let help = HelpInstructions::new("Hola").unwrap();
        let op = SettingsOp::SetHelpInstructions(Some(help));
        assert_eq!(
            postcard::to_allocvec(&op).unwrap(),
            [23, 1, 4, b'H', b'o', b'l', b'a']
        );
        assert_eq!(
            postcard::from_bytes::<SettingsOp>(&[23, 1, 4, b'H', b'o', b'l', b'a']).unwrap(),
            op
        );
        assert!(postcard::from_bytes::<SettingsOp>(&[23, 1, 0]).is_err());

        assert_eq!(HelpInstructions::new(""), Err(HelpError::Empty));
        assert_eq!(HelpInstructions::new(" \n\t "), Err(HelpError::Empty));
        assert_eq!(HelpInstructions::new("a\0b"), Err(HelpError::Control));
        // Both Windows and old Mac line endings become line breaks, before anything is trimmed.
        assert_eq!(HelpInstructions::new("a\r\nb").unwrap().as_str(), "a\nb");
        assert_eq!(HelpInstructions::new("a\rb").unwrap().as_str(), "a\nb");
        // A control character trimming would hide is still refused.
        assert_eq!(HelpInstructions::new("\u{c}hello"), Err(HelpError::Control));
        assert_eq!(
            HelpInstructions::new("hello\u{85}"),
            Err(HelpError::Control)
        );
        assert_eq!(HelpInstructions::new("\u{b}"), Err(HelpError::Control));
        assert_eq!(
            HelpInstructions::new("  line one\n\tline two  ")
                .unwrap()
                .as_str(),
            "line one\n\tline two"
        );
        let longest = "é".repeat(MAX_HELP_CHARS);
        assert_eq!(HelpInstructions::new(&longest).unwrap().as_str(), longest);
        assert_eq!(
            HelpInstructions::new(&format!("{longest}é")),
            Err(HelpError::TooLong)
        );
        let bytes = postcard::to_allocvec(&format!("{longest}é")).unwrap();
        assert!(postcard::from_bytes::<HelpInstructions>(&bytes).is_err());

        let marked = HelpInstructions::new("Zebra-7731").unwrap();
        let printed = format!(
            "{marked:?} {:?}",
            SettingsOp::SetHelpInstructions(Some(marked.clone()))
        );
        assert!(!printed.contains("Zebra-7731"), "{printed}");
        assert_eq!(
            printed,
            "HelpInstructions(len=10) SetHelpInstructions(Some(HelpInstructions(len=10)))"
        );
        assert!(!op.changes_hold_consent());
    }

    #[test]
    fn voice_operations_are_appended_and_round_trip() {
        let ops = [
            (7, SettingsOp::SetTalkBack(true)),
            (7, SettingsOp::SetTalkBack(false)),
            (8, SettingsOp::SetSttUnload(SttUnload::Kept)),
            (8, SettingsOp::SetSttUnload(SttUnload::After15Min)),
            (8, SettingsOp::SetSttUnload(SttUnload::After1Hour)),
            (9, SettingsOp::InstallVoice(VoicePart::SpeechInput)),
            (9, SettingsOp::InstallVoice(VoicePart::SpokenReplies)),
            (9, SettingsOp::InstallVoice(VoicePart::SpokenRepliesGpu)),
            (
                9,
                SettingsOp::InstallVoice(VoicePart::SpokenRepliesMultilingual),
            ),
            (10, SettingsOp::RemoveVoice(VoicePart::SpeechInput)),
            (10, SettingsOp::RemoveVoice(VoicePart::SpokenReplies)),
            (11, SettingsOp::CancelVoiceInstall),
            (12, SettingsOp::SetHoldToTalk(false)),
            (12, SettingsOp::SetHoldToTalk(true)),
            (14, SettingsOp::SetScreenHolds(false)),
            (14, SettingsOp::SetScreenHolds(true)),
            (15, SettingsOp::SetShowScreen(false)),
            (15, SettingsOp::SetShowScreen(true)),
            (16, SettingsOp::LoadSpeechInput),
            (27, SettingsOp::SetSpokenLanguage(SpokenLanguage::French)),
        ];
        for (tag, op) in ops {
            let bytes = postcard::to_allocvec(&op).expect("encodes");
            assert_eq!(bytes[0], tag, "{op:?}");
            assert_eq!(
                postcard::from_bytes::<SettingsOp>(&bytes).expect("decodes"),
                op
            );
        }
        assert_eq!(
            postcard::to_allocvec(&SettingsOp::SetTaskbar(true)).expect("encodes"),
            [6, 1]
        );
        assert!(postcard::from_bytes::<SettingsOp>(&[12]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[12, 2]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[13, 9]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[14]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[14, 2]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[15]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[8, 3]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[9, 4]).is_err());
        assert!(postcard::from_bytes::<SettingsOp>(&[27, 4]).is_err());
        assert_eq!(SttUnload::default(), SttUnload::Kept);
    }

    #[test]
    fn onboarding_steps_keep_their_wire_positions() {
        use crate::message::OnboardingStep;
        let steps = [
            ([13, 0], OnboardingStep::Welcome),
            ([13, 1], OnboardingStep::YourName),
            ([13, 2], OnboardingStep::Accounts),
            ([13, 3], OnboardingStep::Shortcut),
            ([13, 4], OnboardingStep::Ready),
            ([13, 5], OnboardingStep::Language),
            ([13, 6], OnboardingStep::Greeting),
            ([13, 7], OnboardingStep::Voice),
            ([13, 8], OnboardingStep::Permissions),
        ];
        for (bytes, step) in steps {
            let op = SettingsOp::CompleteOnboardingStep(step);
            assert_eq!(postcard::to_allocvec(&op).expect("encodes"), bytes);
            assert_eq!(
                postcard::from_bytes::<SettingsOp>(&bytes).expect("decodes"),
                op
            );
        }
        let view = SettingsView {
            onboarding_from: OnboardingStep::Permissions,
            talk_back: true,
            stt_unload: SttUnload::After1Hour,
            ..view()
        };
        let bytes = postcard::to_allocvec(&view).expect("encodes");
        assert_eq!(
            postcard::from_bytes::<SettingsView>(&bytes).expect("decodes"),
            view
        );
    }

    #[test]
    fn dock_and_taskbar_operations_and_views_round_trip() {
        let positions = [
            DockPosition::TopLeft,
            DockPosition::TopCenter,
            DockPosition::TopRight,
            DockPosition::MiddleLeft,
            DockPosition::Center,
            DockPosition::MiddleRight,
            DockPosition::BottomLeft,
            DockPosition::BottomCenter,
            DockPosition::BottomRight,
        ];
        assert_eq!(DockPosition::ALL, positions);
        assert_eq!(DockPosition::default(), DockPosition::TopCenter);
        for position in positions
            .into_iter()
            .chain(ALONG_POSITIONS.map(|(position, _)| position))
        {
            for shown in [true, false] {
                for op in [
                    SettingsOp::SetDockPosition(position),
                    SettingsOp::SetTaskbar(shown),
                ] {
                    let bytes = postcard::to_allocvec(&op).expect("encodes");
                    assert_eq!(
                        postcard::from_bytes::<SettingsOp>(&bytes).expect("decodes"),
                        op
                    );
                }
                let view = SettingsView {
                    dock_position: position,
                    show_in_taskbar: shown,
                    ..view()
                };
                let bytes = postcard::to_allocvec(&view).expect("encodes");
                assert_eq!(
                    postcard::from_bytes::<SettingsView>(&bytes).expect("decodes"),
                    view
                );
            }
        }
        let outer = super::super::ControlToShell::Settings {
            view: view(),
            answer: true,
        };
        let debug = format!("{outer:?}");
        let other = super::super::ControlToShell::Settings {
            view: SettingsView {
                assistant_name: AssistantName::new("Alternatebot").expect("valid"),
                user_name: Some(UserName::new("Alternatepal").expect("valid")),
                ..view()
            },
            answer: true,
        };
        assert!(
            debug == format!("{other:?}"),
            "names affected settings Debug"
        );
        for marker in ["Sentinelname", "Sentineluser"] {
            assert!(!debug.contains(marker));
            assert!(!debug.contains(&format!("{:?}", marker.as_bytes())));
        }
    }

    #[test]
    fn dock_position_tags_extend_the_nine_saved_values() {
        let check = |position, bytes: &[u8]| {
            let op = SettingsOp::SetDockPosition(position);
            assert_eq!(
                postcard::to_allocvec(&op).expect("encodes"),
                bytes,
                "{position:?}"
            );
            assert_eq!(
                postcard::from_bytes::<SettingsOp>(bytes).expect("decodes"),
                op
            );
        };
        for (position, tag) in DockPosition::ALL.into_iter().zip(0..9) {
            check(position, &[5, tag]);
        }
        for (position, bytes) in ALONG_POSITIONS {
            check(position, bytes);
        }
        assert_eq!(
            postcard::from_bytes::<SettingsOp>(&[5, 9, 3, 232]),
            Err(postcard::Error::DeserializeUnexpectedEnd)
        );
        assert_eq!(
            postcard::from_bytes::<SettingsOp>(&[5, 9, 0, 233, 7]),
            Err(postcard::Error::SerdeDeCustom),
            "1001 is past the end"
        );
    }

    #[test]
    fn only_the_listed_caps_decode() {
        let decode = |fps: Option<u16>| {
            let bytes = postcard::to_allocvec(&fps).expect("encodes");
            postcard::from_bytes::<MaxFrameRate>(&bytes).map(MaxFrameRate::fps)
        };
        assert_eq!(decode(None), Ok(None));
        for fps in [30, 60, 72, 120, 144] {
            assert_eq!(decode(Some(fps)), Ok(Some(fps)));
        }
        for fps in [0, 29, 31, 59, 61, 71, 73, 143, 145, u16::MAX] {
            assert!(decode(Some(fps)).is_err(), "{fps}");
            assert_eq!(MaxFrameRate::cap(fps), Err(NotACap(fps)));
        }
        assert_eq!(MaxFrameRate::default(), MaxFrameRate::AUTOMATIC);
    }

    #[test]
    fn names_follow_the_one_rule() {
        let ok = |text: &str| AssistantName::new(text).map(|name| name.as_str().to_owned());
        assert_eq!(ok("K"), Ok("K".to_owned()));
        assert_eq!(ok("  Kumo \t"), Ok("Kumo".to_owned()));
        assert_eq!(ok(&"a".repeat(MAX_NAME_CHARS)), Ok("a".repeat(24)));
        assert_eq!(
            ok(&"🌥".repeat(24)),
            Ok("🌥".repeat(24)),
            "24 four-byte characters"
        );
        assert_eq!(ok(&"a".repeat(25)), Err(NameError::TooLong));
        assert_eq!(ok(""), Err(NameError::Empty));
        assert_eq!(ok("   "), Err(NameError::Empty));
        for bad in [
            "Ku\nmo",
            "Ku\u{7}mo",
            "Ku\u{2028}mo",
            "Ku\u{2029}mo",
            "Ku\rmo",
        ] {
            assert_eq!(ok(bad), Err(NameError::NotOneLine), "{bad:?}");
        }
        assert_eq!(UserName::new("").map(|_| ()), Err(NameError::Empty));
        let bytes = postcard::to_allocvec(&"a".repeat(25)).expect("encodes");
        assert!(postcard::from_bytes::<AssistantName>(&bytes).is_err());
        let bytes = postcard::to_allocvec(&"  Kumo \t").expect("encodes");
        let name: AssistantName = postcard::from_bytes(&bytes).expect("decodes");
        assert_eq!(name.as_str(), "Kumo");
    }

    #[test]
    fn hold_consent_is_classified_once_for_both_processes() {
        // The classifier's exhaustive match is what makes a fifth operation a compile error;
        // this pins the four that consent and their neighbors.
        for op in [
            SettingsOp::SetTalkBack(true),
            SettingsOp::SetTalkBack(false),
            SettingsOp::SetShowScreen(true),
            SettingsOp::SetShowScreen(false),
            SettingsOp::SetScreenHolds(true),
            SettingsOp::SetScreenHolds(false),
            SettingsOp::InstallVoice(VoicePart::SpokenReplies),
            SettingsOp::InstallVoice(VoicePart::SpokenRepliesMultilingual),
        ] {
            assert!(op.changes_hold_consent(), "{op:?}");
        }
        for op in [
            SettingsOp::InstallVoice(VoicePart::SpeechInput),
            SettingsOp::InstallVoice(VoicePart::SpokenRepliesGpu),
            SettingsOp::RemoveVoice(VoicePart::SpokenReplies),
            SettingsOp::CancelVoiceInstall,
            SettingsOp::SetHoldToTalk(false),
            SettingsOp::LoadSpeechInput,
            SettingsOp::SetSpokenLanguage(SpokenLanguage::Spanish),
        ] {
            assert!(!op.changes_hold_consent(), "{op:?}");
        }
    }
}
