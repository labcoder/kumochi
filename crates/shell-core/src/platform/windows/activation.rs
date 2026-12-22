//! Hears a window come to the front when `EVENT_SYSTEM_FOREGROUND` doesn't say so. A window that
//! opens behind the app in front gets that event as it opens, and none when it first really comes
//! forward; the shell's activation message comes then too. Either one says only that the front may
//! have changed: whoever listens reads what is in front, and `app_switch` decides what it means.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DeregisterShellHookWindow, DestroyWindow, HSHELL_HIGHBIT,
    HSHELL_WINDOWACTIVATED, HWND_MESSAGE, RegisterShellHookWindow, RegisterWindowMessageW,
    WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{Error, PCWSTR, Result, w};

/// A message-only window registered for the shell's messages until it is dropped.
#[derive(Debug)]
pub(super) struct Listener(HWND);

impl Listener {
    /// Calls `route` on this thread, between its messages, each time a window is activated.
    pub(super) fn new(route: fn()) -> Result<Self> {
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
        let route = (route as *const ()).expose_provenance();
        // SAFETY: this thread's new window; `route` is a function, so it is never freed.
        let routed = unsafe { SetWindowSubclass(window, Some(heard), 1, route) }.as_bool();
        // SAFETY: this thread's live window.
        if routed && unsafe { RegisterShellHookWindow(window) }.as_bool() {
            Ok(listener)
        } else {
            Err(Error::from_thread())
        }
    }

    /// Delivers the shell's message with `code`.
    #[cfg(test)]
    pub(super) fn say(&self, code: u32) {
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        // SAFETY: this thread's own window; the message carries no pointer.
        unsafe { SendMessageW(self.0, shell_message(), Some(WPARAM(code as usize)), None) };
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: this thread's own window; a registration that never happened is only refused.
        let _registered = unsafe { DeregisterShellHookWindow(self.0) };
        // SAFETY: as above, for the subclass.
        let _routed = unsafe { RemoveWindowSubclass(self.0, Some(heard), 1) };
        // SAFETY: this thread made the window and destroys it once.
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
    let activated = code.0 & !(HSHELL_HIGHBIT as usize) == HSHELL_WINDOWACTIVATED as usize;
    if activated && message == shell_message() {
        // SAFETY: `Listener::new` exposed this value from a `fn()`.
        let route: fn() =
            unsafe { std::mem::transmute(std::ptr::with_exposed_provenance::<()>(route)) };
        route();
        return LRESULT(0);
    }
    // SAFETY: forwards the unmodified message.
    unsafe { DefSubclassProc(window, message, code, lparam) }
}
