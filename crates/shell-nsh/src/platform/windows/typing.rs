//! The shared windows' Windows half, on the UI thread: the typing panel's opening, its one
//! foreground claim, the region it installs, where the foreground went and the tray menu's
//! continuity, and the pop-out's hide and restore.

use std::time::Instant;

use kumochi_shell_core::platform::presence::{self, focus};
use kumochi_shell_core::presence::geometry::Position;
use nsh_core::NodeId;
use nsh_core::desktop::{WindowAttributes, WindowPointerEvents};

use super::{binding, dock};
use crate::platform::ComposerFocus;
use crate::platform::panel::{self, Location, Shaped};
use crate::platform::shell::connections::{Host, KeyBinding};
use crate::platform::shell::{DockGeometry, TypingAsk, TypingEvent};

mod menu;
mod serving;
#[expect(
    unsafe_code,
    reason = "installs and reads back the identified panel's Win32 region"
)]
mod shape;
#[expect(
    unsafe_code,
    reason = "classifies the foreground's owner and text-service identity"
)]
mod transient;

pub(super) use menu::{foreground_event, reset_foregrounds, tray_menu, tray_pressed};

#[expect(unsafe_code, reason = "checks the UI thread's current keyboard owner")]
fn key_window(window: windows::Win32::Foundation::HWND) -> bool {
    // SAFETY: GetFocus only queries this UI thread's focus, without activating a window.
    let focused = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
    focused == window && focus::foreground() == window && presence::shown(window)
}

impl crate::platform::Panels for super::Windows {
    fn bind_key(
        host: Host,
        binding: KeyBinding,
        ticket: nsh_core::sensitive::Ticket,
        eye: (NodeId, std::sync::Arc<std::sync::atomic::AtomicU64>),
        submit: (
            NodeId,
            impl Fn() -> bool + 'static,
            impl Fn(nsh_core::sensitive::Ticket) -> bool + 'static,
        ),
        paste: impl Fn(u64, std::sync::Weak<()>) -> Option<std::sync::Weak<()>> + 'static,
        intent: impl Fn(nsh_core::sensitive::SensitiveState) -> bool + 'static,
    ) -> bool {
        let Some(field) = nsh_platform_windows::element_bounds(ticket.node) else {
            return false;
        };
        let kind = match host {
            Host::Panel(_) => Some(binding::Kind::Panel),
            Host::Window(_) => Some(binding::Kind::Window),
            Host::Welcome(_) => None,
        };
        let gone = match kind {
            Some(kind) => {
                let Some((window, gone)) = binding::witnessed(kind) else {
                    return false;
                };
                if window != field.window {
                    return false;
                }
                Some(gone)
            }
            None => None,
        };
        nsh_platform_windows::bind_sensitive(
            ticket,
            eye,
            submit,
            move |window| {
                window == field.window
                    && key_window(window)
                    && match host {
                        Host::Panel(opening) => serving::SERVING.get().is_some_and(|s| {
                            s.opening == opening
                                && s.claim == panel::serving::Claim::FieldConfirmed
                                && s.held.is_some_and(|active| active.window == window)
                                && binding::panel() == Some(window)
                        }),
                        Host::Window(_) => binding::witnessed(binding::Kind::Window)
                            .is_some_and(|(current, _)| current == window),
                        Host::Welcome(_) => true,
                    }
            },
            move || binding.live() && gone.as_ref().is_none_or(|gone| !gone.get()),
            paste,
            intent,
        )
        .is_ok()
    }

    fn popout_hidden() -> bool {
        binding::popout_hidden()
    }

    fn popout_restore(_asked: bool, current: impl Fn() -> bool) -> Option<bool> {
        Some(binding::restore_popout(current))
    }

    fn dock_geometry(opening: u64) -> Option<DockGeometry> {
        dock::panel_geometry(opening)
    }

    fn dock_busy() -> bool {
        dock::busy()
    }

    fn frame(
        opening: u64,
        position: Position,
        permit: Option<kumochi_shell_core::presence::stage::admission::Permit>,
    ) -> Option<crate::platform::PanelFrame> {
        serving::frame(opening, position, permit)
    }

    fn ensure_shape(opening: u64, due: Instant) -> Option<Shaped> {
        serving::ensure_shape(opening, due)
    }

    fn panel_input(pointer: WindowPointerEvents) -> WindowAttributes {
        panel::input_attributes(pointer)
    }

    fn lays_out_in_panel(node: NodeId) -> bool {
        nsh_platform_windows::element_bounds(node)
            .is_some_and(|shown| binding::panel() == Some(shown.window))
    }

    fn show(opening: u64, _field: Option<NodeId>) -> Option<(TypingEvent, ComposerFocus)> {
        serving::show(opening, focus::activate, focus::foreground)
            .map(|event| (event, ComposerFocus::Request))
    }

    fn show_reopened(opening: u64, _field: Option<NodeId>) -> Option<(TypingEvent, ComposerFocus)> {
        serving::show(opening, focus::request, focus::foreground)
            .map(|event| (event, ComposerFocus::Request))
    }

    fn confirm_field(opening: u64, _field: Option<NodeId>) -> bool {
        serving::confirm_field(opening)
    }

    fn depart(opening: u64) -> Option<Location> {
        serving::departure(opening, focus::foreground(), focus::activate)
    }

    fn hide(ask: &TypingAsk) -> Option<bool> {
        serving::hide(ask)
    }

    fn panel_shown() -> Option<bool> {
        binding::panel().map(presence::shown)
    }

    fn quit_hidden(ticket: u64) -> bool {
        binding::quit_hidden(ticket)
    }

    fn quit_activate(ticket: u64) -> bool {
        binding::activate_quit(ticket)
    }
}

#[cfg(test)]
mod tests;
