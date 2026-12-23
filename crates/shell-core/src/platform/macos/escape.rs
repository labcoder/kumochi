//! Esc held system-wide on the Mac: a Carbon hot key, which needs no permission from the user,
//! unlike an event tap or a global key monitor. Two kinds: plain Esc, and the talk Esc, Esc with
//! the talk chord's modifiers, which a recognized hold takes. Exclusive, so an app that already
//! holds one refuses it. On the main thread, where Carbon delivers its presses.
//!
//! `NativeShell` installs its own hot-key handler on the same target; each handles only its own
//! signature and passes the other's on. The Carbon declarations and the handler adapt
//! `NativeShell`'s `global_shortcut.rs`; its Apache-2.0 attribution is in THIRD-PARTY-NOTICES.md.

use std::cell::Cell;
use std::ffi::c_void;
use std::fmt;
use std::ptr;

use kumochi_protocol::message::ShortcutChord;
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
/// The talk chord's Carbon modifiers.
const TALK_MODIFIERS: u32 = crate::platform::mac_keys::TALK.carbon();
/// The two kinds' places in `LIVE` and `SINK`.
const PLAIN: usize = 0;
const TALK: usize = 1;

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

/// Where a kind's press goes, once one is held.
type Sink = Option<fn()>;

thread_local! {
    /// The handler was installed on the application's target.
    static HANDLER: Cell<bool> = const { Cell::new(false) };
    /// The last registration's serial.
    static SERIAL: Cell<u32> = const { Cell::new(0) };
    /// The serial of each kind's Esc held now.
    static LIVE: Cell<[Option<u32>; 2]> = const { Cell::new([None; 2]) };
    /// Where each kind's press goes.
    static SINK: Cell<[Sink; 2]> = const { Cell::new([None; 2]) };
    /// No talk Esc's give-back has failed, so the chord's keys are still seen as they are.
    static TALK_TRUSTED: Cell<bool> = const { Cell::new(true) };
    /// No plain Esc's give-back has failed, so a pull may take it.
    static PLAIN_TRUSTED: Cell<bool> = const { Cell::new(true) };
}

/// Plain Esc or the talk Esc, registered system-wide until dropped.
pub struct MacEscape {
    hot_key: EventHotKeyRef,
    serial: u32,
    kind: usize,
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
    pub fn register(mtm: MainThreadMarker, press: fn()) -> Result<Self, MacEscapeRefused> {
        Self::hold(mtm, PLAIN, 0, press)
    }

    /// Holds Esc with the talk chord's modifiers, for this app alone; each press of it calls
    /// `press`, on the main thread.
    ///
    /// # Errors
    /// `MacEscapeRefused::Status` when the handler can't be installed or the system refuses the hot
    /// key.
    pub fn register_talk(mtm: MainThreadMarker, press: fn()) -> Result<Self, MacEscapeRefused> {
        Self::hold(mtm, TALK, TALK_MODIFIERS, press)
    }

    /// The same for the saved custom `chord`: Esc with its modifiers, on either side.
    ///
    /// # Errors
    /// `MacEscapeRefused::Status` as for the talk chord's, and for the combination macOS keeps for
    /// itself: Option + Command + Esc, Force Quit.
    pub fn register_with_chord(
        mtm: MainThreadMarker,
        chord: ShortcutChord,
        press: fn(),
    ) -> Result<Self, MacEscapeRefused> {
        Self::hold(mtm, TALK, crate::platform::mac_keys::carbon(chord), press)
    }

    fn hold(
        _mtm: MainThreadMarker,
        kind: usize,
        modifiers: u32,
        press: fn(),
    ) -> Result<Self, MacEscapeRefused> {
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
                modifiers,
                id,
                target,
                EVENT_HOT_KEY_EXCLUSIVE,
                &raw mut hot_key,
            )
        };
        if status != 0 {
            return Err(MacEscapeRefused::Status(status));
        }
        let (mut live, mut sink) = (LIVE.get(), SINK.get());
        live[kind] = Some(serial);
        sink[kind] = Some(press);
        LIVE.set(live);
        SINK.set(sink);
        Ok(Self {
            hot_key,
            serial,
            kind,
        })
    }
}

/// Whether no talk Esc's give-back has failed on this thread: after one did, a chord key's state
/// may be hidden behind a hot key the system still holds.
pub fn talk_trusted() -> bool {
    TALK_TRUSTED.get()
}

/// Whether no plain Esc's give-back has failed on this thread. After one the system may still hold
/// it, so nothing that must have Esc may start.
pub fn plain_trusted() -> bool {
    PLAIN_TRUSTED.get()
}

impl Drop for MacEscape {
    fn drop(&mut self) {
        let mut live = LIVE.get();
        if live[self.kind] == Some(self.serial) {
            live[self.kind] = None;
            LIVE.set(live);
        }
        // SAFETY: a hot key `RegisterEventHotKey` gave, unregistered once, on the main thread.
        let status = unsafe { UnregisterEventHotKey(self.hot_key) };
        give_back(status, self.kind);
    }
}

/// Distrusts `kind` for good if `status`, its give-back's, may leave the system holding it.
fn give_back(status: OsStatus, kind: usize) {
    if given_back(status) {
        return;
    }
    tracing::warn!(status, "UnregisterEventHotKey failed");
    if kind == PLAIN {
        PLAIN_TRUSTED.set(false);
    } else {
        TALK_TRUSTED.set(false);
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
    /// The kind's Esc held now: it reaches that kind's sink.
    Live(usize),
}

/// What a press with `id` is while `held` are each kind's live serial.
fn heard(held: [Option<u32>; 2], id: &EventHotKeyId) -> Heard {
    if id.signature != SIGNATURE {
        return Heard::Foreign;
    }
    held.iter()
        .position(|&serial| serial == Some(id.id))
        .map_or(Heard::Stale, Heard::Live)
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
        Heard::Live(kind) => {
            if let Some(press) = SINK.get()[kind] {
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

    /// Mutations: distrust on a success; trust again on a later one; distrust the other kind too.
    #[test]
    fn a_failed_give_back_is_remembered_for_its_own_escape_only() {
        for (kind, trusted) in [(PLAIN, [false, true]), (TALK, [true, false])] {
            let read = || [plain_trusted(), talk_trusted()];
            give_back(0, kind);
            give_back(HOT_KEY_INVALID, kind);
            assert_eq!(read(), [true, true]);
            give_back(-9878, kind);
            give_back(0, kind);
            assert_eq!(read(), trusted);
            PLAIN_TRUSTED.set(true);
            TALK_TRUSTED.set(true);
        }
    }

    #[test]
    fn only_the_registration_held_now_is_pressed_and_another_signature_passes_on() {
        let ours = |id| EventHotKeyId {
            signature: SIGNATURE,
            id,
        };
        assert_eq!(heard([Some(3), None], &ours(3)), Heard::Live(PLAIN));
        assert_eq!(
            heard([Some(4), None], &ours(3)),
            Heard::Stale,
            "an earlier registration's press is stale"
        );
        assert_eq!(
            heard([None, None], &ours(3)),
            Heard::Stale,
            "a press queued before the release is stale"
        );
        let other = EventHotKeyId {
            signature: code(*b"NSHk"),
            id: 3,
        };
        assert_eq!(
            heard([Some(3), None], &other),
            Heard::Foreign,
            "NativeShell's own"
        );
    }

    /// Each kind's press reaches its own sink by its serial, and a talk Esc given back is stale.
    /// Mutation: every live press is plain Esc's.
    #[test]
    fn the_talk_escape_s_press_is_its_own_kind_s_by_serial() {
        let ours = |id| EventHotKeyId {
            signature: SIGNATURE,
            id,
        };
        assert_eq!(heard([Some(3), Some(4)], &ours(4)), Heard::Live(TALK));
        assert_eq!(heard([Some(3), Some(4)], &ours(3)), Heard::Live(PLAIN));
        assert_eq!(heard([Some(3), None], &ours(4)), Heard::Stale);
        assert_eq!(TALK_MODIFIERS, 0x1100, "controlKey | cmdKey");
    }

    #[test]
    fn the_signature_and_its_codes_are_carbon_s() {
        assert_eq!(SIGNATURE, 0x4B4D_6573);
        assert_eq!(EVENT_CLASS_KEYBOARD, 0x6B65_7962);
        assert_eq!(TYPE_EVENT_HOT_KEY_ID, 0x686B_6964);
    }
}
