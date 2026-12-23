//! The handle on a seated Kumo: a proxy like the dock's, as big as his body, between his own
//! click-through window and the app's window he sits on. It takes the press and nothing else, and the
//! dock's proxy holds the pointer from the grant on. How it works: docs/development/kumo.md, "The
//! seat".

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kumochi_shell_core::platform::host::{HostId, place_above};
use kumochi_shell_core::platform::presence::{self, HoverBoundary, Proxy, WindowError};
use kumochi_shell_core::presence::geometry::peek::{body_bounds, body_span};
use kumochi_shell_core::presence::line::machine::ROW_SPANS;
use windows::Win32::Foundation::{HWND, LRESULT};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::{WM_CLOSE, WM_MOUSEFIRST, WM_MOUSELAST};

use super::binding::{self, Kind};
use crate::platform::shell::seat::{self, Perched};

/// Its window class's own name.
const NAME: &str = "kumo-handle";

struct Handle {
    proxy: Proxy,
    destroyed: Rc<Cell<bool>>,
}

thread_local! {
    static HANDLE: RefCell<Option<Handle>> = const { RefCell::new(None) };
    /// How he sits under it while it is shown: what a press on it takes.
    static SEAT: Cell<Option<Perched>> = const { Cell::new(None) };
    /// The pointer is over it, and its leaving will be told.
    static OVER: HoverBoundary = HoverBoundary::default();
    /// A screen capture has it hidden, from his window's cover until that is restored.
    static CAPTURED: Cell<bool> = const { Cell::new(false) };
}

/// Its window, while a press can land on it.
pub(in crate::platform::windows) fn shown() -> Option<HWND> {
    let hwnd = HANDLE.with_borrow(|handle| {
        let handle = handle.as_ref().filter(|handle| !handle.destroyed.get())?;
        Some(handle.proxy.hwnd())
    })?;
    presence::shown(hwnd).then_some(hwnd)
}

/// Takes it off the screen, with a press on it that no grant has answered; whether it's gone.
pub(in crate::platform::windows) fn hide() -> bool {
    SEAT.set(None);
    if let Some((pointer, _)) = super::dock_pointer() {
        pointer.drop_handle();
    }
    if shown().is_none() {
        return true;
    }
    HANDLE.with_borrow_mut(|handle| {
        if let Some(handle) = handle {
            handle.proxy.hide().ok();
        }
    });
    OVER.with(HoverBoundary::reset);
    shown().is_none()
}

/// Hides it for a screen capture, until [`release`]; whether it's gone.
pub(in crate::platform::windows) fn capture() -> bool {
    CAPTURED.set(true);
    hide()
}

/// The capture is over, however it ended: he can be taken again as he sits now.
pub(in crate::platform::windows) fn release() {
    if CAPTURED.replace(false) {
        seat::regrip();
    }
}

/// Puts it under his window as `grip` has him sit, or takes it away; whether his window is still
/// directly above the host's.
pub(super) fn grip(grip: Option<(HostId, Perched)>) -> bool {
    let Some((host, seat)) = grip.filter(|_| !CAPTURED.get()) else {
        // One that stays on screen takes presses for no seat, and passes none on.
        hide();
        return true;
    };
    let Some((kumo, _)) = binding::witnessed(Kind::Kumo) else {
        hide();
        return false;
    };
    let own = kumo.0.expose_provenance();
    if put(own, host, seat).is_some() {
        SEAT.set(Some(seat));
        return true;
    }
    hide() && place_above(&[own], host).is_ok()
}

/// Moves it to him, orders the two and shows it: none unless all of that is so.
fn put(own: usize, host: HostId, seat: Perched) -> Option<()> {
    let frame = body_bounds(seat.body);
    let hwnd = HANDLE.with_borrow_mut(|handle| {
        if handle.as_ref().is_none_or(|handle| handle.destroyed.get()) {
            *handle = Handle::new([frame[2], frame[3]]).ok();
        }
        let handle = handle.as_mut()?;
        handle.reshape(frame, seat).ok()?;
        Some(handle.proxy.hwnd())
    })?;
    let pair = [own, hwnd.0.expose_provenance()];
    place_above(&pair, host).ok()?;
    if !presence::shown(hwnd) {
        HANDLE.with_borrow_mut(|handle| handle.as_mut()?.proxy.show_in_place().ok())?;
    }
    (presence::shown(hwnd) && binding::bounds(hwnd) == Some(frame)).then_some(())
}

impl Handle {
    fn new(size: [i32; 2]) -> Result<Self, WindowError> {
        let destroyed = Rc::new(Cell::new(false));
        let messages: presence::Messages = Box::new(|hwnd, message, wparam, lparam| {
            if message == WM_CLOSE {
                return Some(LRESULT(0));
            }
            if !(WM_MOUSEFIRST..=WM_MOUSELAST).contains(&message) && message != WM_MOUSELEAVE {
                return None;
            }
            if let Some((pointer, _)) = super::dock_pointer() {
                OVER.with(|over| pointer.handle(hwnd, message, (wparam, lparam), SEAT.get(), over));
            }
            // It passes nothing on: the app under it is not what was pressed.
            Some(LRESULT(0))
        });
        let reports = super::CLEANUPS.with_borrow(Clone::clone);
        let report = move |failure| {
            if let Some(route) = &reports {
                route.try_send(failure).ok();
            }
        };
        let proxy = Proxy::named(NAME, size, Rc::clone(&destroyed), messages, report)?;
        Ok(Self { proxy, destroyed })
    }

    fn reshape(&mut self, frame: [i32; 4], seat: Perched) -> Result<(), WindowError> {
        let spans = |y| {
            let mut rows = [None; ROW_SPANS];
            rows[0] = body_span(seat.body, y);
            rows
        };
        match self.proxy.reshape(frame, spans) {
            Err(WindowError::MaskSize) => self.proxy.replace_mask(frame, spans).map(drop),
            other => other.map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use kumochi_shell_core::presence::kumo::Body;
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_HWNDPREV, GetWindow, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };

    use super::super::super::binding::tests::{Window, kumo_under};
    use super::*;

    fn over(window: HWND) -> Option<HWND> {
        // SAFETY: a read of the z-order above a live test window.
        unsafe { GetWindow(window, GW_HWNDPREV) }.ok()
    }

    fn id(window: HWND) -> HostId {
        HostId {
            window: window.0.expose_provenance(),
            // SAFETY: a plain read of this process's id.
            process: unsafe { GetCurrentProcessId() },
            // SAFETY: a plain read of the calling thread's id.
            thread: unsafe { GetCurrentThreadId() },
        }
    }

    fn seat(x: f64) -> Perched {
        let body = Body {
            floor: [x, 200.0],
            width: 32.0,
        };
        Perched { revision: 1, body }
    }

    /// Mutations: leave it over his window; leave it where he was; show it always on top; leave it up
    /// when he goes; show it under a capture; keep it away once that is over.
    #[test]
    fn the_handle_is_right_under_his_window_only_while_he_can_be_taken() {
        let (host, kumo) = (Window::top_level(), Window::top_level());
        let _marker = kumo_under(kumo.0);
        let there = |x: f64| {
            let handle = shown().expect("shown");
            assert_eq!([over(host.0), over(handle)], [Some(handle), Some(kumo.0)]);
            assert_eq!(binding::bounds(handle), Some(body_bounds(seat(x).body)));
            assert!(!presence::shown_topmost(handle));
        };
        for x in [300.0, 340.0] {
            assert!(grip(Some((id(host.0), seat(x)))));
            there(x);
        }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: raises this thread's own hidden test window.
        unsafe { SetWindowPos(host.0, Some(HWND_TOP), 0, 0, 0, 0, flags) }.expect("raised");
        assert!(binding::stand_kumo(Some(id(host.0))));
        there(340.0);

        assert!(grip(None));
        assert_eq!(shown(), None);
        assert!(capture());
        assert!(grip(Some((id(host.0), seat(300.0)))));
        assert_eq!(shown(), None, "a capture may see it");
        release();
        assert!(grip(Some((id(host.0), seat(300.0)))));
        there(300.0);
        assert!(capture());
        assert_eq!(shown(), None);
        release();
    }
}
