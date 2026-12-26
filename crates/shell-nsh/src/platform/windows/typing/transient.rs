//! Positive identity for Kumochi's own windows and Windows text-service windows.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use kumochi_shell_core::platform::presence::{self, focus};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::SystemInformation::{GetSystemWindowsDirectoryW, GetTickCount};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_ENABLEDPOPUP, GetClassNameW, GetShellWindow, GetWindow,
};
use windows::core::PWSTR;

pub(super) fn event_clock() -> u32 {
    // SAFETY: reads the uptime clock used for WinEvent timestamps.
    unsafe { GetTickCount() }
}

pub(super) fn taskbar(window: HWND) -> bool {
    // SAFETY: reads the desktop shell's window without acquiring it.
    let shell = unsafe { GetShellWindow() };
    let pid = focus::process_of(shell);
    if pid == 0 || focus::process_of(window) != pid {
        return false;
    }
    let mut class = [0; 64];
    // SAFETY: the API receives the capacity of the writable slice.
    let count = unsafe { GetClassNameW(window, &mut class) };
    let class = &class[..usize::try_from(count).unwrap_or_default()];
    [
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
    ]
    .iter()
    .any(|name| name.encode_utf16().eq(class.iter().copied()))
}

/// Whether `window` takes no input, as while a dialog is open over it.
pub(super) fn blocked(window: HWND) -> bool {
    // SAFETY: a plain query of a window's state.
    !unsafe { IsWindowEnabled(window) }.as_bool()
}

/// The window that takes input for `panel`: itself, or the dialog open over it. None while neither
/// does.
pub(super) fn unblocked(panel: HWND) -> Option<HWND> {
    if !blocked(panel) {
        return Some(panel);
    }
    // SAFETY: a plain query of the windows `panel` owns. With none enabled it answers `panel`.
    let dialog = unsafe { GetWindow(panel, GW_ENABLEDPOPUP) }.ok()?;
    (!blocked(dialog) && presence::shown(dialog) && ours(dialog)).then_some(dialog)
}

pub(super) fn ours(window: HWND) -> bool {
    focus::process_of(window) == std::process::id()
}

pub(super) fn owns(panel: HWND, front: HWND) -> Option<bool> {
    // SAFETY: this only queries the panel's default IME window.
    if !front.is_invalid() && front == unsafe { ImmGetDefaultIMEWnd(panel) } {
        return Some(true);
    }
    // Kumochi's own dialogs and windows, the quit question and the pop-out among them, are ours.
    let pid = focus::process_of(front);
    if pid == std::process::id() {
        return Some(true);
    }
    let mut class = [0; 128];
    // SAFETY: the API receives the size of the writable slice.
    let count = unsafe { GetClassNameW(front, &mut class) };
    if count == 0 {
        return None;
    }
    let class = &class[..usize::try_from(count).unwrap_or_default()];
    let named = |name: &str| name.encode_utf16().eq(class.iter().copied());
    if !named("Windows.UI.Core.CoreWindow")
        && !named("Microsoft.UI.Content.PopupWindowSiteBridge")
        && !named("CiceroUIWndFrame")
        && !named("MSCTFIME UI")
    {
        return Some(false);
    }
    // SAFETY: this opens a query-only handle for the owner of the observed foreground HWND.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut image = [0u16; 1024];
    let mut length = u32::try_from(image.len()).expect("fixed image buffer");
    // SAFETY: length is the capacity of the live, writable image buffer.
    let read = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &raw mut length,
        )
    };
    // SAFETY: this is our single query handle, no longer needed.
    let _ = unsafe { CloseHandle(process) };
    let mut system = [0u16; 512];
    // SAFETY: the API receives the capacity of the writable buffer.
    let windows = unsafe { GetSystemWindowsDirectoryW(Some(&mut system)) };
    let root = usize::try_from(windows)
        .ok()
        .filter(|&n| n > 0 && n < system.len())?;
    let image = usize::try_from(length)
        .ok()
        .and_then(|n| image.get(..n))
        .filter(|_| read.is_ok())?;
    let root = PathBuf::from(OsString::from_wide(&system[..root]));
    let image = OsString::from_wide(image);
    let path = |tail| root.join(tail).as_os_str().eq_ignore_ascii_case(&image);
    Some(if named("CiceroUIWndFrame") || named("MSCTFIME UI") {
        path(r"System32\ctfmon.exe")
    } else {
        path(r"SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\TextInputHost.exe")
            || path(
                r"SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\InputApp\TextInputHost.exe",
            )
            || path(r"SystemApps\InputApp_cw5n1h2txyewy\TextInputHost.exe")
    })
}
