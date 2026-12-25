use kumochi_protocol::geometry::{DisplayId, monitor};
use windows::Win32::Foundation::{E_FAIL, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, HMONITOR,
    MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST,
    IsWindowVisible, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetWindowPos, WS_EX_TOPMOST,
};
use windows::core::PCWSTR;

use super::{WindowError, struct_size};

/// Moves `hwnd` to `[x, y, width, height]` in physical pixels, topmost, and shows it without
/// activating it. `hwnd` must be the calling thread's own live window; this doesn't check.
///
/// # Errors
/// Fails when Windows refuses the move.
pub fn place(hwnd: HWND, [x, y, width, height]: [i32; 4]) -> windows::core::Result<()> {
    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
    // SAFETY: `hwnd` is this thread's live window.
    unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, flags) }
}

/// Hides `hwnd` in place, without activating another window. `hwnd` must be the calling
/// thread's own live window; this doesn't check.
///
/// # Errors
/// Fails when Windows refuses.
pub fn hide(hwnd: HWND) -> windows::core::Result<()> {
    let flags = SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: `hwnd` is live; it is hidden without being moved, sized or activated.
    unsafe { SetWindowPos(hwnd, None, 0, 0, 0, 0, flags) }
}

/// Whether Windows reads `hwnd` back as shown.
pub fn shown(hwnd: HWND) -> bool {
    // SAFETY: a plain query; a handle that names no window answers false.
    unsafe { IsWindowVisible(hwnd) }.as_bool()
}

/// Whether Windows reads `hwnd` back as shown and topmost.
pub fn shown_topmost(hwnd: HWND) -> bool {
    // SAFETY: a plain query; a handle that names no window answers 0.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    shown(hwnd) && isize::try_from(WS_EX_TOPMOST.0).is_ok_and(|topmost| style & topmost != 0)
}

/// The physical pixels per logical pixel `hwnd` is laid out at: its own DPI over 96.
///
/// # Errors
/// `NotWin32` when `hwnd` names no window.
pub fn scale(hwnd: HWND) -> Result<f32, WindowError> {
    // SAFETY: a plain query; a handle that names no window answers 0.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    match u16::try_from(dpi) {
        Ok(dpi) if dpi > 0 => Ok(f32::from(dpi) / 96.0),
        _ => Err(WindowError::NotWin32),
    }
}

/// The primary monitor's work area, `[x, y, width, height]` in physical pixels.
///
/// # Errors
/// Fails when Windows can't report it.
pub fn primary_work_area() -> windows::core::Result<[i32; 4]> {
    let RECT {
        left,
        top,
        right,
        bottom,
    } = primary()?.1.rcWork;
    Ok([left, top, right - left, bottom - top])
}

/// The primary monitor's whole size in physical pixels, from the desktop's origin, and its
/// scale.
///
/// # Errors
/// Fails when Windows can't report it.
pub fn primary_monitor() -> windows::core::Result<([u32; 2], f32)> {
    let (monitor, info) = primary()?;
    let (_, size, scale) = geometry(monitor, info)?;
    Ok((size, scale))
}

/// The containing monitor, never the nearest monitor for a point outside every display.
///
/// # Errors
/// Fails when Windows cannot resolve the monitor or its scale.
pub fn monitor_at([x, y]: [i32; 2]) -> windows::core::Result<([i32; 2], [u32; 2], f32)> {
    // SAFETY: the point is passed by value and no monitor is returned outside all displays.
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
    geometry(monitor, monitor_info(monitor)?)
}

fn geometry(
    monitor: HMONITOR,
    info: MONITORINFO,
) -> windows::core::Result<([i32; 2], [u32; 2], f32)> {
    let (mut dpi, mut unused) = (0, 0);
    // SAFETY: a monitor handle and two writable integers.
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut unused) }?;
    let RECT {
        left,
        top,
        right,
        bottom,
    } = info.rcMonitor;
    let size = [right - left, bottom - top].map(i32::unsigned_abs);
    let dpi = u16::try_from(dpi).map_err(|_| windows::core::Error::from_hresult(E_FAIL))?;
    if dpi == 0 || size.contains(&0) {
        return Err(windows::core::Error::from_hresult(E_FAIL));
    }
    Ok(([left, top], size, f32::from(dpi) / 96.0))
}

fn primary() -> windows::core::Result<(HMONITOR, MONITORINFO)> {
    // SAFETY: a plain query; there is always a primary monitor.
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    Ok((monitor, monitor_info(monitor)?))
}

fn monitor_info(monitor: HMONITOR) -> windows::core::Result<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: struct_size::<MONITORINFO>(),
        ..MONITORINFO::default()
    };
    // SAFETY: `info` is writable for the call and names its own size.
    unsafe { GetMonitorInfoW(monitor, &raw mut info) }.ok()?;
    Ok(info)
}

/// The name of the monitor that contains the point, by which the screen worker checks that it is
/// still the one there; none on no monitor.
#[must_use]
pub fn monitor_name_at([x, y]: [i32; 2]) -> Option<DisplayId> {
    // SAFETY: the point is passed by value and no monitor is returned outside all displays.
    monitor_name(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) })
}

// shortcut: a copy of the brain's `platform/windows/capture.rs::monitor_name`; share it once a
// crate that reads displays sits under both.
/// `monitor`'s name in a release, read now: its display device and the path of the first active
/// monitor on it. A path that can't be read leaves the device alone; none for no monitor.
fn monitor_name(monitor: HMONITOR) -> Option<DisplayId> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = struct_size::<MONITORINFOEXW>();
    // SAFETY: `info` is writable for the call and names its own, extended size.
    if !unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.as_bool() {
        return None;
    }
    let mut path = [0; 128];
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: struct_size::<DISPLAY_DEVICEW>(),
            ..DISPLAY_DEVICEW::default()
        };
        // SAFETY: Windows ended `szDevice` with a NUL, and `device` is writable and names its own
        // size.
        let read = unsafe {
            EnumDisplayDevicesW(
                PCWSTR(info.szDevice.as_ptr()),
                index,
                &raw mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if !read.as_bool() {
            break;
        }
        if device.StateFlags.contains(DISPLAY_DEVICE_ACTIVE) {
            path = device.DeviceID;
            break;
        }
    }
    monitor::name(&info.szDevice, &path)
}

/// Where the pointer is, `[x, y]` in physical screen pixels.
///
/// # Errors
/// Fails when Windows can't report it, such as while the secure desktop is up.
pub fn cursor_position() -> windows::core::Result<[i32; 2]> {
    let mut point = POINT::default();
    // SAFETY: `point` is writable for the call.
    unsafe { GetCursorPos(&raw mut point) }?;
    Ok([point.x, point.y])
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_DISABLED, WS_EX_TOPMOST, WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    use super::{monitor_name_at, shown, shown_topmost};

    /// Mutation: ask for the nearest monitor.
    #[test]
    fn only_a_point_on_a_monitor_has_a_name() {
        let main = monitor_name_at([0, 0]);
        assert!(main.is_some(), "the main monitor is always at 0,0");
        assert_eq!(monitor_name_at([0, 0]), main);
        assert_eq!(monitor_name_at([i32::MIN, i32::MIN]), None);
    }

    #[test]
    fn a_hidden_or_destroyed_window_reads_back_as_not_shown() {
        // SAFETY: creates a hidden, disabled, topmost window of the system STATIC class on this
        // thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP | WS_DISABLED,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }
        .expect("Windows creates a hidden test window");
        assert_eq!((shown(hwnd), shown_topmost(hwnd)), (false, false), "hidden");
        // SAFETY: the window this test made, on its thread.
        unsafe { DestroyWindow(hwnd) }.expect("destroyed");
        assert_eq!(
            (shown(hwnd), shown_topmost(hwnd)),
            (false, false),
            "destroyed"
        );
    }
}
