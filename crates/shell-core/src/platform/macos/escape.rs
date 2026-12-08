//! Plain Esc held system-wide on the Mac: a Carbon hot key, which needs no permission from the
//! user, unlike an event tap or a global key monitor. Exclusive, so an app that already holds plain
//! Esc refuses it. On the main thread, where Carbon delivers its presses.
//!
//! `NativeShell` installs its own hot-key handler on the same target; each handles only its own
//! signature and passes the other's on.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::fmt;
use std::ptr;
use std::rc::Rc;

use objc2::MainThreadMarker;

type OsStatus = i32;
type EventRef = *mut c_void;
type EventTargetRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventHandlerCallRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type EventHandler = unsafe extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OsStatus;

/// A four-character code, as Carbon's constants are.
const fn code(name: [u8; 4]) -> u32 {
    u32::from_be_bytes(name)
}

const EVENT_CLASS_KEYBOARD: u32 = code(*b"keyb");
const EVENT_HOT_KEY_PRESSED: u32 = 5;
const EVENT_PARAM_DIRECT_OBJECT: u32 = code(*b"----");
const TYPE_EVENT_HOT_KEY_ID: u32 = code(*b"hkid");
const EVENT_HOT_KEY_EXCLUSIVE: u32 = 1;
const EVENT_NOT_HANDLED: OsStatus = -9874;
/// `kVK_Escape`.
const ESCAPE: u32 = 53;
/// The signature of Kumochi's hot keys' ids.
const SIGNATURE: u32 = code(*b"KMes");

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Default)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandler,
        count: usize,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out: *mut EventHandlerRef,
    ) -> OsStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: EventTargetRef,
        options: u32,
        out: *mut EventHotKeyRef,
    ) -> OsStatus;
    fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OsStatus;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OsStatus;
}

thread_local! {
    /// The handler was installed on the application's target.
    static HANDLER: Cell<bool> = const { Cell::new(false) };
    /// The last registration's serial.
    static SERIAL: Cell<u32> = const { Cell::new(0) };
    /// The serial of the plain Esc held now.
    static LIVE: Cell<Option<u32>> = const { Cell::new(None) };
    /// Where a press goes.
    static SINK: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Plain Esc, registered system-wide until dropped.
pub struct MacEscape {
    hot_key: EventHotKeyRef,
    serial: u32,
}

impl fmt::Debug for MacEscape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MacEscape(..)")
    }
}

/// The system didn't give plain Esc: another app holds it, or Carbon refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the system refused plain Esc")]
pub struct MacEscapeRefused;

impl MacEscape {
    /// Holds plain Esc, with no modifier, for this app alone.
    ///
    /// # Errors
    /// `MacEscapeRefused` when the handler can't be installed or the system refuses the hot key;
    /// its status is logged as a number.
    pub fn register(_mtm: MainThreadMarker) -> Result<Self, MacEscapeRefused> {
        if !install_handler() {
            return Err(MacEscapeRefused);
        }
        let serial = SERIAL.get().wrapping_add(1);
        SERIAL.set(serial);
        let id = EventHotKeyId {
            signature: SIGNATURE,
            id: serial,
        };
        let mut hot_key = ptr::null_mut();
        let target = application_target();
        // SAFETY: the application's own target, on the main thread; `hot_key` receives the ref.
        let status = unsafe {
            RegisterEventHotKey(
                ESCAPE,
                0,
                id,
                target,
                EVENT_HOT_KEY_EXCLUSIVE,
                &raw mut hot_key,
            )
        };
        if status != 0 {
            tracing::warn!(status, "the system refused plain Esc");
            return Err(MacEscapeRefused);
        }
        LIVE.set(Some(serial));
        Ok(Self { hot_key, serial })
    }
}

impl Drop for MacEscape {
    fn drop(&mut self) {
        if LIVE.get() == Some(self.serial) {
            LIVE.set(None);
        }
        // SAFETY: a hot key `RegisterEventHotKey` gave, unregistered once, on the main thread.
        let status = unsafe { UnregisterEventHotKey(self.hot_key) };
        if status != 0 {
            tracing::warn!(status, "UnregisterEventHotKey failed");
        }
    }
}

/// Sends every press of the plain Esc held to `press`, on the main thread, replacing the last.
pub fn on_press(_mtm: MainThreadMarker, press: impl Fn() + 'static) {
    SINK.with(|sink| *sink.borrow_mut() = Some(Rc::new(press)));
}

/// Whether a press of the registration `pressed` is the one held now: a press queued before a
/// release, or for an earlier registration, is stale.
fn live(held: Option<u32>, pressed: u32) -> bool {
    held == Some(pressed)
}

/// The application's event target, where its hot keys' presses arrive.
fn application_target() -> EventTargetRef {
    // SAFETY: takes no argument and returns the process's application target.
    unsafe { GetApplicationEventTarget() }
}

/// Installs the process's handler, once; whether it is.
fn install_handler() -> bool {
    if HANDLER.get() {
        return true;
    }
    let types = EventTypeSpec {
        event_class: EVENT_CLASS_KEYBOARD,
        event_kind: EVENT_HOT_KEY_PRESSED,
    };
    let target = application_target();
    // SAFETY: a function for the process's life, one type, no user data, no handler ref kept.
    let status = unsafe {
        InstallEventHandler(
            target,
            pressed,
            1,
            &raw const types,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if status != 0 {
        tracing::warn!(status, "InstallEventHandler failed");
    }
    HANDLER.set(status == 0);
    status == 0
}

/// A hot key was pressed, on the main thread: Kumochi's live plain Esc goes to the sink, a stale
/// one stops here, and another signature passes on.
unsafe extern "C" fn pressed(
    _call: EventHandlerCallRef,
    event: EventRef,
    _user_data: *mut c_void,
) -> OsStatus {
    let mut id = EventHotKeyId::default();
    // SAFETY: `id` has the parameter's type and size; the event is Carbon's, for this call.
    let status = unsafe {
        GetEventParameter(
            event,
            EVENT_PARAM_DIRECT_OBJECT,
            TYPE_EVENT_HOT_KEY_ID,
            ptr::null_mut(),
            size_of::<EventHotKeyId>(),
            ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status != 0 {
        return status;
    }
    if id.signature != SIGNATURE {
        return EVENT_NOT_HANDLED;
    }
    if live(LIVE.get(), id.id) {
        let sink = SINK.with(|sink| sink.borrow().clone());
        if let Some(press) = sink {
            press();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_registration_held_now_is_pressed() {
        assert!(live(Some(3), 3));
        assert!(
            !live(Some(4), 3),
            "an earlier registration's press is stale"
        );
        assert!(!live(None, 3), "a press queued before the release is stale");
    }

    #[test]
    fn the_signature_and_its_codes_are_carbon_s() {
        assert_eq!(SIGNATURE, 0x4B4D_6573);
        assert_eq!(EVENT_CLASS_KEYBOARD, 0x6B65_7962);
        assert_eq!(TYPE_EVENT_HOT_KEY_ID, 0x686B_6964);
    }
}
