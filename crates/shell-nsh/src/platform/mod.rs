//! What differs by platform: how the shell starts and the app it runs. The backstop and the
//! link's reducer are shared code, declared here because only the Windows app uses all of them
//! yet, and the OS conditions that say so belong here.

#[cfg_attr(
    all(not(windows), not(test)),
    expect(
        dead_code,
        reason = "only the Windows app tells the backstop of a connection or a quit"
    )
)]
#[path = "../backstop.rs"]
pub(crate) mod backstop;
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "asks Windows for the civil date using its dynamic time zone rules"
)]
#[path = "windows/calendar.rs"]
mod calendar;
#[cfg_attr(
    all(not(windows), not(test)),
    expect(dead_code, reason = "only the Windows app follows the link yet")
)]
#[path = "../capture.rs"]
pub(crate) mod capture;
#[cfg(windows)]
use calendar::local_date;

#[cfg(not(windows))]
fn local_date(utc: time::UtcDateTime) -> Option<time::Date> {
    let offset = time::UtcOffset::local_offset_at(utc.into()).ok()?;
    Some(utc.checked_to_offset(offset)?.date())
}

#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows shell mounts Chat")
)]
#[path = "../chat_view.rs"]
pub(crate) mod chat_view;
#[cfg(all(test, windows))]
#[expect(
    unsafe_code,
    reason = "the test build's allocator forwards to the system's"
)]
pub(crate) mod counting;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows app opens the app window")
)]
#[path = "../erase.rs"]
pub(crate) mod erase;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows shell mounts Settings")
)]
#[path = "../settings_view.rs"]
pub(crate) mod settings_view;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows app follows the link yet")
)]
#[path = "../shell.rs"]
pub(crate) mod shell;
#[path = "../shortcut.rs"]
#[cfg_attr(
    not(windows),
    expect(
        dead_code,
        reason = "the focused adapter and view host are Windows-only"
    )
)]
pub(crate) mod shortcut;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows app opens the app window")
)]
#[path = "../welcome_view.rs"]
pub(crate) mod welcome_view;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use windows::{run, start};

/// The shared shortcut section for a mounted Settings or Welcome opening.
#[cfg(windows)]
pub(crate) fn shortcut_section() -> nsh_core::element::AnyElement {
    use nsh_core::element::IntoElement as _;
    windows::shortcut::section().into_element()
}

/// Off Windows there is no `NativeShell` backend here yet: the brain's 69 for unsupported, before
/// anything is admitted, opened or logged.
#[cfg(not(windows))]
pub(crate) fn start(
    _launch: Result<crate::launch::Launch, crate::launch::LaunchError>,
) -> Result<
    (
        crate::launch::Launch,
        kumochi_shell_core::instance::InstanceLock,
    ),
    std::process::ExitCode,
> {
    Err(std::process::ExitCode::from(crate::UNSUPPORTED))
}

/// Never reached off Windows, since [`start`] refuses first; it answers unsupported too.
#[cfg(not(windows))]
pub(crate) fn run(
    _deadline: Option<std::time::Instant>,
    _backstop: backstop::Backstop,
) -> std::process::ExitCode {
    std::process::ExitCode::from(crate::UNSUPPORTED)
}
