use std::cell::Cell;
use std::ptr;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetTimer, SetWindowPos, WM_NCDESTROY, WM_TIMER, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Error, PCWSTR, Result, w};

use super::os_code;

/// The one timer a handed-over owner sets on itself.
pub(super) const HANDOVER_TIMER: usize = 1;
/// How long a handed-over owner keeps the foreground for the surface the pick opens.
// shortcut: a budget matching the shell's wait for a window to appear, not a measured bound.
const HANDOVER_MS: u32 = 5_000;

/// A popup menu needs an activatable owner, not the non-activating tray callback receiver.
pub(super) struct MenuWindow {
    hwnd: HWND,
    live: Rc<Cell<bool>>,
    handed: bool,
}

impl MenuWindow {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: a hidden top-level window of a system class, with no parent, menu or data.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }?;
        let owner = Self {
            hwnd,
            live: Rc::new(Cell::new(true)),
            handed: false,
        };
        let state = Rc::into_raw(Rc::clone(&owner.live));
        // SAFETY: `hwnd` is new and on this thread. A successful subclass keeps this reference.
        if !unsafe { SetWindowSubclass(hwnd, Some(witness), 1, state.expose_provenance()) }
            .as_bool()
        {
            let error = Error::from_thread();
            // SAFETY: the subclass did not take this reference.
            drop(unsafe { Rc::from_raw(state) });
            return Err(error);
        }
        Ok(owner)
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub(super) fn live(&self) -> bool {
        self.live.get()
    }

    pub(super) fn show(&self) -> Result<()> {
        let flags = SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER;
        // SAFETY: this thread owns the window, and it has not entered the menu's nested loop.
        unsafe { SetWindowPos(self.hwnd, None, 0, 0, 0, 0, flags) }
    }

    /// Leaves the window, and the foreground the menu gave it, to the surface the pick opens:
    /// that surface's own activation takes it, and the window destroys itself after
    /// [`HANDOVER_MS`]. If nothing took it by then, Windows activates the next window, as for
    /// any closed popup. Without the timer it goes now.
    pub(super) fn hand_over(mut self) {
        // SAFETY: this thread owns the live window; the timer ends with it.
        self.handed = self.live()
            && unsafe { SetTimer(Some(self.hwnd), HANDOVER_TIMER, HANDOVER_MS, None) } != 0;
    }
}

impl Drop for MenuWindow {
    fn drop(&mut self) {
        if self.live() && !self.handed {
            // SAFETY: the destruction witness says this is still this thread's own window.
            if let Err(error) = unsafe { DestroyWindow(self.hwnd) } {
                tracing::debug!(code = %os_code(&error), "can't destroy the tray menu owner");
            }
        }
    }
}

unsafe extern "system" fn witness(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    state: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        // SAFETY: this is the exact subclass registered on this thread's window.
        let detached = unsafe { RemoveWindowSubclass(hwnd, Some(witness), id) }.as_bool();
        let state = ptr::with_exposed_provenance::<Cell<bool>>(state);
        // SAFETY: the installed subclass owns this cell through this callback.
        unsafe { &*state }.set(false);
        if detached {
            // SAFETY: successful detach is the one operation that releases this raw reference.
            drop(unsafe { Rc::from_raw(state) });
        }
    }
    if message == WM_TIMER && wparam.0 == HANDOVER_TIMER {
        // SAFETY: this thread's own window, whose handover ended; destroying it kills the timer.
        if let Err(error) = unsafe { DestroyWindow(hwnd) } {
            tracing::debug!(code = %os_code(&error), "can't destroy the tray menu owner");
        }
        return LRESULT(0);
    }
    // SAFETY: these are the parameters of the current subclass call.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}
