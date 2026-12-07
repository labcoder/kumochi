//! What differs by platform: how the shell starts and the app it runs. The backstop and the
//! link's reducer are shared code, declared here because only the Windows app uses all of them
//! yet, and the OS conditions that say so belong here.

#[cfg_attr(
    not(windows),
    expect(
        dead_code,
        reason = "only the Windows app opens its windows and asks the UI thread"
    )
)]
#[path = "../app.rs"]
pub(crate) mod app;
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
#[cfg_attr(
    all(not(windows), not(test)),
    expect(dead_code, reason = "only the Windows app copies a connection code")
)]
#[path = "../clipboard.rs"]
pub(crate) mod clipboard;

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
    expect(dead_code, reason = "only the Windows app opens the typing panel")
)]
#[path = "../panel.rs"]
pub(crate) mod panel;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows app opens the pop-out")
)]
#[path = "../popout.rs"]
pub(crate) mod popout;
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
    expect(dead_code, reason = "only the Windows app shows the shared views")
)]
#[path = "../surface_view.rs"]
pub(crate) mod surface_view;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows app shows the shared views")
)]
#[path = "../typing.rs"]
pub(crate) mod typing_view;
#[cfg(not(windows))]
mod unsupported;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows app opens the app window")
)]
#[path = "../welcome_view.rs"]
pub(crate) mod welcome_view;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub(crate) use unsupported::Unsupported as Os;
#[cfg(windows)]
pub(crate) use windows::Windows as Os;

use std::process::ExitCode;
use std::time::Instant;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use kumochi_shell_core::input::shortcut::binding::Action;
use kumochi_shell_core::instance::InstanceLock;
use kumochi_shell_core::presence::geometry::Position;
use nsh_core::NodeId;

#[cfg_attr(
    all(not(windows), not(test)),
    expect(unused_imports, reason = "only the Windows app shows the shared views")
)]
pub(crate) use app::shortcut_section;

use crate::launch::{Launch, LaunchError};
use panel::{Location, Placement, Shaped};
use shell::{DockGeometry, TypingAsk, TypingEvent};

/// The process's edges, which each system's backend answers: `main` calls each once, in order.
pub(crate) trait Host {
    /// Admits the launch and takes the session lock, which `main` holds for the process's life,
    /// before the backstop arms; an `Err` is the process's exit code.
    fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode>;

    /// Runs the app until it quits.
    fn run(deadline: Option<Instant>, backstop: backstop::Backstop) -> ExitCode;
}

/// The dock's keys, as the shared views reach them.
pub(crate) trait Keys {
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

/// The marker component a window's content mounts so its backend can find that window. Each backend
/// registers its own component under this name.
pub(crate) const WINDOW_MARKER: &str = "shell/window-marker";

/// The typing panel's marker, which its content mounts.
pub(crate) const PANEL_MARKER: &str = "shell/panel-marker";

/// A marker's one prop: `true` once its parent is the window it marks.
pub(crate) const ADOPTED: &str = "adopted";

/// The shared windows' asks of the system, on the UI thread.
pub(crate) trait Panels {
    /// Whether the pop-out's window is confirmed hidden; `false` leaves the hide unconfirmed.
    fn popout_hidden() -> bool;

    /// Restores and activates the pop-out's window while `current` holds; `true` only once it is
    /// confirmed shown and in front.
    fn popout_restore(current: impl Fn() -> bool) -> bool;

    /// The panel geometry the placed dock confirms for `opening`; `None` once it doesn't.
    fn dock_geometry(opening: u64) -> Option<DockGeometry>;

    /// Whether the dock is inside a turn of its own, which the panel's asks wait out.
    fn dock_busy() -> bool;

    /// Serves `opening` from now, and gives the panel's frame against the dock placed at
    /// `position`; `Some(None)` when there is no dock to measure. `None` to ask again: inside a
    /// dock turn, or while the previous opening still holds or is taking the foreground.
    #[expect(
        clippy::option_option,
        reason = "`None` asks again after a dock turn; `Some(None)` refuses the opening"
    )]
    fn frame(opening: u64, position: Position) -> Option<Option<Placement>>;

    /// Installs the input shape of the placement the dock confirms for `opening`, once the panel
    /// is shown and moved to it; `Gone` once the opening, its placement or `due` is gone. `None`
    /// to ask again: inside a dock turn, or until the panel is identified, shown, passive and fits.
    fn ensure_shape(opening: u64, due: Instant) -> Option<Shaped>;

    /// Whether the laid-out `node` sits inside the identified panel.
    fn lays_out_in_panel(node: NodeId) -> bool;

    /// Gives the visible panel the keyboard, once per opening: `Activated` once it is read back
    /// in front, `Refused` when it can't be, `Shown` for an opening already tried. `None` to ask
    /// again inside a dock turn.
    fn show(opening: u64) -> Option<TypingEvent>;

    /// Whether the activated panel still holds the keyboard for `opening`, so its field counts.
    fn confirm_field(opening: u64) -> bool;

    /// Where the foreground went while `opening` is lost; `None` once it isn't served.
    fn depart(opening: u64) -> Option<Location>;

    /// Stops serving the hide's opening, first handing the keyboard back for a `restore`: `true`
    /// once done, `false` for an opening not served. `None` to ask again: inside a dock turn, or
    /// while the foreground is changing.
    fn hide(ask: &TypingAsk) -> Option<bool>;

    /// Whether the identified panel is shown; `None` when no panel is identified.
    fn panel_shown() -> Option<bool>;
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
