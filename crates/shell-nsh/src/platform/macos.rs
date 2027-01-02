//! The Mac's backend, for the Dev and Release editions. The shell is its brain's parent, so the
//! lock and log come after the brain's READY, in the link's first touch, and this backend holds
//! them in its slot until the one quit's last step. It binds, places and presents the dock's window,
//! takes the dock's hover and clicks, shows the menu bar item and serves the typing panel, and
//! hears the dock's keys through an event tap once Input Monitoring is granted. It reads the pointer,
//! the primary display, whether an app is full screen on it, the input counter and Reduce
//! Transparency, and announces the peek's status; its sign-in entry stays off until a desk check,
//! its screen watch hears what macOS tells for one lease (`platform/screen_watch.rs`), and its
//! microphone list reads Core Audio.

use std::io::Write as _;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use async_channel::Sender;
use kumochi_protocol::constants::{self, AppleIds, ParentBoundStart, ProductIdentity, StartMode};
use kumochi_protocol::message::{
    ConnectionKind, Effort, GestureId, ModelChoice, ModelSlug, Narration,
};
use kumochi_protocol::update::Install;
use kumochi_shell_core::escape::EscapeAsk;
use kumochi_shell_core::input::shortcut::binding::{Action, Route};
use kumochi_shell_core::instance::{FirstTouchError, InstanceLock};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, LinkStart, Refusal};
use kumochi_shell_core::platform::macos::desktop::{DisplayWatch, KeyWatch};
use kumochi_shell_core::platform::macos::{Admitted, run_brain, support_dir};
use kumochi_shell_core::presence::role::{Report, Role};
use kumochi_shell_core::settings::VoiceModels;
use kumochi_shell_core::startup;
use kumochi_shell_core::voice::gates::CutView;
use nsh_core::NodeId;
use nsh_core::desktop::QuitRequestOptions;
use nsh_core::element::desktop::on_reopen;
use nsh_core::element::{Root, blocking, cleanup, computed, effect, run_on_main_thread, spawn};
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use nsh_platform_macos::objc2_foundation::{NSUserDefaults, ns_string};
use nsh_platform_macos::{ActivationPolicy, AppOptions, AppSource, CacheOptions, run_app};

use super::shell::NativeEvent;
use super::{EscapeSource, Host, Keys, NormalWindows, Scheme, Timers};
use crate::launch::{Launch, LaunchError};

mod aids;
mod binding;
mod dock;
mod file_window;
mod grant_tile;
mod grants;
mod handle;
mod keys;
mod login;
mod pointer;
mod shortcut;
mod tray;
mod typing;
mod watch;

/// The lock and log first touch admitted.
static ADMITTED: Mutex<Slot<Admitted>> = Mutex::new(Slot::Empty);
/// The owned link, so a failed start can say why it ended.
static LINK: OnceLock<LinkHandle> = OnceLock::new();

pub(crate) struct Mac;

/// The dock keys, behind an event tap; plain Esc is the pointer's one lease, shared with the bar's
/// drag. The shortcut editor's focused listener is the same tap.
impl Keys for Mac {
    const PLAIN_ESCAPE: EscapeSource = EscapeSource::Own;

    fn watch(link: LinkHandle, route: Sender<NativeEvent>, cuts: CutView) {
        shortcut::watch_voice_over(route.clone());
        keys::watch(link, route, cuts);
    }

    fn wire(route: Sender<NativeEvent>) {
        shortcut::wire(route);
    }

    fn route(to: Route) {
        shortcut::route(to);
    }

    fn escape(ask: EscapeAsk) {
        pointer::draw(ask);
    }

    fn release_talk(gesture: GestureId) {
        keys::release_talk(gesture);
    }

    fn press(
        opening: u64,
        node: Option<NodeId>,
        serial: u64,
        action: Action,
        live: Option<Arc<AtomicBool>>,
    ) {
        shortcut::press(opening, node, serial, action, live);
    }
}

/// Nothing to hold: macOS timers are taken to fire on time (assumed, unmeasured).
pub(crate) struct OnTime;

impl Timers for Mac {
    type Fine = OnTime;

    fn fine() -> OnTime {
        OnTime
    }
}

impl Scheme for Mac {
    /// `AppKit` resolves its own in the look's appearance, in the highlight colour the person chose.
    const THEMED_SELECTION: bool = false;

    /// The system's appearance as System Settings keeps it, which the app's own appearance, set
    /// by the look, leaves alone; light when the key is absent.
    // shortcut: read once on a Mac, in Dark, where the drawing took the dark look; Light, Auto appearance and how soon a change is seen are unchecked, check them at the first-light desk session.
    fn system_dark() -> bool {
        NSUserDefaults::standardUserDefaults()
            .stringForKey(ns_string!("AppleInterfaceStyle"))
            .is_some_and(|style| style.to_string() == "Dark")
    }
}

/// Whether macOS brings an app's windows back when it opens again: System Settings' "Close
/// windows when quitting an application" off, which `defaults` keeps as `NSQuitAlwaysKeepsWindows`.
// shortcut: a relaunch by "Reopen windows when logging back in" reads as any opening, so after a
// sign-in the window follows this setting, not that one; tell it apart once the quit can learn it
// was a logout's.
pub(crate) fn quit_keeps_windows(defaults: &NSUserDefaults) -> bool {
    defaults.boolForKey(ns_string!("NSQuitAlwaysKeepsWindows"))
}

impl Host for Mac {
    const DELETE_EVERYTHING: bool = !constants::SCOPED_GATE;

    /// Speech input only where the brain starts its worker: `ProductIdentity::mac_speech`,
    /// outside first light. Any other build's Settings says it has none.
    const VOICE_MODELS: VoiceModels = VoiceModels {
        speech_input: ProductIdentity::ACTIVE.mac_speech() && cfg!(not(feature = "first-light")),
        spoken_replies: true,
    };

    /// The dock's window, plain Esc, drawings, the dock's keys and the pointer with the screen
    /// watch's sources, which only an edition `start` admits reaches. Keys whose tap is refused,
    /// as without Input Monitoring, tell the pump `KeysLost`.
    const REPORT: Report = Report::wired(&[
        Role::Surfaces,
        Role::Escape,
        Role::Drawing,
        Role::Keys,
        Role::Pointer,
    ]);

    /// The slot, which first touch fills later.
    type Held = Hold;

    fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, Hold), ExitCode> {
        let launch = admit(ProductIdentity::ACTIVE, launch)?;
        if launch.install.is_some_and(installing) {
            return Err(ExitCode::SUCCESS);
        }
        Ok((launch, Hold))
    }

    /// The owned link, whose first touch takes the lock and starts the log, and whose later
    /// touches check them again.
    fn link(
        events: Sender<LinkEvent>,
        narration: Narration,
        live_budget: Option<u32>,
    ) -> std::io::Result<(LinkHandle, LinkStart)> {
        owned_link(events, narration, live_budget)
    }

    /// The replay's model at low effort, only when `link` starts the brain on the replay: first
    /// light's replay takes only a new root, and its catalog is empty while signed out.
    fn replay_model() -> Option<ModelChoice> {
        replay_model(super::app::start_mode())
    }

    /// Logout, restart and shutdown too, so each runs the one quit before `AppKit` ends the process.
    fn quit_requests() -> QuitRequestOptions {
        QuitRequestOptions::default().system(true)
    }

    fn watch_normal_windows(
        windows: impl Fn() -> NormalWindows + Clone + 'static,
        ignore: impl Fn() -> bool + 'static,
        open_app: impl Fn() + 'static,
    ) {
        let open = windows.clone();
        let policy = computed(move || activation_policy(&open()));
        effect(move || apply_policy(policy.get()));
        on_reopen(move || {
            if ignore() {
                return;
            }
            let target = windows()
                .into_iter()
                .flatten()
                .min_by_key(|(state, _)| (!state.focused, state.minimized));
            match target {
                // `show`, not `focus`: it only asks for activation, so a late one can't take the
                // keyboard back after a switch away.
                Some((state, window)) if !state.focused => window.show(),
                Some(_) => {}
                None => open_app(),
            }
        });
    }

    /// Empties the slot: the log closes, then the lock is released.
    fn release() {
        slot().end();
    }

    /// However the install ends, the app opens again: updated, or as it was.
    fn install_now(began: impl FnOnce()) -> bool {
        began();
        let _ended = run_brain(Install::Pressed.args(), constants::UPDATE_INSTALL_WAIT);
        true
    }

    fn restart() {
        if LINK.get().is_some_and(LinkHandle::restart_reaped) {
            nsh_core::element::desktop::restart();
        }
    }

    /// Starts the app on the main thread as an accessory until a normal window opens; a logout's
    /// quit ends the process in `AppKit` instead.
    fn run(root: Root) -> ExitCode {
        let options = app_options();
        let mtm = MainThreadMarker::new().expect("main runs the app on the main thread");
        binding::register(&options.components, mtm);
        grant_tile::register(&options.components, mtm);
        let _displays = DisplayWatch::new(dock::displays_changed, mtm);
        let _keys = KeyWatch::new(|key| pointer::front(dock::front(key)), mtm);
        // Always `SUCCESS` on the Mac: the ending is read from the slot.
        let _ran = run_app(AppSource::Rust(root), options);
        let ending = slot().ending();
        if let Some(line) = ending_for(LINK.get(), ending) {
            let _unwritten = writeln!(std::io::stderr(), "{line}");
        }
        ending
    }
}

fn app_options() -> AppOptions {
    let product = support_dir()
        .ok()
        .map(|support| support.join(constants::DATA_DIR));
    AppOptions {
        app_id: constants::SHELL_APP_ID.to_owned(),
        data_dir: product.map(|product| super::window_state_dir(&product)),
        title: constants::DISPLAY_NAME.to_owned(),
        activation_policy: ActivationPolicy::Accessory,
        cache: CacheOptions::off(),
        ..AppOptions::default()
    }
}

fn activation_policy(windows: &NormalWindows) -> NSApplicationActivationPolicy {
    if windows.iter().any(Option::is_some) {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    }
}

#[cfg(test)]
pub(crate) use typing::hold as hold_keyboard;

#[cfg(test)]
type PolicySetter = fn(NSApplicationActivationPolicy) -> bool;

#[cfg(test)]
thread_local! {
    pub(super) static POLICY_SETTER: std::cell::Cell<Option<PolicySetter>> = const { std::cell::Cell::new(None) };
}

thread_local! {
    /// Dropping to Accessory deactivates the app, which takes the keyboard from the
    /// non-activating typing panel it handed it to, so that waits until the panel lets it go:
    /// dropping this sender wakes the request that waits.
    static WAITING: std::cell::RefCell<Option<async_channel::Sender<()>>> = const { std::cell::RefCell::new(None) };
}

/// What asking for a policy did.
enum Asked {
    Set,
    Refused,
    /// Closes when the typing panel lets go of the keyboard or a newer request asks.
    WaitsForPanel(async_channel::Receiver<()>),
}

fn ask_policy(policy: NSApplicationActivationPolicy) -> Asked {
    WAITING.take();
    if policy == NSApplicationActivationPolicy::Accessory && typing::holds_keyboard() {
        let (release, released) = async_channel::bounded(1);
        WAITING.set(Some(release));
        Asked::WaitsForPanel(released)
    } else if set_policy(policy) {
        Asked::Set
    } else {
        Asked::Refused
    }
}

/// The typing panel let go of the keyboard: the request that waited for it asks again.
fn keyboard_released() {
    WAITING.take();
}

fn set_policy(policy: NSApplicationActivationPolicy) -> bool {
    #[cfg(test)]
    if let Some(set) = POLICY_SETTER.get() {
        return set(policy);
    }
    let mtm = MainThreadMarker::new().expect("the platform runs this on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.activationPolicy() == policy || app.setActivationPolicy(policy)
}

fn apply_policy(policy: NSApplicationActivationPolicy) {
    let live = Arc::new(AtomicBool::new(true));
    let retire = Arc::clone(&live);
    cleanup(move || retire.store(false, Ordering::Release));
    let attempt = move || {
        let live = Arc::clone(&live);
        run_on_main_thread(move || live.load(Ordering::Acquire).then(|| ask_policy(policy)))
    };
    let mut applied = attempt();
    spawn(async move {
        let regular = policy == NSApplicationActivationPolicy::Regular;
        let mut refused = false;
        loop {
            match applied.await {
                Ok(Some(Asked::Refused)) if !refused => refused = true,
                Ok(Some(Asked::WaitsForPanel(released))) => {
                    while released.recv().await.is_ok() {}
                    refused = false;
                }
                Err(_) | Ok(Some(Asked::Refused)) => {
                    drop(blocking(|| {
                        tracing::warn!("could not update the app's Dock presence");
                    }));
                    break;
                }
                Ok(Some(Asked::Set)) => {
                    drop(blocking(move || {
                        tracing::debug!(regular, "updated the app's Dock presence");
                    }));
                    break;
                }
                Ok(None) => break,
            }
            applied = attempt();
        }
    });
}

/// The line a run ends with, from the link's latest reason.
fn ending_for(link: Option<&LinkHandle>, ending: ExitCode) -> Option<String> {
    ending_line(ending, link.and_then(LinkHandle::reason))
}

/// The Mac's Dev diagnostic. Profile recovery and a busy history can stop the brain after first
/// touch admitted the shell's log and lock, so those refusals need a line even when the shell exits 0.
fn ending_line(ending: ExitCode, refusal: Option<Refusal>) -> Option<String> {
    let why = match refusal {
        Some(Refusal::StoreRetired) => {
            return Some(format!(
                "{}: the brain exited {}: the store is missing or empty and an old copy may remain; \
                 preserve the entire \"{}\" folder and move it aside before restarting",
                constants::DISPLAY_NAME,
                constants::BRAIN_EXIT_STORE_RETIRED,
                constants::DATA_DIR
            ));
        }
        Some(Refusal::EraseOwed) => {
            return Some(format!(
                "{}: the brain exited {}: can't rule out a pending erase in \"{}\"; \
                 finish the erase with a build that can complete it",
                constants::DISPLAY_NAME,
                constants::BRAIN_EXIT_ERASE_OWED,
                constants::DATA_DIR
            ));
        }
        Some(Refusal::BrainBusy) => {
            let busy = format!(
                "the brain exited {}: this user's profile is in use by another session or program",
                constants::BRAIN_EXIT_BUSY
            );
            if ending == ExitCode::SUCCESS {
                return Some(format!("{}: {busy}", constants::DISPLAY_NAME));
            }
            busy
        }
        _ if ending == ExitCode::SUCCESS => return None,
        Some(Refusal::FolderUntrusted) => format!(
            "the brain exited {}: its data folder \"{}\", a folder above it or its lock isn't \
             private to this user, so nothing was opened; fix its permissions or move it aside",
            constants::BRAIN_EXIT_FOLDER_UNTRUSTED,
            constants::DATA_DIR
        ),
        Some(Refusal::FirstTouch(error)) => format!("first touch at the brain's READY: {error}"),
        Some(Refusal::Expired) => "the brain didn't connect before the deadline".to_owned(),
        Some(Refusal::Connect | Refusal::MixedPair) => "no brain reached READY".to_owned(),
        Some(Refusal::Lost) => "the link to the brain was lost".to_owned(),
        None => "the app ended before the brain was ready".to_owned(),
    };
    Some(format!(
        "{}: nothing was admitted; {why}",
        constants::DISPLAY_NAME
    ))
}

/// `main`'s hold on the slot for the process's life, as Windows' `main` holds its lock: letting
/// go empties it, if the quit hasn't.
pub(crate) struct Hold;

impl Drop for Hold {
    fn drop(&mut self) {
        slot().end();
    }
}

/// Checks that [`AppleIds::admitted`] allows the edition before acting on the parsed flags. Any
/// other edition is the brain's 69 for unsupported; with no log before first touch, a bad flag ends
/// 1 unlogged.
fn admit(
    identity: ProductIdentity,
    launch: Result<Launch, LaunchError>,
) -> Result<Launch, ExitCode> {
    if AppleIds::admitted(identity).is_none() {
        return Err(ExitCode::from(super::UNSUPPORTED));
    }
    launch.map_err(|_| ExitCode::FAILURE)
}

/// The first act of a start, before any brain runs: whether this start ends here. A copy that
/// updates itself hands a newer version it holds to the brain's one-shot, which puts it in this
/// app's place; the new app then opens once this process has ended. A start also ends while
/// another start's install is at work, and that one opens the app.
fn installing(asked: Install) -> bool {
    let Ok(support) = support_dir() else {
        return false;
    };
    let installed = std::cell::Cell::new(false);
    let install = constants::UPDATE_SOURCE.map(|_| {
        || {
            let code = run_brain(asked.args(), constants::UPDATE_INSTALL_WAIT);
            let installing = Some(constants::UPDATE_INSTALLING.into());
            installed.set(code.as_ref().is_ok_and(|code| *code == installing));
            code
        }
    });
    let data = support.join(ProductIdentity::ACTIVE.data_dir);
    if !startup::installing(&data, constants::UPDATE_ARCHIVE, install) {
        return false;
    }
    if installed.get()
        && let Err(error) = nsh_core::restart::spawn_after_exit()
    {
        let _unwritten = writeln!(std::io::stderr(), "the updated app wasn't opened: {error}");
    }
    true
}

/// The model a brain started serving `mode` needs chosen: the replay's, at low effort on `ChatGpt`,
/// for `Draw` alone.
fn replay_model(mode: StartMode) -> Option<ModelChoice> {
    (mode == StartMode::Draw).then(|| ModelChoice {
        model: ModelSlug::new(constants::DRAW_REPLAY_MODEL).expect("the replay's model is a slug"),
        effort: Effort::Low,
        connection: ConnectionKind::ChatGpt,
    })
}

fn owned_link(
    events: Sender<LinkEvent>,
    narration: Narration,
    live_budget: Option<u32>,
) -> std::io::Result<(LinkHandle, LinkStart)> {
    use kumochi_protocol::message::AudioSession;
    use kumochi_shell_core::link::{self, AtReady};

    let (link, start) = link::prepare_owned(
        events,
        AudioSession::QueuedRequired,
        narration,
        AtReady::with_access(first_touch),
        ParentBoundStart {
            mode: super::app::start_mode(),
            live_budget,
        },
    )?;
    let _first = LINK.set(link.clone());
    Ok((link, start))
}

/// First touch at each brain's READY, on the link's worker. The first takes the lock in the
/// product folder the brain made and starts the log in its storage, both kept in the slot; a later
/// one checks the held lock's folders again.
fn first_touch() -> Result<kumochi_shell_core::link::ReadyAccess, FirstTouchError> {
    use kumochi_shell_core::link::ReadyAccess;

    let mut slot = slot();
    if let Slot::Held(held) = &mut *slot {
        let previous = held.access();
        let access = held.retry_ready()?;
        if previous == ReadyAccess::MaintenanceOnly && access == ReadyAccess::Ordinary {
            started();
        }
        return Ok(access);
    }
    admit_once(&mut slot, || {
        let support = support_dir().map_err(|_| FirstTouchError::Refused)?;
        let lock = InstanceLock::try_acquire_existing(&support)?;
        Admitted::start(lock).map_err(|_| FirstTouchError::Log)
    })?;
    let Slot::Held(held) = &*slot else {
        unreachable!("first touch holds the admitted lock")
    };
    Ok(held.access())
}

/// Fills `slot` from `admit`, and only then writes the one "shell started" line.
fn admit_once<T: AsRef<InstanceLock>>(
    slot: &mut Slot<T>,
    admit: impl FnOnce() -> Result<T, FirstTouchError>,
) -> Result<(), FirstTouchError> {
    slot.fill(|| {
        let admitted = admit()?;
        // `main`'s line came before there was a log to write it to.
        started();
        Ok(admitted)
    })
}

fn started() {
    tracing::info!(
        build = kumochi_protocol::BUILD_ID,
        identity = constants::DATA_DIR,
        edition = constants::EDITION,
        "shell started"
    );
}

fn slot() -> MutexGuard<'static, Slot<Admitted>> {
    ADMITTED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What first touch admitted, from the link's worker until the one quit's last step.
enum Slot<T> {
    Empty,
    Held(T),
    /// Emptied for good, saying whether it ever held anything.
    Ended {
        admitted: bool,
    },
}

impl<T: AsRef<InstanceLock>> Slot<T> {
    /// Fills an empty slot with what `touch` makes; a refusal leaves it empty. A held slot checks
    /// its lock's folders again instead and stays held whatever the answer, so its lock never
    /// passes to another shell. An ended slot refuses as `Busy` without touching, so nothing is
    /// admitted after the quit.
    fn fill(
        &mut self,
        touch: impl FnOnce() -> Result<T, FirstTouchError>,
    ) -> Result<(), FirstTouchError> {
        match self {
            Self::Empty => {
                *self = Self::Held(touch()?);
                Ok(())
            }
            Self::Held(held) => held.as_ref().check(),
            Self::Ended { .. } => Err(FirstTouchError::Busy),
        }
    }
}

impl<T> Slot<T> {
    /// Empties the slot for good, dropping what it held.
    fn end(&mut self) {
        if !matches!(self, Self::Ended { .. }) {
            *self = Self::Ended {
                admitted: matches!(self, Self::Held(_)),
            };
        }
    }

    /// The process's exit code once the app has quit: 0 when first touch admitted the lock and
    /// log, whose log then tells the run, else 1, the one sign of a run that ended with no log.
    fn ending(&self) -> ExitCode {
        match self {
            Self::Held(_) | Self::Ended { admitted: true } => ExitCode::SUCCESS,
            Self::Empty | Self::Ended { admitted: false } => ExitCode::FAILURE,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use nsh_platform_macos::objc2::AllocAnyThread as _;
    use nsh_platform_macos::objc2_foundation::NSString;

    use nsh_core::desktop::{DesktopCommand, WindowEvent};
    use nsh_core::element::{Component, IntoElement, NoEvent, Scope, view};
    use nsh_core::{Command, Core, EventKind, EventPayload, MountItem, Points, Size};

    use super::*;

    /// A throwaway profile must isolate the shell's own storage, and an erase must remove it:
    /// both follow from keeping it inside the product folder (OSC-1805).
    #[test]
    fn native_shell_keeps_its_storage_in_the_profiles_window_state() {
        let product = support_dir()
            .expect("Application Support")
            .join(constants::DATA_DIR);
        assert_eq!(
            app_options().data_dir,
            Some(product.join(constants::WINDOW_STATE_DIR))
        );
    }

    #[test]
    fn the_last_normal_window_leaves_the_switcher_only_when_retired() {
        use NSApplicationActivationPolicy as Policy;
        use nsh_core::desktop::WindowState;
        use nsh_core::element::desktop::main_window;

        let mut shown = WindowState::default();
        shown.visible = true;
        let mut minimized = WindowState::default();
        minimized.minimized = true;
        let window = |state| Some((state, main_window()));
        for open in [
            [window(shown), None],
            [window(shown), window(shown)],
            [None, window(minimized)],
            [None, window(shown)],
            [None, window(WindowState::default())],
        ] {
            assert_eq!(activation_policy(&open), Policy::Regular);
        }
        assert_eq!(activation_policy(&[None, None]), Policy::Accessory);
    }

    #[test]
    fn only_a_brain_started_on_the_replay_gets_its_model_chosen() {
        assert_eq!(
            replay_model(StartMode::Draw),
            Some(ModelChoice {
                model: ModelSlug::new("draw-replay").expect("slug"),
                effort: Effort::Low,
                connection: ConnectionKind::ChatGpt,
            })
        );
        assert_eq!(replay_model(StartMode::Normal), None);
    }

    #[test]
    fn the_docks_window_plain_escape_drawings_keys_and_pointer_are_wired_and_nothing_else() {
        use kumochi_shell_core::presence::role::{Capability, Reason};
        let roles = [
            Role::Surfaces,
            Role::Escape,
            Role::Drawing,
            Role::Keys,
            Role::Pointer,
            Role::Dock,
            Role::Tray,
        ]
        .map(|role| Mac::REPORT.get(role));
        let (wired, none) = (
            Capability::Available,
            Capability::Unavailable(Reason::NoBackend),
        );
        assert_eq!(roles, [wired, wired, wired, wired, wired, none, none]);
    }

    #[test]
    fn dev_and_release_start_gate_never_does_and_a_bad_flag_ends_it_unlogged() {
        let good = || Launch::parse(std::iter::empty());
        let table = [
            ProductIdentity::DEV,
            ProductIdentity::GATE,
            ProductIdentity::RELEASE,
        ]
        .map(|identity| admit(identity, good()).err());
        let refused = Some(ExitCode::from(69));
        assert_eq!(table, [None, refused, None]);
        assert_eq!(
            admit(ProductIdentity::DEV, Err(LaunchError::Unknown)).err(),
            Some(ExitCode::from(1))
        );
        assert_eq!(
            admit(ProductIdentity::GATE, Err(LaunchError::Unknown)).err(),
            refused,
            "admission comes before the flags"
        );
    }

    /// A plain file lock in a fresh folder of its own: held, but never admitted. The folder is
    /// the caller's to remove.
    fn file_lock(label: &str) -> (InstanceLock, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let folder = std::env::temp_dir().join(format!(
            "kumochi-slot-{label}-{}-{nanos}",
            std::process::id()
        ));
        let lock = InstanceLock::try_acquire(&folder.join("shell.lock"))
            .expect("a fresh lock file")
            .expect("nobody else holds it");
        (lock, folder)
    }

    /// Mutations: a held slot refuses Busy without checking; a held slot answers Ok unchecked.
    #[test]
    fn the_slot_is_filled_once_and_a_held_one_is_checked_instead() {
        let (first, folder) = file_lock("fill");
        let (second, other) = file_lock("fill-other");
        let touched = Cell::new(0);
        let mut slot = Slot::Empty;
        assert_eq!(
            slot.fill(|| {
                touched.set(touched.get() + 1);
                Err(FirstTouchError::Busy)
            }),
            Err(FirstTouchError::Busy)
        );
        assert_eq!(
            slot.fill(|| {
                touched.set(touched.get() + 1);
                Ok(first)
            }),
            Ok(()),
            "the refusal left it empty"
        );
        assert_eq!(
            slot.fill(|| {
                touched.set(touched.get() + 1);
                Ok(second)
            }),
            Err(FirstTouchError::Refused),
            "a held lock that was never admitted fails its check"
        );
        assert_eq!(touched.get(), 2, "a held slot never touches");
        assert!(matches!(slot, Slot::Held(_)));
        drop(slot);
        for folder in [folder, other] {
            std::fs::remove_dir_all(folder).expect("remove the fixture folder");
        }
    }

    #[test]
    fn the_quits_last_step_drops_what_it_held_and_nothing_fills_it_after() {
        let (held, folder) = file_lock("quit");
        let path = folder.join("shell.lock");
        let mut slot = Slot::Empty;
        assert_eq!(slot.fill(|| Ok(held)), Ok(()));
        let while_held = InstanceLock::try_acquire(&path).expect("a lock attempt");
        assert!(while_held.is_none(), "the slot holds the lock");
        assert_eq!(
            slot.ending(),
            ExitCode::from(0),
            "a run that admitted its log"
        );
        slot.end();
        let after = InstanceLock::try_acquire(&path)
            .expect("a lock attempt")
            .expect("dropped at the quit");
        slot.end();
        assert_eq!(
            slot.ending(),
            ExitCode::from(0),
            "a second end keeps the answer"
        );
        let mut touched = false;
        let late = slot.fill(|| {
            touched = true;
            Err(FirstTouchError::Log)
        });
        assert_eq!((late, touched), (Err(FirstTouchError::Busy), false));
        drop(after);
        std::fs::remove_dir_all(&folder).expect("remove the fixture folder");

        let mut never: Slot<InstanceLock> = Slot::Empty;
        assert_eq!(never.ending(), ExitCode::from(1), "nothing was admitted");
        never.end();
        assert_eq!(
            never.fill(|| Err(FirstTouchError::Log)),
            Err(FirstTouchError::Busy)
        );
        assert_eq!(
            never.ending(),
            ExitCode::from(1),
            "a quit before first touch"
        );
    }

    /// Counts the startup lines in [`STARTED`]: the events that carry the build.
    struct Started;

    static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl tracing::Subscriber for Started {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if event.metadata().fields().field("build").is_some() {
                STARTED.fetch_add(1, Ordering::SeqCst);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// Over a real admitted lock: a second READY checks it again and starts nothing; once its root
    /// has moved a READY refuses and the slot keeps the original. Mutations: the held slot isn't
    /// checked; it's emptied on a failed check; it refuses Busy; the startup line is written
    /// outside the admission.
    #[test]
    #[ignore = "needs STORAGE_ADMISSION_FIXTURE_PARENT set to a private native folder; run: cargo test -p kumochi-shell-nsh -- --ignored --exact platform::macos::tests::native_a_later_ready_checks_the_held_lock_and_starts_nothing_again"]
    fn native_a_later_ready_checks_the_held_lock_and_starts_nothing_again() {
        use std::os::unix::fs::DirBuilderExt as _;

        let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
            .expect("an explicitly commissioned fixture parent");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let support = std::path::Path::new(&parent)
            .join(format!("first-touch-slot-{}-{nanos}", std::process::id()));
        let product = support.join(constants::DATA_DIR);
        let aside = support.join("aside");
        for folder in [&support, &product] {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(folder)
                .expect("exclusive fixture folder");
        }
        let admits = Cell::new(0);
        let admit = || {
            admits.set(admits.get() + 1);
            InstanceLock::try_acquire_existing(&support)
        };
        let mut slot = Slot::Empty;
        let (first, again, moved, while_moved) = tracing::subscriber::with_default(Started, || {
            let first = admit_once(&mut slot, admit);
            let again = admit_once(&mut slot, admit);
            std::fs::rename(&product, &aside).expect("move the product folder aside");
            let moved = admit_once(&mut slot, admit);
            let while_moved = InstanceLock::try_acquire_existing(&support).map(drop);
            std::fs::rename(&aside, &product).expect("put the product folder back");
            (first, again, moved, while_moved)
        });
        let contender = InstanceLock::try_acquire_existing(&support).map(drop);
        slot.end();
        let after = InstanceLock::try_acquire_existing(&support).map(drop);
        std::fs::remove_dir(product.join("logs")).expect("remove the fixture logs folder");
        std::fs::remove_file(product.join(format!("{}.lock", constants::SHELL_LOCK)))
            .expect("remove the fixture lock");
        std::fs::remove_dir(&product).expect("remove the fixture product folder");
        std::fs::remove_dir(&support).expect("remove the fixture anchor");
        assert_eq!((first, again), (Ok(()), Ok(())));
        assert_eq!(moved, Err(FirstTouchError::Refused));
        assert_eq!(while_moved, Err(FirstTouchError::Missing));
        assert_eq!(admits.get(), 1, "admitted once");
        assert_eq!(STARTED.load(Ordering::SeqCst), 1, "one startup line");
        assert_eq!(
            contender,
            Err(FirstTouchError::Busy),
            "the slot kept the original"
        );
        assert_eq!(after, Ok(()), "the quit released it");
    }

    /// A data folder custody refused names the brain's code, what it means, the folder and the way
    /// out, in one line; a busy brain names its own. Mutation: the folder's case says what a plain
    /// refusal does.
    #[test]
    fn a_run_that_admitted_nothing_says_why_in_one_line() {
        let unadmitted = |refusal| ending_line(ExitCode::FAILURE, refusal).expect("one line");
        assert_eq!(
            unadmitted(Some(Refusal::FolderUntrusted)),
            "Kumochi: nothing was admitted; the brain exited 78: its data folder \"Kumochi Dev\", \
             a folder above it or its lock isn't private to this user, so nothing was opened; fix \
             its permissions or move it aside"
        );
        assert_eq!(
            unadmitted(Some(Refusal::BrainBusy)),
            "Kumochi: nothing was admitted; the brain exited 75: this user's profile is in use by \
             another session or program"
        );
        assert_eq!(
            unadmitted(None),
            "Kumochi: nothing was admitted; the app ended before the brain was ready"
        );
        assert_eq!(
            unadmitted(Some(Refusal::Connect)),
            "Kumochi: nothing was admitted; no brain reached READY",
            "true too when the shell never started one"
        );
    }

    /// Mutation: a busy brain after first touch falls to the success guard and says nothing.
    #[test]
    fn after_first_touch_only_profile_recovery_and_busy_need_a_line() {
        let mut slot = Slot::Held(());
        slot.end();
        let ending = slot.ending();
        assert_eq!(ending, ExitCode::SUCCESS);
        assert_eq!(
            ending_line(ending, Some(Refusal::StoreRetired)).as_deref(),
            Some(
                "Kumochi: the brain exited 79: the store is missing or empty and an old copy may remain; \
                  preserve the entire \"Kumochi Dev\" folder and move it aside before restarting"
            )
        );
        assert_eq!(
            ending_line(ending, Some(Refusal::EraseOwed)).as_deref(),
            Some(
                "Kumochi: the brain exited 80: can't rule out a pending erase in \"Kumochi Dev\"; \
                  finish the erase with a build that can complete it"
            )
        );
        assert_eq!(
            ending_line(ending, Some(Refusal::BrainBusy)).as_deref(),
            Some(
                "Kumochi: the brain exited 75: this user's profile is in use by another session or \
                 program"
            )
        );
        for refusal in [None, Some(Refusal::Connect), Some(Refusal::Lost)] {
            assert_eq!(ending_line(ending, refusal), None);
        }
    }

    /// The run's line follows the link's latest reason. Mutation: it reads anything but `reason`.
    #[test]
    fn the_ending_line_follows_the_links_latest_reason() {
        let link = LinkHandle::detached();
        let said = |link| ending_for(link, ExitCode::FAILURE).expect("one line");
        assert!(said(None).ends_with("the app ended before the brain was ready"));
        link.set_reason(Some(Refusal::FolderUntrusted));
        let folder = said(Some(&link));
        link.set_reason(Some(Refusal::EraseOwed));
        let erase = said(Some(&link));
        assert!(folder.contains("the brain exited 78"), "{folder}");
        assert!(erase.contains("the brain exited 80"), "{erase}");
    }

    /// A root that hears quits as the app's does, with `HEARD` for its pump.
    struct Listening;

    impl Component for Listening {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let route = HEARD.with(|(route, _)| route.clone());
            super::super::app::hear_quits(route, || panic!("the pump is there to decide"));
            view()
        }
    }

    thread_local! {
        static HEARD: (Sender<NativeEvent>, async_channel::Receiver<NativeEvent>) =
            async_channel::unbounded();
    }

    /// Mutation: leave `system` out of `quit_requests`, or let the listener quit without the pump.
    #[test]
    fn a_logout_reaches_the_pump_as_the_trays_quit_does() {
        let mut core = Core::new(
            super::super::TextEngine::default(),
            Size::new(Points(100.0), Points(100.0)),
        );
        core.mount_root(&nsh_core::element::Root::of::<Listening>());
        let asked_system = core
            .commit()
            .expect("mounted")
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    command: Command::Desktop(command),
                    ..
                } => match **command {
                    DesktopCommand::SetQuitRequestOptions(options) => Some(options.system),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(asked_system, [true], "the system's requests are asked");
        core.component_event(
            nsh_core::ROOT_ID,
            EventKind::Window,
            &EventPayload::Window(Box::new(WindowEvent::QuitRequest)),
        );
        let heard = HEARD
            .with(|(_, heard)| std::iter::from_fn(|| heard.try_recv().ok()).collect::<Vec<_>>());
        assert!(
            matches!(
                heard[..],
                [NativeEvent::Picked(crate::platform::shell::Pick::Quit)]
            ),
            "the pump decides it once, as it does the tray's Quit"
        );
    }

    struct RestartWithoutReap;

    impl Component for RestartWithoutReap {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            Mac::restart();
            view()
        }
    }

    #[test]
    fn mac_host_does_not_dispatch_restart_when_the_child_was_not_reaped() {
        let link = LinkHandle::detached();
        link.mark_restarting();
        assert!(link.restarting());
        assert!(!link.restart_reaped());
        LINK.set(link).expect("this test owns the unstarted link");
        let mut core = Core::new(
            super::super::TextEngine::default(),
            Size::new(Points(100.0), Points(100.0)),
        );
        core.mount_root(&Root::of::<RestartWithoutReap>());
        let batch = core.commit().expect("mounted");
        assert!(!batch.items.into_iter().any(|item| matches!(
            item,
            MountItem::Command { command: Command::Desktop(command), .. }
                if *command == DesktopCommand::Restart
        )));
    }

    /// Each value of "Close windows when quitting an application", in a scratch suite of its
    /// own, which wins over the user's global setting and is removed after. Mutations: read the
    /// key inverted; read another key.
    #[test]
    fn the_pop_out_reopens_only_when_quitting_keeps_windows() {
        let name = NSString::from_str(&format!("ai.kumochi.tests.quit-{}", std::process::id()));
        let defaults = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name))
            .expect("a scratch suite");
        let key = ns_string!("NSQuitAlwaysKeepsWindows");
        let read = [true, false].map(|kept| {
            defaults.setBool_forKey(kept, key);
            quit_keeps_windows(&defaults)
        });
        defaults.removePersistentDomainForName(&name);
        assert_eq!(read, [true, false]);
    }
}
