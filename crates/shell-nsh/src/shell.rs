//! What the shell knows of the link and its own windows, and decides from them. No `NativeShell`
//! name appears here, so it is tested without the framework; `platform` runs it on the engine
//! thread.

use std::cell::Cell;
use std::fmt;
use std::future::{Future, Pending, poll_fn};
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime};

use async_channel::{Receiver, RecvError, Sender, TryRecvError};
use kumochi_protocol::geometry::ReleasePointer;
use kumochi_protocol::message::{
    AppearanceSettings, CaptureFor, ControlToBrain, DataToShell, DockPosition, ErrorKey, GestureId,
    HeldScreen, LeaseGeneration, ModelChoice, Phase, RunId, RunOrigin, SettingsOp, SettingsView,
    ThreadId,
};
use kumochi_render::Event as StageEvent;
use kumochi_scene::text::Bounded;
use kumochi_scene::theme::Theme;
use kumochi_shell_core::app_switch::Over;
use kumochi_shell_core::chat_notice::Source;
pub(crate) use kumochi_shell_core::escape::EscapeAsk;
use kumochi_shell_core::escape::{Escape, Panel, SpeechEscapeOwner};
use kumochi_shell_core::input::TalkHeld;
use kumochi_shell_core::input::shortcut::binding::Listener;
use kumochi_shell_core::key_paste::{Attempt, KeyWriteResult};
use kumochi_shell_core::link::{
    DrawingText, LinkEvent, LinkHandle, LinkState, Refusal as LinkRefusal, Session, batch, policy,
    scene_naming,
};
use kumochi_shell_core::onboarding::{NameAdvance, ThisRun, Welcome};
use kumochi_shell_core::platform::clipboard::KeyClipboardResult;
use kumochi_shell_core::platform::screen_watch::{Changed, Unstarted};
use kumochi_shell_core::presence::dock::{Dock, Shown};
use kumochi_shell_core::presence::exclusion::machine::{Error, Slot};
use kumochi_shell_core::presence::geometry::Position;
#[cfg(test)]
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::kumo::task::Attention;
use kumochi_shell_core::presence::kumo::{Facts, Run, Voice};
use kumochi_shell_core::presence::navigation::SettingsTarget;
use kumochi_shell_core::presence::role::{Capability, Report, Role};
use kumochi_shell_core::presence::surface::{
    Binding, Failure, Op, Outcome, Receipt, Request, SurfaceId,
};
use kumochi_shell_core::presence::wanted::{
    Event as SurfaceEvent, Front, Generation, Landing, PeekEvent, Primary, Tab, WindowReport,
};
use kumochi_shell_core::presenter::{Completion, Naming, Refuser, owner};
use kumochi_shell_core::runs::{Models, Registration, RunTail};
use kumochi_shell_core::settings::{AppearanceChange, Save, Settings, Update, VoiceModels};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::Connected;
use kumochi_shell_core::voice::gates::CutView;
use kumochi_shell_core::voice::level::VoiceLevel;
use kumochi_shell_core::voice::{FailureReason, Offer as ScreenOffer, Stamp};

use super::backstop::{Backstop, Order};
use super::capture::{
    Answer, Ask, Capture, Held, Op as CaptureOp, Refusal, Reply, Route as Toward, Stand,
};
use crate::drawing::{
    Anchor, Bound, DismissChoice, DismissOffer, DismissSample, Drawings, Driver, Events,
    ReleaseTarget, SavedDrawingNotice,
};
use crate::platform::erase::{Page, Press, Screen};
use crate::platform::shortcut::{
    Event as ShortcutEvent, Lease as ShortcutLease, PairedLease, Section as ShortcutSection,
    keys_wired_for,
};
use crate::platform::welcome_view::WelcomeInput;
use crate::platform::{
    EscapeSource, Grants as _, Host as _, Keys as _, Login as _, LoginState, Os, Timers, Watch as _,
};
use crate::ui::theme::Backdrop;

/// How long a request that asks the UI thread for something new, a bind or a place, waits for its
/// answer, and how long a quit waits for the binding's retire; an undo, a hide or a retire, has no
/// deadline. Sized from the backstop's grace, which keeps about 1.8 s spare past the link's quit
/// and `NativeShell`'s quit hooks: a quit's one retire fits in it.
// shortcut: a budget, not a measured bound: no UI-thread round trip has been measured; the native
// session measures the bind's before anything relies on this number.
pub(crate) const ANSWER: Duration = Duration::from_secs(1);

/// How long a held recovery waits for a dock the system hid to show again: a display change's
/// burst of notices, and the one `Place` asked back, with room to spare.
// shortcut: a budget, not a measured bound: no display change has been timed; time a hotplug on
// the Mac before relying on this number.
const PLACED_BACK_BY: Duration = Duration::from_secs(10);

/// Kumo's facts as the pump tells the root.
pub(crate) use kumochi_shell_core::presence::kumo::Told;

/// The turns the pump takes in one poll before it returns once, already woken, so the engine polls
/// its other tasks (an answer's waiter, a close press, the quit) before more of a backlog: one for
/// each route, so with two routes a poll takes at most two of the link's 256-event batches, or one
/// and a native event; the drawing's stage route makes it three.
const TURNS: usize = 2;

/// What the root does after an event.
#[derive(Debug)]
pub(crate) enum Act {
    /// A connection is open, so the start or attempt limit is off.
    Opened,
    /// The connection was lost and the link is trying again: with no flag, re-arm the limit.
    Reconnecting,
    /// The link won't come back, or never started: quit.
    Quit,
    /// A scoped tray Quit on this connected generation.
    TrayQuit(u64),
    /// An erase this shell asked for may be recorded: end for the fresh shell the brain starts,
    /// without Quit.
    Restart,
    /// The mailbox refused a scene refusal, so the connection is sealed here: end it off the
    /// engine thread, and the link reconnects.
    End(LinkHandle, Session),
    Preview(LinkHandle, Session, voice_settings::PreviewCommand),
    /// The tray shows Retry for the failed link, so the attempt limit waits for the user.
    Waiting,
    /// The user picked Retry: ask the link off the engine thread, since a retry already pending
    /// logs.
    Retry(LinkHandle),
}

/// What the user picked from the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Open,
    Position(DockPosition),
    Retry(u64),
    /// The peek's Esc control as it was shown, while Windows refuses plain Esc with a drawing shown.
    Escape(Escape),
    Window(Tab),
    /// The tray's Settings item, at the destination it names.
    Settings(SettingsTarget),
    Quit,
}

#[path = "shell/copy.rs"]
mod copy;
pub(crate) use copy::{Hint, PeekCopy};
#[path = "shell/announce.rs"]
mod announce;
pub(crate) use announce::Announcement;
#[path = "shell/about.rs"]
mod about;
#[path = "shell/chat.rs"]
pub(crate) mod chat;
#[path = "shell/check.rs"]
mod check;
pub(crate) use check::{CheckEvent, CheckView};
#[path = "shell/connections.rs"]
pub(crate) mod connections;
#[path = "shell/erase.rs"]
mod erase;
#[path = "shell/escape.rs"]
mod escape;
#[path = "shell/general.rs"]
mod general;
pub(crate) use general::{TaskbarAttempt, TaskbarRefresh};
#[path = "shell/grants.rs"]
mod grants;
pub(crate) use grants::{GrantPress, Visit};
#[path = "shell/hold.rs"]
mod hold;
#[path = "shell/panel_placement.rs"]
mod panel_placement;
pub(crate) use hold::{Join, Listen, MicEvent};
#[path = "shell/peek.rs"]
pub(crate) mod peek;
#[path = "shell/perch.rs"]
mod perch;
#[path = "shell/pointer.rs"]
pub(crate) mod pointer;
#[path = "shell/privacy.rs"]
mod privacy;
#[path = "shell/pull.rs"]
pub(crate) mod pull;
#[path = "shell/reply.rs"]
mod reply;
#[path = "shell/seat.rs"]
pub(crate) mod seat;
#[path = "shell/tray.rs"]
pub(crate) mod tray;
#[path = "shell/voice_settings.rs"]
pub(crate) mod voice_settings;
#[path = "shell/welcome.rs"]
mod welcome;
pub(crate) use peek::{DockGeometry, Presentation, Reopen};

/// What reaches the pump beside the link: the UI thread's answers, their deadlines, the bound
/// window's end, and the quit.
pub(crate) enum NativeEvent {
    ArmDismissal {
        opening: u64,
        serial: u64,
    },
    ConfirmDismissal {
        opening: u64,
        serial: u64,
        offer: Arc<DismissOffer>,
        choice: DismissChoice,
    },
    DismissEscape(u64),
    Chat(chat::Visit, chat::Input),
    /// The Tasks tab of `Visit`'s host.
    Tasks(chat::Visit, chat::TasksInput),
    /// The message box on the Chat tab of `Visit`'s host.
    Compose(chat::Visit, chat::compose::Input),
    /// A file window's answer.
    ImagePicked(
        kumochi_shell_core::attach::AttachId,
        chat::attach::FilePicked,
    ),
    /// A picked file was sealed, or why it wasn't.
    ImageSealed(
        kumochi_shell_core::attach::AttachId,
        Result<kumochi_shell_core::attach::Attachment, kumochi_shell_core::attach::SealError>,
    ),
    /// Physical placement read back by the UI thread, or no confirmed line.
    DockPlaced(Option<DockGeometry>),
    /// A confirmed placement pass of the dock, whose window the drawing host sits behind.
    Anchored(Anchor),
    BarReleased {
        stamp: u64,
        from: Position,
        position: DockPosition,
    },
    Pointer(PeekEvent),
    /// A press on Kumo that asks for a pull: its stamp while it lasts, the perch and the point.
    GrabKumo(std::sync::Weak<u64>, pull::Origin, [i32; 2]),
    /// A step of the pull that stamp admitted.
    Pull(u64, pointer::PullInput),
    /// The window that pull would drop him on, for the label to name; none over nothing.
    KumoOffer(u64, Option<perch::Offer>),
    /// Where he sits now, after his host moved; none once that seat is over.
    Perched(Option<seat::Perched>),
    /// The name of the app he was dropped on as that seat began at this revision.
    KumoApp(u64, kumochi_protocol::message::AppName),
    PeekClicked,
    Fullscreen(Primary),
    /// The process of the window now in front and when that was seen: once at the start, then as
    /// it changes.
    Front(u32, Instant),
    /// The UI thread answered a request.
    Receipt(Receipt),
    /// A request's answer was due: whatever is still out by now has failed.
    Due,
    /// The UI thread saw the bound marker's window or the dock's proxy destroyed: that surface is
    /// gone for good.
    Destroyed(SurfaceId),
    /// The one quit was admitted: the drawing host retires for the last time, and the pump drops
    /// this once its retire is answered.
    QuitBegun(Sender<()>),
    /// The one quit began: the binding retires, and the pump drops this once nothing is owed.
    Quitting(Sender<()>),
    /// The user picked from the tray.
    Picked(Pick),
    /// The tray answered the offer `id`: whether its menu can show Retry.
    Offered {
        id: u64,
        shown: bool,
    },
    /// The tray's icon was refused or couldn't come back: its fixed line to log.
    TrayLost(&'static str),
    /// The tray's menu failed: its fixed line to log.
    Noted(&'static str),
    Taskbar(
        TaskbarAttempt,
        kumochi_shell_core::settings::TaskbarApplication,
    ),
    TaskbarRefreshed(TaskbarAttempt, TaskbarRefresh),
    /// The one explicit request to type: the typing panel opens, if it can.
    OpenTyping,
    /// The last run left the window open and this start brings it back, once it can open.
    ReopenWindow,
    /// A press in the app window.
    Erase(Press),
    Connections(connections::Host, connections::Input),
    /// A paste's clipboard read returned from the blocking pool.
    KeyClipboard(Attempt, KeyClipboardResult),
    /// A paste's staged write returned from the blocking pool.
    KeyWritten(KeyWriteResult),
    /// The permissions backend's report.
    Grant(crate::platform::GrantReport),
    /// Not now, pressed on the helper beside System Settings for that attempt.
    GrantNotNow(kumochi_shell_core::grants::AttemptId),
    MicrophoneObserved(u64, voice_settings::Observation),
    MicrophonePrivacy(u64, voice_settings::PrivacyLaunch),
    /// Which of About's documents are there to open.
    Documents([bool; crate::platform::settings_view::Document::ALL.len()]),
    /// The system didn't open a document.
    DocumentFailed,
    /// The sign-in entry as the system read it back, and whether it refused the change asked.
    Login(Option<LoginState>, bool),
    /// The profile's folder wasn't there to open, or the system didn't open it.
    ProfileFolderFailed,
    PreviewSubmitted(voice_settings::PreviewReceipt),
    Welcome {
        window: u64,
        generation: u64,
        step: Welcome,
        input: WelcomeInput,
    },
    TrayClicked,
    TrayMenu(crate::platform::TrayAnchor),
    Tray(tray::Reply),
    /// The typing panel reported on one of its openings.
    Typing(TypingEvent),
    Window(WindowEvent),
    /// The dock's keys, from the `stamp`th keys made on the UI thread.
    Keys {
        stamp: u64,
        effect: KeyEffect,
    },
    /// A step of the held talk chord for the pump's hold owner, under the link and choice its
    /// keys saw; the target is the pump's.
    Hold {
        stamp: Stamp,
        key: HoldKey,
    },
    /// Plain Esc's own lease, apart from the keys (the Mac's pointer), told its `Escape` press or
    /// `EscapeRefused`: no keys' stamp orders it, and a lost chord leaves it working.
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "Windows' plain Esc is its keys', told as `Keys`")
    )]
    PlainEscape(KeyEffect),
    /// The dock's keys couldn't be armed, and why. Plain Esc goes with them only where it is their
    /// own registration (`EscapeSource::Keys`).
    KeysLost(KeysLoss),
    /// What the root heard of the admitted hold's microphone.
    Mic(MicEvent),
    /// What the root heard of Welcome's microphone check.
    Check(CheckEvent),
    Shortcut(ShortcutEvent),
    /// Whether `VoiceOver` is running, which only the Mac reports: at its watch, then each change.
    #[cfg_attr(
        not(any(target_os = "macos", test)),
        expect(dead_code, reason = "only the Mac reports VoiceOver")
    )]
    VoiceOver(bool),
    /// The UI thread's answer to one of the capture exclusion's asks.
    Exclusion(Answer),
    Display(Changed),
    WatchStarted {
        lease: LeaseGeneration,
        started: Result<(), Unstarted>,
    },
    ScreenWoke,
    /// Time passed: something due may now be, from any of the pump's clocks.
    Tick,
    /// A scheduled pump wake for this instant: an early wake may re-arm its matching deadline.
    Woke(Instant),
    /// The richest backdrop the system can draw now: Blurred on Windows 11 with transparency
    /// effects on.
    Drawable(Backdrop),
    /// The scene palette of the look as shown, Match system resolved.
    Palette(Arc<Theme>),
    /// A drawing's preparation finished off the engine thread.
    Prepared(Box<Completion>),
}

impl fmt::Debug for NativeEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DockPlaced(_) => "DockPlaced",
            Self::Anchored(_) => "Anchored",
            Self::BarReleased { .. } => "BarReleased",
            Self::Pointer(_) => "Pointer",
            Self::GrabKumo(..) => "GrabKumo",
            Self::Pull(..) => "Pull",
            Self::KumoOffer(..) => "KumoOffer",
            Self::Perched(_) => "Perched",
            Self::PeekClicked => "PeekClicked",
            Self::Fullscreen(_) => "Fullscreen",
            Self::Front(..) => "Front",
            Self::Receipt(_) => "Receipt",
            Self::Due => "Due",
            Self::Destroyed(_) => "Destroyed",
            Self::QuitBegun(_) => "QuitBegun",
            Self::Quitting(_) => "Quitting",
            Self::Picked(_) => "Picked",
            Self::Offered { .. } => "Offered",
            Self::TrayLost(_) => "TrayLost",
            Self::Noted(_) => "Noted",
            Self::Taskbar(..) => "Taskbar",
            Self::TaskbarRefreshed(..) => "TaskbarRefreshed",
            Self::OpenTyping => "OpenTyping",
            Self::ReopenWindow => "ReopenWindow",
            Self::Erase(_) => "Erase",
            Self::Connections(_, _) => "Connections",
            Self::KeyClipboard(..) => "KeyClipboard",
            Self::KeyWritten(_) => "KeyWritten",
            Self::Grant(_) => "Grant",
            Self::GrantNotNow(_) => "GrantNotNow",
            Self::MicrophoneObserved(..) => "MicrophoneObserved",
            Self::MicrophonePrivacy(..) => "MicrophonePrivacy",
            Self::Documents(_) => "Documents",
            Self::DocumentFailed => "DocumentFailed",
            Self::Login(..) => "Login",
            Self::ProfileFolderFailed => "ProfileFolderFailed",
            Self::PreviewSubmitted(..) => "PreviewSubmitted",
            Self::Chat(_, _) => "Chat",
            Self::Tasks(_, _) => "Tasks",
            Self::Compose(_, _) => "Compose",
            Self::ImagePicked(..) => "ImagePicked",
            Self::ImageSealed(..) => "ImageSealed",
            Self::Welcome { .. } => "Welcome",
            Self::TrayClicked => "TrayClicked",
            Self::TrayMenu(_) => "TrayMenu",
            Self::Tray(_) => "Tray",
            Self::Typing(_) => "Typing",
            Self::Window(_) => "Window",
            Self::Keys { .. } => "Keys",
            Self::Hold { .. } => "Hold",
            Self::PlainEscape(_) => "PlainEscape",
            Self::KeysLost(_) => "KeysLost",
            Self::Mic(_) => "Mic",
            Self::Check(_) => "Check",
            Self::Shortcut(_) => "Shortcut",
            Self::VoiceOver(_) => "VoiceOver",
            Self::Exclusion(_) => "Exclusion",
            Self::Display(_) => "Display",
            Self::ArmDismissal { .. } => "ArmDismissal",
            Self::ConfirmDismissal { .. } => "ConfirmDismissal",
            Self::DismissEscape(_) => "DismissEscape",
            Self::WatchStarted { .. } => "WatchStarted",
            Self::ScreenWoke => "ScreenWoke",
            Self::Tick => "Tick",
            Self::Woke(_) => "Woke",
            Self::Drawable(_) => "Drawable",
            Self::Palette(_) => "Palette",
            Self::Prepared(_) => "Prepared",
            Self::KumoApp(..) => "KumoApp",
        })
    }
}

/// What the dock's keys tell the pump: no key, layout or content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyEffect {
    /// A double tap: the typing panel opens.
    OpenInput,
    CheckedOpen(ShortcutLease),
    /// A hold took its chord Esc; with no microphone here, it collects nothing.
    Recognized(GestureId),
    CheckedHold(ShortcutLease, GestureId),
    /// A hold was recognized with no connection ready for it: no Esc, microphone or gesture.
    HoldUnheard,
    /// A hold ended, released or cancelled.
    Ended(GestureId),
    /// Plain Esc, held for a drawing, was pressed; `Panel` when the typing panel was in front.
    Escape(SpeechEscapeOwner),
    /// Windows refused plain Esc for a drawing (`true`), or it is held or given back.
    EscapeRefused(bool),
}

/// What the dock's keys tell the pump's hold owner of a held talk chord.
pub(crate) enum HoldKey {
    /// The chord's keys went down under this offer, if any.
    Warm {
        gesture: GestureId,
        qpc: u64,
        offer: Option<ScreenOffer>,
    },
    /// The hold was recognized and took the talk Esc, its generation the owner's to start or
    /// retire; or it armed none and took no Esc. `checked` is the shortcut lease it was heard
    /// under, if any.
    Recognized {
        gesture: GestureId,
        generation: Result<
            kumochi_shell_core::platform::microphone::Generation,
            kumochi_shell_core::platform::microphone::MicError,
        >,
        qpc: u64,
        checked: Option<ShortcutLease>,
        /// Where the pointer was, which a screen hold's line starts from.
        pointer: Option<ReleasePointer>,
        /// The cut run, whether its blockers were read, and the offer at the original key-down.
        cut: Option<(kumochi_protocol::message::RunId, bool, Option<ScreenOffer>)>,
    },
    End {
        gesture: GestureId,
        cancelled: bool,
        /// The native edge, before this event waited on the pump's route.
        released_at: Instant,
        qpc: u64,
        /// Where the pointer was as the keys came up; none for an end the keys didn't see.
        pointer: Option<ReleasePointer>,
        /// The chord's keys still down through the release, which the screen watch ignores.
        held: TalkHeld,
        /// Read in the layout still in front, with the talk Esc trusted once it went back: only then
        /// may the release show the screen.
        continuous: bool,
    },
    /// No gesture is engaged any more.
    Disengaged,
}

/// The dock's keys as the pump follows them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct KeysRole {
    /// The newest keys heard from; an older one's effects are stale.
    stamp: u64,
    /// Its hold whose keys are down.
    current: Option<GestureId>,
    state: KeysState,
}

impl KeysRole {
    /// Whether the keys can still be heard: anything else is final.
    fn heard(&self) -> bool {
        self.state == KeysState::Armed
    }
}

/// Whether the dock's keys are heard, and if not, why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum KeysState {
    #[default]
    Armed,
    /// The build's report doesn't wire the keys: nothing failed, there's no shortcut yet.
    Unwired,
    /// Wired, but refused or lost.
    Lost(KeysLoss),
}

/// Why wired keys can't be heard: a permission the user can still grant, or anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeysLoss {
    /// The system's permission to hear the keyboard isn't granted, or was taken back.
    NotGranted,
    /// The keys couldn't be made, or stopped and couldn't start again.
    Failed,
}

/// Plain Esc for a shown drawing as the pump follows it, apart from the keys: a system can give it
/// without the permission the hold chord needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EscapeRole {
    /// Whose registration it is.
    source: EscapeSource,
    /// Not wired, or lost with the keys that held it: final.
    failed: bool,
    /// What plain Esc was last asked.
    ask: EscapeAsk,
    /// The system refused that ask's hold.
    refused: bool,
}

/// What the typing panel reports, each for the opening it served, so one for an older opening
/// changes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TypingEvent {
    /// It is visible.
    Shown(u64),
    /// It took the foreground, and Windows reads it back in front.
    Activated(u64),
    /// It couldn't be identified, shown or activated, so it closed.
    Refused(u64),
    /// The checked shortcut lost its lease before the panel owned anything to hide.
    Unstarted(u64),
    /// The native dock rejected the site's permit without admitting glass.
    PlacementChanged(u64),
    /// It lost the foreground.
    Deactivated(u64, Front),
    /// Escape in the panel, not consumed by a focused control.
    Escape(u64),
    Settings(u64, SettingsPress),
    /// The retiring window no longer owns pixels, including during its closing fade.
    Hidden(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SettingsPress {
    Appearance {
        generation: u64,
        change: AppearanceChange,
    },
    Voice {
        generation: u64,
        press: crate::platform::settings_view::VoicePress,
    },
    General {
        generation: u64,
        press: crate::platform::settings_view::GeneralPress,
    },
    Privacy {
        generation: u64,
        press: crate::platform::settings_view::PrivacyPress,
    },
    /// A press on the Shortcut section's permission row.
    Grant { generation: u64, press: GrantPress },
    /// Settings › Models' chip and picker.
    Pick {
        generation: u64,
        input: crate::platform::shell::chat::pick::PickInput,
    },
    /// Settings › Models' own model server.
    Local {
        generation: u64,
        press: kumochi_shell_core::settings::LocalPress,
    },
    /// One of About's documents, to open in the system's viewer.
    OpenDocument {
        generation: u64,
        document: crate::platform::settings_view::Document,
    },
    /// Delete everything's final button, under the erase opening its dialog was made for.
    ConfirmErase { opening: u64, models: Models },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WindowEvent {
    Open(u64, Tab),
    Back(Generation, Tab),
    Settings(Generation, SettingsPress),
    Escape(Generation),
    /// The user pressed the window's close; the hide result follows separately.
    Close(Generation),
    /// The generation's intent has ended, but withdrawal of its host is not proved.
    HideUnconfirmed(Generation),
    Report(Generation, WindowReport),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WindowAsk {
    Show {
        generation: Generation,
        landing: Landing,
    },
    ShowFromMenu {
        generation: Generation,
        landing: Landing,
    },
    RestoreShortcut {
        generation: Generation,
        landing: Landing,
        lease: PairedLease,
    },
    Hide(Generation),
}

/// Whether the hold a capture is for was admitted as a screen hold, or a typed send's check
/// asked for the screen.
#[derive(Clone, Copy)]
enum Admission {
    /// Only the tests ask for a capture no hold admitted.
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "every capture here is a screen hold's release")
    )]
    NoVoiceOwner,
    Screen(TalkHeld, Option<ReleaseTarget>),
    /// A typed send's: no talk key is down through it.
    Typed,
}

/// Where a capture's watch is, with the ticket of the hold's release it answers, if any: each
/// ticket lives in one phase, and the watch's one exit answers it.
enum WatchPhase {
    Covering(TalkHeld, Option<hold::HoldCover>),
    Starting(Option<hold::HoldWatch>),
    Listening,
}

/// Kinds only: a ticket carries where the pointer went.
impl fmt::Debug for WatchPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (phase, ticket) = match self {
            Self::Covering(_, ticket) => ("Covering", ticket.is_some()),
            Self::Starting(ticket) => ("Starting", ticket.is_some()),
            Self::Listening => ("Listening", false),
        };
        f.debug_struct(phase).field("ticket", &ticket).finish()
    }
}

impl WatchPhase {
    /// The gesture whose release the phase's ticket answers.
    fn gesture(&self) -> Option<GestureId> {
        match self {
            Self::Covering(_, ticket) => ticket.as_ref().map(hold::HoldCover::gesture),
            Self::Starting(ticket) => ticket.as_ref().map(hold::HoldWatch::gesture),
            Self::Listening => None,
        }
    }
}

#[derive(Debug)]
struct ReleaseWatch {
    lease: LeaseGeneration,
    input: CaptureFor,
    display: Changed,
    unchanged: Unchanged,
    phase: WatchPhase,
    target: Option<ReleaseTarget>,
}

/// What says the screen hasn't changed since a release, chosen once per release.
#[derive(Debug)]
enum Unchanged {
    /// shortcut: a refusing shell has no presenter, so its release watch starts and stops the
    /// sources on a bit of its own; this arm goes when drawings are on in every build (OSC-956).
    Own(Changed),
    /// The presenter owns the sources and the watch; the release watch only reads it.
    Presenter,
}

impl Unchanged {
    /// The release watch is over: a bit of the shell's own says so, and the presenter's watch
    /// outlives it.
    fn lapse(&self) {
        if let Self::Own(changed) = self {
            changed.set();
        }
    }
}

#[derive(Debug)]
pub(crate) enum WatchAsk {
    Start {
        lease: LeaseGeneration,
        held: TalkHeld,
        changed: Changed,
    },
    Stop,
}

/// What the shell asks of the typing panel, each for one opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TypingAsk {
    /// Open against the dock placed at `position`, then take the foreground once.
    Open { opening: u64, position: Position },
    OpenShortcut {
        opening: u64,
        position: Position,
        shortcut: PairedLease,
    },
    Back {
        opening: u64,
        position: Position,
        tab: Tab,
    },
    /// Open on the New task box, inside the shortcut's lease when one is live.
    NewTask {
        opening: u64,
        position: Position,
        shortcut: Option<PairedLease>,
    },
    /// Hide, giving the foreground back first only for `restore`.
    Hide { opening: u64, restore: bool },
}

/// A request for the UI thread, with its deadline when it asks for something new.
#[derive(Debug)]
pub(crate) struct Post {
    pub(crate) request: Request,
    pub(crate) due: Option<Instant>,
}

/// What the pump hands the root beside its acts.
#[derive(Debug)]
pub(crate) enum Next {
    DismissAvailable(bool),
    DismissOffer(u64, Option<DismissOffer>),
    /// The picker's choice took nothing: it opens again on what is up now.
    DismissAgain {
        opening: u64,
        serial: u64,
        offer: Option<DismissOffer>,
    },
    DismissEscape(u64),
    ChatChanged,
    /// What the Tasks tab shows changed.
    Tasks(chat::tasks::Cards),
    /// The pump's answer to a task's rename: why nothing was sent, or none to close the editor.
    Renamed(
        kumochi_protocol::message::ThreadId,
        Option<kumochi_shell_core::strings::Text>,
    ),
    /// The message box's answer to one of its sends, or words to give back.
    Compose(chat::compose::Told),
    /// What the message box shows from the pump changed.
    Composer(Box<chat::compose::Composer>),
    /// Open the file window over the box's host, which answers with [`NativeEvent::ImagePicked`].
    PickImage(kumochi_shell_core::attach::AttachId),
    /// Read and seal a picked file, which answers with [`NativeEvent::ImageSealed`].
    SealImage(chat::attach::SealImage),
    DockPlaced(Option<DockGeometry>),
    Present(Presentation),
    PeekCopy(PeekCopy),
    /// Replay did not need a placement; return any released preview to its saved place.
    SettleBar(u64),
    /// A request for the UI thread.
    Post(Post),
    /// Open one of About's documents.
    Document(crate::platform::settings_view::Document),
    /// Read the system's sign-in entry, after making it `On` or `Off` when one is asked.
    Login(Option<crate::platform::LoginChange>),
    /// Open the profile's folder in the system's file manager.
    ProfileFolder,
    /// The bind's first final outcome, for its log line.
    Bound(Verdict),
    /// The binding ended with its marker's window or its proxy while no bind was out, for its log
    /// line.
    Destroyed,
    /// Offer the tray's Retry, with the id its answer carries, or withdraw it (`None`).
    Offer(Option<u64>),
    Tray(tray::Ask),
    /// Give back the foreground the tray menu kept for a window that won't open.
    TrayGiveBack,
    /// A request for the typing panel.
    Typing(TypingAsk),
    TypingPlaced(
        TypingAsk,
        kumochi_shell_core::presence::stage::admission::Permit,
    ),
    Window(WindowAsk),
    /// The start that owns the instance and an open profile reads the window the last run left
    /// open, once, and answers [`NativeEvent::ReopenWindow`] when the system brings it back.
    ReadKeptWindow,
    /// Keep whether the window is open, for the next start to bring back; a quit keeps the last.
    KeepWindow(bool),
    /// A fixed line to log off the engine thread.
    Note(&'static str),
    /// One of the capture exclusion's asks, with the receipt it carries.
    Exclusion(Ask, Option<Held>),
    Watch(WatchAsk),
    /// Tell the pump `Tick` at this instant.
    Wake(Instant),
    /// What Kumo shows changed.
    Kumo(Told),
    /// Only the mounted body's accepted press may take the native pointer and plain Esc.
    CapturePull(u64, LinkHandle),
    /// The pending hold's level, which Kumo follows while it listens, or a silent one once no hold
    /// is pending.
    Heard(VoiceLevel),
    /// The shortcut's chord went down: a hold or a double tap may open the peek next.
    ChordDown,
    /// Have a screen reader say this, from the dock's window.
    Announce(Announcement),
    /// The richest backdrop the system can draw changed.
    Drawable(Backdrop),
    /// What the app window shows changed.
    Screen(Screen),
    Connections(Box<connections::Projection>),
    CopyConnectionCode(connections::Challenge),
    /// Capture the paste's clipboard read now and run it off the UI thread.
    ReadKey(connections::ReadKey),
    /// Write the paste's staged chunks off the UI thread.
    WriteKey(connections::WriteKey),
    Microphone(voice_settings::Work),
    /// Carry out the permissions machine's effect.
    Grant(kumochi_shell_core::grants::Effect),
    /// Where System Settings' window is for the open attempt's helper, or nowhere to show.
    GrantAnchor(
        kumochi_shell_core::grants::AttemptId,
        Option<kumochi_shell_core::grants::place::Area>,
    ),
    /// The open attempt's periodic read, run only while its helper still shows.
    GrantPoll(
        kumochi_shell_core::grants::AttemptId,
        kumochi_shell_core::grants::Grant,
        kumochi_shell_core::grants::ReadId,
    ),
    Shortcut(ShortcutSection),
    /// Hold plain Esc for a shown drawing, or give it back.
    Escape(EscapeAsk),
    /// Give the talk Esc back if this hold's keys still hold it.
    TalkEscape(GestureId),
    /// Watch the admitted hold's started microphone.
    Listen(Box<Listen>),
    /// Forward the microphone's packets and await its receipt.
    Join(Box<Join>),
    /// Watch Welcome's microphone check.
    Check(crate::platform::check_source::CheckAsk),
    /// The current brain's confirmed appearance choices.
    Appearance(AppearanceSettings),
    /// Apply the confirmed taskbar choice on the UI thread, answering this attempt.
    Taskbar(TaskbarAttempt, Session),
}

/// What an event owes the root beyond its one answer, in order.
#[derive(Debug)]
enum Owed {
    Act(Act),
    Next(Next),
}

/// The tray's Retry while the link has failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Offer {
    None,
    /// A cold start's stopped link waits for the dock's placement to ask the tray.
    Placing,
    /// Asked of the tray, which answers by `ANSWER`.
    Asked(u64),
    /// The tray shows it, so the shell waits for the user.
    Shown(u64),
    /// Picked: the link tries again, and another pick does nothing.
    Retrying,
}

/// How the bind ended, as the reducer decided it, once: its log line's fixed `kind`, and `ms`, the
/// whole milliseconds from the ask to the decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub(crate) kind: &'static str,
    pub(crate) ms: u64,
}

/// What the shell does with scene traffic.
enum Scenes {
    /// No drawing surface, only where the platform wires no Drawing role: each frame's credit, and
    /// a refusal of the scene a call draws on.
    Refused(Refuser),
    /// The drawing owner, which every platform wiring the Drawing role starts before it links.
    Drawn(Box<Drawings>),
}

/// The refuser's state, or only that the drawing owner is in place.
impl std::fmt::Debug for Scenes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refuser) => f.debug_tuple("Refused").field(refuser).finish(),
            Self::Drawn(_) => f.write_str("Drawn"),
        }
    }
}

/// The link and the shell's windows as this shell follows them, owned by the root's pump alone.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is its own fact, and `delete_everything` is the platform's capability"
)]
pub(crate) struct Shell {
    link: LinkHandle,
    pulls: pull::KumoPull,
    /// The open connection; every grant and refusal goes through it.
    session: Option<Session>,
    scenes: Scenes,
    dismissal_sample: Option<(DismissSample, Option<bool>)>,
    dismissal_available: bool,
    panel_placement: Option<panel_placement::PendingPanel>,
    /// The draw-timing fixture's question, until it is asked.
    fixture: Option<&'static str>,
    /// The default model sent on each open connection, for a brain started on the drawing replay
    /// ([`crate::platform::Host::replay_model`]).
    replay: Option<ModelChoice>,
    /// The connection whose answer to [`Self::replay`] the draw-timing fixture waits for: a turn
    /// doesn't wait for a model change still in flight. A refusal releases the question too (the
    /// brain's as an error then its answer, the link's as nothing owed), and it then starts no run.
    replay_owed: Option<u64>,
    /// Asked to quit: final.
    quit: bool,
    /// The hidden main window, bound as the dock's surface.
    dock: Binding,
    /// Where the dock goes, asked of the bound window.
    placing: Dock,
    peek: Option<peek::Peek>,
    /// The begun quit's wait, which ends when this drops: once the binding is settled.
    quitting: Option<Sender<()>>,
    /// When the bind was asked.
    asked: Option<Instant>,
    /// The bind's outcome, until the pump hands it on.
    decided: Option<Verdict>,
    /// The binding ended with its window while no bind was out, until the pump hands it on.
    ended: bool,
    /// The brain's settings as the shell last heard them, and the position saves it sent.
    prefs: Settings,
    taskbar: general::Taskbar,
    shortcut: ShortcutSection,
    /// `VoiceOver` is running, as the Mac last said.
    voice_over: bool,
    attention: Attention,
    copy: copy::Key<'static>,
    drawing_turn_notice: Option<(ThreadId, Text)>,
    drawing_notice_run: Option<RunId>,
    saved_drawing_notice: SavedDrawingNotice,
    /// Whether the view's peek is open, so each opening is announced once.
    voice: announce::PeekVoice,
    voice_models: VoiceModels,
    devices: voice_settings::Devices,
    sample: voice_settings::Sample,
    check: check::CheckOwner,
    /// The permission rows and their one attempt.
    grants: kumochi_shell_core::grants::Grants,
    /// The open attempt's press, and the page and section that drew it.
    pressed: Option<grants::Pressed>,
    /// How many attempts ended allowed, and the last one's grant, for the rows that announce it.
    allowed: (u64, Option<kumochi_shell_core::grants::Grant>),
    /// The link's state as its events last told it.
    linked: LinkState,
    /// The link's reason, read once as it last reported Failed.
    failed: Option<LinkRefusal>,
    /// The failed link's recovery the pump serves after the link's channel ended.
    recovery: Recovery,
    /// Kumo's facts as the root last heard them.
    kumo: Told,
    /// The hold whose level the root last heard, if one was pending.
    heard: Option<GestureId>,
    offer: Offer,
    tray: tray::Tray,
    /// The last offer's id.
    offers: u64,
    keys: KeysRole,
    plain_escape: EscapeRole,
    /// The speech lease, as Kumo's voice and Esc's stop read it.
    speech: escape::Speech,
    /// The pending hold, its notice and its gates.
    hold: hold::HoldOwner,
    screen_seen: (u64, u64),
    screen_publish: bool,
    /// The capture exclusion's lease; this shell's one request for it is refused.
    capture: Capture,
    watch: Option<ReleaseWatch>,
    display: Option<Changed>,
    /// The other app in front, which any drawing on screen is shown over.
    over: Over,
    watch_failed: bool,
    /// The input counter a screen release is stamped with after its cover; none leaves every
    /// hold voice only.
    counter: Option<fn() -> i64>,
    /// The richest backdrop the system can draw, as the root was last told; it starts at Solid.
    drawable: Backdrop,
    owed: Vec<Owed>,
    /// Both Chat hosts' history and the one run owner, including Delete everything's admission.
    pub(crate) chat: chat::Chat,
    /// The app window's page.
    page: Page,
    onboarding_run: ThisRun,
    welcome_finish: welcome::FinishOffer,
    welcome_name_advance: NameAdvance,
    /// Settings › Models' picker, while it's open, and the host and view it was opened from.
    settings_picker: Option<(
        voice_settings::Admission,
        kumochi_shell_core::picker::Picker,
    )>,
    /// What the root was last told the app window shows.
    screen: Screen,
    connections: connections::Mounted,
    /// Whether this shell takes a confirmation: the platform's [`Host::DELETE_EVERYTHING`], which
    /// the tests set themselves.
    delete_everything: bool,
    /// This build offers a model server on this computer; only a test turns it on.
    local_chat: bool,
    /// The opening a confirmation is taken for now, and the last one issued.
    opening: Option<u64>,
    openings: u64,
    /// The app window the page is shown in: [`Screen::window`].
    window: u64,
    /// What the last Clear of Kumo's chat came to, until the next Settings visit.
    clear_said: Option<Text>,
    /// Open when Windows starts, as the system's entry last read.
    login: crate::platform::settings_view::LoginDisplay,
    /// The profile's folder didn't open, until the next press or Settings visit.
    folder_failed: bool,
    /// The documents the platform found to open, and whether the last one failed to, until the
    /// next Settings visit.
    about: crate::platform::settings_view::AboutDisplay,
}

impl Shell {
    #[cfg(test)]
    pub(crate) fn new(link: LinkHandle) -> Self {
        Self::reopening(link, Reopen::Unread)
    }

    /// A shell that starts from `reopen`, on a system that brings an app's windows back after a
    /// relaunch or one that never does, whatever this one does.
    #[cfg(test)]
    pub(crate) fn reopening(link: LinkHandle, reopen: Reopen) -> Self {
        let mut shell = Self::with_chat(link, chat::Chat::default(), CutView::default());
        shell.peek = Some(peek::Peek::new(reopen));
        shell
    }

    fn with_chat(link: LinkHandle, chat: chat::Chat, cuts: CutView) -> Self {
        let prefs = Settings::default();
        let grants = Self::usable_grants(Os::GATED, Os::REPORT);
        let shortcut = ShortcutSection::project(&prefs.shortcut, KeysState::Armed)
            .granting(grants.row(kumochi_shell_core::grants::Grant::Keys));
        Self {
            link,
            pulls: pull::KumoPull::default(),
            session: None,
            scenes: Scenes::Refused(Refuser::default()),
            dismissal_sample: None,
            dismissal_available: false,
            panel_placement: None,
            fixture: None,
            replay: Os::replay_model(),
            replay_owed: None,
            quit: false,
            dock: Binding::new(Slot::Dock),
            placing: Dock::new(ANSWER),
            peek: Some(peek::Peek::new(
                if <Os as crate::platform::Panels>::POPOUT_CAN_REOPEN {
                    Reopen::Unread
                } else {
                    Reopen::Never
                },
            )),
            quitting: None,
            asked: None,
            decided: None,
            ended: false,
            prefs,
            shortcut,
            voice_over: false,
            attention: Attention::default(),
            copy: copy::Key::default(),
            drawing_turn_notice: None,
            drawing_notice_run: None,
            saved_drawing_notice: SavedDrawingNotice::Unseen,
            voice: announce::PeekVoice::default(),
            voice_models: Os::VOICE_MODELS,
            taskbar: general::Taskbar::with_setter(Os::SET_TASKBAR),
            devices: voice_settings::Devices::for_host(),
            sample: voice_settings::Sample::default(),
            check: check::CheckOwner::default(),
            grants,
            pressed: None,
            allowed: (0, None),
            linked: Told::UNLINKED.facts.link,
            failed: None,
            recovery: Recovery::Unheld,
            kumo: Told::UNLINKED,
            heard: None,
            offer: Offer::None,
            tray: tray::Tray::default(),
            offers: 0,
            keys: KeysRole::default(),
            plain_escape: EscapeRole::default(),
            speech: escape::Speech::default(),
            hold: hold::HoldOwner::sharing(cuts),
            screen_seen: (0, 0),
            screen_publish: false,
            capture: Capture::default(),
            watch: None,
            display: None,
            over: Over::new(std::process::id()),
            watch_failed: false,
            counter: Os::RELEASE_COUNTER,
            drawable: Backdrop::Solid,
            owed: Vec::new(),
            chat,
            page: Page::Hidden,
            onboarding_run: ThisRun::Owed,
            welcome_finish: welcome::FinishOffer::Idle,
            welcome_name_advance: NameAdvance::default(),
            settings_picker: None,
            screen: Screen::default(),
            connections: connections::Mounted::default(),
            delete_everything: Os::DELETE_EVERYTHING,
            local_chat: kumochi_protocol::constants::LOCAL_CHAT,
            opening: None,
            openings: 0,
            window: 0,
            clear_said: None,
            login: crate::platform::settings_view::LoginDisplay {
                offered: Os::LOGIN,
                ..Default::default()
            },
            folder_failed: false,
            about: crate::platform::settings_view::AboutDisplay::default(),
        }
    }

    /// The same shell with the drawing owner in place of the refuser.
    #[cfg(test)]
    pub(crate) fn drawing(link: LinkHandle, drawings: Drawings) -> Self {
        Self {
            scenes: Scenes::Drawn(Box::new(drawings)),
            ..Self::new(link)
        }
    }

    /// Runs `then` on the drawing owner's port, if this shell has one, and hands the root what it
    /// asked. A pair it sealed, or dropped because the link had closed it, is lost here as the
    /// refuser's seal is.
    fn drive<R>(&mut self, then: impl FnOnce(&mut Driver<'_>) -> R) -> Option<R> {
        let paired = self.session.is_some();
        let Scenes::Drawn(drawings) = &mut self.scenes else {
            return None;
        };
        let out = then(&mut Driver {
            link: &self.link,
            session: &mut self.session,
            prefs: &self.prefs,
            drawings,
            saved_drawing_notice: &mut self.saved_drawing_notice,
        });
        let asks = drawings.take_watch_asks();
        let acts: Vec<Act> = drawings.take_acts().collect();
        let told: Vec<_> = drawings.take_told().collect();
        for ask in asks {
            self.owed.push(Owed::Next(Next::Watch(ask)));
        }
        let sealed = acts.iter().any(|act| matches!(act, Act::End(..)));
        if sealed || paired && self.session.is_none() {
            self.pair_lost();
        }
        self.owed.extend(acts.into_iter().map(Owed::Act));
        for (session, sent) in told {
            self.hold.sent(session, sent);
        }
        Some(out)
    }

    /// The session is gone: nothing more is credited, refused or drawn for it.
    fn forget_scenes(&mut self) {
        if let Scenes::Refused(refuser) = &mut self.scenes {
            refuser.disconnected();
        }
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        self.drive(|driver| driver.ended());
    }

    /// A hold or a run started: the drawing stage, if this shell draws, makes its device now.
    fn wake_stage(&mut self) {
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.wake();
        }
    }

    /// One of the drawing stage's events; its warm, or its stop, may be what the replay's question
    /// waits for.
    pub(crate) fn stage(&mut self, event: StageEvent) {
        self.stage_at(event, Instant::now());
    }

    fn stage_at(&mut self, event: StageEvent, now: Instant) {
        self.drive(|driver| driver.stage(event));
        self.clear_left_over(now);
        self.settle_picture(now);
        self.follow_panel_placement(now);
        self.ask_fixture();
    }

    /// Takes down what was on screen when the last app switch was seen, a frame's receipt that
    /// comes after the switch included.
    fn clear_left_over(&mut self, now: Instant) {
        if self.drive(|driver| driver.preview_left_over()) == Some(true) {
            self.hide_drawing(None);
        }
        if self.drive(|driver| driver.leaves_over()) == Some(true) {
            let chat = self.chat.clone();
            self.drive(|driver| owner::clear_left_over(driver, &mut chat.runs_mut(), now));
        }
    }

    /// The drawing stage's route ended.
    pub(crate) fn stage_ended(&mut self) {
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        self.drive(|driver| driver.stage_ended());
        self.settle_picture(Instant::now());
        self.ask_fixture();
    }

    /// The drawing's deadline came.
    pub(crate) fn due(&mut self, now: Instant) {
        let notice = self.saved_drawing_notice;
        self.drive(|driver| driver.due(now));
        if notice != self.saved_drawing_notice {
            self.tell_kumo(now);
        }
        self.settle_picture(now);
        self.follow_panel_placement(now);
    }

    /// What the drawing is owed after an event; the deadline to wake it at.
    pub(crate) fn drawn(&mut self) -> Option<Instant> {
        // Before the host settles, so a still its owner may no longer show never reaches it.
        self.follow_preview();
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "the method's path fixes the driver's lifetime before the borrow names it"
        )]
        let at = self.drive(|driver| driver.settle());
        at.flatten()
            .into_iter()
            .chain(self.follow_panel_placement(Instant::now()))
            .chain(self.picture_due())
            .min()
    }

    fn fine_drawing_wait(&self, at: Instant) -> bool {
        match &self.scenes {
            Scenes::Drawn(drawings) => {
                self.frozen_picture_pending()
                    || drawings.fine_deadline(self.session.as_ref().map(Session::generation))
                        == Some(at)
            }
            Scenes::Refused(_) => false,
        }
    }

    /// Settles the stage's events the pump took but won't apply.
    fn drain(&mut self, events: &Events) {
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.drain(events);
        }
    }

    /// Asks the UI thread to bind the hidden main window as the dock's surface, if `report` has
    /// a backend for its role; otherwise nothing is asked, ever. A missing keys backend leaves
    /// the dock and shortcut editor unwired, not failed.
    pub(crate) fn start(&mut self, report: Report, now: Instant) -> Option<Post> {
        if !keys_wired_for(report) {
            self.keys.state = KeysState::Unwired;
            self.grants = Self::usable_grants(Os::GATED, report);
            self.shortcut = ShortcutSection::project(&self.prefs.shortcut, self.keys.state)
                .voicing(self.voice_over);
        }
        self.plain_escape.failed |= report.get(Role::Escape) != Capability::Available;
        self.watch_failed |= report.get(Role::Pointer) != Capability::Available;
        let request = self.dock.bind(report, now.checked_add(ANSWER)?).ok()?;
        self.asked = Some(now);
        Some(self.post(request))
    }

    /// The connection's settings came with the dock's saved position: the dock goes there once
    /// its window is bound, and shows nothing before.
    pub(crate) fn settings(&mut self, position: Position, now: Instant) -> Option<Post> {
        let request = self.placing.want(position, &mut self.dock, now)?;
        Some(self.post(request))
    }

    /// Applies one native event at `now`, and says what to ask the UI thread next. A quit stops
    /// the placing, so a placement out ends and nothing more is asked, and retires the binding at
    /// once, behind whatever is already posted; the retire hides the dock and drops its proxy. Its
    /// wait ends once nothing is bound, out or owed. The event that ends the bind still out decides
    /// its outcome: `done` only as it binds, `late` once it is due, else the failure it answered or
    /// `gone` for its window's destruction; a bind the quit retires first decides none.
    #[expect(clippy::too_many_lines, reason = "one arm per native event")]
    pub(crate) fn native(&mut self, event: NativeEvent, now: Instant) -> Option<Post> {
        let out = self.dock.due();
        let decides = !matches!(
            event,
            NativeEvent::Quitting(_) | NativeEvent::QuitBegun(_) | NativeEvent::Anchored(_)
        );
        let mut answered = None;
        if (self.inert() || matches!(self.page, Page::Welcome(_)))
            && matches!(
                event,
                NativeEvent::OpenTyping
                    | NativeEvent::TrayClicked
                    | NativeEvent::PeekClicked
                    | NativeEvent::Pointer(PeekEvent::HoverEntered | PeekEvent::BarTapped)
                    | NativeEvent::Keys {
                        effect: KeyEffect::OpenInput
                            | KeyEffect::CheckedOpen(_)
                            | KeyEffect::Recognized(_)
                            | KeyEffect::CheckedHold(..)
                            | KeyEffect::HoldUnheard,
                        ..
                    }
            )
        {
            return None;
        }
        let next = match event {
            NativeEvent::Chat(visit, input) => {
                self.chat_input(visit, input);
                None
            }
            NativeEvent::Tasks(visit, input) => {
                self.tasks_input(visit, input, now);
                None
            }
            NativeEvent::Compose(visit, input) => {
                self.compose(&visit, input, now);
                None
            }
            NativeEvent::ImagePicked(id, answer) => {
                self.image_picked(id, answer);
                None
            }
            NativeEvent::ImageSealed(id, sealed) => {
                self.image_sealed(id, sealed);
                None
            }
            NativeEvent::Erase(press) => {
                self.erase_pressed(press, now);
                None
            }
            NativeEvent::Connections(host, input) => {
                self.connections_input(host, input, now);
                None
            }
            NativeEvent::KeyClipboard(at, result) => {
                self.key_clipboard(at, result, now);
                None
            }
            NativeEvent::KeyWritten(result) => {
                self.key_written(&result, now);
                None
            }
            NativeEvent::MicrophoneObserved(ticket, observation) => {
                self.microphone_observed(ticket, observation);
                None
            }
            NativeEvent::MicrophonePrivacy(ticket, result) => {
                self.microphone_privacy_result(ticket, result);
                None
            }
            NativeEvent::Documents(shipped) => {
                self.about.shipped = shipped;
                None
            }
            NativeEvent::DocumentFailed => {
                self.about.failed = true;
                None
            }
            NativeEvent::Login(state, refused) => {
                self.login.state = state;
                self.login.busy = None;
                self.login.refused = refused;
                self.login.unread = state.is_none();
                None
            }
            NativeEvent::ProfileFolderFailed => {
                self.folder_failed = true;
                None
            }
            NativeEvent::Taskbar(attempt, result) => {
                self.taskbar_answered(attempt, result);
                None
            }
            NativeEvent::TaskbarRefreshed(attempt, refresh) => {
                self.taskbar_refreshed(attempt, refresh);
                None
            }
            NativeEvent::PreviewSubmitted(receipt) => {
                self.preview_submitted(receipt);
                None
            }
            NativeEvent::Shortcut(event) => {
                self.shortcut_heard(event);
                None
            }
            NativeEvent::Grant(report) => {
                self.grant_told(report);
                None
            }
            NativeEvent::GrantNotNow(id) => {
                self.grant_helper_dismissed(id);
                None
            }
            NativeEvent::VoiceOver(running) => {
                self.voice_over = running;
                None
            }
            NativeEvent::Welcome {
                window,
                generation,
                step,
                input,
            } => {
                self.welcome_pressed(window, generation, step, input);
                None
            }
            NativeEvent::DockPlaced(geometry) => {
                self.recovery_placed(geometry, now);
                self.pulls.placed(geometry, now);
                // On the way out nothing is asked: the quit retires the dock.
                if self.quitting_or_restarting() {
                    self.placing.stop();
                }
                // A dock the system dropped is asked back to its place: nobody chose to hide it.
                let back = geometry
                    .is_none_or(|g| g.preview.is_none())
                    .then(|| {
                        let shown = geometry.map_or(Shown::Uncertain, |g| Shown::At(g.position));
                        self.placing.refreshed(shown, &mut self.dock, now)
                    })
                    .flatten();
                let paintable = geometry.is_none_or(|g| {
                    g.panel
                        .is_none_or(|id| self.panel().is_some_and(|panel| panel.opening.id() == id))
                });
                if geometry.is_none() || (paintable && !self.quit && !self.dock.settled()) {
                    self.owed.push(Owed::Next(Next::DockPlaced(geometry)));
                    self.voice.placed(geometry.as_ref());
                }
                if let Some(peek) = &mut self.peek {
                    let event = peek.placed(geometry);
                    self.surface(event, now);
                }
                if let Some(g) = geometry {
                    self.drive(|driver| driver.docked(g));
                } else {
                    if let Some(opening) = self.waiting_panel() {
                        self.typed(TypingEvent::Refused(opening), now);
                    }
                    self.cancel_panel_placement();
                    self.drive(|driver| driver.anchored(None));
                }
                back
            }
            NativeEvent::Anchored(anchor) => {
                self.drive(|driver| driver.anchored(Some(anchor)));
                None
            }
            NativeEvent::QuitBegun(proved) => {
                let released = self.grants_quit();
                self.owed.extend(
                    released
                        .into_iter()
                        .map(|effect| Owed::Next(Next::Grant(effect))),
                );
                self.voice.quit();
                self.quit_pull(now);
                self.drive(|driver| driver.quit(proved));
                None
            }
            NativeEvent::Receipt(receipt) => {
                answered = Some(receipt.outcome);
                if matches!(
                    receipt.outcome,
                    Outcome::Failed(Failure::Refused | Failure::Gone)
                ) {
                    self.lose_offer();
                }
                let bound = self.dock.receipt(receipt, now);
                let next = bound.or_else(|| self.placing.receipt(receipt, &mut self.dock, now));
                self.offer_where_placed();
                next
            }
            NativeEvent::Due => {
                let next =
                    (self.dock.overdue(now)).or_else(|| self.placing.overdue(&mut self.dock, now));
                self.offer_where_placed();
                next
            }
            NativeEvent::Destroyed(surface) => {
                self.capture.revoke();
                answered = Some(Outcome::Failed(Failure::Gone));
                let settled = self.dock.destroyed(surface);
                if settled {
                    self.placing.stop();
                    self.voice.placed(None);
                }
                self.ended |= settled && out.is_none();
                self.lose_offer();
                if settled {
                    self.lose_recovery();
                }
                None
            }
            NativeEvent::Quitting(told) => {
                self.quitting = Some(told);
                if self.recovery.held() {
                    self.recovery = Recovery::Ended;
                }
                self.voice.quit();
                self.offer = Offer::None;
                self.placing.stop();
                self.capture.revoke();
                // Its hide goes right behind the retire, both ahead of the quit's barrier.
                let hides = self.close_surfaces();
                self.owed
                    .extend(hides.into_iter().flatten().map(Owed::Next));
                self.dock.retire()
            }
            NativeEvent::Picked(pick) => self.picked(pick, now),
            NativeEvent::BarReleased {
                from,
                position,
                stamp,
            } => {
                let current = self.peek.is_some()
                    && self.panel().is_none()
                    && !self.dock.settled()
                    && self.placing.accepts_release(from);
                let place = current
                    .then(|| self.picked(Pick::Position(position), now))
                    .flatten();
                if place.is_none() {
                    self.owed.push(Owed::Next(Next::SettleBar(stamp)));
                }
                place
            }
            NativeEvent::Offered { id, shown } => {
                if self.offer == Offer::Asked(id) {
                    if shown {
                        self.offer = Offer::Shown(id);
                        self.owed.push(Owed::Act(Act::Waiting));
                    } else {
                        self.lose_offer();
                    }
                }
                None
            }
            NativeEvent::TrayLost(note) => {
                self.owed.push(Owed::Next(Next::Note(note)));
                self.lose_offer();
                None
            }
            NativeEvent::Noted(note) => {
                self.owed.push(Owed::Next(Next::Note(note)));
                None
            }
            NativeEvent::Pointer(event) => {
                self.surface(SurfaceEvent::Peek(event), now);
                None
            }
            NativeEvent::GrabKumo(press, origin, at) => press
                .upgrade()
                .and_then(|press| self.grab_kumo(*press, origin, at, now)),
            NativeEvent::Pull(stamp, input) => self.pulled(stamp, input, now),
            NativeEvent::KumoOffer(stamp, offer) => {
                self.pulls.offered(stamp, offer);
                None
            }
            NativeEvent::Perched(seat) => {
                self.pulls.perched(seat, now);
                None
            }
            NativeEvent::KumoApp(seat, app) => {
                self.pulls.named(seat, app);
                None
            }
            NativeEvent::PeekClicked => {
                self.surface(SurfaceEvent::PeekClicked, now);
                None
            }
            NativeEvent::Fullscreen(primary) => {
                self.surface(SurfaceEvent::Fullscreen(primary), now);
                None
            }
            NativeEvent::Front(process, at) => {
                if self.over.front(process) {
                    let chat = self.chat.clone();
                    self.drive(|driver| owner::app_switched(driver, &mut chat.runs_mut(), at, now));
                    self.clear_left_over(now);
                }
                None
            }
            NativeEvent::OpenTyping => {
                self.surface(SurfaceEvent::DoubleTap, now);
                None
            }
            NativeEvent::ReopenWindow => {
                if let Some(peek) = &mut self.peek
                    && peek.reopen == Reopen::Asked
                {
                    peek.reopen = Reopen::Owed;
                }
                None
            }
            NativeEvent::TrayClicked => {
                self.surface(SurfaceEvent::TrayClicked, now);
                None
            }
            NativeEvent::TrayMenu(at) => {
                self.ask_tray_menu(at);
                None
            }
            NativeEvent::Tray(reply) => self.tray_reply(reply, now),
            NativeEvent::Typing(event) => self.typed(event, now),
            NativeEvent::Window(event) => self.window_event(event, now),
            NativeEvent::Keys { stamp, effect } => {
                self.keyed(stamp, effect, now);
                None
            }
            NativeEvent::ArmDismissal { opening, serial } => {
                let offer = self.dismissal_connection(opening).and_then(|connection| {
                    self.drive(|driver| driver.drawings.offer_dismissal(connection))
                        .flatten()
                });
                self.owed
                    .push(Owed::Next(Next::DismissOffer(serial, offer)));
                None
            }
            NativeEvent::ConfirmDismissal {
                opening,
                serial,
                offer,
                choice,
            } => {
                let refused = self.dismissal_connection(opening).and_then(|connection| {
                    self.drive(|driver| {
                        let refused = driver.dismiss(&offer, choice, now).err()?;
                        let offer = driver.drawings.offer_dismissal(connection);
                        Some(offer.map(|offer| offer.after(refused)))
                    })
                    .flatten()
                });
                if let Some(offer) = refused {
                    self.owed.push(Owed::Next(Next::DismissAgain {
                        opening,
                        serial,
                        offer,
                    }));
                }
                None
            }
            NativeEvent::DismissEscape(serial) => {
                self.owed.push(Owed::Next(Next::DismissEscape(serial)));
                None
            }
            NativeEvent::PlainEscape(effect) => {
                self.plain_escaped(effect, now);
                None
            }
            NativeEvent::Hold { stamp, key } => {
                self.hold_key(stamp, key, now);
                None
            }
            NativeEvent::Mic(event) => {
                self.hold_mic(event, now);
                None
            }
            NativeEvent::Check(event) => {
                self.check_heard(event);
                None
            }
            NativeEvent::KeysLost(loss) => {
                self.screen_publish = true;
                self.keys.state = KeysState::Lost(loss);
                self.plain_escape.failed |= self.plain_escape.source == EscapeSource::Keys;
                let serial = self.prefs.shortcut.route().serial;
                self.prefs
                    .check_shortcut(serial, Listener::Unavailable, |_, _| false);
                self.keys.current = None;
                self.hold_cancel();
                self.capture.revoke();
                None
            }
            NativeEvent::Display(display) => {
                self.screen_publish = true;
                self.capture.revoke();
                // A display placed again changed the screen under any marks, whatever it reads now.
                if self.display.replace(display).is_some() {
                    self.stop_line();
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method's path fixes the driver's lifetime before the borrow names it"
                    )]
                    self.drive(|driver| driver.marks_changed());
                }
                self.drive(|driver| {
                    driver.drawings.display_generation =
                        driver.drawings.display_generation.wrapping_add(1);
                    driver.marks_display();
                });
                None
            }
            NativeEvent::WatchStarted { lease, started } => {
                if let Some(watch) = &mut self.watch
                    && watch.lease == lease
                    && let WatchPhase::Starting(ticket) = &mut watch.phase
                {
                    let (ticket, input) = (ticket.take(), watch.input);
                    watch.phase = WatchPhase::Listening;
                    // Only sources gone for good take the screen from later holds.
                    self.watch_failed |= started == Err(Unstarted::Gone);
                    self.screen_publish |= self.watch_failed;
                    let ready = started
                        .map_err(|unstarted| match unstarted {
                            Unstarted::NotNow => FailureReason::ScreenWatchNotReady,
                            Unstarted::Gone => FailureReason::ScreenWatchNotStarted,
                        })
                        .and_then(|()| {
                            (self.watch.as_ref())
                                .map_or(Err(FailureReason::ScreenWatchNotStarted), |watch| {
                                    self.watch_current(watch, now)
                                })
                        });
                    if ready.is_err() {
                        self.capture.revoke();
                    }
                    if let Some(ticket) = ticket {
                        self.hold_watched(ticket, ready, now);
                    }
                    if let CaptureFor::Turn(turn) = input {
                        self.typed_watched(turn, lease, ready.is_ok(), now);
                    }
                }
                None
            }
            NativeEvent::ScreenWoke => {
                #[expect(
                    clippy::redundant_closure_for_method_calls,
                    reason = "the method's path fixes the driver's lifetime before the borrow names it"
                )]
                self.drive(|driver| driver.source_woke());
                None
            }
            NativeEvent::Drawable(drawable) => {
                // From the first accepted quit the dock draws nothing new; its watch can still be heard.
                let quit = self.quit || self.link.is_quitting() || self.quitting.is_some();
                if !quit && !self.dock.settled() && self.drawable != drawable {
                    self.drawable = drawable;
                    self.owed.push(Owed::Next(Next::Drawable(drawable)));
                }
                None
            }
            NativeEvent::Palette(theme) => {
                if let Scenes::Drawn(drawings) = &mut self.scenes {
                    drawings.palette(theme);
                }
                None
            }
            NativeEvent::Exclusion(mut answer) => {
                // Refusing a show or hiding a pop-out does not prove the native window is gone.
                if answer.reply == Reply::Read(None)
                    && match answer.ask.slot {
                        Slot::Text => self.panel().is_some_and(|panel| panel.shown),
                        Slot::Threads => self.expects_window_binding(),
                        Slot::Kumo => self.pulls.away(),
                        _ => false,
                    }
                {
                    answer.reply = Reply::Failed;
                }
                // His window's end frees its slot, but he still shows in one: another, uncovered.
                let uncovered = (answer.ask.slot, answer.ask.op)
                    == (Slot::Kumo, CaptureOp::Exclude)
                    && answer.reply == Reply::Gone
                    && self.pulls.away();
                self.capture.answered(answer, now);
                if uncovered {
                    self.capture.revoke();
                }
                None
            }
            NativeEvent::Tick => {
                self.ticked(now, None);
                None
            }
            NativeEvent::Woke(at) => {
                self.ticked(now, Some(at));
                None
            }
            NativeEvent::Prepared(done) => {
                self.drive(|driver| driver.prepared(*done));
                None
            }
        };
        if decides
            && let (Some(due), Some(asked)) = (out, self.asked)
            && self.dock.due().is_none()
        {
            let kind = match answered {
                Some(outcome) if now < due => answer_kind(outcome),
                _ => "late",
            };
            let ms = now.saturating_duration_since(asked).as_millis();
            self.decided = Some(Verdict {
                kind,
                ms: u64::try_from(ms).unwrap_or(u64::MAX),
            });
        }
        if self.dock.settled() {
            self.quitting = None;
        }
        self.reopen_window(now);
        let post = next.map(|request| self.post(request));
        self.publish_shortcut();
        self.screen_moved();
        self.settle_picture(now);
        self.excluding(now);
        self.hold_settle(now);
        self.tell_kumo(now);
        post
    }

    /// One tick at `now`, from the timer armed for `woke` if it is that timer: the hold's gates,
    /// the capture's deadlines, the drawing's, and a held recovery's bound.
    fn ticked(&mut self, now: Instant, woke: Option<Instant>) {
        self.hold.poke();
        self.capture.tick(now, woke);
        self.surface(SurfaceEvent::Tick, now);
        self.recovery_ticked(now, woke);
        self.welcome_ticked(now, woke);
    }

    /// The peek's line while the answer on screen lost its marks to a changed screen.
    fn marks_line(&self) -> Option<Text> {
        let Scenes::Drawn(drawings) = &self.scenes else {
            return None;
        };
        let shown = self.chat.runs().shown().map(|shown| shown.run);
        drawings.marks_skipped(shown).then_some(Text::MarksSkipped)
    }

    fn drawing_notice(&self, thread: Option<ThreadId>) -> Option<Text> {
        self.session.as_ref().filter(|session| session.open())?;
        if let Some((owner, text)) = self.drawing_turn_notice
            && Some(owner) == thread
        {
            Some(text)
        } else {
            (self.saved_drawing_notice == SavedDrawingNotice::Showing)
                .then_some(Text::SavedDrawingRejected)
        }
    }

    fn reset_drawing_notices(&mut self) {
        self.drawing_turn_notice = None;
        self.drawing_notice_run = None;
        self.saved_drawing_notice = SavedDrawingNotice::Unseen;
    }

    /// Tells the root Kumo's facts when what it holds changes. A completion's hop or a reply's
    /// Done window ends with no event, so its facts go with what follows them and when: the view's
    /// presenter wakes for that deadline, and the pump arms nothing for Kumo. A speech lease's end
    /// moves while the speaker plays, so it isn't one: the pump wakes at it and reads it again.
    fn tell_kumo(&mut self, now: Instant) {
        self.read_speech(now);
        let glance = copy::Glance::read(self.session.as_ref(), &self.prefs);
        let speaking = self.speaking(now);
        let live = match self.linked {
            LinkState::Failed | LinkState::StoreFull | LinkState::Busy => Facts {
                run: match self.kumo.at(now).run {
                    failed @ Run::Failed(_) => failed,
                    _ => Run::Failed(now),
                },
                ..Facts::READY
            },
            link => Facts {
                link,
                voice: if speaking.is_some() {
                    Voice::Speaking
                } else if glance.voice_off() {
                    Voice::Off
                } else {
                    Voice::On
                },
                run: (self.hold.failed(now)).map_or(Facts::READY.run, |(at, _)| Run::Failed(at)),
                listening: matches!(
                    self.hold.state.status,
                    Some(Text::HoldListening | Text::HoldNearLimit)
                ),
                ..Facts::READY
            },
        };
        let wall = SystemTime::now();
        let view = self.attention.project(live, now, wall);
        let runs = self.chat.runs();
        let playing = speaking
            .filter(|_| live.voice == Voice::Speaking)
            .map(|(run, _)| run);
        let facts = runs.kumo_reply_expression(view.facts, playing, now);
        // A hop hides the reply's expression, so at most one of the two ends is ahead.
        let then = view
            .hop_ends
            .or_else(|| runs.reply_expression_ends(&facts))
            .map(|end| (end, self.attention.project(live, end, wall).facts));
        drop(runs);
        let told = Told { facts, then };
        if self.kumo.settled(now) != told {
            self.kumo = told;
            self.owed.push(Owed::Next(Next::Kumo(told)));
        }
        // One clone of the gate owner's level as it begins, a hold's or Welcome's check's, and a
        // silent level once it ends, however.
        let owner = (self.hold.state.pending.as_ref())
            .map(|hold| (hold.token().gesture(), hold.level()))
            .or_else(|| self.check.heard());
        if owner.map(|(gesture, _)| gesture) != self.heard {
            self.heard = owner.map(|(gesture, _)| gesture);
            let level = owner.map_or_else(VoiceLevel::default, |(_, level)| level.clone());
            self.owed.push(Owed::Next(Next::Heard(level)));
        }
        let stops = self.chat.hold_stops();
        let local = self.chat.runs().answering_locally().map(str::to_owned);
        let key = copy::Key::project(
            view.facts.mood(now),
            view.notice.map(|row| row.title.as_str()),
            view.failure.and_then(|(_, cause)| cause),
            glance,
            self.linked,
            self.failed,
            self.keys,
            self.offer,
            self.hold.failed(now).map(|(_, text)| text),
            self.attention.working(),
        )
        .answered_by(local.as_deref())
        .answer(self.hold.answered.as_ref())
        .glance_line(self.peek_drawing_notice(), self.answer_line())
        .escape(self.escape_control(now), self.escape_held(now))
        .stops(stops.as_deref())
        .on(self.peek.as_ref());
        let event = match (key.status_word(), view.facts.run) {
            (Text::KumoDone, Run::Done(_)) => self
                .session
                .as_ref()
                .zip(view.notice.and_then(|row| row.task?.latest_run))
                .map(|(session, completed)| {
                    announce::StatusEvent::Completion(session.generation(), completed.id)
                }),
            (Text::PeekShortcutFailed, _) => Some(announce::StatusEvent::ShortcutFailed),
            (word, _) if copy::link_failure(word) => Some(announce::StatusEvent::LinkFailure(word)),
            (_, Run::Failed(_)) if key.is_failure() => {
                self.session
                    .as_ref()
                    .zip(view.failure)
                    .map(|(session, (run, _))| {
                        announce::StatusEvent::Failure(session.generation(), run)
                    })
            }
            _ => None,
        };
        let spoken = self.voice.observe(&key, event);
        if let Some(lines) = key.changed(&mut self.copy) {
            self.owed.push(Owed::Next(Next::PeekCopy(lines)));
        }
        if let Some(spoken) = spoken {
            self.owed.push(Owed::Next(Next::Announce(spoken)));
        }
    }

    fn peek_drawing_notice(&self) -> Option<Text> {
        if !self.chat.runs().maintenance_connection() {
            return self.drawing_notice(self.chat.peek_thread());
        }
        None
    }

    /// A tray pick: a position is saved and wanted, a Retry counts only while the tray shows it,
    /// once, and nothing counts after the quit.
    fn picked(&mut self, pick: Pick, now: Instant) -> Option<Request> {
        if self.quit {
            return None;
        }
        match pick {
            Pick::Position(_) if self.inert() => None,
            Pick::Open => {
                if !self.inert() && !matches!(self.page, Page::Welcome(_)) {
                    self.surface(SurfaceEvent::TrayOpen, now);
                }
                None
            }
            Pick::Window(tab) => {
                if !self.inert() && !matches!(self.page, Page::Welcome(_)) {
                    self.surface(SurfaceEvent::OpenWindow(tab), now);
                }
                None
            }
            Pick::Settings(target) => {
                if !self.inert() && !matches!(self.page, Page::Welcome(_)) {
                    self.surface(SurfaceEvent::OpenSettings(target), now);
                }
                None
            }
            Pick::Position(position) => {
                let pair = self.session.as_ref().map(|session| (&self.link, session));
                self.prefs.apply_save(Save::DockPosition(position), pair);
                let choice = self.prefs.dock_position_choice()?;
                self.placing.want(choice.into(), &mut self.dock, now)
            }
            Pick::Retry(id) if self.offer == Offer::Shown(id) => {
                self.offer = Offer::Retrying;
                self.owed.extend([
                    Owed::Act(Act::Retry(self.link.clone())),
                    Owed::Act(Act::Reconnecting),
                    Owed::Next(Next::Offer(None)),
                ]);
                None
            }
            Pick::Escape(shown) if self.escape_control(now) == Some(shown) => {
                self.escape(Panel::Closed, now);
                None
            }
            Pick::Retry(_) | Pick::Escape(_) => None,
            Pick::Quit => {
                self.ask_tray_quit();
                None
            }
        }
    }

    /// An effect from the `stamp`th keys made: newer keys start over, and an older one's
    /// is dropped. This is the keys' role, which hold's keys are down; the hold and its peek are
    /// the hold owner's (`hold.rs`), and its end's capture is refused.
    fn keyed(&mut self, stamp: u64, effect: KeyEffect, now: Instant) {
        let failed = match effect {
            KeyEffect::Escape(_) | KeyEffect::EscapeRefused(_) => self.plain_escape.failed,
            _ => !self.keys.heard(),
        };
        if failed || stamp < self.keys.stamp {
            return;
        }
        if stamp > self.keys.stamp {
            self.keys = KeysRole {
                stamp,
                state: self.keys.state,
                ..KeysRole::default()
            };
            // Newer keys register a plain Esc of their own, not refused yet, where it is theirs.
            if self.plain_escape.source == EscapeSource::Keys {
                self.plain_escape.refused = false;
            }
        }
        match effect {
            KeyEffect::OpenInput => self.surface(SurfaceEvent::DoubleTap, now),
            // A stopped link has no session to check the lease against; the press shows its line.
            KeyEffect::CheckedOpen(_) if self.link_stopped() => {
                self.surface(SurfaceEvent::DoubleTap, now);
            }
            KeyEffect::CheckedOpen(serial) if self.shortcut_current(serial) => {
                self.surface_from_shortcut(SurfaceEvent::DoubleTap, now, Some(serial));
            }
            KeyEffect::Recognized(gesture) => self.keys.current = Some(gesture),
            KeyEffect::CheckedHold(serial, gesture) if self.shortcut_current(serial) => {
                self.keys.current = Some(gesture);
            }
            KeyEffect::Ended(gesture) if self.keys.current == Some(gesture) => {
                self.keys.current = None;
            }
            KeyEffect::Escape(_) | KeyEffect::EscapeRefused(_) => self.plain_escaped(effect, now),
            KeyEffect::HoldUnheard if self.link_stopped() => {
                self.surface(SurfaceEvent::Peek(PeekEvent::Failed(now)), now);
            }
            KeyEffect::Ended(_)
            | KeyEffect::CheckedOpen(_)
            | KeyEffect::CheckedHold(..)
            | KeyEffect::HoldUnheard => {}
        }
    }

    fn dismissal_connection(&self, opening: u64) -> Option<u64> {
        let session = self.session.as_ref().filter(|session| session.open())?;
        (!self.quitting_or_restarting()
            && self
                .display
                .as_ref()
                .is_none_or(|display| !display.is_set())
            && self
                .panel()
                .is_some_and(|panel| panel.activated && panel.opening.id() == opening))
        .then(|| session.generation())
    }

    fn follow_dismissal(&mut self) {
        let panel = self
            .panel()
            .and_then(|panel| self.dismissal_connection(panel.opening.id()));
        let drawing = match (&self.scenes, panel) {
            (Scenes::Drawn(drawings), Some(_)) => Some(drawings),
            _ => None,
        };
        let sample = drawing.and_then(|drawings| drawings.dismissal_sample());
        let previous = self.dismissal_sample;
        if previous.map(|(sample, _)| sample) == sample {
            return;
        }
        self.dismissal_sample = sample.zip(drawing).map(|(sample, drawings)| {
            let display = previous
                .filter(|(old, _)| old.display == sample.display)
                .and_then(|(_, display)| display)
                .or_else(|| drawings.dismissal_display());
            (sample, display)
        });
        let available = matches!(self.dismissal_sample, Some((_, Some(true))))
            && drawing.is_some_and(|drawings| drawings.presenter().has_dismiss_target());
        if std::mem::replace(&mut self.dismissal_available, available) != available {
            self.owed
                .push(Owed::Next(Next::DismissAvailable(available)));
        }
    }

    fn shortcut_current(&self, lease: ShortcutLease) -> bool {
        lease.current()
            && self.session.as_ref().is_some_and(Session::open)
            && self.prefs.shortcut.live(lease.serial)
    }

    fn shortcut_heard(&mut self, event: ShortcutEvent) {
        if self.inert() {
            return;
        }
        match event {
            ShortcutEvent::Act {
                owner,
                serial,
                action,
            } => self.prefs.shortcut.act_from(serial, owner, action),
            ShortcutEvent::Checked(serial, available) => {
                let (link, session) = (&self.link, self.session.as_ref());
                self.prefs.check_shortcut(serial, available, |pair, op| {
                    session.is_some_and(|session| {
                        session.generation() == pair
                            && link.send_control(session, ControlToBrain::Settings(op))
                    })
                });
            }
            ShortcutEvent::Captured(serial, outcome) => {
                self.prefs.shortcut.captured(serial, outcome);
            }
            ShortcutEvent::Practiced(serial, outcome) => {
                self.prefs.shortcut.practiced(serial, outcome);
            }
        }
    }

    fn publish_shortcut(&mut self) {
        if self.inert() || self.quit {
            self.prefs.shortcut.close();
        } else if !self.keys.heard() && self.prefs.shortcut.route().target.live() {
            let serial = self.prefs.shortcut.route().serial;
            self.prefs
                .check_shortcut(serial, Listener::Unavailable, |_, _| false);
        }
        let section = ShortcutSection::project(&self.prefs.shortcut, self.keys.state)
            .voicing(self.voice_over)
            .granting(self.grants.row(kumochi_shell_core::grants::Grant::Keys));
        if section != self.shortcut {
            if section.route != self.shortcut.route {
                ShortcutLease::retire(self.shortcut.route.serial);
            }
            self.shortcut = section;
            self.owed.push(Owed::Next(Next::Shortcut(section)));
        }
    }

    /// The tray can't take the Retry offered or shown any more, so the shell quits.
    fn lose_offer(&mut self) {
        if matches!(
            self.offer,
            Offer::Placing | Offer::Asked(_) | Offer::Shown(_)
        ) {
            let quit = self.ask_quit();
            self.owed.extend(quit.map(Owed::Act));
        }
    }

    fn link_stopped(&self) -> bool {
        matches!(
            self.linked,
            LinkState::Failed | LinkState::StoreFull | LinkState::Busy
        )
    }

    /// Asks the tray to offer Retry, under a fresh id.
    fn ask_offer(&mut self) {
        self.offers += 1;
        self.offer = Offer::Asked(self.offers);
        self.owed.push(Owed::Next(Next::Offer(Some(self.offers))));
    }

    /// A cold start's link stopped before settings said where the dock goes: the bound or
    /// binding dock, never placed, goes to its default place to offer Retry there. One whose
    /// placement already failed can't, and the shell quits as before.
    fn place_for_retry(&mut self) -> bool {
        if self.asked.is_none() || self.dock.settled() || self.placing.shown() != Shown::Hidden {
            return false;
        }
        self.offer = Offer::Placing;
        self.want_saved(Some(DockPosition::default()));
        true
    }

    /// A failed link's recovery, on a link that can't retry: shown where the dock is, or where a
    /// cold dock goes by default, with nothing offered. A dock that can't show it ends the shell.
    /// The recovery is held from here, so a terminal that comes before the link's end ends it too.
    fn show_recovery(&mut self) -> Option<Act> {
        if matches!(self.placing.shown(), Shown::At(_)) {
            self.owed.push(Owed::Act(Act::Waiting));
        } else if !self.place_for_retry() {
            return self.ask_quit();
        }
        self.recovery = Recovery::Held(None);
        None
    }

    /// The link's channel ended: true while the shell holds the failed link's recovery, which the
    /// dock shows, is placed to show, or is waited for to show again, until the user quits. A
    /// terminal seen before, the dock's loss or the native route's end, already ended it.
    fn link_ended(&self) -> bool {
        self.recovery.held()
    }

    /// The held recovery's dock is gone, or stayed hidden to its bound, so nothing shows it: the
    /// shell quits and the pump ends.
    fn lose_recovery(&mut self) {
        if self.recovery.held() {
            self.recovery = Recovery::Ended;
            let quit = self.ask_quit();
            self.owed.extend(quit.map(Owed::Act));
        }
    }

    /// A held recovery's dock shows at `geometry`, or hid, at `now`. One the system hid is still
    /// bound, so it can still show before the deadline, by the place asked back or the next
    /// display change. A second hide doesn't extend the wait. Once due, even a placement quits.
    fn recovery_placed(&mut self, geometry: Option<DockGeometry>, now: Instant) {
        match (self.recovery, geometry) {
            (Recovery::Held(Some(until)), _) if now >= until => self.lose_recovery(),
            (Recovery::Held(None), None) => {
                let until = now + PLACED_BACK_BY;
                self.recovery = Recovery::Held(Some(until));
                self.owed.push(Owed::Next(Next::Wake(until)));
            }
            (Recovery::Held(Some(_)), Some(_)) => self.recovery = Recovery::Held(None),
            _ => {}
        }
    }

    /// A tick at `now`, from the timer armed for `woke` if it is one: a held recovery's dock
    /// still hidden at its bound is lost. Its own wake told before the bound is asked for again.
    fn recovery_ticked(&mut self, now: Instant, woke: Option<Instant>) {
        let Recovery::Held(Some(until)) = self.recovery else {
            return;
        };
        if now >= until {
            self.lose_recovery();
        } else if woke == Some(until) {
            self.owed.push(Owed::Next(Next::Wake(until)));
        }
    }

    /// The native route ended, so a held recovery has nothing left to show it.
    fn natives_ended(&mut self) {
        if self.recovery.held() {
            self.recovery = Recovery::Ended;
        }
    }

    /// The dock placed for Retry offers it, if the link can retry; one that can't be placed ends
    /// the shell.
    fn offer_where_placed(&mut self) {
        if self.offer != Offer::Placing {
            return;
        }
        match self.placing.shown() {
            Shown::At(_) if !self.link.retries() => {
                self.offer = Offer::None;
                self.owed.push(Owed::Act(Act::Waiting));
            }
            Shown::At(_) => self.ask_offer(),
            Shown::Uncertain => self.lose_offer(),
            Shown::Hidden if self.dock.settled() => self.lose_offer(),
            Shown::Hidden => {}
        }
    }

    /// Wants the dock at the saved `position`, if any.
    fn want_saved(&mut self, position: Option<DockPosition>) {
        if let Some(post) =
            position.and_then(|position| self.settings(position.into(), Instant::now()))
        {
            self.owed.push(Owed::Next(Next::Post(post)));
        }
    }

    fn receive_settings(&mut self, generation: u64, view: SettingsView, update: Update) {
        if self.chat.runs().maintenance_connection() {
            return;
        }
        let appearance = view.appearance;
        let pair = self
            .session
            .as_ref()
            .filter(|session| session.open())
            .map(|session| (&self.link, session));
        if self
            .prefs
            .receive_and_replay_dock(pair, generation, view, update)
        {
            self.owed.push(Owed::Next(Next::Appearance(appearance)));
            if let Scenes::Drawn(drawings) = &mut self.scenes {
                drawings.saved_look(appearance.look);
            }
            self.want_saved(self.prefs.dock_position_choice());
            self.profile_opened(generation);
            if let (Some(view), Some(pair)) = (self.prefs.view(), self.session.as_ref()) {
                self.chat.settings(view, pair);
            }
            let now = Instant::now();
            self.sync_welcome(now);
            self.reopen_window(now);
            if let Some(answer) = self.prefs.take_quit_warning_answer() {
                self.quit_warning_answered(generation, answer, now);
            }
            self.sync_taskbar();
            self.screen_recheck();
        }
    }

    /// The binding's retire, for a pump that ends.
    fn retire(&mut self) -> Option<Post> {
        let request = self.dock.retire()?;
        Some(self.post(request))
    }

    /// Begins the capture exclusion's lease for `input`, refused first unless it was `admitted`
    /// as a screen hold or a typed send, and asks the UI thread for its snapshots. The quit refuses it,
    /// and so does a typing panel only asked to open; a shown one is covered with the rest.
    fn request_capture(
        &mut self,
        input: CaptureFor,
        admitted: Admission,
        now: Instant,
    ) -> Result<(), Refusal> {
        let (held, target) = match admitted {
            Admission::Screen(held, target) => (held, target),
            Admission::Typed => (TalkHeld::default(), None),
            Admission::NoVoiceOwner => return Err(Refusal::NoAdmission),
        };
        if self.quit || self.peek.is_none() {
            return Err(Refusal::Quitting);
        }
        // shortcut: the app window isn't one of the exclusion's slots yet, so nothing is captured
        // while it shows; cover it before screen holds are admitted.
        if self.page != Page::Hidden || self.tray.blocks_capture() || self.pulls.blocks_capture() {
            return Err(Refusal::Busy);
        }
        if self.panel_hiding()
            || self.window_hiding()
            || self.panel().is_some_and(|panel| !panel.shown)
            || self.popout().is_some_and(|window| !window.shown)
        {
            return Err(Refusal::TypingChanging);
        }
        if self.popout().is_some() {
            return Err(Refusal::WindowUnproved);
        }
        let Some(display) = self.display.as_ref().filter(|d| !d.is_set()) else {
            return Err(Refusal::NoWatch);
        };
        if self.watch_failed || !self.keys.heard() {
            return Err(Refusal::NoWatch);
        }
        let session = self
            .session
            .as_ref()
            .filter(|s| s.open())
            .map(Session::generation);
        let lease = self.capture.request(session, input, now)?;
        self.watch = Some(ReleaseWatch {
            lease,
            input,
            display: display.clone(),
            unchanged: match self.scenes {
                Scenes::Drawn(_) => Unchanged::Presenter,
                Scenes::Refused(_) => Unchanged::Own(Changed::default()),
            },
            phase: WatchPhase::Covering(held, None),
            target,
        });
        self.excluding(now);
        Ok(())
    }

    /// Whether `watch` still holds and its lease still protects capture, or the first reason
    /// it doesn't.
    fn watch_current(&self, watch: &ReleaseWatch, now: Instant) -> Result<(), FailureReason> {
        self.watch_holds(watch)?;
        let live = self.session.as_ref().is_some_and(|s| {
            self.capture
                .live(s.generation(), watch.input, watch.lease, now)
        });
        if live {
            Ok(())
        } else {
            Err(FailureReason::ScreenLeaseLapsed)
        }
    }

    /// Whether nothing but the capture's own end can end `watch`, or the first thing that
    /// changed, failed or closed.
    fn watch_holds(&self, watch: &ReleaseWatch) -> Result<(), FailureReason> {
        let unchanged = match (&watch.unchanged, &self.scenes) {
            (Unchanged::Own(changed), _) => !changed.is_set(),
            // Before its release starts the watch there is nothing to read.
            _ if matches!(watch.phase, WatchPhase::Covering(..)) => true,
            (Unchanged::Presenter, Scenes::Drawn(drawings)) => {
                drawings.presenter().screen_unchanged()
            }
            (Unchanged::Presenter, Scenes::Refused(_)) => false,
        };
        let lapse = [
            (self.quit, FailureReason::ScreenQuit),
            (self.watch_failed, FailureReason::ScreenWatchNotStarted),
            (!self.keys.heard(), FailureReason::ScreenKeysLost),
            (watch.display.is_set(), FailureReason::ScreenDisplayChanged),
            (
                !unchanged
                    || watch.target.is_some_and(|target| {
                        !matches!(&self.scenes, Scenes::Drawn(drawings) if drawings.release_current(target))
                    }),
                FailureReason::ScreenWatchChanged,
            ),
            (
                !self.session.as_ref().is_some_and(Session::open),
                FailureReason::ScreenSessionClosed,
            ),
        ];
        lapse
            .into_iter()
            .find_map(|(lapsed, reason)| lapsed.then_some(reason))
            .map_or(Ok(()), Err)
    }

    #[cfg(test)]
    fn ready_to_release(&self, lease: LeaseGeneration, now: Instant) -> bool {
        self.watch.as_ref().is_some_and(|watch| {
            watch.lease == lease
                && matches!(watch.phase, WatchPhase::Listening)
                && self.watch_current(watch, now).is_ok()
        })
    }

    /// Moves the watch on: a cover waits while it is acquired, and a granted one stamps its
    /// release and starts the screen watch. Its one exit, once the watch isn't current or its
    /// hold's gesture is over, answers the phase's ticket, stops a started watch and revokes.
    fn advance_watch(&mut self, now: Instant) {
        let Some(mut watch) = self.watch.take() else {
            return;
        };
        let live = (watch.phase.gesture()).is_none_or(|gesture| self.hold.state.live(gesture));
        if live
            && self.watch_holds(&watch).is_ok()
            && matches!(watch.phase, WatchPhase::Covering(..))
            && self.capture.stand() == Stand::Acquiring
        {
            self.watch = Some(watch);
            return;
        }
        let current = if live {
            self.watch_current(&watch, now)
        } else {
            Err(FailureReason::ScreenHoldEnded)
        };
        if current.is_ok() {
            if let WatchPhase::Covering(held, ticket) = watch.phase {
                let ticket = if let Some(ticket) = ticket {
                    let Some(covered) = self.hold_covered(ticket, Ok(watch.lease), now) else {
                        self.fade_picture(watch.input, now);
                        return self.capture.revoke();
                    };
                    Some(covered)
                } else {
                    None
                };
                if let CaptureFor::Turn(turn) = watch.input
                    && !self.typed_covered(turn)
                {
                    return self.capture.revoke();
                }
                match &watch.unchanged {
                    Unchanged::Own(changed) => {
                        let start = WatchAsk::Start {
                            lease: watch.lease,
                            held,
                            changed: changed.clone(),
                        };
                        self.owed.push(Owed::Next(Next::Watch(start)));
                    }
                    Unchanged::Presenter => {
                        let origin = match watch.input {
                            CaptureFor::Gesture(_) => {
                                (ticket.as_ref()).map(|ticket| RunOrigin::Hold {
                                    gesture: ticket.gesture(),
                                })
                            }
                            CaptureFor::Turn(turn) => Some(RunOrigin::Typed { turn }),
                        };
                        let after = self.chat.runs().newest_run();
                        self.drive(|driver| {
                            driver.marks_display();
                            driver.marks_released(origin, watch.lease, after, held, now);
                        });
                    }
                }
                watch.phase = WatchPhase::Starting(ticket);
            }
            self.watch = Some(watch);
            return;
        }
        let started = !matches!(watch.phase, WatchPhase::Covering(..));
        self.fade_picture(watch.input, now);
        match watch.phase {
            WatchPhase::Covering(_, Some(ticket)) => {
                self.hold_covered(ticket, Err(Error::Busy), now);
                // Only an ended hold leaves the wait; its cover goes back though still acquiring.
                if self.capture.stand() == Stand::Acquiring {
                    self.capture.revoke();
                }
            }
            WatchPhase::Starting(Some(ticket)) => self.hold_watched(ticket, current, now),
            _ => {}
        }
        if let CaptureFor::Turn(turn) = watch.input {
            self.typed_uncovered(turn);
        }
        match &watch.unchanged {
            Unchanged::Own(changed) if started => {
                changed.set();
                self.owed.push(Owed::Next(Next::Watch(WatchAsk::Stop)));
            }
            // The presenter's watch outlives the capture, for the marks. A change its sources saw, a
            // failed release, capture or picture, lost keys (`MarksDropped`) and a quit (the presenter's
            // shutdown) each end it.
            Unchanged::Own(_) | Unchanged::Presenter => {}
        }
        if self.capture.stand() == Stand::Granted {
            self.capture.revoke();
        }
    }

    /// Hands the root the capture exclusion's window asks and its next wake, answers the drawing
    /// slot's in place, and tells the brain, once, of a published lease that stopped protecting
    /// capture before its capture ended.
    fn excluding(&mut self, now: Instant) {
        let lapse = self.exclusion_turn(now);
        self.advance_tray(now);
        self.tell_lapse(lapse);
    }

    /// The exclusion's end of every pump turn, after the drawing's settle: what the host owes the
    /// drawing slot, the watch a grant or revoke moves, then the asks, the drawing slot's answered
    /// in place, then the lease the host is counted under and the wake. Says which published lease
    /// lapsed, once.
    fn exclusion_turn(&mut self, now: Instant) -> Option<(u64, LeaseGeneration)> {
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            for bound in drawings.take_bound() {
                match bound {
                    Bound::Bind(lease) => self.capture.bound(lease),
                    Bound::Revoke(lease) => self.capture.revoked(lease),
                    Bound::Gone(host) => self.capture.host_gone(host, now),
                    Bound::Answered(ask, reply) => self.capture.drawing_answered(ask, reply, now),
                }
            }
        }
        self.advance_watch(now);
        self.route_asks(now);
        if let Scenes::Drawn(drawings) = &mut self.scenes {
            drawings.set_lease(self.capture.lease(), now);
        }
        let lapse = self.capture.lapsed(now);
        if let Some(at) = self.capture.wake() {
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
        lapse
    }

    fn tell_lapse(&mut self, lapse: Option<(u64, LeaseGeneration)>) {
        let Some((generation, lease)) = lapse else {
            return;
        };
        let Some(session) = self
            .session
            .as_ref()
            .filter(|s| s.generation() == generation)
        else {
            return;
        };
        if self
            .link
            .send_control(session, ControlToBrain::ExclusionLapsed { lease })
        {
            return;
        }
        // As a scene's refusal: a lapse the brain can't hear ends its connection.
        if let Some(end) = self.end_session() {
            self.owed.push(Owed::Act(end));
        }
    }

    /// Hands the root the window asks and answers the drawing slot's in place, until none is left:
    /// an answer here can ask again, as a refused cover's revoke asks its restores.
    fn route_asks(&mut self, now: Instant) {
        while let Some(route) = self.capture.next() {
            let (ask, host, lease) = match route {
                Toward::Window(ask, held) => {
                    self.owed.push(Owed::Next(Next::Exclusion(ask, held)));
                    continue;
                }
                Toward::Drawing(ask, host, lease) => (ask, host, lease),
            };
            let drawings = match &mut self.scenes {
                Scenes::Drawn(drawings) => Some(drawings),
                Scenes::Refused(_) => None,
            };
            let reply = match (ask.op, drawings, host) {
                (CaptureOp::Snapshot, drawings, _) => {
                    Reply::Read(drawings.and_then(|drawings| drawings.unproved()))
                }
                (_, Some(drawings), Some(host)) => {
                    if drawings.cover(ask, host, lease) {
                        continue;
                    }
                    Reply::Failed
                }
                _ => Reply::Failed,
            };
            self.capture.drawing_answered(ask, reply, now);
        }
    }

    /// The request for the UI thread, with its deadline; a placement, which can make the dock's
    /// proxy, revokes a capture exclusion's lease first.
    fn post(&mut self, request: Request) -> Post {
        if matches!(request.op, Op::Place(_)) {
            self.capture.revoke();
        }
        let due = match request.op {
            Op::Bind => self.dock.due(),
            Op::Place(_) | Op::Hide => self.placing.due(),
            Op::Retire => None,
        };
        Post { request, due }
    }

    /// Applies one event, in the order the link sent it, and says what the root must do.
    #[expect(
        clippy::too_many_lines,
        reason = "the final match names every link event, so a new one needs its disposition"
    )]
    pub(crate) fn apply(&mut self, event: LinkEvent) -> Option<Act> {
        // Capture bookkeeping runs before the event is handled: ask whether a new event needs it.
        match &event {
            LinkEvent::State(_) => self.capture.revoke(),
            LinkEvent::CaptureDone {
                generation,
                capture_for,
            }
            | LinkEvent::CaptureFailed {
                generation,
                capture_for,
                ..
            } => self.capture.finished(*generation, *capture_for),
            _ => {}
        }
        // A lost hold reads the target the box shows before `Runs` forget the pair's main chat.
        if !self.quit && matches!(event, LinkEvent::State(_)) {
            self.chat.forget_unconfirmed();
            self.hold_lost();
        }
        self.erase_heard(&event);
        if self.quit {
            self.excluding(Instant::now());
            return None;
        }
        self.connections_heard(&event);
        match event {
            LinkEvent::State(_) => self.hold_cancel(),
            LinkEvent::Connected(ref session) => self.hold_connected(session),
            LinkEvent::RunState {
                phase: Phase::Thinking | Phase::Answering,
                ..
            } => self.wake_stage(),
            LinkEvent::Settings {
                generation,
                answer: true,
                ..
            } if self.replay_owed == Some(generation) => self.replay_owed = None,
            // Whether the brain takes a hold's screen now, on this pair only.
            LinkEvent::ScreenHolds {
                generation,
                ref state,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                let turned_off = {
                    let mut runs = self.chat.runs_mut();
                    let before = runs.holds_turned_off();
                    runs.set_screen_holds(state.clone());
                    !before && runs.holds_turned_off()
                };
                if turned_off {
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method's path fixes the driver's lifetime before the borrow names it"
                    )]
                    self.drive(|driver| driver.marks_off());
                }
            }
            LinkEvent::ScreenOfferAnswered {
                generation,
                ref state,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.open() && session.generation() == generation) =>
            {
                let target = self.chat.screen_request_target(&self.prefs);
                let turned_off = {
                    let mut runs = self.chat.runs_mut();
                    let before = runs.holds_turned_off();
                    runs.screen_answered(generation, target, state.clone(), Instant::now());
                    !before && runs.holds_turned_off()
                };
                if turned_off {
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method's path fixes the driver's lifetime before the borrow names it"
                    )]
                    self.drive(|driver| driver.marks_off());
                }
            }
            // Credited with every other frame below; only the catalog is kept here.
            LinkEvent::Data {
                generation,
                message:
                    DataToShell::Models {
                        connection,
                        ref models,
                        ref images,
                    },
                ..
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.prefs.set_models(connection, models.clone());
                self.prefs.set_image_models(connection, images.clone());
                self.chat.set_models(self.prefs.model_choices());
                self.screen_recheck();
            }
            LinkEvent::VoiceHold {
                generation,
                gesture,
                status,
            } => self.hold_status(generation, gesture, status, Instant::now()),
            LinkEvent::Data {
                generation,
                ref message,
                ..
            } => self.hold_data(generation, message),
            _ => {}
        }
        // shortcut: local chat has no Connections state, so a local-only setup shows No model yet
        // until its catalog arrives; give it one if that's seen.
        self.chat.set_connected(
            if self.no_engine() && self.prefs.model_choices().next().is_none() {
                Connected::Nothing
            } else {
                Connected::Something
            },
        );
        if let Some(mut applied) = self.chat_heard(&event)
            && let LinkEvent::RunState {
                generation,
                run,
                thread,
                phase,
                origin,
                ..
            } = event
        {
            if phase == Phase::Thinking
                && origin.is_some()
                && matches!(applied.registration, Registration::Named(_))
            {
                self.drawing_turn_notice = self
                    .drawing_turn_notice
                    .filter(|(owner, _)| *owner != thread);
                if self.saved_drawing_notice == SavedDrawingNotice::Showing {
                    self.saved_drawing_notice = SavedDrawingNotice::Dismissed;
                }
            }
            let tail = RunTail {
                run,
                thread,
                control_closed: false,
                data_ended: false,
            };
            self.hold_run(generation, tail, phase, origin, &mut applied);
            self.drive(|driver| {
                driver.marks_run(run, origin, applied.visible);
                driver.registered(generation, run, &applied);
            });
        }
        self.compose_heard(&event);
        self.spoken_told(Instant::now());
        self.ask_fixture();
        self.attention
            .apply(&event, || (Instant::now(), SystemTime::now()));
        self.tasks_heard(&event);
        self.edits_heard(&event);
        // Streamed text and drawing never move a task, so they don't project the overview again.
        if !matches!(event, LinkEvent::Data { .. } | LinkEvent::SceneData { .. }) {
            self.chat.tasks_changed();
        }
        let stopped_link = matches!(
            event,
            LinkEvent::State(LinkState::Failed | LinkState::StoreFull | LinkState::Busy)
        ) && !matches!(
            self.linked,
            LinkState::Failed | LinkState::StoreFull | LinkState::Busy
        );
        match &event {
            LinkEvent::Connected(session) if session.open() => self.linked = LinkState::Connected,
            LinkEvent::State(state) => {
                self.linked = *state;
                if *state == LinkState::Failed {
                    self.failed = self.link.reason();
                }
            }
            _ => {}
        }
        let replaced = match &event {
            LinkEvent::Connected(session) => self
                .session
                .as_ref()
                .is_some_and(|old| old.generation() != session.generation()),
            LinkEvent::State(_) => self.session.is_some(),
            _ => false,
        };
        if replaced {
            self.reset_drawing_notices();
            self.grant_end_open(kumochi_shell_core::grants::End::Invalid);
        }
        let act = match event {
            LinkEvent::DrawingNotice {
                generation,
                key: key @ (ErrorKey::DrawingReplacementFailed | ErrorKey::DrawingNotReturned),
                thread,
                run,
            } if self.session.as_ref().is_some_and(|session| {
                session.open() && session.generation() == generation
            }) && !self.chat.runs().maintenance_connection() =>
            {
                let runs = self.chat.runs();
                let loss = key == ErrorKey::DrawingReplacementFailed;
                let admissible = loss || (run == runs.newest_run() && !runs.output_fenced(run));
                let supersedes = loss
                    && self.drawing_notice_run == Some(run)
                    && self.drawing_turn_notice == Some((thread, Text::DrawingNotReturned));
                if admissible
                    && (supersedes || self.drawing_notice_run.is_none_or(|previous| run > previous))
                {
                    self.drawing_notice_run = Some(run);
                    let text = if loss {
                        Text::DrawingReplacementFailed
                    } else {
                        Text::DrawingNotReturned
                    };
                    self.drawing_turn_notice = Some((thread, text));
                }
                None
            }
            LinkEvent::Connected(session) => {
                self.sample_disconnected();
                self.welcome_name_advance = NameAdvance::default();
                if let Scenes::Refused(refuser) = &mut self.scenes {
                    refuser.connected(session.generation());
                }
                let open = session.open();
                // Only once the pair is up: the brain drops a shell op that comes before it. A
                // closed session refuses it in `send_control`.
                if let Some(choice) = &self.replay {
                    // shortcut: its answer isn't a pending setting, so a setting changed before it
                    // lands takes it; first light's replay only, until the replay keeps a model.
                    let op = ControlToBrain::Settings(SettingsOp::SetDefaultModel(choice.clone()));
                    let sent = self.link.send_control(&session, op);
                    if !sent {
                        tracing::warn!("the drawing replay's model wasn't sent");
                    }
                    self.replay_owed = sent.then_some(session.generation());
                }
                self.session = Some(session);
                #[expect(
                    clippy::redundant_closure_for_method_calls,
                    reason = "the method's path fixes the driver's lifetime before the borrow names it"
                )]
                self.drive(|driver| driver.connected());
                open.then_some(Act::Opened)
            }
            LinkEvent::State(state) => {
                self.sample_disconnected();
                self.welcome_name_advance = NameAdvance::default();
                self.session = None;
                self.forget_scenes();
                self.prefs.disconnected();
                match state {
                    // A link that can't retry ends the shell on its failure, unless that names a
                    // recovery of its own: the dock shows it with nothing offered, and the user quits.
                    LinkState::Failed if !self.link.retries() && copy::has_recovery(self.failed) => {
                        self.show_recovery()
                    }
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy if !self.link.retries() => {
                        self.ask_quit()
                    }
                    // A placed dock's tray may offer Retry; the shell waits only once it shows.
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy if self.offer_on_page() => None,
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy
                        if matches!(self.placing.shown(), Shown::At(_)) && !self.dock.settled() =>
                    {
                        self.ask_offer();
                        None
                    }
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy
                        if self.place_for_retry() =>
                    {
                        None
                    }
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy | LinkState::OutputUnavailable => {
                        self.ask_quit()
                    }
                    LinkState::Restarting => self.restart(),
                    LinkState::Reconnecting => Some(Act::Reconnecting),
                    LinkState::Connecting | LinkState::Connected => None,
                }
            }
            LinkEvent::Data {
                generation,
                message,
                bytes,
            } if chat::takes(&message) => {
                self.chat_data(generation, message, bytes);
                None
            }
            LinkEvent::Data {
                generation,
                message,
                bytes,
            } => match self.drive(|driver| driver.data(generation, bytes)) {
                Some(()) => None,
                None => self.frame(generation, scene_naming(&message), bytes),
            },
            LinkEvent::SceneData {
                generation,
                frame,
                bytes,
            } => {
                if matches!(self.scenes, Scenes::Drawn(_)) {
                    let current = self.session.as_ref().map(Session::generation);
                    let disposition =
                        policy::scene_disposition(&self.chat.runs(), current, generation, &frame);
                    self.drive(|driver| driver.scene(generation, frame, bytes, disposition));
                    None
                } else {
                    self.frame(generation, scene_naming(&frame), bytes)
                }
            }
            // Control lists owe no credit; the drawing owner learns the connection's scenes.
            LinkEvent::ScenesV1 { generation, scenes } => {
                self.drive(|driver| driver.described(generation, &scenes));
                None
            }
            LinkEvent::Scenes(_) => {
                if let Some(generation) = self.session.as_ref().map(Session::generation) {
                    self.drive(|driver| driver.described(generation, &Bounded::default()));
                }
                None
            }
            LinkEvent::Settings {
                generation,
                view,
                answer,
            } => {
                let update = if answer {
                    Update::Answer
                } else {
                    Update::Unsolicited
                };
                self.receive_settings(generation, view, update);
                None
            }
            LinkEvent::LocalServer { generation, saved } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.prefs.set_local_server(saved);
                None
            }
            LinkEvent::LocalModels {
                generation,
                address,
                result,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.prefs.set_local_models(address, result);
                None
            }
            LinkEvent::MainChatCleared {
                generation,
                request,
                thread,
                outcome,
            } => {
                self.main_chat_cleared(generation, request, thread, outcome);
                None
            }
            // The store's physical cleanup debt, on reconnect and on change: Privacy says the
            // old copies stay until it can run.
            LinkEvent::HistoryCleanupPending {
                generation,
                pending,
            } => {
                self.chat
                    .runs_mut()
                    .receive_history_cleanup_pending(generation, pending);
                None
            }
            LinkEvent::SpokenRepliesDefaulted { generation, view } => {
                self.receive_settings(generation, view, Update::SpokenRepliesDefaulted);
                self.offer_deferred_talk_back(generation);
                None
            }
            // A refused save on this connection puts the dock back where the brain holds it.
            LinkEvent::Error { generation, error }
                if self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.generation() == generation) =>
            {
                let (_, restore) = self.prefs.link_error(&error, Source::Account);
                self.want_saved(restore);
                None
            }
            LinkEvent::Voice { generation, view } => {
                self.prefs.receive_voice(
                    self.session.as_ref().filter(|s| s.open()).map(Session::generation),
                    generation,
                    view,
                );
                None
            }
            // A refused capture, or an answer without the screen's picture, has nothing to mark.
            LinkEvent::CaptureFailed {
                generation,
                capture_for: CaptureFor::Gesture(gesture),
                ..
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.drive(|driver| driver.marks_dropped(gesture));
                None
            }
            LinkEvent::CaptureFailed {
                generation,
                capture_for: CaptureFor::Turn(turn),
                ..
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.drive(|driver| driver.marks_dropped_for(RunOrigin::Typed { turn }));
                None
            }
            LinkEvent::HoldScreen {
                generation,
                gesture,
                outcome,
            } if outcome != HeldScreen::Screen
                && self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.generation() == generation) =>
            {
                self.drive(|driver| driver.marks_dropped(gesture));
                None
            }
            LinkEvent::VoicePreview {
                generation,
                request,
                state,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.open() && session.generation() == generation) => {
                self.sample_heard(request, state);
                None
            }
            // The capture pass above settled these.
            LinkEvent::CaptureDone { .. }
            | LinkEvent::CaptureFailed { .. }
            // Stale: an error from another connection, or with none open, has no save to undo.
            | LinkEvent::Error { .. }
            // Another connection's.
            | LinkEvent::LocalServer { .. }
            | LinkEvent::LocalModels { .. }
            // These control events were offered to their mounted owners above.
            | LinkEvent::Account { .. }
            | LinkEvent::Connections { .. }
            | LinkEvent::GitHub { .. }
            | LinkEvent::ActionState { .. }
            | LinkEvent::IssueRefused { .. }
            | LinkEvent::IssueUnavailable { .. }
            | LinkEvent::ScreenHolds { .. }
            | LinkEvent::ScreenOfferAnswered { .. }
            | LinkEvent::RunState { .. }
            | LinkEvent::VoiceHold { .. }
            | LinkEvent::ThreadsChanged
            | LinkEvent::TaskAttention { .. }
            | LinkEvent::TaskCounts { .. }
            | LinkEvent::TurnRefused { .. }
            | LinkEvent::TurnKept { .. }
            | LinkEvent::TextReady { .. }
            // None of the shipped NativeShell flows asks the brain to move input.
            | LinkEvent::Focus { .. }
            | LinkEvent::DrawingNotice { .. }
            // The rest answer flows this shell never starts: holds, queued audio, requests.
            | LinkEvent::NarrationReady(_)
            | LinkEvent::HoldScreen { .. }
            | LinkEvent::VoicePreview { .. }
            | LinkEvent::VoicePreviewReady { .. }
            | LinkEvent::KeyStage { .. }
            | LinkEvent::GitHubError { .. }
            // `erase_heard` took it.
            | LinkEvent::ProfileErase { .. }
            // `chat_heard` took it.
            | LinkEvent::ModelChoice { .. }
            | LinkEvent::LinkPreview { .. }
            | LinkEvent::MovedToLocal { .. }
            | LinkEvent::LocalSlow { .. }
            // `edits_heard` took it.
            | LinkEvent::ThreadDeleted { .. } => None,
            // A debug brain's fixture-engine notice comes unasked on connect and owes no reply.
            #[cfg(debug_assertions)]
            LinkEvent::FixtureEngineActive { .. } => None,
        };
        let now = Instant::now();
        let ended = self.chat.runs_mut().take_ended();
        if let Some(run) = ended {
            self.drive(|driver| driver.marks_ended(run, now));
        }
        self.publish_shortcut();
        self.screen_moved();
        self.excluding(now);
        self.hold_settle(now);
        let before = self.kumo.at(now).run;
        self.tell_kumo(now);
        if let Run::Failed(at) = self.kumo.facts.run
            && (stopped_link || before != Run::Failed(at))
        {
            self.surface(
                SurfaceEvent::Peek(PeekEvent::Failed(if stopped_link { now } else { at })),
                now,
            );
        }
        act
    }

    /// The event channel ended, so the link is gone: quit, unless a failure already asked.
    pub(crate) fn closed(&mut self) -> Option<Act> {
        self.ask_quit()
    }

    fn ask_quit(&mut self) -> Option<Act> {
        self.end(Act::Quit)
    }

    /// The link ended for an erase: the shell ends for a fresh one, once, and nothing quits after.
    /// The window's row is owed first and the restart after it, so the root hears them in order.
    fn restart(&mut self) -> Option<Act> {
        self.erase_screen();
        if let Some(act) = self.end(Act::Restart) {
            self.owed.push(Owed::Act(act));
        }
        None
    }

    fn end(&mut self, act: Act) -> Option<Act> {
        self.voice.quit();
        self.hold_quit();
        self.check_end();
        let released = self.grants_quit();
        self.owed.extend(
            released
                .into_iter()
                .map(|effect| Owed::Next(Next::Grant(effect))),
        );
        self.offer = Offer::None;
        self.attention.disconnected();
        self.prefs.shortcut.close();
        self.publish_shortcut();
        (!std::mem::replace(&mut self.quit, true)).then_some(act)
    }

    /// One delivered frame: its credit on its own connection, then a refusal of the scene a call
    /// draws on. A refusal the mailbox won't take seals the connection, as in the GPUI shell.
    fn frame(&mut self, generation: u64, naming: Option<Naming<'_>>, bytes: u32) -> Option<Act> {
        let Scenes::Refused(refuser) = &mut self.scenes else {
            return None;
        };
        let disposal = refuser.data(generation, naming.unwrap_or(Naming::Other), bytes)?;
        let session = self.session.as_ref()?;
        session.grant(disposal.credit);
        let scene = disposal.refuse?;
        tracing::warn!("a scene was refused: this shell draws nothing");
        if self
            .link
            .send_control(session, ControlToBrain::SceneFailed { scene })
        {
            return None;
        }
        self.end_session()
    }

    fn end_session(&mut self) -> Option<Act> {
        let session = self.session.take()?;
        session.close();
        self.forget_scenes();
        self.pair_lost();
        Some(Act::End(self.link.clone(), session))
    }

    /// The shell ends the pair itself: what a clear or erase may have removed goes, and a lost
    /// hold says what became of its words, while `Runs` still know the pair, then the chat forgets it.
    fn pair_lost(&mut self) {
        self.reset_drawing_notices();
        self.chat.forget_unconfirmed();
        self.hold_lost();
        self.attention.disconnected();
        self.chat.disconnected();
    }
}

/// An answer in time as the fixed kind the bind's log line names.
pub(crate) fn answer_kind(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Done => "done",
        Outcome::Failed(Failure::Refused) => "refused",
        Outcome::Failed(Failure::Gone) => "gone",
        Outcome::Failed(Failure::Lost) => "lost",
        Outcome::Failed(Failure::Os) => "os",
    }
}

/// [`serve`] with no native route and no role wired: the link alone, as it ran before the shell
/// had windows of its own.
#[cfg(test)]
pub(crate) async fn pump(
    link: Option<LinkHandle>,
    events: Receiver<LinkEvent>,
    act: impl FnMut(Act),
) {
    let (_, natives) = async_channel::unbounded();
    serve(
        link,
        chat::Chat::default(),
        CutView::default(),
        pull::KumoPull::default(),
        events,
        natives,
        None::<NoDrawing>,
        Report::wired(&[]),
        act,
        |_| {},
    )
    .await;
}

/// A failed link's recovery after its link's channel ended, as the reducer owns it: the pump keeps
/// serving while it's held and ends once it ends, at the quit's retire, the dock's loss or the
/// native route's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    Unheld,
    /// Held, with the instant a dock the system hid must show again by; none while it shows or
    /// is first placed.
    Held(Option<Instant>),
    Ended,
}

impl Recovery {
    fn held(self) -> bool {
        matches!(self, Self::Held(_))
    }
}

/// The drawing's own route into the pump: the stage thread's events, and the one timer the
/// pump keeps for the drawing's earliest deadline, made by `timer` and dropped when replaced.
pub(crate) struct Stage<T> {
    pub(crate) events: Events,
    pub(crate) timer: T,
}

/// A pump that doesn't draw has no stage route, and so no drawing timer.
type NoStage = Stage<fn(Instant) -> Pending<()>>;

/// What the root hands the pump when the shell draws: the drawing owner, its stage route, and the
/// question a Gate draw-timing launch asks once its pair admits turns.
pub(crate) struct Drawing<T> {
    pub(crate) drawings: Drawings,
    pub(crate) stage: Stage<T>,
    pub(crate) fixture: Option<&'static str>,
}

/// A pump that doesn't draw.
#[cfg(test)]
pub(crate) type NoDrawing = Drawing<fn(Instant) -> Pending<()>>;

/// Drains the link's events in order for as long as it sends them, telling `act` what each asks,
/// and the native events beside them, telling `post` what to ask the UI thread and how the bind
/// ended; when both routes have one, each takes its turn, and after `TURNS` it lets the engine run
/// its other tasks. When the link's channel ends the binding retires and the pump asks for quit,
/// whatever the native route holds, unless the shell holds the failed link's recovery: then the
/// pump serves the native route until the quit's retire, or that route's end. Otherwise the native
/// route's end only stops its reads. `link` is
/// `None` when it never started. With `drawing`, the shell draws scenes and its stage route
/// is the pump's third; without it, every scene is refused. `cuts` is what the dock keys read of
/// the pump's hold gates from the UI thread.
#[expect(
    clippy::too_many_arguments,
    reason = "the root hands over each route the pump drains"
)]
pub(crate) async fn serve<F: Future<Output = ()>>(
    link: Option<LinkHandle>,
    chat: chat::Chat,
    cuts: CutView,
    pulls: pull::KumoPull,
    links: Receiver<LinkEvent>,
    natives: Receiver<NativeEvent>,
    drawing: Option<Drawing<impl Fn(Instant) -> F>>,
    report: Report,
    mut act: impl FnMut(Act),
    post: impl FnMut(Next),
) {
    let Some(link) = link else {
        act(Act::Quit);
        return;
    };
    let mut shell = Shell::with_chat(link, chat, cuts);
    shell.pulls = pulls;
    let Some(Drawing {
        drawings,
        stage,
        fixture,
    }) = drawing
    else {
        return run(shell, links, natives, None::<NoStage>, report, act, post).await;
    };
    shell.scenes = Scenes::Drawn(Box::new(drawings));
    shell.fixture = fixture;
    run(shell, links, natives, Some(stage), report, act, post).await;
}

/// [`serve`] on `shell`, with the drawing's stage route as a third route when it has one:
/// then each of the three takes its turn, a turn more per poll, and after every event the pump
/// settles the drawing (its cut, its paint and its one deadline) before the next. When the link
/// ends, the stage's queued events are settled, so their leases are home, and not applied.
pub(crate) async fn run<F: Future<Output = ()>>(
    mut shell: Shell,
    links: Receiver<LinkEvent>,
    natives: Receiver<NativeEvent>,
    stage: Option<Stage<impl Fn(Instant) -> F>>,
    report: Report,
    mut act: impl FnMut(Act),
    mut post: impl FnMut(Next),
) {
    shell.plain_escape.source = Os::PLAIN_ESCAPE;
    if let Some(next) = shell.start(report, Instant::now()) {
        post(Next::Post(next));
    }
    let turns = if stage.is_some() { TURNS + 1 } else { TURNS };
    let (mut events, timer) = stage.map_or((None, None), |stage| {
        (Some(stage.events), Some(stage.timer))
    });
    let mut wake = Wake {
        armed: None,
        fine: None,
        timer: timer.as_ref(),
    };
    let mut due = pin!(None::<F>);
    wake.settle(&mut shell, due.as_mut());
    settle(&mut shell, &mut act, &mut post);
    let mut linked = true;
    let mut natives = Some(natives);
    let mut turn = Route::Link;
    let mut ready = 0;
    loop {
        if shell.recovery == Recovery::Ended {
            break;
        }
        if wake.stale_fine(&shell) {
            wake.settle(&mut shell, due.as_mut());
            settle(&mut shell, &mut act, &mut post);
            continue;
        }
        let heard = heard(
            linked.then_some(&links),
            natives.as_ref(),
            events.as_ref(),
            due.as_mut(),
            turn,
            (&mut ready, turns),
        );
        match heard.await {
            Heard::Link(Ok(first)) => {
                let mut ready = batch(first, &links);
                for event in ready.drain(..) {
                    if let Some(next) = shell.apply(event) {
                        act(next);
                    }
                    wake.settle(&mut shell, due.as_mut());
                    settle(&mut shell, &mut act, &mut post);
                }
                ready.attribute(ready.capacity() * size_of::<LinkEvent>());
                turn = Route::Native;
            }
            Heard::Link(Err(RecvError)) if shell.link_ended() => linked = false,
            Heard::Link(Err(RecvError)) => break,
            Heard::Native(Ok(event)) => {
                if let Some(next) = shell.native(event, Instant::now()) {
                    post(Next::Post(next));
                }
                if let Some(verdict) = shell.decided.take() {
                    post(Next::Bound(verdict));
                }
                if std::mem::take(&mut shell.ended) {
                    post(Next::Destroyed);
                }
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
                turn = Route::Stage;
            }
            Heard::Native(Err(RecvError)) => {
                natives = None;
                shell.natives_ended();
            }
            Heard::Stage(Ok(event)) => {
                shell.stage(event);
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
                turn = Route::Link;
            }
            Heard::Stage(Err(RecvError)) => {
                events = None;
                shell.stage_ended();
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
            }
            Heard::Due => {
                wake.disarm(due.as_mut());
                shell.due(Instant::now());
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
            }
        }
        if shell.chat.take_change() {
            post(Next::ChatChanged);
        }
    }
    wake.clear(due.as_mut());
    close(shell, events.as_ref(), act, post);
}

/// The pump's last step once the link ended: the stage's queued events settled, the surfaces,
/// the watch and the dock retired, and the open permission attempt released, so the backend stops
/// serving it, before the root hears the shell closed.
fn close(
    mut shell: Shell,
    events: Option<&Events>,
    mut act: impl FnMut(Act),
    mut post: impl FnMut(Next),
) {
    if let Some(events) = events {
        shell.drain(events);
    }
    for hide in shell.close_surfaces().into_iter().flatten() {
        post(hide);
    }
    if let Some(watch) = shell.watch.take() {
        watch.unchanged.lapse();
        post(Next::Watch(WatchAsk::Stop));
    }
    if let Some(next) = shell.retire() {
        post(Next::Post(next));
    }
    for effect in shell.grants_quit() {
        post(Next::Grant(effect));
    }
    if let Some(next) = shell.closed() {
        act(next);
    }
}

/// The drawing's one timer: the deadline it is set for, and how to make one.
struct Wake<'a, T> {
    armed: Option<(Instant, bool)>,
    fine: Option<<Os as Timers>::Fine>,
    timer: Option<&'a T>,
}

impl<T: Fn(Instant) -> F, F: Future<Output = ()>> Wake<'_, T> {
    fn stale_fine(&self, shell: &Shell) -> bool {
        self.armed
            .is_some_and(|(at, fine)| fine && !shell.fine_drawing_wait(at))
    }

    /// Settles the drawing; rearms only when the deadline or its precision changes.
    fn settle(&mut self, shell: &mut Shell, mut due: Pin<&mut Option<F>>) {
        let next = shell.drawn().map(|at| (at, shell.fine_drawing_wait(at)));
        let Some(timer) = self.timer else {
            return;
        };
        let fine = next.is_some_and(|(_, fine)| fine);
        if fine != self.fine.is_some() {
            self.fine = fine.then(Os::fine);
        }
        if next != self.armed {
            self.armed = next;
            due.set(next.map(|(at, _)| timer(at)));
        }
    }

    fn disarm(&mut self, mut due: Pin<&mut Option<F>>) {
        due.set(None);
        self.armed = None;
    }

    fn clear(&mut self, due: Pin<&mut Option<F>>) {
        self.disarm(due);
        self.fine = None;
    }
}

/// Hands the root what the last event owed, in order.
fn settle(shell: &mut Shell, act: &mut impl FnMut(Act), post: &mut impl FnMut(Next)) {
    shell.erase_screen();
    let now = Instant::now();
    shell.screen_moved();
    let lapse = shell.exclusion_turn(now);
    shell.tell_lapse(lapse);
    shell.connections_settle(now);
    shell.chat_settle(now);
    shell.screen_moved();
    shell.escape_settle();
    shell.follow_dismissal();
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Act(next) => act(next),
            Owed::Next(next) => post(next),
        }
    }
    shell.screen_settled();
}

/// A route's queued event or its end, as a waiter would hear them; none while it is empty.
fn taken<T>(tried: Result<T, TryRecvError>) -> Option<Result<T, RecvError>> {
    match tried {
        Ok(event) => Some(Ok(event)),
        Err(TryRecvError::Closed) => Some(Err(RecvError)),
        Err(TryRecvError::Empty) => None,
    }
}

enum Heard {
    Link(Result<LinkEvent, RecvError>),
    Native(Result<NativeEvent, RecvError>),
    Stage(Result<StageEvent, RecvError>),
    /// The drawing's timer fired.
    Due,
}

/// Which route goes first when more than one has an event; the others follow in this order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Link,
    Native,
    Stage,
}

impl Route {
    /// This route, then the ones after it in turn.
    fn order(self) -> [Self; 3] {
        match self {
            Self::Link => [Self::Link, Self::Native, Self::Stage],
            Self::Native => [Self::Native, Self::Stage, Self::Link],
            Self::Stage => [Self::Stage, Self::Link, Self::Native],
        }
    }
}

/// The next event of any route, `first`'s polled first and the rest in turn, each once a wake, after
/// the drawing's timer; `natives` and `stage` are `None` once their route has ended or when there is
/// none. `ready` counts the turns taken since the pump last waited: at `turns` this returns once,
/// already woken, before it polls anything.
async fn heard<F: Future<Output = ()>>(
    links: Option<&Receiver<LinkEvent>>,
    natives: Option<&Receiver<NativeEvent>>,
    stage: Option<&Events>,
    mut due: Pin<&mut Option<F>>,
    first: Route,
    (ready, turns): (&mut usize, usize),
) -> Heard {
    let mut link = pin!(links.map(Receiver::recv));
    let mut native = pin!(natives.map(Receiver::recv));
    let mut next = |cx: &mut Context<'_>| {
        if let Some(timer) = due.as_mut().as_pin_mut()
            && timer.poll(cx).is_ready()
        {
            return Poll::Ready(Heard::Due);
        }
        // A queued event is taken without a waiter, so a backlog on one route registers none on
        // the idle others.
        for route in first.order() {
            let queued = match route {
                Route::Link => links
                    .and_then(|links| taken(links.try_recv()))
                    .map(Heard::Link),
                Route::Native => natives
                    .and_then(|natives| taken(natives.try_recv()))
                    .map(Heard::Native),
                Route::Stage => stage
                    .and_then(|stage| taken(stage.try_recv()))
                    .map(Heard::Stage),
            };
            if let Some(heard) = queued {
                return Poll::Ready(heard);
            }
        }
        for route in first.order() {
            let heard = match route {
                Route::Link => match link.as_mut().as_pin_mut() {
                    Some(link) => link.poll(cx).map(Heard::Link),
                    None => Poll::Pending,
                },
                Route::Native => match native.as_mut().as_pin_mut() {
                    Some(native) => native.poll(cx).map(Heard::Native),
                    None => Poll::Pending,
                },
                Route::Stage => match stage {
                    Some(stage) => stage.poll_recv(cx).map(Heard::Stage),
                    None => Poll::Pending,
                },
            };
            if heard.is_ready() {
                return heard;
            }
        }
        Poll::Pending
    };
    poll_fn(|cx| {
        if *ready == turns {
            *ready = 0;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let heard = next(cx);
        match &heard {
            Poll::Pending => *ready = 0,
            Poll::Ready(
                Heard::Link(Ok(_)) | Heard::Native(Ok(_)) | Heard::Stage(Ok(_)) | Heard::Due,
            ) => *ready += 1,
            Poll::Ready(_) => {}
        }
        heard
    })
    .await
}

/// `answer`'s output if it ends before `due` does, else `None`, with `answer` left to finish:
/// how a wait on another thread sees its deadline. Dropped, it leaves `answer` as it was.
pub(crate) async fn before<T>(
    mut answer: Pin<&mut impl Future<Output = T>>,
    due: impl Future<Output = ()>,
) -> Option<T> {
    let mut due = pin!(due);
    poll_fn(|cx| {
        if let Poll::Ready(output) = answer.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        due.as_mut().poll(cx).map(|()| None)
    })
    .await
}

/// The quit's wait for the binding's retire, all by one `deadline`: until `settled` ends, as the
/// pump drops its sender once nothing is owed, then until `barrier()` ends, a no-op it queues on
/// the UI thread behind the retire. `settled` is `None` when the pump had already ended. A
/// deadline that ends the first wait skips the second.
pub(crate) async fn retired<B: Future>(
    settled: Option<impl Future>,
    barrier: impl FnOnce() -> B,
    deadline: impl Future<Output = ()>,
) {
    let mut deadline = pin!(deadline);
    if let Some(settled) = settled {
        let settled = pin!(settled);
        if before(settled, deadline.as_mut()).await.is_none() {
            return;
        }
    }
    let _ran = before(pin!(barrier()), deadline.as_mut()).await;
}

/// The drawing owner and the link the root starts beside it, from `drawing`, the owner's start
/// where the platform draws: `start` links, told whether the shell draws. An owner that didn't
/// start leaves no link, so the pump asks the quit before any scene reaches a refusal, whose
/// `SceneFailed` would end a retained scene and its stored copy.
pub(crate) fn linked<D>(
    drawing: Option<std::io::Result<D>>,
    start: impl FnOnce(bool) -> (Option<LinkHandle>, Receiver<LinkEvent>),
) -> (Option<D>, Option<LinkHandle>, Receiver<LinkEvent>) {
    let drawing = match drawing {
        Some(Err(_)) => return (None, None, async_channel::unbounded().1),
        Some(Ok(drawing)) => Some(drawing),
        None => None,
    };
    let (link, events) = start(drawing.is_some());
    (drawing, link, events)
}

/// Starts the scene dropper, then the backend's link with the ordinary queued speaker, which
/// samples the drawing font on each attempt with `profiles` when the shell draws, and sends none
/// when it doesn't. `None` when either can't start, and the pump asks for quit;
/// nothing then holds the sender, so no clone of it outlives the link.
pub(crate) fn started(
    profiles: Option<impl FnMut(Instant) -> DrawingText + Send + 'static>,
    live_budget: Option<u32>,
) -> (Option<LinkHandle>, Receiver<LinkEvent>) {
    // Unbounded and always drained: a stopped link can't strand the pump behind its own events.
    let (sender, events) = async_channel::unbounded();
    let link = kumochi_scene::deferred::start()
        .and_then(|()| Os::link(sender, live_budget))
        .and_then(|(link, start)| {
            let mut profiles = profiles;
            let sample = move |now| {
                profiles
                    .as_mut()
                    .map_or_else(DrawingText::default, |p| p(now))
            };
            start.spawn(sample).map(|()| link)
        })
        .ok();
    (link, events)
}

/// The one quit: every way out asks it, and only the first ask goes on.
#[derive(Debug)]
pub(crate) struct Quit {
    backstop: Backstop,
    link: Option<LinkHandle>,
    asked: Rc<Cell<bool>>,
}

/// What a begun quit waits for before `NativeShell`'s `quit()`.
#[derive(Debug)]
pub(crate) enum Begun {
    /// `finish_quit` on this link, off the engine thread, since it can take 13 s.
    Finish(LinkHandle),
    /// Nothing: quit now.
    Now,
    /// An erase ended the link: no Quit is marked or sent, and the process ends with
    /// `SHELL_EXIT_RESTART` for the fresh shell the brain starts.
    Restart,
}

impl Quit {
    pub(crate) fn new(backstop: Backstop, link: Option<LinkHandle>) -> Self {
        Self {
            backstop,
            link,
            asked: Rc::default(),
        }
    }

    pub(super) fn asked(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.asked)
    }

    pub(crate) fn begun(&self) -> bool {
        self.asked.get()
    }

    /// The first ask arms the backstop's grace, then marks Quit on the link; later asks get
    /// `None`.
    pub(crate) fn begin(&self) -> Option<Begun> {
        if self.asked.replace(true) {
            return None;
        }
        // A restart the link already decided wins: no Quit is marked after it.
        if self.link.as_ref().is_some_and(LinkHandle::restarting) {
            self.backstop.restarting(Instant::now());
            return Some(Begun::Restart);
        }
        self.backstop.tell(Order::Quitting(Instant::now()));
        Some(match &self.link {
            Some(link) if link.begin_quit() => Begun::Finish(link.clone()),
            _ => Begun::Now,
        })
    }

    /// The restart takes the one ask, so no quit follows it, and arms the grace; it never marks
    /// Quit on the link, which already ended. `None` once anything asked.
    pub(crate) fn restart(&self) -> Option<Begun> {
        if self.asked.replace(true) {
            return None;
        }
        self.backstop.restarting(Instant::now());
        Some(Begun::Restart)
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
pub(in crate::platform) mod tests;

#[cfg(test)]
#[path = "capture_tests.rs"]
mod capture_tests;

#[cfg(test)]
#[path = "shell_native_tests.rs"]
mod native_tests;

#[cfg(test)]
#[path = "shell_tray_tests.rs"]
pub(super) mod tray_tests;

#[cfg(test)]
#[path = "shell_drawing_tests.rs"]
mod drawing_tests;

#[cfg(test)]
#[path = "shell_erase_tests.rs"]
mod erase_tests;

#[cfg(test)]
#[path = "shell_general_tests.rs"]
mod general_tests;

#[cfg(test)]
#[path = "shell_models_tests.rs"]
mod models_tests;

#[cfg(test)]
#[path = "shell_privacy_tests.rs"]
mod privacy_tests;
