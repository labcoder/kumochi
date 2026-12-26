//! The UI thread's half of the panel: the opening it serves, through the shared serving machine,
//! with what its one foreground claim took, the shape it installs and where the foreground went.

use std::cell::Cell;
use std::time::Instant;

use kumochi_shell_core::platform::presence::focus::{self, Foreground};
use kumochi_shell_core::platform::presence::{self, WindowError};
use kumochi_shell_core::presence::geometry::Position;
use windows::Win32::Foundation::HWND;

use super::menu::{Handoff, Menu};
use super::{Location, Shaped, TypingAsk, TypingEvent, binding, dock, shape, transient};
use crate::platform::panel::Placement;
use crate::platform::panel::serving::{self as shared, Slot};

/// What the claim took: the panel read back in front, and the window in front before it.
#[derive(Clone, Copy)]
pub(super) struct Active {
    pub(super) window: HWND,
    pub(super) previous: Option<Foreground>,
}

impl Active {
    /// The panel, while it's still the bound panel and in front.
    pub(super) fn returns_to(self, panel: Option<HWND>, front: HWND) -> Option<HWND> {
        (Some(self.window) == panel && self.window == front).then_some(self.window)
    }
}

/// The opening's tray-menu continuity, and Kumochi's window last in front while a dialog blocked the
/// panel: the file window, or the one Windows shows while it downloads the picked file.
#[derive(Clone, Copy, Default)]
pub(super) struct Continuity {
    pub(super) menu: Menu,
    pub(super) handoff: Handoff,
    pub(super) dialog: Option<HWND>,
}

/// The opening the UI thread serves.
pub(super) type Serving = shared::Serving<Active, Continuity>;

thread_local! {
    pub(super) static SERVING: Slot<Active, Continuity> = const { Cell::new(None) };
}

/// Serves `opening` from now, and gives its frame in points against the dock placed at
/// `position` in the primary work area, at the dock's scale. A missing dock refuses the frame;
/// a changed site rejects the permit. Only a busy turn asks again.
pub(super) fn frame(
    opening: u64,
    position: Position,
    permit: Option<kumochi_shell_core::presence::stage::admission::Permit>,
) -> Option<crate::platform::PanelFrame> {
    let continuity = Continuity {
        handoff: Handoff::new(transient::event_clock()),
        ..Continuity::default()
    };
    if !SERVING.with(|slot| shared::serve(slot, opening, dock::busy, continuity)) {
        return None;
    }
    Some(dock::admit_placed_panel(opening, position, permit).map(|g| g.map(Placement::from)))
}

/// Installs the region of the placement the dock confirms for `opening` now, once the panel is
/// shown, passive and moved to it; `None` to ask again.
pub(super) fn ensure_shape(opening: u64, due: Instant) -> Option<Shaped> {
    if Instant::now() >= due || SERVING.get().is_none_or(|s| s.opening != opening) {
        return Some(Shaped::Gone);
    }
    if dock::busy() {
        return None;
    }
    let Some(place) = Placement::confirmed(opening) else {
        return Some(Shaped::Gone);
    };
    let window = binding::panel()?;
    if !presence::shown(window) || !shape::fits(window, place.shape) || !shape::passive(window) {
        return None;
    }
    Some(if shape::install(window, place.shape) {
        Shaped::Installed(place)
    } else {
        Shaped::Gone
    })
}

/// Confirms the field once, while the panel that took the foreground is the bound panel, in front
/// and shown.
pub(super) fn confirm_field(opening: u64) -> bool {
    SERVING.with(|slot| {
        shared::confirm(slot, opening, |active| {
            active
                .returns_to(binding::panel(), focus::foreground())
                .is_some_and(presence::shown)
        })
    })
}

/// Takes the foreground for the visible panel, once for the opening it serves: `Activated` once
/// `front` reads it back in front, else `Refused`, as when its window isn't identified or shown.
/// `Shown`, nothing new, for another opening or one already tried, and `None` inside a dock turn.
pub(super) fn show(
    opening: u64,
    activate: impl FnOnce(HWND) -> Result<Option<Foreground>, WindowError>,
    front: impl FnOnce() -> HWND,
) -> Option<TypingEvent> {
    SERVING.with(|slot| {
        shared::claim(slot, opening, dock::busy, || {
            let window = binding::panel()
                .filter(|&window| presence::shown(window) && shape::passive(window))?;
            let previous = activate(window).ok()?;
            (front() == window).then_some(Active { window, previous })
        })
    })
}

pub(super) fn location(window: HWND, front: HWND, proxy: Option<HWND>, menu: Menu) -> Location {
    if binding::panel() != Some(window) || !presence::shown(window) {
        return Location::Elsewhere(0);
    }
    if front == window {
        return if menu == Menu::Open {
            Location::Transient
        } else {
            Location::Panel
        };
    }
    if front.is_invalid() || focus::process_of(front) == 0 {
        return Location::Unknown;
    }
    if Some(front) == proxy {
        return if menu == Menu::Open {
            Location::Transient
        } else {
            Location::Elsewhere(front.0.addr())
        };
    }
    if transient::taskbar(front)
        && menu.keeps_taskbar(Instant::now(), super::super::tray::secondary_held)
    {
        return Location::Transient;
    }
    match transient::owns(window, front) {
        Some(true) => Location::Transient,
        Some(false) => Location::Elsewhere(front.0.addr()),
        None => Location::Unknown,
    }
}

/// Where the foreground is from `opening`'s panel. When a dialog's window goes and Windows hands the
/// front to another app, which the user didn't choose, the panel or the dialog still open over it
/// tries once to take the front back.
pub(super) fn departure(
    opening: u64,
    front: HWND,
    activate: impl FnOnce(HWND) -> Result<Option<Foreground>, WindowError>,
) -> Option<Location> {
    let mut serving = SERVING.get().filter(|s| s.opening == opening)?;
    let panel = serving.held?.window;
    let found = location(panel, front, dock::proxy_window(), serving.extra.menu);
    let dialog = &mut serving.extra.dialog;
    let mut handed = false;
    match found {
        Location::Panel => *dialog = None,
        // The download's window keeps the front a while after the panel takes input again.
        Location::Transient if *dialog != Some(front) => {
            *dialog = (transient::blocked(panel) && transient::ours(front)).then_some(front);
        }
        // Spent at the first sight of another app: one still shown means the user switched.
        Location::Elsewhere(app) => {
            let gone = dialog.take().is_some_and(|w| !presence::shown(w));
            handed = gone && app != 0;
        }
        Location::Transient | Location::Unknown => {}
    }
    SERVING.set(Some(serving));
    if handed
        && let Some(window) = transient::unblocked(panel)
        && activate(window).is_ok()
    {
        return Some(Location::Transient);
    }
    Some(found)
}

/// Stops serving the hide's opening, giving the foreground back first for its `restore` while the
/// panel still holds it: `Some(true)` then, `Some(false)` for another opening or ask, `None`
/// inside a dock turn or while the foreground is changing.
pub(super) fn hide(ask: &TypingAsk) -> Option<bool> {
    SERVING.with(|slot| {
        shared::stop(slot, ask, dock::busy, |active| {
            if let Some(previous) = active.previous
                && let Some(window) = active.returns_to(binding::panel(), focus::foreground())
            {
                focus::restore(window, previous);
            }
        })
    })
}
