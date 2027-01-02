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

impl crate::platform::Panels for super::Windows {
    fn popout_hidden() -> bool {
        binding::popout_hidden()
    }

    fn popout_restore(_asked: bool, current: impl Fn() -> bool) -> Option<bool> {
        Some(binding::restore_popout(current))
    }

    fn own_window_in_front() -> bool {
        focus::process_of(focus::foreground()) == std::process::id()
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
