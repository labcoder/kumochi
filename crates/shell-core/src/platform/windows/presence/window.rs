use kumochi_protocol::geometry::monitor::{self, Monitor};
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors,
    GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST,
    IsWindowVisible, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetWindowPos, WS_EX_TOPMOST,
};
use windows::core::{BOOL, PCWSTR};

use super::{WindowError, struct_size};
use crate::presence::desktop::pointed_among;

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

/// Where the pointer is, `[x, y]` in physical screen pixels, and the name of the monitor it's on, by
/// which the screen worker checks that it is still the one there. None when Windows can't report
/// either, or while the monitors change around the read, since another one could have taken the
/// point's place.
#[must_use]
pub fn pointed() -> Option<([i32; 2], Option<DisplayId>)> {
    pointed_among(monitors, || cursor_position().ok().map(PhysicalPoint))
        .map(|(at, name)| (at.0, name))
}

/// Every monitor, read now; none when Windows can't list them or one leaves meanwhile. It can take
/// milliseconds, so never on the thread that hears the keys. A typed press with the screen ticked
/// pays it twice through [`pointed`], on `NativeShell`'s engine thread, where that is accepted.
#[must_use]
pub fn monitors() -> Option<Vec<Monitor>> {
    extern "system" fn list(monitor: HMONITOR, _: HDC, _: *mut RECT, listed: LPARAM) -> BOOL {
        let listed =
            std::ptr::with_exposed_provenance_mut::<Vec<HMONITOR>>(listed.0.cast_unsigned());
        // SAFETY: Windows hands back `monitors`' own vector, on its thread, before the call below
        // returns.
        unsafe { &mut *listed }.push(monitor);
        TRUE
    }
    let mut listed = Vec::<HMONITOR>::new();
    let to = LPARAM((&raw mut listed).expose_provenance().cast_signed());
    // SAFETY: `list` runs only during this call, while `listed` lives and nothing else uses it.
    if !unsafe { EnumDisplayMonitors(None, None, Some(list), to) }.as_bool() {
        return None;
    }
    listed.into_iter().map(named).collect()
}

// shortcut: a copy of the brain's `platform/windows/capture.rs::monitor_name`; share it once a
// crate that reads displays sits under both.
/// `monitor` as it is now, named in a release by its display device and the path of the first active
/// monitor on it. A path that can't be read leaves the device alone; none for no monitor.
fn named(monitor: HMONITOR) -> Option<Monitor> {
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
    let RECT {
        left,
        top,
        right,
        bottom,
    } = info.monitorInfo.rcMonitor;
    Some(Monitor {
        bounds: PhysicalRect {
            origin: [left, top],
            size: [right.abs_diff(left), bottom.abs_diff(top)],
        },
        name: monitor::name(&info.szDevice, &path),
    })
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

    use super::{monitors, primary_monitor, shown, shown_topmost};

    /// The main monitor is always at the origin. Mutation: list the monitors without their names.
    #[test]
    fn the_monitors_are_listed_where_they_are_with_their_names() {
        let listed = monitors().expect("Windows lists its monitors");
        let main: Vec<_> = (listed.iter())
            .filter(|monitor| monitor.bounds.origin == [0, 0])
            .collect();
        let [main] = main[..] else {
            panic!("one main monitor: {listed:?}");
        };
        assert_eq!(main.bounds.size, primary_monitor().expect("read").0);
        assert!(listed.iter().all(|monitor| monitor.name.is_some()));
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
