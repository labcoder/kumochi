//! The product's own window, and the raw-input observation `input-quiet` runs.

use std::process::Child;

use anyhow::{Result, ensure};
use kumochi_protocol::constants::INPUT_SESSION_MARKER;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::BOOL;

mod guard;
mod quiet;

pub(crate) use quiet::quiet;

const MARKER: usize = INPUT_SESSION_MARKER;

fn size<T>() -> u32 {
    u32::try_from(size_of::<T>()).expect("Win32 input structs fit in u32")
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Window {
    hwnd: HWND,
    pid: u32,
}

fn pid(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: the API accepts an arbitrary handle and the PID output is writable.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut pid)) };
    pid
}

fn class_name(window: HWND) -> String {
    let mut name = [0u16; 128];
    // SAFETY: name is a writable class-name buffer; no window text is read.
    let length = unsafe { GetClassNameW(window, &mut name) };
    let length = usize::try_from(length).unwrap_or(0);
    String::from_utf16_lossy(name.get(..length).unwrap_or_default())
}

/// Finds the child's one presence proxy, the old shell's window.
pub(crate) fn owned_proxy(child: &mut Child) -> Result<Window> {
    struct Search {
        pid: u32,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn collect(window: HWND, param: LPARAM) -> BOOL {
        let search = std::ptr::with_exposed_provenance_mut::<Search>(param.0.cast_unsigned());
        // SAFETY: EnumWindows synchronously passes the exclusive search pointer supplied below.
        let search = unsafe { &mut *search };
        // SAFETY: EnumWindows supplies the window handle for this callback.
        let visible = unsafe { IsWindowVisible(window) }.as_bool();
        if visible && pid(window) == search.pid && class_name(window).ends_with("-presence") {
            search.found.push(window);
        }
        BOOL::from(true)
    }
    ensure!(
        child.try_wait()?.is_none(),
        "owned child exited before window discovery"
    );
    let mut search = Search {
        pid: child.id(),
        found: Vec::new(),
    };
    // SAFETY: collect receives a live exclusive search pointer for this synchronous enumeration.
    unsafe {
        EnumWindows(
            Some(collect),
            LPARAM((&raw mut search).expose_provenance().cast_signed()),
        )
    }?;
    ensure!(
        search.found.len() == 1,
        "expected exactly one owned session window, found {}",
        search.found.len()
    );
    Ok(Window {
        hwnd: search.found[0],
        pid: child.id(),
    })
}

impl Window {
    pub(crate) fn close(self) -> Result<()> {
        ensure!(
            pid(self.hwnd) == self.pid,
            "owned window disappeared or changed PID"
        );
        // SAFETY: ownership was checked; WM_CLOSE has no pointer arguments.
        unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }?;
        Ok(())
    }
}
