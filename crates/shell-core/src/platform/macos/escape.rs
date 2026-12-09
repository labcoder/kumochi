//! Plain Esc held system-wide on the Mac: a Carbon hot key, which needs no permission from the
//! user, unlike an event tap or a global key monitor. Exclusive, so an app that already holds plain
//! Esc refuses it. On the main thread, where Carbon delivers its presses.
//!
//! `NativeShell` installs its own hot-key handler on the same target; each handles only its own
//! signature and passes the other's on. The Carbon declarations and the handler adapt
//! `NativeShell`'s `global_shortcut.rs`; its Apache-2.0 attribution is in THIRD-PARTY-NOTICES.md.

use std::cell::Cell;
use std::ffi::c_void;
use std::fmt;
use std::ptr;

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
/// `eventHotKeyInvalidErr`: the hot key isn't registered.
const HOT_KEY_INVALID: OsStatus = -9879;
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
    static SINK: Cell<Option<fn()>> = const { Cell::new(None) };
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

/// Plain Esc wasn't given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MacEscapeRefused {
    /// Asked off the main thread, where Carbon doesn't deliver presses.
    #[error("plain Esc is held on the main thread only")]
    OffMain,
    /// Carbon refused the handler or the hot key: another app holds plain Esc (-9878), or worse.
    #[error("the system refused plain Esc: status {0}")]
    Status(OsStatus),
}

impl MacEscape {
    /// Holds plain Esc, with no modifier, for this app alone; each press of it calls `press`, on
    /// the main thread.
    ///
    /// # Errors
    /// `MacEscapeRefused::Status` when the handler can't be installed or the system refuses the hot
    /// key.
    pub fn register(_mtm: MainThreadMarker, press: fn()) -> Result<Self, MacEscapeRefused> {
        install_handler().map_err(MacEscapeRefused::Status)?;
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
            return Err(MacEscapeRefused::Status(status));
        }
        LIVE.set(Some(serial));
        SINK.set(Some(press));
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
        if !given_back(status) {
            tracing::warn!(status, "UnregisterEventHotKey failed");
        }
    }
}

/// Whether an unregister's `status` leaves plain Esc given back: done, or not registered any more.
fn given_back(status: OsStatus) -> bool {
    matches!(status, 0 | HOT_KEY_INVALID)
}

/// What a hot-key press is to Kumochi.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    /// Another signature's: it passes on.
    Foreign,
    /// Queued before a release, or for an earlier registration: it stops here.
    Stale,
    /// The plain Esc held now: it reaches the sink.
    Live,
}

/// What a press with `id` is while the plain Esc `held` is the live serial.
fn heard(held: Option<u32>, id: &EventHotKeyId) -> Heard {
    match (id.signature == SIGNATURE, held == Some(id.id)) {
        (false, _) => Heard::Foreign,
        (true, false) => Heard::Stale,
        (true, true) => Heard::Live,
    }
}

/// The application's event target, where its hot keys' presses arrive.
fn application_target() -> EventTargetRef {
    // SAFETY: takes no argument and returns the process's application target.
    unsafe { GetApplicationEventTarget() }
}

/// Installs the process's handler, once, or gives Carbon's status.
fn install_handler() -> Result<(), OsStatus> {
    if HANDLER.get() {
        return Ok(());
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
    HANDLER.set(status == 0);
    if status == 0 { Ok(()) } else { Err(status) }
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
        return EVENT_NOT_HANDLED;
    }
    match heard(LIVE.get(), &id) {
        Heard::Foreign => EVENT_NOT_HANDLED,
        Heard::Stale => 0,
        Heard::Live => {
            if let Some(press) = SINK.get() {
                press();
            }
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unregistered_hot_key_counts_as_given_back_and_any_other_failure_keeps_it() {
        assert_eq!(
            [0, -9879, -9878, -50, 1].map(given_back),
            [true, true, false, false, false]
        );
    }

    #[test]
    fn only_the_registration_held_now_is_pressed_and_another_signature_passes_on() {
        let ours = |id| EventHotKeyId {
            signature: SIGNATURE,
            id,
        };
        assert_eq!(heard(Some(3), &ours(3)), Heard::Live);
        assert_eq!(
            heard(Some(4), &ours(3)),
            Heard::Stale,
            "an earlier registration's press is stale"
        );
        assert_eq!(
            heard(None, &ours(3)),
            Heard::Stale,
            "a press queued before the release is stale"
        );
        let other = EventHotKeyId {
            signature: code(*b"NSHk"),
            id: 3,
        };
        assert_eq!(heard(Some(3), &other), Heard::Foreign, "NativeShell's own");
    }

    #[test]
    fn the_signature_and_its_codes_are_carbon_s() {
        assert_eq!(SIGNATURE, 0x4B4D_6573);
        assert_eq!(EVENT_CLASS_KEYBOARD, 0x6B65_7962);
        assert_eq!(TYPE_EVENT_HOT_KEY_ID, 0x686B_6964);
    }
}
