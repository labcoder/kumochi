// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! The test thread's own message loop, as the app's loop runs it, for tests here and in
//! `window::tests`: a key is posted, removed (the thread's hook runs on it), translated and
//! dispatched one step at a time.

use std::rc::Rc;

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{
        DestroyWindow, DispatchMessageW, MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostMessageW,
        TranslateMessage, WM_CHAR, WM_DEADCHAR, WM_KEYDOWN, WM_KEYFIRST, WM_KEYLAST, WM_SYSCHAR,
        WM_SYSDEADCHAR, WM_UNICHAR,
    },
};

use crate::{surface::Surface, window::WM_NSH_KEYDOWN};

/// Dispatches everything that arrives for `ms` milliseconds.
pub(crate) fn pump_for(ms: u64) {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    let mut msg = MSG::default();
    loop {
        // Read before the queue: a timer due while a busy machine sleeps still has to run.
        let last = std::time::Instant::now() >= until;
        // SAFETY: the test thread's own queue.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if last {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Posts `message` for `hwnd` as the system would.
pub(crate) fn post(hwnd: HWND, message: u32, wparam: usize, lparam: isize) {
    // SAFETY: posting to a window of this thread.
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), LPARAM(lparam)) }.unwrap();
}

/// A key message's `lParam`: repeat count 1, `scan`, and the previous-state bit for a repeat.
pub(crate) fn key_bits(scan: usize, repeat: bool) -> isize {
    (1 | (scan << 16) | (usize::from(repeat) << 30)) as isize
}

/// Posts a key down for `hwnd` with `vk` and `scan`.
pub(crate) fn post_key(hwnd: HWND, vk: u16, scan: usize) {
    post(hwnd, WM_KEYDOWN, usize::from(vk), key_bits(scan, false));
}

/// The next message of `hwnd`, as the caller's loop gets it (the thread hook runs on it).
pub(crate) fn next_message(hwnd: HWND) -> Option<MSG> {
    let mut msg = MSG::default();
    // SAFETY: a removal from this thread's queue.
    unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }
        .as_bool()
        .then_some(msg)
}

/// The next key message of `hwnd`, as the caller's loop gets it (the thread hook runs on it).
/// Whatever else the system queued for the window meanwhile stays where it is.
pub(crate) fn next_key(hwnd: HWND) -> Option<MSG> {
    let mut msg = MSG::default();
    // SAFETY: a removal from this thread's queue.
    unsafe { PeekMessageW(&mut msg, Some(hwnd), WM_KEYFIRST, WM_KEYLAST, PM_REMOVE) }
        .as_bool()
        .then_some(msg)
}

/// The next key message of `hwnd`, looked at and left in place (the thread hook sees a peek).
pub(crate) fn peek_key(hwnd: HWND) -> Option<MSG> {
    let mut msg = MSG::default();
    // SAFETY: a look at this thread's queue.
    unsafe { PeekMessageW(&mut msg, Some(hwnd), WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE) }
        .as_bool()
        .then_some(msg)
}

/// Whether a `WM_CHAR` waits in `hwnd`'s queue.
pub(crate) fn char_queued(hwnd: HWND) -> bool {
    queued(hwnd, WM_CHAR)
}

/// Whether any character message waits in `hwnd`'s queue.
pub(crate) fn any_char_queued(hwnd: HWND) -> bool {
    [WM_CHAR, WM_DEADCHAR, WM_SYSCHAR, WM_SYSDEADCHAR, WM_UNICHAR]
        .into_iter()
        .any(|message| queued(hwnd, message))
}

fn queued(hwnd: HWND, message: u32) -> bool {
    let mut msg = MSG::default();
    // SAFETY: a look at this thread's queue (no removal).
    unsafe { PeekMessageW(&mut msg, Some(hwnd), message, message, PM_NOREMOVE).as_bool() }
}

/// `TranslateMessage` and `DispatchMessage` for `msg`, as the message loop does them; whether
/// it made a character message.
pub(crate) fn translate_and_dispatch(msg: &MSG) -> bool {
    // SAFETY: a message this test made for a window of this thread.
    let translated = unsafe { TranslateMessage(msg).as_bool() };
    // SAFETY: as above.
    unsafe { DispatchMessageW(msg) };
    translated
}

/// Dispatch what is already queued for `hwnd`, so a test's posted messages are what it looks at.
pub(crate) fn drain_messages(hwnd: HWND) {
    while let Some(msg) = next_message(hwnd) {
        let _ = translate_and_dispatch(&msg);
    }
}

/// Drain one `WM_CHAR`.
pub(crate) fn drain_char(hwnd: HWND) {
    let mut msg = MSG::default();
    // SAFETY: a removal from this thread's queue.
    unsafe {
        let _ = PeekMessageW(&mut msg, Some(hwnd), WM_CHAR, WM_CHAR, PM_REMOVE);
    }
}

fn apply(surface: &Rc<Surface>, items: &[nsh_core::MountItem]) {
    for item in items {
        surface.mounter.borrow_mut().apply(surface, item);
    }
}

/// A capture takes its key out of translation: the thread hook gives the window procedure a
/// private key down, `TranslateMessage` makes no `WM_CHAR`, and an uncaptured key still types.
#[test]
fn a_captured_key_is_never_translated() {
    use nsh_core::{KeyCapture, MountItem, ROOT_ID, ViewKind};

    let surface = Surface::new(Default::default());
    surface.root.state_mut().frame = crate::geom::rect(0.0, 0.0, 200.0, 150.0);
    let hwnd =
        crate::window::create(&surface, "NSH key capture test", (200, 150), None, false).unwrap();
    apply(
        &surface,
        &[
            MountItem::Create {
                id: 2,
                kind: ViewKind::View,
            },
            MountItem::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            MountItem::Frame {
                id: 2,
                frame: crate::geom::rect(0.0, 0.0, 100.0, 40.0),
            },
        ],
    );
    let view = surface.view(2).expect("the view");
    let set_capture = |capture: KeyCapture| {
        let mut props: nsh_core::ViewProps = (*view.state().props).clone();
        props.focusable = Some(true);
        props.key_capture = capture;
        apply(
            &surface,
            &[MountItem::ViewProps {
                id: 2,
                props: Box::new(props),
            }],
        );
    };
    set_capture(KeyCapture::All);
    assert!(crate::keyboard::focus_control(&surface, &view));
    drain_messages(hwnd);
    // The hook changed the key down before the caller translated it.
    post_key(hwnd, 0x41, 0x1E);
    let down = next_message(hwnd).expect("the key down");
    assert_eq!(down.message, WM_NSH_KEYDOWN, "the capture took its text");
    assert!(
        !translate_and_dispatch(&down),
        "a private key down is not translated"
    );
    assert!(!char_queued(hwnd), "a captured key types nothing");
    // A key no capture takes translates and types as usual.
    set_capture(KeyCapture::None);
    post_key(hwnd, 0x42, 0x30);
    let down = next_message(hwnd).expect("the key down");
    assert_eq!(down.message, WM_KEYDOWN);
    assert!(
        translate_and_dispatch(&down),
        "the key translates to a character"
    );
    assert!(char_queued(hwnd), "an uncaptured key still types");
    drain_char(hwnd);
    // A captured key that types nothing is taken out too, and leaves nothing behind for the next
    // key.
    set_capture(KeyCapture::All);
    post_key(hwnd, 0x25, 0x4B);
    let down = next_message(hwnd).expect("the key down");
    assert_eq!(down.message, WM_NSH_KEYDOWN);
    let _ = translate_and_dispatch(&down);
    assert!(!char_queued(hwnd));
    set_capture(KeyCapture::None);
    post_key(hwnd, 0x43, 0x2E);
    let down = next_message(hwnd).expect("the key down");
    assert!(
        translate_and_dispatch(&down),
        "the key translates to a character"
    );
    assert!(char_queued(hwnd), "the next key's character is untouched");
    drain_char(hwnd);
    // SAFETY: the test's own window.
    unsafe { DestroyWindow(hwnd).unwrap() };
}
