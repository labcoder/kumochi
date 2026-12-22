//! The clipboard, for the test that a capped job keeps it from its child.

use std::io;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

const CF_UNICODETEXT: u32 = 13;

/// The clipboard, open on this thread until dropped.
struct Open;

impl Open {
    /// Opens it for `owner`, waiting up to 5 s for another app to close it.
    fn new(owner: HWND) -> io::Result<Self> {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            // SAFETY: `owner` is null or a live window of this thread.
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
            let error = io::Error::last_os_error();
            if Instant::now() >= until {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard once.
        unsafe { CloseClipboard() };
    }
}

/// The clipboard's text, or the step that was refused.
pub(super) fn text() -> Result<String, String> {
    let _open = Open::new(std::ptr::null_mut()).map_err(|error| format!("open {error:?}"))?;
    // SAFETY: the clipboard is open on this thread.
    let data = unsafe { GetClipboardData(CF_UNICODETEXT) };
    if data.is_null() {
        return Err(format!("read {:?}", io::Error::last_os_error()));
    }
    // SAFETY: the clipboard's global handle is live while the clipboard is open.
    let start = unsafe { GlobalLock(data) }.cast::<u16>().cast_const();
    if start.is_null() {
        return Err(format!("lock {:?}", io::Error::last_os_error()));
    }
    // SAFETY: the handle is live, as above.
    let units = unsafe { GlobalSize(data) } / size_of::<u16>();
    // SAFETY: the locked block holds `units` whole units and nothing writes to it.
    let units = unsafe { std::slice::from_raw_parts(start, units) }.to_vec();
    // SAFETY: locked once above.
    unsafe { GlobalUnlock(data) };
    let end = units.iter().position(|unit| *unit == 0);
    Ok(String::from_utf16_lossy(
        &units[..end.unwrap_or(units.len())],
    ))
}

/// A text on the clipboard, which is emptied when this drops.
pub(super) struct Held(HWND);

impl Held {
    pub(super) fn new(text: &str) -> Self {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: a message-only window of a system class; the name outlives the call.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!window.is_null(), "a window to own the clipboard");
        let held = Self(window);
        let units: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let _open = Open::new(window).expect("the clipboard opens");
        // SAFETY: the clipboard is open on this thread.
        assert_ne!(unsafe { EmptyClipboard() }, 0, "the clipboard empties");
        // SAFETY: a plain allocation of the text's size.
        let data = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(units.as_slice())) };
        // SAFETY: `data` was allocated above; a null one gives null.
        let start = unsafe { GlobalLock(data) }.cast::<u16>();
        assert!(!start.is_null(), "the text's memory");
        // SAFETY: `start` is writable for the text's size and overlaps nothing.
        unsafe { start.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
        // SAFETY: locked once above.
        unsafe { GlobalUnlock(data) };
        // SAFETY: the clipboard is open and takes ownership of `data`.
        let set = unsafe { SetClipboardData(CF_UNICODETEXT, data) };
        assert!(!set.is_null(), "the text is set");
        held
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Ok(_open) = Open::new(self.0) {
            // SAFETY: the clipboard is open on this thread.
            unsafe { EmptyClipboard() };
        }
        // SAFETY: the window was made on this thread and is destroyed once.
        unsafe { DestroyWindow(self.0) };
    }
}
