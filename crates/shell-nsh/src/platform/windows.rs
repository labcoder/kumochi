//! The shell on Windows: its start-up, then `NativeShell`'s Windows app running the
//! shared root with this backend's window markers, and this backend's answers to the root's calls.

#[expect(
    unsafe_code,
    reason = "raises a UI Automation alert from the dock's window through a COM provider"
)]
mod announce;
#[expect(
    unsafe_code,
    reason = "reads the Windows build with ntdll's RtlGetVersion"
)]
mod backdrop;
#[expect(
    unsafe_code,
    reason = "makes the marker's window and checks its parent with Win32"
)]
mod binding;
#[cfg_attr(
    test,
    expect(
        unsafe_code,
        reason = "the tests read back the affinity of hidden windows of their own"
    )
)]
mod capture;
#[cfg_attr(
    test,
    expect(
        unsafe_code,
        reason = "the tests make and destroy hidden windows of their own"
    )
)]
mod dock;
#[expect(
    unsafe_code,
    reason = "observes the foreground window and its display through Win32"
)]
mod fullscreen;
mod keys;
#[expect(
    unsafe_code,
    reason = "reads and writes this edition's Run value in the user's registry"
)]
mod login;
#[expect(unsafe_code, reason = "owns the Windows logon's reopen event")]
mod reopen;
#[expect(unsafe_code, reason = "shows Windows' own message box")]
mod repair;
#[expect(
    unsafe_code,
    reason = "reads the apps' and taskbar's color scheme from the registry"
)]
mod scheme;
#[expect(
    unsafe_code,
    reason = "identifies the loaded system compiler and admits its bytecode"
)]
mod shader_cache;
mod shortcut;
#[expect(
    unsafe_code,
    reason = "owns an unparented Win32 window for the optional taskbar button"
)]
mod taskbar;
#[expect(unsafe_code, reason = "asks winmm for millisecond timers")]
mod timers;
#[cfg(test)]
pub(crate) use timers::held as fine_held;
#[expect(
    unsafe_code,
    reason = "gives this thread's title bars the system's material through DWM"
)]
mod title_bar;
#[expect(
    unsafe_code,
    reason = "loads the icon and defers its menu on the owned proxy"
)]
mod tray;
mod typing;
#[expect(
    unsafe_code,
    reason = "reads Windows audio endpoint metadata and hands a fixed privacy URI to the OS"
)]
pub(crate) mod voice_devices;
mod watch;

use std::process::ExitCode;

use async_channel::Sender;
use kumochi_protocol::constants;
use kumochi_protocol::message::{AudioSession, Narration};
use kumochi_shell_core::instance::{InstanceLock, SessionLockError};
use kumochi_shell_core::link::{self, LinkEvent, LinkHandle, LinkStart};
use kumochi_shell_core::logging;
use kumochi_shell_core::platform::{GateRun, ShutdownOrder, data_dir, run_brain};
use kumochi_shell_core::presence::role::{Report, Role};
use kumochi_shell_core::startup::{self, Refused};
use nsh_core::desktop::QuitRequestOptions;
use nsh_core::element::Root;
use nsh_platform_windows::{AppOptions, AppSource, CacheOptions, run_app};

use super::app::ask;
use crate::launch::{Launch, LaunchError};
use crate::words::with_catalog;

/// The Windows backend's process edges.
pub(crate) struct Windows;

static PILL_STYLE: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

/// Windows' microphone access is the Voice section's, so it has no rows.
impl super::Grants for Windows {}

impl super::Host for Windows {
    fn shader_profile(generation: Option<u64>) {
        shader_cache::profile(generation);
    }

    const VOICE_MODELS: kumochi_shell_core::settings::VoiceModels =
        kumochi_shell_core::settings::VoiceModels {
            speech_input: kumochi_protocol::voice::WINDOWS_SPEECH,
            spoken_replies: true,
        };

    const SET_TASKBAR: Option<super::SetTaskbar> = Some(|attempt| {
        use kumochi_shell_core::settings::TaskbarApplication::{Applied, Refused};
        match taskbar::set(attempt) {
            Ok(()) => Applied,
            Err(_) => Refused,
        }
    });

    /// The brain erases Credential Manager's entries, Kumochi's folders and its Claude Code folder.
    const DELETE_EVERYTHING: bool = !constants::SCOPED_GATE;

    /// The binding of its own windows, the dock's keys and plain Esc, which fail together, the
    /// pointer's screen watch and the renderer's drawing stage.
    const REPORT: Report = Report::wired(&[
        Role::Surfaces,
        Role::Keys,
        Role::Escape,
        Role::Pointer,
        Role::Drawing,
    ]);

    /// The session's lock, taken before the app runs, with the log open.
    type Held = InstanceLock;

    fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
        start(launch)
    }

    /// The ordinary link, which relaunches its detached brain and offers Retry.
    fn link(
        events: Sender<LinkEvent>,
        narration: Narration,
        _live_budget: Option<u32>,
    ) -> std::io::Result<(LinkHandle, LinkStart)> {
        link::prepare(events, AudioSession::QueuedRequired, narration)
    }

    /// A system request would veto `WM_QUERYENDSESSION`, even if the user cancels shutdown.
    fn quit_requests() -> QuitRequestOptions {
        QuitRequestOptions::default()
    }

    fn opened() {
        drop(nsh_core::element::run_on_main_thread(
            title_bar::follow_system,
        ));
    }

    fn watch_normal_windows(
        windows: impl Fn() -> super::NormalWindows + Clone + 'static,
        ignore: impl Fn() -> bool + 'static,
        open: impl Fn() + 'static,
    ) {
        reopen::listen(move || {
            if ignore() {
                return;
            }
            if let [Some((state, window)), _] = windows() {
                if !state.focused {
                    window.focus();
                }
            } else {
                open();
            }
        });
    }

    fn on_session_end(owner: std::rc::Rc<super::shell::Quit>) {
        use nsh_core::element::blocking;
        use nsh_core::element::desktop::{QUIT_TIMEOUT, on_app_quit};
        use std::time::Instant;

        on_app_quit(move || {
            let started = Instant::now();
            let begun = owner.begin();
            async move {
                if let Some(super::shell::Begun::Finish(link)) = begun {
                    let ended = blocking(move || {
                        link.finish_quit_by(started + QUIT_TIMEOUT);
                        tracing::debug!(
                            elapsed_ms = started.elapsed().as_millis(),
                            "session quit wait ended"
                        );
                    })
                    .await;
                    if ended.is_err() {
                        tracing::warn!("the session quit worker failed");
                    }
                }
            }
        });
    }

    /// Report the Gate clock off the UI thread. `main` holds the lock until `run_app` exits.
    fn release() {
        use std::io::Write as _;

        if constants::GATE_IDENTITY
            && let Some(at) = PILL_STYLE.get()
            && writeln!(std::io::stdout(), "pill-style {} {at}", std::process::id()).is_err()
        {
            tracing::warn!("couldn't report the first visible pill style");
        }
    }

    fn repair(sentence: &str) -> bool {
        repair::ask(sentence)
    }

    fn run(root: Root) -> ExitCode {
        run(root)
    }
}

/// The start: the instance lock, then the log.
fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
    if constants::SCOPED_GATE
        && (launch.is_err()
            || !claim_shell(
                |name| std::env::var_os(name).is_some(),
                || GateRun::shell().is_ok(),
            ))
    {
        return Err(ExitCode::FAILURE);
    }
    // A refused data folder is said in Windows' own box, before the log or the lock opens. A
    // Gate run or a start with a deadline has no one to answer a box, so it ends as before.
    let answered = !constants::SCOPED_GATE
        && (launch.as_ref()).is_ok_and(|launch| launch.quit_after.is_none());
    let admit = || {
        InstanceLock::admit_current_session().inspect_err(|refused| {
            if let (true, SessionLockError::Folder(folder)) = (answered, refused) {
                let line = with_catalog(|words| words.with_folder(folder.text(), &folder.path));
                repair::tell(&line);
            }
        })
    };
    let (launch, held) = startup::start(admit, launch, || logging::init(constants::SHELL_LOG))
        .map_err(|reason| reopen::refused(reason, std::env::args_os().skip(1), reopen::signal))?;
    if !constants::SCOPED_GATE {
        reopen::prepare();
    }
    // The first act, with the lock held and no brain started: a copy that updates itself hands
    // a newer version it holds to the brain's one-shot. Every copy ends while Setup runs.
    if let (Some(asked), Some(data)) = (launch.install, data_dir()) {
        let wait = constants::UPDATE_INSTALL_WAIT;
        let install = constants::UPDATE_SOURCE.map(|_| || run_brain(asked.args(), wait));
        if startup::installing(&data, constants::UPDATE_SETUP, install) {
            return Err(ExitCode::SUCCESS);
        }
    }
    ShutdownOrder::SHELL.apply();
    Ok((launch, held))
}

fn claim_shell(set: impl Fn(&str) -> bool, claim: impl FnOnce() -> bool) -> bool {
    !set("NSH_FPS") && !set(nsh_core::restart::WAIT_FOR_ENV) && claim()
}

fn app_options(scope: Option<(std::path::PathBuf, String)>) -> AppOptions {
    let (data_dir, app_id) = match scope {
        None => (
            data_dir().map(|product| crate::platform::window_state_dir(&product)),
            constants::SHELL_APP_ID.to_owned(),
        ),
        Some((folder, id)) => (Some(folder), id),
    };
    AppOptions {
        app_id,
        data_dir,
        prepare_graphics: true,
        title: constants::DISPLAY_NAME.to_owned(),
        skip_taskbar: true,
        cache: CacheOptions::off(),
        ..AppOptions::default()
    }
}

/// Runs the app until it quits, then ends the process: 0 when its message loop ended with 0, else 1.
fn run(root: Root) -> ExitCode {
    let Ok(scope) = constants::SCOPED_GATE.then(GateRun::shell_host).transpose() else {
        return ExitCode::FAILURE;
    };
    let options = app_options(scope);
    let root = if constants::SCOPED_GATE {
        root.app_id(options.app_id.clone())
    } else {
        root
    };
    binding::register(&options.components);
    // A scoped Gate run must stay in its launch folder, never the ordinary profile.
    if !constants::SCOPED_GATE {
        nsh_platform_windows::fxc::install(shader_cache::open);
    }
    // shortcut: NativeShell's own `log` lines go nowhere, since their content (paths, foreign
    // error text) isn't vetted for Kumochi's log; bridge them through an allow-list of targets
    // once the shell shows something worth diagnosing.
    run_app(AppSource::Rust(root), options)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use kumochi_shell_core::presence::role::{Capability, Reason};

    use super::*;
    use crate::platform::Host as _;

    #[test]
    fn a_confirmed_session_end_marks_the_link_without_asking_or_holding_the_query() {
        use crate::platform::{
            TextEngine, app,
            backstop::{Backstop, Limit},
            shell::Quit,
        };
        use nsh_core::element::desktop::QUIT_TIMEOUT;
        use nsh_core::element::{Component, IntoElement, NoEvent, Scope, view};
        use nsh_core::{Core, Points, Size};
        use std::rc::Rc;
        use std::time::Instant;

        thread_local! {
            static LINK: LinkHandle = LinkHandle::detached();
        }
        struct Listening;
        impl Component for Listening {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let backstop = Backstop::arm(
                    Limit::Start(Instant::now()),
                    QUIT_TIMEOUT,
                    QUIT_TIMEOUT,
                    |_| {},
                )
                .expect("backstop");
                // With no pump to take it, a quit request would reach the panic.
                let (route, _) = async_channel::bounded(1);
                app::hear_quits(route, || panic!("a session end isn't a quit request"));
                Windows::on_session_end(Rc::new(Quit::new(
                    backstop,
                    Some(LINK.with(Clone::clone)),
                )));
                view()
            }
        }

        let mut core = Core::new(
            TextEngine::default(),
            Size::new(Points(100.0), Points(100.0)),
        );
        core.mount_root(&Root::of::<Listening>());
        core.commit().expect("mounted");
        assert!(!Windows::quit_requests().system);
        assert!(!LINK.with(LinkHandle::is_quitting));
        core.start_quit();
        core.run_component_tasks();
        assert!(LINK.with(LinkHandle::is_quitting));
    }

    #[test]
    fn the_panel_grows_from_placement_without_waiting_for_admission() {
        crate::platform::panel::assert_panel_growth(nsh_core::platform::Os::Windows);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_launch_that_draws_conducts_two_narrated_steps() {
        use crate::platform::shell::narration;

        let (events, receiver) = async_channel::unbounded();
        let asked = narration(Windows::VOICE_MODELS, true);
        let prepared = Windows::link(events, asked, None).expect("the ordinary link prepares");
        link::conduct_fixture::conducts_two_steps("nativeshell-two-steps", prepared, receiver);
    }

    #[test]
    fn scoped_gate_refuses_native_host_overrides_before_claiming_the_run() {
        for present in ["NSH_FPS", "NSH_RESTART_AFTER"] {
            assert!(!claim_shell(|name| name == present, || panic!("claimed")));
        }
        assert!(claim_shell(|_| false, || true));
        assert!(!claim_shell(|_| false, || false));
    }

    #[test]
    fn ordinary_and_scoped_launches_both_opt_into_early_graphics() {
        let scope = (std::path::PathBuf::new(), String::new());
        assert!(app_options(None).prepare_graphics);
        assert!(app_options(Some(scope)).prepare_graphics);
    }

    #[test]
    fn scoped_gate_keeps_window_placement_and_toast_ownership_in_the_run() {
        let ordinary = app_options(None);
        assert_eq!(
            ordinary.data_dir,
            data_dir().map(|product| crate::platform::window_state_dir(&product))
        );
        assert_eq!(ordinary.app_id, constants::SHELL_APP_ID);
        let folder = std::path::PathBuf::from(r"C:\fixture\local\window-state");
        let id = format!(
            "{}-run-0123456789abcdef0123456789abcdef-17",
            constants::SHELL_APP_ID
        );
        let scoped = app_options(Some((folder.clone(), id.clone())));
        assert_eq!(scoped.data_dir, Some(folder));
        assert_eq!(scoped.app_id, id);
    }

    #[test]
    fn the_binary_has_the_name_the_staging_task_copies() {
        assert_eq!(
            concat!(env!("CARGO_BIN_NAME"), ".exe"),
            constants::NSH_SHELL_EXE
        );
    }

    /// What this executable's version resource calls it.
    fn edition() -> &'static str {
        if constants::GATE_IDENTITY {
            "Kumochi Gate"
        } else if cfg!(debug_assertions) {
            "Kumochi Dev"
        } else {
            "Kumochi"
        }
    }

    /// With a real window of this test executable, whose title is something else.
    #[test]
    #[expect(unsafe_code, reason = "makes a hidden window for the read to name")]
    fn a_windows_app_is_named_by_its_programs_description_and_never_the_title() {
        use kumochi_shell_core::platform::host::{HostId, app_name};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        };
        use windows::core::w;

        // SAFETY: creates a hidden window of a system class on this thread.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("A title"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }
        .expect("Windows creates a hidden test window");
        // SAFETY: takes no arguments.
        let thread = unsafe { GetCurrentThreadId() };
        let id = HostId {
            window: window.0.expose_provenance(),
            process: std::process::id(),
            thread,
        };
        let named = app_name(id);
        let other = app_name(HostId {
            thread: thread + 1,
            ..id
        });
        // SAFETY: this thread's own window, destroyed once.
        unsafe { DestroyWindow(window) }.expect("the test window goes");
        assert_eq!(named.expect("a name").as_str(), edition());
        assert_eq!(other, None, "not that window any more");
        assert_eq!(app_name(id), None, "a window that's gone");
    }

    #[test]
    #[expect(unsafe_code, reason = "reads the executable's application manifest")]
    fn the_shell_requests_the_segment_heap() {
        use windows::Win32::System::LibraryLoader::{
            FindResourceW, LoadResource, LockResource, SizeofResource,
        };
        use windows::Win32::UI::WindowsAndMessaging::RT_MANIFEST;
        use windows::core::PCWSTR;

        let name = PCWSTR(std::ptr::without_provenance(1));
        // SAFETY: None names this executable and both identifiers are integer resources.
        let manifest = unsafe { FindResourceW(None, name, RT_MANIFEST) };
        assert!(!manifest.is_invalid(), "application manifest 1");
        // SAFETY: the resource was found in this executable, which stays loaded.
        let loaded = unsafe { LoadResource(None, manifest) }.expect("a readable manifest");
        // SAFETY: the size is for that same resource in this executable.
        let len = unsafe { SizeofResource(None, manifest) };
        let len = usize::try_from(len).expect("the manifest fits in memory");
        // SAFETY: the handle names the loaded manifest.
        let data = unsafe { LockResource(loaded) };
        assert!(!data.is_null());
        // SAFETY: the loaded resource is readable for its reported length until process exit.
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) };
        let xml = std::str::from_utf8(bytes).expect("the shell embeds a UTF-8 manifest");
        assert!(xml.contains("SegmentHeap"));
    }

    #[test]
    fn the_executable_names_its_edition_for_the_taskbar() {
        let expected = edition();
        let info = version_info();
        let text = |key| {
            let value = query(&info, &format!(r"\StringFileInfo\040904B0\{key}"))?;
            let words: Vec<u16> = value
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .take_while(|&word| word != 0)
                .collect();
            String::from_utf16(&words).ok()
        };
        assert_eq!(text("FileDescription").as_deref(), Some(expected));
        assert_eq!(text("ProductName").as_deref(), Some(expected));
        assert_eq!(
            text("LegalCopyright").as_deref(),
            Some(constants::COPYRIGHT)
        );
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(text("FileVersion").as_deref(), Some(version));
        assert_eq!(text("ProductVersion").as_deref(), Some(version));
        let fixed = query(&info, r"\").expect("the fixed file information");
        let word =
            |at: usize| u32::from_le_bytes(fixed[at..at + 4].try_into().expect("four bytes"));
        let [major, minor, patch] = [
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("CARGO_PKG_VERSION_PATCH"),
        ]
        .map(|part| part.parse::<u32>().expect("a numeric version part"));
        assert_eq!(
            [word(0), word(8), word(12)],
            [0xFEEF_04BD, major << 16 | minor, patch << 16]
        );
    }

    /// This test executable's version resource, which `build.rs` links into it as into the shell.
    #[expect(unsafe_code, reason = "reads the executable's version resource")]
    fn version_info() -> Vec<u8> {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW};
        use windows::core::PCWSTR;

        let exe = std::env::current_exe().expect("a test knows its executable");
        let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path is NUL-terminated and outlives the call.
        let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(exe.as_ptr()), None) };
        let mut info = vec![0; usize::try_from(size).expect("a u32 fits a usize")];
        // SAFETY: the path is NUL-terminated, and the buffer holds the size just reported.
        unsafe { GetFileVersionInfoW(PCWSTR(exe.as_ptr()), None, size, info.as_mut_ptr().cast()) }
            .expect("the executable has a version resource");
        info
    }

    /// The bytes from one value in a version block to its end, by `VerQueryValueW`'s path.
    #[expect(unsafe_code, reason = "looks a value up in a version resource")]
    fn query<'a>(info: &'a [u8], path: &str) -> Option<&'a [u8]> {
        use windows::Win32::Storage::FileSystem::VerQueryValueW;
        use windows::core::PCWSTR;

        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut value = std::ptr::null_mut();
        let mut len = 0;
        // SAFETY: `info` is a block `GetFileVersionInfoW` filled and the path is NUL-terminated;
        // the value it returns points into `info`.
        let found = unsafe {
            VerQueryValueW(
                info.as_ptr().cast(),
                PCWSTR(path.as_ptr()),
                &raw mut value,
                &raw mut len,
            )
        };
        let start = value.addr().checked_sub(info.as_ptr().addr())?;
        found.as_bool().then(|| info.get(start..)).flatten()
    }

    #[test]
    fn the_keys_and_plain_esc_are_both_wired() {
        for (role, capability) in [
            (Role::Surfaces, Capability::Available),
            (Role::Keys, Capability::Available),
            (Role::Escape, Capability::Available),
            (Role::Pointer, Capability::Available),
            (Role::Drawing, Capability::Available),
            (Role::Dock, Capability::Unavailable(Reason::NoBackend)),
            (Role::Tray, Capability::Unavailable(Reason::NoBackend)),
        ] {
            assert_eq!(Windows::REPORT.get(role), capability, "{role:?}");
        }
    }

    #[test]
    fn an_argument_that_isnt_unicode_is_unknown() {
        // The flag with a valid delay, then an unpaired surrogate: a Windows argument, not Unicode.
        let mut arg: Vec<u16> = "--quit-after-ms=2000".encode_utf16().collect();
        arg.push(0xD800);
        assert_eq!(
            Launch::parse(std::iter::once(OsString::from_wide(&arg))),
            Err(LaunchError::Unknown)
        );
    }
}
