//! The shell on Windows: the GPUI shell's start-up, then `NativeShell`'s Windows app running the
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
    reason = "reads the apps' and taskbar's color scheme from the registry"
)]
mod scheme;
mod shortcut;
#[expect(unsafe_code, reason = "asks winmm for millisecond timers")]
mod timers;
#[cfg(test)]
pub(crate) use timers::held as fine_held;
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
use kumochi_shell_core::instance::InstanceLock;
use kumochi_shell_core::link::{self, LinkEvent, LinkHandle, LinkStart};
use kumochi_shell_core::logging;
use kumochi_shell_core::presence::role::{Report, Role};
use kumochi_shell_core::startup::{self, Refused};
use nsh_core::desktop::QuitRequestOptions;
use nsh_core::element::Root;
use nsh_platform_windows::{AppOptions, AppSource, CacheOptions, Components, run_app};

use super::app::ask;
use crate::launch::{Launch, LaunchError};

/// The Windows backend's process edges.
pub(crate) struct Windows;

impl super::Host for Windows {
    /// The binding of its own windows, the dock's keys and plain Esc, which fail together, the
    /// pointer's screen watch and the renderer's drawing stage.
    const REPORT: Report = Report::wired(&[
        Role::Surfaces,
        Role::Keys,
        Role::Escape,
        Role::Pointer,
        Role::Drawing,
    ]);

    /// Segoe UI.
    // shortcut: Windows' UI font under the English UI, where GPUI's `.SystemUIFont` resolves to it;
    // read the system's message font when another UI language ships.
    const DRAWING_FAMILY: &'static str = "Segoe UI";

    /// The session's lock, taken before the app runs, with the log open.
    type Held = InstanceLock;

    fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
        start(launch)
    }

    /// The ordinary link, which relaunches its detached brain and offers Retry.
    fn link(events: Sender<LinkEvent>) -> std::io::Result<(LinkHandle, LinkStart)> {
        link::prepare(events, AudioSession::QueuedRequired, Narration::Plain)
    }

    /// Only the app's own: Windows' system requests aren't asked yet.
    fn quit_requests() -> QuitRequestOptions {
        QuitRequestOptions::default()
    }

    /// Nothing: `main` holds the lock until `run_app` ends the process.
    fn release() {}

    fn run(root: Root) -> ExitCode {
        run(root)
    }
}

/// The GPUI shell's own start: the same lock and log, so the two shells exclude each other.
fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
    startup::start(InstanceLock::admit_current_session, launch, || {
        logging::init(constants::SHELL_LOG)
    })
    .map_err(Refused::exit_code)
}

/// Runs the app until it quits, then ends the process: 0 when its message loop ended with 0, else 1.
fn run(root: Root) -> ExitCode {
    let components = Components::default();
    binding::register(&components);
    // shortcut: NativeShell's own `log` lines go nowhere, since their content (paths, foreign
    // error text) isn't vetted for Kumochi's log; bridge them through an allow-list of targets
    // once the shell shows something worth diagnosing.
    run_app(
        AppSource::Rust(root),
        AppOptions {
            app_id: constants::SHELL_APP_ID.to_owned(),
            title: constants::DISPLAY_NAME.to_owned(),
            skip_taskbar: true,
            components,
            cache: CacheOptions::off(),
            ..AppOptions::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use kumochi_shell_core::presence::role::{Capability, Reason};

    use super::*;
    use crate::platform::Host as _;

    #[test]
    fn the_binary_has_the_name_the_staging_task_copies() {
        assert_eq!(
            concat!(env!("CARGO_BIN_NAME"), ".exe"),
            constants::NSH_SHELL_EXE
        );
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
