//! What differs by platform: the backend each system's `Os` names and the contract it answers.
//! The root and the modules it shows are shared code, declared here because some of what they
//! receive is reported only by Windows' backend yet, and the OS conditions that say so belong here.

#[path = "../app.rs"]
pub(crate) mod app;
#[path = "../backstop.rs"]
pub(crate) mod backstop;
#[path = "../box_editor.rs"]
pub(crate) mod box_editor;
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "asks Windows for the civil date using its dynamic time zone rules"
)]
#[path = "windows/calendar.rs"]
mod calendar;
#[cfg_attr(
    all(not(windows), not(test)),
    expect(
        dead_code,
        reason = "only Windows' backend sees an excluded window destroyed: the Mac's cover changes none"
    )
)]
#[path = "../capture.rs"]
pub(crate) mod capture;
#[cfg(windows)]
use calendar::{local_date, local_time};
#[path = "../clipboard.rs"]
pub(crate) mod clipboard;

/// The exit code for a build or system this shell doesn't run on, as the brain's.
#[cfg(not(windows))]
const UNSUPPORTED: u8 = 69;

/// The civil date and time of day here at `utc`.
#[cfg(not(windows))]
fn local_time(utc: time::UtcDateTime) -> Option<time::PrimitiveDateTime> {
    let offset = time::UtcOffset::local_offset_at(utc.into()).ok()?;
    let local = utc.checked_to_offset(offset)?;
    Some(time::PrimitiveDateTime::new(local.date(), local.time()))
}

#[cfg(not(windows))]
fn local_date(utc: time::UtcDateTime) -> Option<time::Date> {
    local_time(utc).map(time::PrimitiveDateTime::date)
}

#[path = "../attach_view.rs"]
pub(crate) mod attach_view;
#[path = "../chat_view.rs"]
pub(crate) mod chat_view;
#[path = "../check_source.rs"]
mod check_source;
#[cfg(test)]
#[expect(
    unsafe_code,
    reason = "the test build's allocator forwards to the system's"
)]
pub(crate) mod counting;
#[path = "../dock.rs"]
pub(crate) mod dock_view;
#[cfg(not(windows))]
mod dormant;
#[path = "../erase.rs"]
pub(crate) mod erase;
#[path = "../grant_helper.rs"]
pub(crate) mod grant_helper;
#[path = "../grants_view.rs"]
pub(crate) mod grants_view;
#[path = "../hold_source.rs"]
mod hold_source;
#[cfg_attr(
    not(windows),
    expect(
        dead_code,
        reason = "only Windows' keys check the default route's lease and read a hold's state"
    )
)]
#[path = "../keys.rs"]
mod keys;
#[cfg_attr(
    not(any(windows, target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only Windows' and the Mac's keys route a focused shortcut listener"
    )
)]
#[path = "../listener.rs"]
mod listener;
#[cfg(target_os = "macos")]
mod macos;
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    expect(
        dead_code,
        reason = "only Windows' and the Mac's backends read the microphone row"
    )
)]
mod microphones;
#[cfg_attr(
    not(windows),
    expect(
        dead_code,
        reason = "only Windows' backend shapes the panel or follows its foreground until B6"
    )
)]
#[path = "../panel.rs"]
pub(crate) mod panel;
#[path = "../popout.rs"]
pub(crate) mod popout;
#[path = "../quit_question.rs"]
pub(crate) mod quit_question;
#[path = "../screen_view.rs"]
pub(crate) mod screen_view;
// Built only where a system has sources to answer for.
#[cfg(any(windows, target_os = "macos"))]
mod screen_watch;
#[path = "../settings_view.rs"]
pub(crate) mod settings_view;
#[cfg_attr(
    not(windows),
    expect(
        dead_code,
        reason = "only Windows' backend reports some of its events (shell-nsh.md) until B and C"
    )
)]
#[path = "../shell.rs"]
pub(crate) mod shell;
#[path = "../shortcut.rs"]
pub(crate) mod shortcut;
#[path = "../surface_view.rs"]
pub(crate) mod surface_view;
#[path = "../tasks_view.rs"]
pub(crate) mod tasks_view;
#[cfg(any(windows, target_os = "macos"))]
#[path = "../tray_menu.rs"]
pub(crate) mod tray_menu;
#[path = "../typing.rs"]
pub(crate) mod typing_view;
#[cfg(not(any(windows, target_os = "macos")))]
mod unsupported;
#[path = "../welcome_view.rs"]
pub(crate) mod welcome_view;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub(crate) use macos::Mac as Os;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use unsupported::Unsupported as Os;
#[cfg(windows)]
pub(crate) use windows::Windows as Os;
#[cfg(all(test, windows))]
pub(crate) use windows::fine_held;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Weak};

use async_channel::Sender;
use kumochi_protocol::geometry::monitor::Monitor;
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect, ReleasePointer};
use kumochi_protocol::message::{GestureId, ModelChoice, Narration};
use kumochi_shell_core::grants::place::Area;
use kumochi_shell_core::grants::{
    Access, AttemptId, ControlPane, Grant, How, ReadId, Refused, Route as GrantRoute, Seen,
};
use kumochi_shell_core::input::shortcut::binding::{Action, Route};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, LinkStart};
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::role::Report;
use kumochi_shell_core::presence::surface::{Outcome, Receipt, Request, SurfaceId};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::gates::CutView;
use nsh_core::NodeId;
use nsh_core::desktop::{QuitRequestOptions, WindowAttributes, WindowPointerEvents, WindowState};
use nsh_core::element::desktop::WindowRef;
use nsh_core::element::{Owner, Root};

pub(crate) use app::shortcut_section;

use crate::launch::{Launch, LaunchError};
use capture::{Held, Op, Reply};
use kumochi_shell_core::platform::host::HostId;
use panel::{Location, Placement, Shaped};
use shell::seat::Perched;
use shell::tray::Ticket;
use shell::voice_settings::Work;
use shell::{
    Announcement, DockGeometry, EscapeAsk, NativeEvent, Presentation, TypingAsk, TypingEvent,
    WatchAsk,
};

pub(crate) type NormalWindows = [Option<(WindowState, WindowRef)>; 2];

pub(crate) type SetTaskbar =
    fn(Option<shell::TaskbarAttempt>) -> kumochi_shell_core::settings::TaskbarApplication;

/// The process's edges, which each system's backend answers: `main` starts, then the root runs.
pub(crate) trait Host {
    /// The link generation whose settings opened the profile. `None` revokes pending saves.
    fn shader_profile(_generation: Option<u64>) {}

    /// The roles the pump may ask of this backend, one `Capability` per `Role`.
    const REPORT: Report;

    /// Whether Settings' Delete everything may send its confirmation: the brain this backend starts
    /// must erase this system's own sign-ins and files, so each backend says so once its brain does.
    /// While false the final button stays disabled and a confirmation is never sent.
    const DELETE_EVERYTHING: bool;

    const VOICE_MODELS: kumochi_shell_core::settings::VoiceModels =
        kumochi_shell_core::settings::VoiceModels::NONE;

    /// The UI-thread setter, absent on hosts without an optional taskbar button.
    /// With no attempt it removes the button at shutdown.
    const SET_TASKBAR: Option<SetTaskbar> = None;

    /// What `start` admitted, which `main` holds for the process's life.
    type Held;

    /// Admits the launch before the backstop arms; an `Err` is the process's exit code.
    fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, Self::Held), ExitCode>;

    /// Prepares the root's link, which reports on `events` and asks each pair for `narration`.
    fn link(
        events: Sender<LinkEvent>,
        narration: Narration,
        live_budget: Option<u32>,
    ) -> std::io::Result<(LinkHandle, LinkStart)>;

    /// The default model the shell sends on each open connection, for a brain this backend starts
    /// on the drawing replay with no settings file to name it; none where the launcher names it.
    fn replay_model() -> Option<ModelChoice> {
        None
    }

    /// Which requests beyond the app's own reach the root's one quit.
    fn quit_requests() -> QuitRequestOptions;

    /// A backend that ends the engine without a quit request can still tell the brain.
    fn on_session_end(_owner: std::rc::Rc<shell::Quit>) {}

    /// The root just opened a window with a title bar, which isn't shown yet. Engine thread.
    fn opened() {}

    /// The app window and pop-out eligible for switching. Windows already lists each separately.
    fn watch_normal_windows(
        _windows: impl Fn() -> NormalWindows + Clone + 'static,
        _ignore: impl Fn() -> bool + 'static,
        _open: impl Fn() + 'static,
    ) {
    }

    /// Shows `sentence` in the system's own box with OK and Cancel and waits for the answer, off
    /// the engine thread: whether OK was chosen. Only Windows' install can leave a mixed pair.
    fn repair(_sentence: &str) -> bool {
        false
    }

    /// The one quit's last step, off the engine thread: what the backend holds for the process is
    /// released. The quit writes nothing after it, and a later line from anywhere may be dropped.
    fn release();

    /// Restart to update, once the quit has released, off the engine thread: a shell that
    /// installs a newer version itself does so now that its brain has gone, calling `began`
    /// first, and says whether the app opens again. Elsewhere the brain's last act starts the
    /// shell that installs.
    fn install_now(_began: impl FnOnce()) -> bool {
        false
    }

    /// Hands off an erase after the backend releases its process resources.
    fn restart() {
        std::process::exit(i32::from(kumochi_protocol::constants::SHELL_EXIT_RESTART));
    }

    /// Registers the backend's marker components and runs `root` until the app quits.
    fn run(root: Root) -> ExitCode;
}

/// Whose registration plain Esc is, which each backend states once (`Keys::PLAIN_ESCAPE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum EscapeSource {
    /// The dock keys' own (Windows): lost with them, and registered afresh by each newer keys.
    #[default]
    Keys,
    /// A lease of its own (the Mac's pointer), which neither lost keys nor newer keys touch.
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "Windows' plain Esc is its keys' own")
    )]
    Own,
}

/// The dock's keys and their shortcut listener, on the UI thread unless a function says otherwise.
pub(crate) trait Keys {
    /// Whose registration plain Esc is: the keys' own, lost with them and made afresh by each
    /// newer keys, or a lease of its own that neither touches.
    const PLAIN_ESCAPE: EscapeSource;

    /// Keeps the link, the route to the pump and the pump's cut reads for the dock's keys; queued
    /// before the first bind.
    fn watch(link: LinkHandle, route: Sender<NativeEvent>, cuts: CutView);

    /// Keeps where the shortcut listener reports; queued before the first bind.
    fn wire(route: Sender<NativeEvent>);

    /// Routes the armed listener to `to`, on the engine thread. The root asks only for a route newer
    /// than the last, once it has advanced the shared lease ratchet (`shortcut::advance`).
    fn route(to: Route);

    /// Holds or gives back plain Esc on the dock's keys, for a shown drawing, on the UI thread; its
    /// press comes back as a key effect.
    fn escape(ask: EscapeAsk);

    /// Gives the talk Esc back if `gesture`'s keys still hold it, on the UI thread: the pump's
    /// hold owner refused that hold.
    fn release_talk(gesture: GestureId);

    /// Hands a shortcut editor's `action` from the section `opening` to the armed key listener, on
    /// the UI thread. `live` is cleared when a newer action in that section supersedes it.
    fn press(
        opening: u64,
        node: Option<NodeId>,
        serial: u64,
        action: Action,
        live: Option<Arc<AtomicBool>>,
    );
}

/// Something a backend reports from the UI thread, which writes no log: the root writes it from
/// the blocking pool.
pub(crate) trait Log: Send + 'static {
    /// Writes fixed text with kinds and codes only, never content.
    fn log(self);
}

/// Writes a startup failure's log line off the UI and engine threads. The runtime's blocking
/// pool can panic when the OS refuses a thread, so this warning is best-effort.
pub(crate) fn note_failure(log: impl FnOnce() + Send + 'static) {
    drop(
        std::thread::Builder::new()
            .name("kumochi-note".into())
            .spawn(log),
    );
}

/// Nothing to report, for a backend with nothing to clean up or watch.
impl Log for () {
    fn log(self) {}
}

/// The windows the pump binds and places, and their capture exclusion, on the UI thread.
pub(crate) trait Surfaces {
    /// Keeps where the bound marker's end is told; queued before the first bind.
    fn watch(route: Sender<NativeEvent>);

    /// `Pending` keeps the dock hidden and calls `ready` once the adapter can answer.
    fn prepare_place(
        _surface: SurfaceId,
        _ready: impl FnOnce(bool) + 'static,
    ) -> std::task::Poll<Outcome> {
        std::task::Poll::Ready(Outcome::Done)
    }

    /// Carries out the pump's `request` against the window that the root's marker `node` sits in;
    /// `None` to ask again after a dock turn.
    fn answer(request: Request, node: Option<NodeId>) -> Option<Receipt>;

    /// Applies one capture-exclusion `op` to `slot`.
    fn exclude(slot: Slot, op: Op, held: Option<Held>) -> Reply;
}

/// Where this system's tray item was clicked.
pub(crate) type TrayAnchor = <Os as Dock>::TrayAnchor;

#[cfg(test)]
pub(crate) fn test_tray_anchor(point: [i32; 2]) -> TrayAnchor {
    Os::test_tray_anchor(point)
}

/// The dock's presentation and its tray, on the UI thread unless a function says otherwise.
pub(crate) trait Dock {
    /// A dock resource that couldn't be released, reported as it happens.
    type CleanupFailure: Log;

    /// Where the tray item was clicked, as this system's tray reports it.
    type TrayAnchor: Copy + std::fmt::Debug + Eq;

    /// An anchor at `point`, for a test's tray click.
    #[cfg(test)]
    fn test_tray_anchor(point: [i32; 2]) -> Self::TrayAnchor;

    /// Shows the dock as the pump wants it.
    fn present(want: Presentation);

    /// The placed pill's style is visible. Only the Windows start-up gate times this.
    fn pill_visible() {}

    /// Fits the placed dock to what it is sized for, once that changed, or as soon as the pointer
    /// lets go of it. No display change is told. On the UI thread.
    fn place_again() {}

    /// Settles the bar's preview `id`.
    fn settle(id: u64);

    /// Delivers the grant to the native source, which posts any refusal in input order.
    /// False when no source can receive it.
    fn grant_pull(_stamp: u64) -> bool {
        false
    }

    /// Ends a press on Kumo as shutdown starts, granted or not, and gives back the pointer and
    /// plain Esc it took. It asks nothing of any view.
    fn cancel_pull() {}

    /// Puts Kumo's own window at `frame`, in physical pixels where `scale` make a point of the
    /// dock's display, neither raising it nor taking the keyboard. On the UI thread. Whether it is there now.
    fn place_kumo(_frame: [i32; 4], _scale: f32) -> bool {
        false
    }

    /// Shows Kumo's own window directly above `host`'s in the stacking order, or above every
    /// window with none, and never takes the keyboard; whether it's there. On the UI thread.
    fn stand_kumo(_host: Option<HostId>) -> bool {
        false
    }

    /// Hides Kumo's own window until it next stands somewhere. On the UI thread.
    fn hide_kumo() {}

    /// Lets a press take Kumo where he sits, directly above that host and under his own window, or
    /// nowhere with none. Without it he only can't be picked up; whether his own window is still
    /// directly above the host. On the UI thread.
    fn grip_kumo(_grip: Option<(HostId, Perched)>) -> bool {
        true
    }

    /// Runs `serve` on the UI thread once the frame being shown is through, so that a window it
    /// orders is where it was put by the time it looks. The UI framework runs what it is given inside
    /// the frame.
    fn after_frame(serve: fn()) {
        serve();
    }

    /// Tells the pump `event` from the UI thread.
    fn tell(_event: NativeEvent) {}

    /// Where [`Self::tell`] goes, for another thread to tell the pump. On the UI thread.
    fn natives() -> Option<Sender<NativeEvent>> {
        None
    }

    /// Puts the puffs' sheet at `frame` as [`Self::place_kumo`] does his window, and directly
    /// behind that window while it is there.
    fn place_puffs(_frame: [i32; 4], _scale: f32) -> bool {
        false
    }

    /// Gives back the foreground the tray menu kept for a pick's window, unless a window took
    /// it. Only Windows lends the menu's foreground to the window a pick opens.
    fn tray_give_back() {}

    /// Offers the tray's Retry under `id`, or withdraws it; whether an offer is shown.
    fn offer(id: Option<u64>) -> Option<bool>;

    /// Sets the tray's status text, on the engine thread from the root's effect, which first runs
    /// as the root mounts.
    fn tooltip(text: String, natives: &Sender<NativeEvent>);

    /// Opens the tray menu for `ticket` at `at`, with `escape`'s Stop or Clear item, on the engine
    /// thread, from a task `root` owns, telling `natives` if it never opens.
    fn tray_menu(
        ticket: Ticket,
        at: Self::TrayAnchor,
        shows: shell::tray::MenuShows,
        root: Owner,
        natives: &Sender<NativeEvent>,
    );

    /// Reports each cleanup failure on `reports` from now; queued before the first bind.
    fn watch_cleanup(reports: Sender<Self::CleanupFailure>);

    /// Drops the cleanup reports' sender, once a dock still held by a turn has its own.
    fn finish_cleanup();

    /// Keeps the peek's visible button, so the dock's pointer can press it while it lives.
    fn peek_action(offer: Weak<kumochi_shell_core::presence::geometry::peek::Action>);
}

/// What the dock watches on the system, on the UI thread.
pub(crate) trait Watch {
    /// What fullscreen observation found by the time it stopped.
    type Summary: Log;

    /// Why the system's transparency setting isn't followed; the dock stays Solid.
    type Unwatched: Log;

    /// Readies the pointer's screen watch when the app starts, long before any release starts it.
    fn screen_prepare(route: &Sender<NativeEvent>);

    /// Carries out the pump's screen-watch `ask`.
    fn screen_run(ask: WatchAsk, route: &Sender<NativeEvent>);

    /// Ends the screen watch.
    fn screen_shutdown();

    /// Starts watching the window in front: which app it belongs to, and whether it's fullscreen on
    /// the primary display.
    fn fullscreen_start(route: &Sender<NativeEvent>);

    /// Stops watching the window in front.
    fn fullscreen_stop() -> Option<Self::Summary>;

    /// Tells `route` the richest backdrop the system can draw, now and at each change.
    fn backdrop_start(route: Sender<NativeEvent>) -> Result<(), Self::Unwatched>;

    /// Ends the backdrop's subscription. Quit always reaches this one, so the Mac also ends the app
    /// in front's and full screen's here.
    fn backdrop_stop();

    /// The input counter on the brain's clock, including for drawing paint stamps. Any thread.
    const INPUT_COUNTER: Option<fn() -> i64>;

    /// The counter for an implemented screen release path; none leaves holds voice only.
    const RELEASE_COUNTER: Option<fn() -> i64> = None;

    /// Where the pointer is, in physical desktop pixels; none when it can't be read. Any thread.
    fn cursor() -> Option<PhysicalPoint>;

    /// The primary display, which a drawing's host covers, in physical desktop pixels, and its
    /// scale; none when it can't be read. Any thread.
    fn primary_display() -> Option<(PhysicalRect, f32)>;

    fn display_at(point: PhysicalPoint) -> Option<(PhysicalRect, f32)> {
        Self::primary_display().filter(|(display, _)| display.contains(point))
    }

    /// Every monitor and its name, for a hold's release to name the one under its pointer; none
    /// when they can't be read. It takes milliseconds, so it runs on the blocking pool from the
    /// hold's start. Without it, the keys name the display as they read the pointer.
    const MONITORS: Option<fn() -> Option<Vec<Monitor>>> = None;

    /// Reads the frontmost ordinary window of another app, by its number, where the system tells
    /// of no other window of the app in front coming forward by itself: a release reads it, and
    /// again before its first mark. The read gives none when it can't tell. Any thread.
    const FRONT_WINDOW: Option<fn() -> Option<u32>> = None;

    /// Where the pointer is, with the display it's on named as it's read, so that another one can't
    /// pass for it once the displays change; no name where the system has none. Any thread.
    fn pointed() -> Option<(ReleasePointer, Option<DisplayId>)> {
        Self::cursor().map(|point| (ReleasePointer(point), None))
    }
}

/// The engine's timers, which a paced frame loop waits on between the frames it draws.
pub(crate) trait Timers {
    /// Millisecond timers while held.
    type Fine;

    /// Asks for millisecond timers until the value drops.
    fn fine() -> Self::Fine;
}

/// The system's own color scheme, which drawings under Match system take.
pub(crate) trait Scheme {
    /// Whether text fields paint the theme's `selection`, for a system whose own ignores the look.
    const THEMED_SELECTION: bool = true;

    /// Whether the system's apps are dark now, whatever look the app's windows show; any thread.
    fn system_dark() -> bool;
}

/// What the system lends a person beyond the windows: a screen reader's announcements, the
/// microphone's devices and Kumochi's own documents.
pub(crate) trait Aids {
    const GROW_AFTER_ADMISSION: bool = false;

    const MICROPHONES: bool = false;

    /// The blocked microphone's button, named for the settings it opens.
    const MICROPHONE_SETTINGS: kumochi_shell_core::strings::Text;

    /// Whether this system's package carries Kumochi's own documents for About to open.
    const DOCUMENTS: bool;

    /// Where the package puts About's documents given the path to the running executable.
    fn documents_dir(exe: &Path) -> Option<PathBuf> {
        exe.parent()
            .filter(|_| Self::DOCUMENTS)
            .map(Path::to_path_buf)
    }

    /// Starts announcing what's posted on the returned sender, on the engine thread, from a task
    /// `root` owns, until its deadline.
    fn announce_start(link: Option<LinkHandle>, root: Owner) -> Sender<(Announcement, Instant)>;

    /// Carries out microphone settings `work` off the UI and engine threads, telling `natives`.
    fn microphones(natives: &Sender<NativeEvent>, work: Work);
}

/// What a permissions backend tells the pump.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    all(not(target_os = "macos"), not(test)),
    expect(
        dead_code,
        reason = "only the Mac's backend reads or asks for a permission"
    )
)]
pub(crate) enum GrantReport {
    /// The newest read's answer for its grant, none when it failed.
    Read(Grant, ReadId, Option<Seen>),
    /// Where a press led, or why nothing was asked.
    Asked(AttemptId, Result<GrantRoute, Refused>),
    /// The system answered the microphone prompt.
    MicrophoneAnswered(AttemptId, Access),
    /// Where System Settings' window is now, or that the helper has nowhere to show.
    Anchor(AttemptId, Option<Area>),
    /// System Settings' window is gone, told once.
    Gone(AttemptId),
    /// The helper shows, and the grant is due a read.
    Due(AttemptId),
    /// The helper's tile ended its drag; not a permission result.
    Dropped(AttemptId),
    /// A periodic read that didn't run: the helper it was for no longer showed.
    Unread(Grant, ReadId),
}

/// The system's permissions, read and asked for by a backend that has any. Each call returns at
/// once and does its work on the backend's own thread, never the UI or engine thread.
pub(crate) trait Grants {
    /// What this system puts behind a permission it can read and ask for. With none the pump has
    /// no rows, so of what's below only `control_pane` is ever called.
    const GATED: &'static [Grant] = &[];

    /// What this system calls the pane that holds the permission to use other apps.
    fn control_pane() -> ControlPane {
        ControlPane::default()
    }

    /// Reads `grant` without prompting, and tells `Read` for the newest read of that grant; one
    /// a newer read replaced tells nothing.
    fn read(_tell: impl Fn(GrantReport) + Clone + Send + 'static, _grant: Grant, _id: ReadId) {}

    /// Carries out one press the pump admitted, reading the system afresh first, and tells
    /// `Asked`. The microphone prompt also tells `MicrophoneAnswered`, possibly straight away.
    fn ask(
        _tell: impl Fn(GrantReport) + Clone + Send + Sync + 'static,
        _id: AttemptId,
        _grant: Grant,
        _how: How,
    ) {
    }

    /// Follows the System Settings window the attempt opened, telling `Anchor`, `Gone` and `Due`
    /// within the follow's bounds. Called on the UI thread.
    fn follow(_tell: impl Fn(GrantReport) + Clone + Send + 'static, _id: AttemptId) {}

    /// The read `Due` asked for, as `read` does, but only while attempt `id`'s helper still shows
    /// as it starts; else it tells `Unread`.
    fn poll(
        tell: impl Fn(GrantReport) + Clone + Send + 'static,
        _id: AttemptId,
        grant: Grant,
        read: ReadId,
    ) {
        Self::read(tell, grant, read);
    }

    /// Whether attempt `id`'s helper shows where it was last told. Called on the UI thread.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "what the helper says is one yes or no"
    )]
    fn helper_shown(_id: AttemptId, _shows: bool) {}

    /// Opens the attempt's fixed link again.
    fn show(_id: AttemptId) {}

    /// Marks `id` dead and returns: nothing queued for it reaches the system or tells.
    fn retire(_id: AttemptId) {}
}

/// Whether Kumochi opens when the user signs in, as the system's own entry says. The entry is the
/// setting's only record: nothing is saved beside it, so a choice the user made in the system's
/// own settings is what the row reads, and nothing here ever overrides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoginState {
    On,
    Off,
    /// The entry is there, but the user turned it off in the system's startup settings (Task
    /// Manager's Startup apps on Windows): only they can turn it back on, there.
    OffInStartupApps,
}

/// What a press asks of the system's entry: the user's Startup apps choice is never one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoginChange {
    On,
    Off,
}

/// What General's sign-in row says. Each system has its own name for the setting and for the
/// place its own switch for it lives, so the backend that keeps the entry names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoginWords {
    /// The row's label.
    pub(crate) label: Text,
    /// The system refused a change.
    pub(crate) refused: Text,
    /// The user's choice in the system's startup settings holds the entry off, and where that is.
    pub(crate) held: Text,
    /// The entry couldn't be read.
    pub(crate) unread: Text,
}

/// The system's entry that opens Kumochi at sign-in: the Run value on Windows, and on the Mac
/// `SMAppService`'s main app item, whose contract is the same.
pub(crate) trait Login {
    /// Whether this backend keeps the entry; General shows its row only where it does.
    const LOGIN: bool;

    /// The row's words on this system.
    const WORDS: LoginWords;

    /// The entry as the system holds it now, or `None` when it can't be read. Blocks, so never
    /// on the UI thread.
    fn login() -> Option<LoginState>;

    /// Makes the entry `to`: `On` adds it, `Off` removes it. `false` when the system refused,
    /// or when the user turned it off in the system's startup settings, which only they may undo.
    /// Blocks, so never on the UI thread.
    fn set_login(to: LoginChange) -> bool;
}

/// The state a Run value `run` gives, with `approved`, the first byte of Startup apps' record of
/// it: odd once the user turned it off there. A value that isn't `command`, this executable's
/// quoted path in any letter case, opens another copy, so it isn't this one's entry.
// shortcut: Startup apps' record isn't documented; Task Manager marks a disabled entry with an odd
// first byte, as Windows 10 and 11 do; read it through an API once Windows offers one.
#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only Windows keeps a Run value")
)]
pub(crate) fn login_state(run: Option<&str>, command: &str, approved: Option<u8>) -> LoginState {
    match (run, approved) {
        (Some(_), Some(flag)) if flag & 1 == 1 => LoginState::OffInStartupApps,
        (Some(value), _) if value.to_lowercase() == command.to_lowercase() => LoginState::On,
        _ => LoginState::Off,
    }
}

/// The marker component a window's content mounts so its backend can find that window. Each backend
/// registers its own component under this name.
pub(crate) const WINDOW_MARKER: &str = "shell/window-marker";

/// The typing panel's marker, which its content mounts.
pub(crate) const PANEL_MARKER: &str = "shell/panel-marker";

/// The open picker serial, or zero. Native keys also check the panel owns the foreground.
pub(crate) static DISMISS_ESCAPE: AtomicU64 = AtomicU64::new(0);

#[cfg(any(windows, target_os = "macos"))]
fn dismiss_escape_owner() -> Option<u64> {
    let serial = DISMISS_ESCAPE.load(std::sync::atomic::Ordering::Relaxed);
    (serial != 0).then_some(serial)
}

/// The marker of Kumo's own window, which its content mounts.
pub(crate) const KUMO_MARKER: &str = "shell/kumo-marker";

/// The marker of the sheet Kumo's puffs show on.
pub(crate) const PUFF_MARKER: &str = "shell/puff-marker";

/// The dock's marker, which the root's dock window mounts.
pub(crate) const DOCK_MARKER: &str = "shell/marker";

/// Kumochi's row in the permission helper, which a drag lifts.
pub(crate) const GRANT_TILE: &str = "shell/grant-tile";
pub(crate) const GRANT_TILE_ENDED: &str = "ended";
/// The tile's props for the colours of its name and of its fill: red, green, blue and alpha, each
/// 0 to 1.
pub(crate) const GRANT_TILE_INK: &str = "ink";
pub(crate) const GRANT_TILE_FILL: &str = "fill";

/// The quit question's marker, which its window mounts.
pub(crate) const QUIT_MARKER: &str = "shell/quit-marker";

/// A marker's one prop: `true` once its parent is the window it marks.
pub(crate) const ADOPTED: &str = "adopted";

pub(crate) type PanelFrame =
    Result<Option<Placement>, kumochi_shell_core::presence::stage::admission::SiteChanged>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ComposerFocus {
    Request,
    Deferred,
    #[cfg(target_os = "macos")]
    Already(NodeId),
}

impl ComposerFocus {
    fn early(self) -> Option<NodeId> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Already(node) => Some(node),
            Self::Request | Self::Deferred => None,
        }
    }
}

/// The shared windows' asks of the system, on the UI thread.
pub(crate) trait Panels {
    /// Whether the pop-out's window is confirmed hidden; `false` leaves the hide unconfirmed.
    fn popout_hidden() -> bool;

    /// Whether the system brings an app's windows back when it starts again, so a pop-out the
    /// last run left open reopens. Windows doesn't for an app that registers no restart; the Mac
    /// says so in System Settings. Any thread.
    fn popout_reopens() -> bool {
        false
    }

    /// Whether the system can ever bring an app's windows back; where it can't, the window-open
    /// record is neither written nor read.
    const POPOUT_CAN_REOPEN: bool = false;

    /// Whether the system's file window for images is this platform's own, not `NativeShell`'s
    /// dialog. The Mac's is: `NativeShell` hangs its sheet on the app's main window, which there
    /// is the dock and never takes the keyboard.
    const OWN_FILE_WINDOW: bool = false;

    /// Opens that file window over the window `over` sits in, for as many files of `types` as
    /// there is `room` for, and tells the pump its answer for `id` only after it has taken the
    /// window down.
    fn pick_images(
        _id: kumochi_shell_core::attach::AttachId,
        _over: NodeId,
        _title: &str,
        _types: &[&str],
        _room: usize,
    ) {
    }

    /// Whether a window of this app's own is in front of every other app's, read now. Asked as
    /// `NativeShell`'s file dialog closes, so never where the file window is the platform's own.
    /// Any thread.
    fn own_window_in_front() -> bool {
        false
    }

    /// Closes that file window if it is open, and answers for it as cancelled. It is a sheet on
    /// its host, which goes before the host is hidden or closed.
    fn close_file_window() {}

    /// Restores and activates the pop-out's window while `current` holds: `Some(true)` only once it
    /// is confirmed shown and in front, `Some(false)` when it won't be. `None` while it was asked
    /// for and isn't there yet: the next look has `asked`, and only reads it.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the window was asked for before"
    )]
    fn popout_restore(asked: bool, current: impl Fn() -> bool) -> Option<bool>;

    /// The panel geometry the placed dock confirms for `opening`; `None` once it doesn't.
    fn dock_geometry(opening: u64) -> Option<DockGeometry>;

    /// Whether the dock is inside a turn of its own, which the panel's asks wait out.
    fn dock_busy() -> bool;

    /// Serves `opening` from now, and gives the panel's frame against the dock placed at
    /// `position`; `Ok(None)` when there is no dock to measure, or `SiteChanged` when the proof no
    /// longer fits. `None` waits out a native turn or the previous opening.
    fn frame(
        opening: u64,
        position: Position,
        permit: Option<kumochi_shell_core::presence::stage::admission::Permit>,
    ) -> Option<PanelFrame>;

    /// Installs the input shape of the placement the dock confirms for `opening`, once the panel
    /// is shown and moved to it; `Gone` once the opening, its placement or `due` is gone. `None`
    /// to ask again: inside a dock turn, or until the panel is identified, shown, passive and fits.
    fn ensure_shape(opening: u64, due: Instant) -> Option<Shaped>;

    /// The typing panel's window attributes for taking `pointer` input, merged over the shared ones.
    fn panel_input(pointer: WindowPointerEvents) -> WindowAttributes;

    /// Whether the laid-out `node` sits inside the identified panel.
    fn lays_out_in_panel(node: NodeId) -> bool;

    /// Gives the visible panel the keyboard, once per opening: `Activated` once it is read back
    /// in front, `Refused` when it can't be, `Shown` for an opening already tried. `None` to ask
    /// again inside a dock turn. `field` is the panel's own input, which a platform may focus in
    /// the same turn.
    fn show(opening: u64, field: Option<NodeId>) -> Option<(TypingEvent, ComposerFocus)>;

    fn show_reopened(opening: u64, field: Option<NodeId>) -> Option<(TypingEvent, ComposerFocus)> {
        Self::show(opening, field)
    }

    /// Whether the activated panel still holds the keyboard for `opening`. If an early `field`
    /// was reported, it must still be the first responder.
    fn confirm_field(opening: u64, field: Option<NodeId>) -> bool;

    /// Where the foreground went while `opening` is lost; `None` once it isn't served. A window
    /// of Kumochi's own process, such as the quit question or the pop-out, is never `Elsewhere`.
    fn depart(opening: u64) -> Option<Location>;

    /// Stops serving the hide's opening, first handing the keyboard back for a `restore`: `true`
    /// once done, `false` for an opening not served. `None` to ask again: inside a dock turn, or
    /// while the foreground is changing. A panel that never took the foreground may hand the
    /// keyboard back only as it orders out.
    fn hide(ask: &TypingAsk) -> Option<bool>;

    /// Whether the identified panel is shown; `None` when no panel is identified.
    fn panel_shown() -> Option<bool>;

    /// Whether the quit question `ticket` is confirmed hidden; `false` leaves it unproved.
    fn quit_hidden(ticket: u64) -> bool;

    /// Brings the shown quit question `ticket` to the front; whether one was there to ask.
    fn quit_activate(ticket: u64) -> bool;
}

/// `NativeShell`'s storage folder inside the profile's product folder `product`: the window
/// placements and web storage that a throwaway profile must isolate and an erase must remove.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn window_state_dir(product: &Path) -> PathBuf {
    product.join(kumochi_protocol::constants::WINDOW_STATE_DIR)
}

/// The text engine the platform's views lay out with, for headless tests.
#[cfg(all(test, windows))]
pub(crate) type TextEngine = nsh_platform_windows::DWriteTextEngine;
#[cfg(all(test, target_os = "macos"))]
pub(crate) type TextEngine = nsh_platform_macos::CoreTextEngine;
/// Elsewhere there's no backend here, so the core's approximation.
#[cfg(all(test, not(any(windows, target_os = "macos"))))]
pub(crate) type TextEngine = nsh_core::ApproxTextEngine;

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use nsh_core::element::{
        Component, IntoElement, NoEvent, ParentElement, Root, Scope, text, view,
    };
    use nsh_core::{Core, MountItem, Points, Size};

    struct Label;

    impl Component for Label {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            view().child(text(|| "Kumo".to_owned()))
        }
    }

    #[test]
    fn a_themed_view_lays_out_its_text_headless_with_the_platform_engine() {
        let mut core = Core::new(
            super::TextEngine::default(),
            Size::new(Points(440.0), Points(500.0)),
        );
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Label>(|| ()));
        let mounted = core.commit().expect("mounted");
        let laid_out: Vec<_> = mounted
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, content, .. } => Some((
                    text.text.as_str(),
                    content.size.width > Points(0.0) && content.size.height > Points(0.0),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(laid_out, [("Kumo", true)], "one text, measured");
    }
}

#[cfg(test)]
mod login_tests {
    use super::{LoginState, login_state};

    /// The entry is on only while the Run value opens this executable and Startup apps hasn't
    /// turned it off; a choice made there reads as that, whatever the value holds. Mutations: read
    /// any value as on; read the even "enabled" byte as off; let a disabled record read on.
    #[test]
    fn the_run_value_and_startup_apps_give_the_entry_s_state() {
        let command = r#""C:\Users\me\AppData\Local\Programs\Kumochi\kumochi.exe""#;
        let other = r#""D:\old\kumochi.exe""#;
        for (name, run, approved, want) in [
            ("no value", None, None, LoginState::Off),
            ("a stale disabled record", None, Some(3), LoginState::Off),
            ("this executable", Some(command), None, LoginState::On),
            (
                "this executable in another letter case",
                Some(r#""c:\users\ME\AppData\Local\Programs\Kumochi\Kumochi.exe""#),
                None,
                LoginState::On,
            ),
            (
                "enabled in Startup apps",
                Some(command),
                Some(2),
                LoginState::On,
            ),
            (
                "enabled, another byte",
                Some(command),
                Some(6),
                LoginState::On,
            ),
            (
                "disabled in Startup apps",
                Some(command),
                Some(3),
                LoginState::OffInStartupApps,
            ),
            (
                "disabled, another byte",
                Some(command),
                Some(7),
                LoginState::OffInStartupApps,
            ),
            ("another copy", Some(other), None, LoginState::Off),
            (
                "another copy, disabled",
                Some(other),
                Some(3),
                LoginState::OffInStartupApps,
            ),
        ] {
            assert_eq!((name, login_state(run, command, approved)), (name, want));
        }
    }
}
