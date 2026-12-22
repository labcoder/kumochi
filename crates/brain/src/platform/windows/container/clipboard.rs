//! The clipboard, for the test that a capped job keeps it from its child, and a window in front,
//! since Windows gives a contained process more of the clipboard while the user is in its window.

use std::io;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, CountClipboardFormats, EmptyClipboard, GetClipboardData, GetClipboardOwner,
    OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CreateWindowExW, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW, SetForegroundWindow,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

const CF_UNICODETEXT: u32 = 13;

/// The clipboard, open on this thread until dropped.
struct Open;

impl Open {
    /// Opens it for `owner`, waiting up to 2 s for another app to close it.
    fn new(owner: HWND) -> io::Result<Self> {
        let until = Instant::now() + Duration::from_secs(2);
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

/// Whether the clipboard, read for `owner`, holds exactly `expected`, or the step that was refused.
/// Another app can put its own text there at any time, so what it holds never leaves this function.
fn holds(owner: HWND, expected: &str) -> Result<bool, String> {
    let _open = Open::new(owner).map_err(|error| format!("open {error:?}"))?;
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
    let expected: Vec<u16> = expected.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the handle is live, as above.
    let fits = unsafe { GlobalSize(data) } >= size_of_val(expected.as_slice());
    // It stops at the first difference, so it never reads past the text's end.
    let same = fits
        && expected.iter().enumerate().all(|(at, unit)| {
            // SAFETY: the locked block is at least as long as `expected`.
            let held = unsafe { start.add(at) };
            // SAFETY: in the block, as above, and nothing writes to it while it's locked.
            *unit == unsafe { held.read() }
        });
    // SAFETY: locked once above.
    unsafe { GlobalUnlock(data) };
    Ok(same)
}

/// Whether this process can read `expected` off the clipboard: first with no window, then with one
/// it tried to bring to the front. Says only which it was, never what the clipboard held.
pub(super) fn attempts(expected: &str) -> [String; 2] {
    let read = |owner| match holds(owner, expected) {
        Ok(true) => "read".to_owned(),
        Ok(false) => "read something else".to_owned(),
        Err(what) => format!("refused: {what}"),
    };
    let windowless = read(std::ptr::null_mut());
    let in_front = Front::new().map_or_else(
        || format!("refused: window {:?}", io::Error::last_os_error()),
        |window| {
            let front = window.take();
            format!("front={front} {}", read(window.0))
        },
    );
    [format!("windowless {windowless}"), in_front]
}

/// A small visible window of this thread.
pub(super) struct Front(HWND);

impl Front {
    /// None when the OS refuses the window.
    pub(super) fn new() -> Option<Self> {
        let window = window(
            WS_EX_TOOLWINDOW,
            WS_POPUP | WS_VISIBLE,
            std::ptr::null_mut(),
        );
        (!window.is_null()).then_some(Self(window))
    }

    /// Brings it to the front as the shell does, after an input that moves nothing, and says
    /// whether it got there. A child started now may take the front in turn.
    pub(super) fn take(&self) -> bool {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            ..INPUT::default()
        };
        let size = i32::try_from(size_of::<INPUT>()).expect("small");
        // SAFETY: one initialized INPUT, with its exact size.
        unsafe { SendInput(1, &raw const input, size) };
        // SAFETY: the window is this thread's and live.
        unsafe { SetForegroundWindow(self.0) };
        // SAFETY: takes no pointer.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let until = Instant::now() + Duration::from_millis(500);
        loop {
            let mut message = MSG::default();
            // SAFETY: `message` is writable, and a null window means any of this thread's.
            while unsafe { PeekMessageW(&raw mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) }
                != 0
            {
                // SAFETY: the message was filled in above.
                unsafe { DispatchMessageW(&raw const message) };
            }
            // SAFETY: reads a handle without taking ownership.
            let front = unsafe { GetForegroundWindow() } == self.0;
            if front || Instant::now() >= until {
                return front;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        // SAFETY: the window was made on this thread and is destroyed once.
        unsafe { DestroyWindow(self.0) };
    }
}

/// A 1 by 1 window of a system class, or null when the OS refuses it.
fn window(extended: u32, style: u32, parent: HWND) -> HWND {
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    // SAFETY: the class name outlives the call, and there is no menu or data.
    unsafe {
        CreateWindowExW(
            extended,
            class.as_ptr(),
            std::ptr::null(),
            style,
            0,
            0,
            1,
            1,
            parent,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    }
}

/// A text on the clipboard, which is emptied when this drops if the text is still there.
pub(super) struct Held(HWND);

impl Held {
    /// Refuses a clipboard that holds anything, without reading or changing it.
    pub(super) fn new(text: &str) -> Self {
        let window = window(0, 0, HWND_MESSAGE);
        assert!(!window.is_null(), "a window to own the clipboard");
        let held = Self(window);
        let _open = Open::new(window).expect("the clipboard opens");
        // SAFETY: takes no pointer.
        let formats = unsafe { CountClipboardFormats() };
        assert_eq!(
            formats, 0,
            "the clipboard isn't empty, so it was left untouched"
        );
        // SAFETY: the clipboard is open on this thread.
        assert_ne!(unsafe { EmptyClipboard() }, 0, "the clipboard empties");
        // Windows keeps what has this format beside it out of its clipboard history and sync.
        let name: Vec<u16> = "ExcludeClipboardContentFromMonitorProcessing\0"
            .encode_utf16()
            .collect();
        // SAFETY: the name is NUL-terminated and outlives the call.
        let unkept = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
        put(unkept, &[0]);
        let units: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        put(CF_UNICODETEXT, &units);
        held
    }

    /// Whether the clipboard still holds this text: another app's copy takes it over.
    pub(super) fn ours(&self) -> bool {
        // SAFETY: takes no pointer.
        unsafe { GetClipboardOwner() == self.0 }
    }
}

/// Puts `units` as `format` on the clipboard, which is open on this thread.
fn put(format: u32, units: &[u16]) {
    // SAFETY: a plain allocation of the units' size.
    let data = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(units)) };
    // SAFETY: `data` was allocated above; a null one gives null.
    let start = unsafe { GlobalLock(data) }.cast::<u16>();
    assert!(!start.is_null(), "the clipboard's memory");
    // SAFETY: `start` is writable for the units' size and overlaps nothing.
    unsafe { start.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
    // SAFETY: locked once above.
    unsafe { GlobalUnlock(data) };
    // SAFETY: the clipboard is open and takes ownership of `data`.
    let set = unsafe { SetClipboardData(format, data) };
    assert!(!set.is_null(), "format {format} is set");
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Ok(_open) = Open::new(self.0)
            && self.ours()
        {
            // SAFETY: the clipboard is open on this thread.
            let emptied = unsafe { EmptyClipboard() } != 0;
            println!("the test's text is off the clipboard: {emptied}");
        } else {
            println!("the clipboard isn't the test's, so it was left alone");
        }
        // SAFETY: the window was made on this thread and is destroyed once.
        unsafe { DestroyWindow(self.0) };
    }
}
