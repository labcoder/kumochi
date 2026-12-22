//! Hears a window come to the front when `EVENT_SYSTEM_FOREGROUND` doesn't say so. A window that
//! opens behind the app in front gets that event as it opens, and none when it first really comes
//! forward; the shell's activation message comes then too. Either one says only that the front may
//! have changed: whoever listens reads what is in front, and `app_switch` decides what it means.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DeregisterShellHookWindow, DestroyWindow, HSHELL_HIGHBIT,
    HSHELL_WINDOWACTIVATED, HWND_MESSAGE, RegisterShellHookWindow, RegisterWindowMessageW,
    WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{Error, PCWSTR, Result, w};

thread_local! {
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

/// Whether a [`Listener`] runs on this thread, so a second reader needs none of its own.
pub(super) fn listening() -> bool {
    LISTENING.get()
}

/// A message-only window registered for the shell's messages until it is dropped.
#[derive(Debug)]
pub struct Listener(HWND);

impl Listener {
    /// Calls `route` on this thread, between its messages, each time a window is activated.
    /// # Errors
    /// Windows refused the shell's message number, the window or its registration.
    pub fn new(route: &'static fn()) -> Result<Self> {
        if shell_message() == 0 {
            return Err(Error::from_thread());
        }
        // SAFETY: a message-only window of a system class, with no menu or data.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }?;
        let listener = Self(window);
        let route = std::ptr::from_ref(route).expose_provenance();
        // SAFETY: this thread's new window; `route` is a static, so it outlives any window.
        let routed = unsafe { SetWindowSubclass(window, Some(heard), 1, route) }.as_bool();
        // SAFETY: this thread's live window.
        if routed && unsafe { RegisterShellHookWindow(window) }.as_bool() {
            LISTENING.set(true);
            Ok(listener)
        } else {
            Err(Error::from_thread())
        }
    }

    /// Delivers the shell's message with `code`.
    /// # Panics
    /// Never: a shell code fits a message.
    #[cfg(any(test, feature = "test-support"))]
    pub fn say(&self, code: u32) {
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        let code = WPARAM(usize::try_from(code).expect("a small code"));
        // SAFETY: this thread's own window; the message carries no pointer.
        unsafe { SendMessageW(self.0, shell_message(), Some(code), None) };
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        LISTENING.set(false);
        // SAFETY: this thread's own window; a registration that never happened is only refused.
        let _registered = unsafe { DeregisterShellHookWindow(self.0) };
        // SAFETY: as above, for the subclass.
        let _routed = unsafe { RemoveWindowSubclass(self.0, Some(heard), 1) };
        // SAFETY: this thread made the window and destroys it once. One that Windows refuses to
        // destroy is already unregistered, and its route is a static, so nothing dangles.
        if let Err(error) = unsafe { DestroyWindow(self.0) } {
            let code = error.code().0;
            tracing::warn!(code, "the activation listener's window stays");
        }
    }
}

/// The number Windows gave the shell's message, the same for the whole session.
fn shell_message() -> u32 {
    // SAFETY: a plain call with a static name.
    unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) }
}

unsafe extern "system" fn heard(
    window: HWND,
    message: u32,
    code: WPARAM,
    lparam: LPARAM,
    _id: usize,
    route: usize,
) -> LRESULT {
    // The high bit only marks a full-screen app.
    let activated =
        u32::try_from(code.0).is_ok_and(|code| code & !HSHELL_HIGHBIT == HSHELL_WINDOWACTIVATED);
    if activated && message == shell_message() {
        // SAFETY: `Listener::new` exposed this address from a `&'static fn()`.
        let route = unsafe { *std::ptr::with_exposed_provenance::<fn()>(route) };
        route();
        return LRESULT(0);
    }
    // SAFETY: forwards the unmodified message.
    unsafe { DefSubclassProc(window, message, code, lparam) }
}
