//! The system's own material behind the title bars it draws for this app's windows, as every
//! ordinary Windows app has it. `NativeShell` turns it off as it opens a window without a backdrop
//! and has no option for the system's default.

use kumochi_shell_core::platform::presence::struct_size;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_AUTO, DWMWA_SYSTEMBACKDROP_TYPE, DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GWL_STYLE, GetWindowLongW, WS_CAPTION, WS_POPUP,
};
use windows::core::BOOL;

/// Gives each of this thread's windows with a system title bar the system's default, on the UI
/// thread. Before Windows 11 22H2 there is none to give, and Windows refuses the call.
pub(super) fn follow_system() {
    // SAFETY: a plain call with no arguments.
    let thread = unsafe { GetCurrentThreadId() };
    // SAFETY: `automatic` keeps nothing it is passed.
    let _all = unsafe { EnumThreadWindows(thread, Some(automatic), LPARAM(0)) };
}

extern "system" fn automatic(window: HWND, _: LPARAM) -> BOOL {
    // SAFETY: a read of a window the enumeration passes.
    let style = unsafe { GetWindowLongW(window, GWL_STYLE) }.cast_unsigned();
    // A frameless window can carry the caption style for its shadow, as a popup.
    if style & (WS_CAPTION | WS_POPUP).0 == WS_CAPTION.0
        && let Err(error) = give(window, DWMSBT_AUTO)
    {
        tracing::debug!(%error, "a title bar has no system material");
    }
    true.into()
}

fn give(window: HWND, material: DWM_SYSTEMBACKDROP_TYPE) -> windows::core::Result<()> {
    // SAFETY: a live value of the size given, on this thread's own window.
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const material).cast(),
            struct_size::<DWM_SYSTEMBACKDROP_TYPE>(),
        )
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dwm::{DWMSBT_NONE, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{PCWSTR, w};

    use super::*;

    /// A hidden window opened as `NativeShell` opens one, or none before Windows 11 22H2.
    fn opened(style: WINDOW_STYLE) -> Option<HWND> {
        // SAFETY: a system class, no parent, menu or creation data.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                PCWSTR::null(),
                style,
                0,
                0,
                200,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .expect("a hidden window of this test");
        if give(window, DWMSBT_NONE).is_err() {
            closed(window);
            return None;
        }
        Some(window)
    }

    fn material(window: HWND) -> DWM_SYSTEMBACKDROP_TYPE {
        let mut material = DWM_SYSTEMBACKDROP_TYPE(-1);
        // SAFETY: a writable value of the size given, on this test's window.
        unsafe {
            DwmGetWindowAttribute(
                window,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&raw mut material).cast(),
                struct_size::<DWM_SYSTEMBACKDROP_TYPE>(),
            )
        }
        .expect("the material just set");
        material
    }

    fn closed(window: HWND) {
        // SAFETY: a window this test made on this thread.
        unsafe { DestroyWindow(window) }.expect("the test's own window");
    }

    #[test]
    fn only_a_window_with_a_system_title_bar_gets_the_systems_material_back() {
        let (Some(framed), Some(bare)) =
            (opened(WS_OVERLAPPEDWINDOW), opened(WS_POPUP | WS_CAPTION))
        else {
            return;
        };
        follow_system();
        assert_eq!(material(framed), DWMSBT_AUTO);
        assert_eq!(material(bare), DWMSBT_NONE, "a frameless window has none");
        closed(framed);
        closed(bare);
    }
}
