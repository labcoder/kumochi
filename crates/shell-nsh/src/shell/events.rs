//! What the shell hears and asks: the UI thread's events into the pump, and what the pump hands
//! back.

use std::cell::OnceCell;
use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::monitor::Monitor;
use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_protocol::message::{AppearanceSettings, DockPosition, GestureId, LeaseGeneration};
use kumochi_scene::theme::Theme;
use kumochi_shell_core::escape::{Escape, EscapeAsk, SpeechEscapeOwner};
use kumochi_shell_core::input::TalkHeld;
use kumochi_shell_core::link::{InputFence, LinkHandle, Session};
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::platform::screen_watch::{Changed, Unstarted};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::kumo::{Motion, Told};
use kumochi_shell_core::presence::navigation::SettingsTarget;
use kumochi_shell_core::presence::surface::{Receipt, Request, SurfaceId};
use kumochi_shell_core::presence::wanted::{
    Front, Generation, Landing, PeekEvent, Primary, Tab, WindowReport,
};
use kumochi_shell_core::presenter::Completion;
use kumochi_shell_core::runs::Models;
use kumochi_shell_core::settings::AppearanceChange;
use kumochi_shell_core::voice::level::VoiceLevel;
use kumochi_shell_core::voice::{Offer as ScreenOffer, Stamp};

use super::{
    Announcement, CheckEvent, DockGeometry, GrantPress, Join, KeysLoss, Listen, MicEvent, PeekCopy,
    Presentation, TaskbarAttempt, TaskbarRefresh, WatchAsk, chat, connections, perch, pointer,
    pull, seat, tray, voice_settings,
};
use crate::drawing::{Anchor, DismissChoice, DismissOffer};
use crate::platform::LoginState;
use crate::platform::capture::{Answer, Ask, Held};
use crate::platform::erase::{Press, Screen};
use crate::platform::shortcut::{
    Event as ShortcutEvent, Lease as ShortcutLease, PairedLease, Section as ShortcutSection,
};
use crate::platform::welcome_view::WelcomeInput;
use crate::ui::theme::Backdrop;

/// What the root does after an event.
#[derive(Debug)]
pub(crate) enum Act {
    /// A connection is open, so the start or attempt limit is off.
    Opened,
    /// The connection was lost and the link is trying again: with no flag, re-arm the limit.
    Reconnecting,
    /// The link won't come back, or never started: quit.
    Quit,
    /// Restart to update was told to the brain: quit as [`Act::Quit`] does. A shell that installs
    /// by itself then does, once its brain has gone, and opens again.
    Update,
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
    /// The brain beside this shell is another build, which only Setup mends: say so in the
    /// system's own box, then quit.
    Repair,
    /// The user picked Retry: ask the link off the engine thread, since a retry already pending
    /// logs.
    Retry(LinkHandle),
    /// This pair's narration was busy: wait for it off the engine thread, then answer with
    /// [`NativeEvent::NarrationRetried`].
    RetryNarration(Session, NarrationRetry),
}

/// The wait for a busy narration, which takes locks the engine thread never waits on.
pub(crate) struct NarrationRetry(pub(crate) Box<dyn FnOnce() + Send>);

impl fmt::Debug for NarrationRetry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NarrationRetry")
    }
}

/// What the user picked from the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Open,
    Position(DockPosition),
    Retry(u64),
    /// The peek's Esc control as it was shown, while Windows refuses plain Esc with a drawing shown,
    /// and the connection it was shown for.
    Escape(Escape, u64),
    Window(Tab),
    /// The tray's Settings item, at the destination it names.
    Settings(SettingsTarget),
    /// The tray's Restart to update.
    Update,
    Quit,
}

/// The link's fence, for a Stop on the peek or in the tray, whose press no view hears.
static STOPS: OnceLock<InputFence> = OnceLock::new();

/// Keeps the process's one `fence`, before the first peek or menu.
pub(crate) fn fence_stops(fence: InputFence) {
    STOPS.get_or_init(|| fence);
}

impl Pick {
    /// A press of the peek's Esc control `shown` for connection `pair`, there or in the tray. Stop
    /// ends the holds recognized by now before the pump hears it, as the box's does.
    pub(crate) fn escape(shown: Escape, pair: u64) -> Self {
        if let (Escape::Stop, Some(fence)) = (shown, STOPS.get()) {
            fence.stop_holds(pair);
        }
        Self::Escape(shown, pair)
    }
}

thread_local! {
    static NOTICES: OnceCell<Sender<NativeEvent>> = const { OnceCell::new() };
}

/// Keeps where the bound marker's end is told; the root's one call is queued before its bind.
pub(in crate::platform) fn watch(notices: Sender<NativeEvent>) {
    NOTICES.with(|cell| cell.set(notices)).ok();
}

/// Where [`tell`] goes, for another thread.
pub(in crate::platform) fn natives() -> Option<Sender<NativeEvent>> {
    NOTICES
        .try_with(|notices| notices.get().cloned())
        .ok()
        .flatten()
}

/// Tells the pump `event`, once the root handed over where. A local already torn down, as the
/// thread ends, means nobody is left to tell.
pub(in crate::platform) fn tell(event: NativeEvent) {
    try_tell(event);
}

/// Tells the pump `event`; whether it was sent.
pub(in crate::platform) fn try_tell(event: NativeEvent) -> bool {
    NOTICES
        .try_with(|notices| {
            notices
                .get()
                .is_some_and(|route| route.try_send(event).is_ok())
        })
        .unwrap_or(false)
}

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
    /// A deferred placement may now start; it hasn't moved the dock yet.
    PlaceReady(Request),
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
    ReopenApp,
    /// The last run left the window open and this start brings it back, once it can open.
    ReopenWindow,
    /// A press in the app window.
    Erase(Press),
    Connections(connections::Host, connections::Input),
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
    /// The monitors a hold asked for, from the blocking pool; none when they can't be read.
    Monitors(GestureId, Option<Vec<Monitor>>),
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
    /// How much the system lets drawings move.
    Motion(Motion),
    /// A drawing's preparation finished off the engine thread.
    Prepared(Box<Completion>),
    /// The wait for this pair's busy narration is over.
    NarrationRetried(Session),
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
            Self::PlaceReady(_) => "PlaceReady",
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
            Self::ReopenApp => "ReopenApp",
            Self::ReopenWindow => "ReopenWindow",
            Self::Erase(_) => "Erase",
            Self::Connections(_, _) => "Connections",
            Self::Grant(_) => "Grant",
            Self::GrantNotNow(_) => "GrantNotNow",
            Self::MicrophoneObserved(..) => "MicrophoneObserved",
            Self::MicrophonePrivacy(..) => "MicrophonePrivacy",
            Self::Documents(_) => "Documents",
            Self::DocumentFailed => "DocumentFailed",
            Self::Login(..) => "Login",
            Self::Monitors(..) => "Monitors",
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
            Self::Motion(_) => "Motion",
            Self::Prepared(_) => "Prepared",
            Self::NarrationRetried(_) => "NarrationRetried",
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoldEnd {
    Released,
    Cancelled,
    LostRelease,
}

/// What the dock's keys tell the pump's hold owner of a held talk chord.
pub(crate) enum HoldKey {
    /// The chord's keys went down under this offer, if any.
    Warm {
        gesture: GestureId,
        qpc: u64,
        offer: Option<ScreenOffer>,
    },
    /// The chord's keys went down over speech they may cut, so nothing warms.
    OverSpeech,
    /// The hold was recognized and took the talk Esc, its generation the owner's to start or
    /// retire; or it armed none and took no Esc. `checked` is the shortcut lease it was heard
    /// under, if any.
    Recognized {
        gesture: GestureId,
        /// Empty until the keys publish this gesture's release for the drawing tick.
        released_at: Arc<OnceLock<Instant>>,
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
        reason: HoldEnd,
        /// The native edge, before this event waited on the pump's route.
        released_at: Instant,
        qpc: u64,
        /// Where the pointer was as the keys came up; none for an end the keys didn't see.
        pointer: Option<ReleasePointer>,
        /// The display that pointer was on; none where the system names none, or the hold listed
        /// its monitors.
        display: Option<DisplayId>,
        /// The chord's keys still down through the release, which the screen watch ignores.
        held: TalkHeld,
        /// Read in the layout still in front, with the talk Esc trusted once it went back: only then
        /// may the release show the screen.
        continuous: bool,
    },
    /// No gesture is engaged any more.
    Disengaged,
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
    /// Esc in this focused field of General, which alone hears the key.
    Escape(crate::platform::settings_view::TextField),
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

/// What the shell asks of the typing panel, each for one opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TypingAsk {
    /// Open against the dock placed at `position`, then take the foreground once.
    Open {
        opening: u64,
        position: Position,
    },
    Reopen {
        opening: u64,
        position: Position,
    },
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
    Hide {
        opening: u64,
        restore: bool,
    },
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
    PickImage {
        id: kumochi_shell_core::attach::AttachId,
        /// How many it can add.
        room: usize,
    },
    /// Read and seal the picked files one after another, each answering with
    /// [`NativeEvent::ImageSealed`].
    SealImages(Vec<chat::attach::SealImage>),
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
    /// List the monitors for this hold with `Watch::MONITORS`.
    Monitors(GestureId),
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
    Screen(Box<Screen>),
    Connections(Box<connections::Projection>),
    CopyConnectionCode(connections::Challenge),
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

/// How the bind ended, as the reducer decided it, once: its log line's fixed `kind`, and `ms`, the
/// whole milliseconds from the ask to the decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub(crate) kind: &'static str,
    pub(crate) ms: u64,
}
