use std::cell::Cell;
use std::ptr;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SET_WINDOW_POS_FLAGS, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetTimer, SetWindowPos, WA_INACTIVE,
    WM_ACTIVATE, WM_NCDESTROY, WM_TIMER, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Error, PCWSTR, Result, w};

use super::focus::{self, Foreground};
use super::os_code;

/// The one timer a handed-over owner sets on itself.
pub(super) const HANDOVER_TIMER: usize = 1;
/// How long a handed-over owner keeps the foreground for the window the pick opens.
// shortcut: a budget matching the shell's wait for a window to appear, not a measured bound.
const HANDOVER_MS: u32 = 5_000;

/// What the window's subclass shares with its owner.
struct State {
    /// Cleared at `WM_NCDESTROY`.
    live: Cell<bool>,
    /// Set while the window is kept for a pick's window.
    handed: Cell<bool>,
    /// The app to give the foreground back to when a handover ends with nothing else in front.
    back_to: Cell<Option<Foreground>>,
}

/// A popup menu needs an activatable owner, not the non-activating tray callback receiver.
/// Once handed over, it hides as soon as it loses activation, so Windows never activates it
/// again.
pub(super) struct MenuWindow {
    hwnd: HWND,
    state: Rc<State>,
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
            state: Rc::new(State {
                live: Cell::new(true),
                handed: Cell::new(false),
                back_to: Cell::default(),
            }),
        };
        let state = Rc::into_raw(Rc::clone(&owner.state));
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
        self.state.live.get()
    }

    pub(super) fn show(&self) -> Result<()> {
        place(self.hwnd, SWP_SHOWWINDOW)
    }

    /// Keeps the window, and the foreground the menu gave it, for the window the pick opens,
    /// whose own activation takes it. The handover ends after [`HANDOVER_MS`] or at
    /// [`end_handover`](Self::end_handover). False, with nothing armed, when the timer is refused.
    pub(super) fn hand_over(&self, back_to: Option<Foreground>) -> bool {
        // SAFETY: this thread owns the live window; the timer ends with it.
        let armed = self.live()
            && unsafe { SetTimer(Some(self.hwnd), HANDOVER_TIMER, HANDOVER_MS, None) } != 0;
        if armed {
            self.state.handed.set(true);
            self.state.back_to.set(back_to);
        }
        armed
    }

    /// Gives the foreground back if the window still has it, then destroys the window.
    pub(super) fn end_handover(&self) {
        if self.live() {
            end(self.hwnd, &self.state);
        }
    }
}

impl Drop for MenuWindow {
    fn drop(&mut self) {
        if self.live() {
            destroy(self.hwnd);
        }
    }
}

fn place(hwnd: HWND, show: SET_WINDOW_POS_FLAGS) -> Result<()> {
    let flags = show | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER;
    // SAFETY: this thread owns the window; it is neither moved, sized nor activated.
    unsafe { SetWindowPos(hwnd, None, 0, 0, 0, 0, flags) }
}

fn destroy(hwnd: HWND) {
    // SAFETY: the destruction witness says this is still this thread's own window.
    if let Err(error) = unsafe { DestroyWindow(hwnd) } {
        tracing::debug!(code = %os_code(&error), "can't destroy the tray menu owner");
    }
}

/// Ends a handover: only a window still in front gives the foreground back.
fn end(hwnd: HWND, state: &State) {
    if let Some(previous) = state.back_to.take() {
        focus::restore_visible(hwnd, previous);
    }
    destroy(hwnd);
}

unsafe extern "system" fn witness(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    state: usize,
) -> LRESULT {
    let shared = ptr::with_exposed_provenance::<State>(state);
    if message == WM_NCDESTROY {
        // SAFETY: this is the exact subclass registered on this thread's window.
        let detached = unsafe { RemoveWindowSubclass(hwnd, Some(witness), id) }.as_bool();
        // SAFETY: the installed subclass owns this state through this callback.
        unsafe { &*shared }.live.set(false);
        if detached {
            // SAFETY: successful detach is the one operation that releases this raw reference.
            drop(unsafe { Rc::from_raw(shared) });
        }
    } else if message == WM_TIMER && wparam.0 == HANDOVER_TIMER {
        // SAFETY: the subclass holds its reference until `WM_NCDESTROY`, which `end` runs last.
        end(hwnd, unsafe { &*shared });
        return LRESULT(0);
    } else if message == WM_ACTIVATE
        && u32::try_from(wparam.0 & 0xFFFF).is_ok_and(|state| state == WA_INACTIVE)
        // SAFETY: the subclass holds its reference until `WM_NCDESTROY`.
        && unsafe { &*shared }.handed.get()
        && let Err(error) = place(hwnd, SWP_HIDEWINDOW)
    {
        tracing::debug!(code = %os_code(&error), "can't hide the tray menu owner");
    }
    // SAFETY: these are the parameters of the current subclass call.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}
