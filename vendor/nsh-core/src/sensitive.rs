// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! Sensitive inputs (`Input::sensitive`: a password, an API key): their text never leaves the
//! native editor through events, values, commands, the core or its layout. The app reads it once,
//! fills it, shows or hides it and clears it only through the operations here. Each runs in order
//! on the main thread after the batch of the turn that asked, and is refused there when the input
//! moved on since the app last heard from it ([`Ticket`]).
//!
//! # Typing
//!
//! Every backend that lets a sensitive input be typed into meets one contract; nothing above the
//! backends sees any of it.
//!
//! - **C1** Typed text is produced and committed inside the backend during the key event that
//!   typed it. It is never an app event, a queued message or a value. Any input the field does
//!   not type is consumed, never handed to the system to translate.
//! - **C2** Its owner is the focus interval in which the key went down. An edit for an ended
//!   interval is dropped, never redirected.
//! - **C3** A typing edit goes in whole or not at all.
//! - **C4** [`key_action`] says what a key can be, on every backend.
//! - **C5** The field never puts an unfinished dead key anywhere outside the backend. On Windows a
//!   dead key pressed in the field types nothing. One pending from elsewhere is not composed into
//!   the field, except where it appears and disappears between two adjacent system calls: then
//!   one typing edit (up to two units per character, possibly more than one character) can
//!   differ from what the keys type elsewhere. No field text leaves through that case. On the Mac
//!   this is unmeasured.
//! - **C6** Capability is checked where the field is bound, on that thread: a backend that cannot
//!   keep a typed key away from the system's own translation refuses the binding.

use std::{
    cell::RefCell,
    fmt,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU64, Ordering, compiler_fence},
};

use crate::{
    EventKind, EventPayload, NodeId, PayloadValue, main_thread::OnMainThread, time::Instant,
};

/// Text from or for a sensitive input. Prints `SensitiveText(***)` and wipes its whole buffer on
/// drop ([`wipe`]).
pub struct SensitiveText(String);

impl SensitiveText {
    /// Takes `text` as it is, without copying it. Build `text` once, at the capacity it needs:
    /// a buffer it left behind when it grew is freed unwiped, as with `zeroize`.
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// The text itself. Keep the borrow short and never log it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for SensitiveText {
    fn drop(&mut self) {
        wipe_text(&mut self.0);
    }
}

/// Empties `text` and wipes its whole buffer; returns the wiped buffer, freed with it.
fn wipe_text(text: &mut String) -> Vec<u8> {
    let mut bytes = std::mem::take(text).into_bytes();
    wipe(&mut bytes);
    bytes
}

/// Empties `buffer` and overwrites its whole capacity with zeros, in writes the compiler keeps.
// shortcut: hand-rolled wipe because vendored manifests can't add dependencies under the vendored
// CI step; switch to zeroize if that's ever supported.
pub fn wipe(buffer: &mut Vec<u8>) {
    wipe_with(buffer, 0);
}

/// [`wipe`] for UTF-16 units (a native editor's text).
pub fn wipe_units(buffer: &mut Vec<u16>) {
    wipe_with(buffer, 0);
}

fn wipe_with<T: Copy>(buffer: &mut Vec<T>, zero: T) {
    // Elements are `Copy`: clearing drops nothing and leaves every slot spare.
    buffer.clear();
    for slot in buffer.spare_capacity_mut() {
        // SAFETY: `slot` is an exclusively borrowed, aligned element of the buffer's allocation.
        unsafe { std::ptr::write_volatile(slot.as_mut_ptr(), zero) };
    }
    // The writes stay ahead of the buffer's release.
    compiler_fence(Ordering::SeqCst);
}

impl fmt::Debug for SensitiveText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SensitiveText(***)")
    }
}

/// The sensitive input an operation is for, as the app last heard of it. The input's epoch moves on
/// every edit, selection change, show or hide, fill, take, clear, focus loss and detach, and an
/// operation runs only while it is still this one. Every epoch comes from [`next_epoch`], so no two
/// inputs share one in any window or incarnation: the epoch names the surface and the incarnation
/// as well, and `node` only finds the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    /// The input's node, where the backend finds its editor.
    pub node: NodeId,
    /// The input's epoch the app last heard of ([`SensitiveState::epoch`]).
    pub epoch: u64,
}

/// What a sensitive input tells the app (`Input::on_sensitive_change`): never its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SensitiveState {
    /// It holds text.
    pub filled: bool,
    /// Its text shows (the app revealed it); hidden otherwise.
    pub shown: bool,
    /// Its epoch now: the next operation's [`Ticket::epoch`].
    pub epoch: u64,
    /// The editor incarnation, stable across edits, focus changes, takes and clears.
    pub visit: u64,
}

impl SensitiveState {
    /// Only the two flags and exactly representable epoch and visit are admitted.
    pub fn from_payload(payload: &EventPayload) -> Option<Self> {
        let EventPayload::Map(entries) = payload else {
            return None;
        };
        let (mut filled, mut shown, mut epoch) = (None, None, None);
        let mut visit = None;
        let exact = |n: &f64| n.fract() == 0.0 && (0.0..=MAX_EXACT).contains(n);
        for (name, value) in entries {
            match (*name, value) {
                ("filled", PayloadValue::Bool(b)) if filled.is_none() => filled = Some(*b),
                ("shown", PayloadValue::Bool(b)) if shown.is_none() => shown = Some(*b),
                ("epoch", PayloadValue::Number(n)) if epoch.is_none() && exact(n) => {
                    epoch = Some(*n as u64);
                }
                ("visit", PayloadValue::Number(n)) if visit.is_none() && exact(n) => {
                    visit = Some(*n as u64);
                }
                _ => return None,
            }
        }
        Some(Self {
            filled: filled?,
            shown: shown?,
            epoch: epoch?,
            visit: visit?,
        })
    }

    /// The payload a backend sends it in.
    pub fn to_payload(self) -> EventPayload {
        EventPayload::Map(vec![
            ("filled", PayloadValue::Bool(self.filled)),
            ("shown", PayloadValue::Bool(self.shown)),
            // shortcut: exact only below 2^53; a process never makes that many epochs.
            ("epoch", PayloadValue::Number(self.epoch as f64)),
            ("visit", PayloadValue::Number(self.visit as f64)),
        ])
    }
}

/// The largest whole number an f64 payload holds exactly.
const MAX_EXACT: f64 = 9_007_199_254_740_992.0;

/// Keys a sensitive input's key events may still name: none of them types a character.
const NAMED_KEYS: &[&str] = &[
    "Enter",
    "Tab",
    "Escape",
    "Backspace",
    "Delete",
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "ArrowDown",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Shift",
    "Control",
    "Alt",
    "Meta",
    "CapsLock",
];

/// What an event on a sensitive input may carry: never its text, and nothing a backend added. Its
/// edits, compositions, pastes and drops go no further, a submit carries no text, key events keep
/// only named keys and the letter or digit of a Ctrl or Cmd shortcut's press, metadata events carry exactly
/// their fields, and any other event passes only when it holds no string.
pub(crate) fn seal(kind: EventKind, payload: &EventPayload) -> Option<EventPayload> {
    match (kind, payload) {
        (
            EventKind::ChangeText
            | EventKind::CompositionChange
            | EventKind::Paste
            | EventKind::TextDrop,
            _,
        ) => None,
        (EventKind::SensitiveChange, _) => {
            SensitiveState::from_payload(payload).map(SensitiveState::to_payload)
        }
        (EventKind::PasteRequest, _) => Some(EventPayload::None),
        (EventKind::SubmitEditing, EventPayload::Text { count, stamp, .. }) => {
            Some(EventPayload::Text {
                text: String::new(),
                count: *count,
                stamp: *stamp,
                splice: None,
            })
        }
        (EventKind::KeyPress, EventPayload::Map(entries)) => match entries.as_slice() {
            [("key", PayloadValue::Str(key)), ..] => NAMED_KEYS
                .iter()
                .find(|named| **named == *key)
                .map(|named| EventPayload::Map(vec![("key", PayloadValue::Str((*named).into()))])),
            _ => None,
        },
        (EventKind::KeyDown | EventKind::KeyUp, EventPayload::Key(key)) => {
            let mut key = key.clone();
            let named = NAMED_KEYS.contains(&&*key.key);
            // Modifiers are those held after this transition: only a fresh press proves Ctrl or
            // Cmd came first, never a release or a repeat of a key typed before it.
            let shortcut = kind == EventKind::KeyDown
                && !key.repeat
                && (key.modifiers.ctrl || key.modifiers.cmd)
                && !key.modifiers.alt
                && !key.modifiers.alt_graph
                && matches!(key.key.as_bytes(), [b] if b.is_ascii_alphanumeric());
            if !named && !shortcut {
                key.key = crate::element::SharedString::new_static("Unidentified");
            }
            key.code = crate::element::SharedString::default();
            Some(EventPayload::Key(key))
        }
        (
            EventKind::SubmitEditing | EventKind::KeyPress | EventKind::KeyDown | EventKind::KeyUp,
            _,
        ) => None,
        (_, payload) => holds_no_string(payload).then(|| payload.clone()),
    }
}

fn holds_no_string(payload: &EventPayload) -> bool {
    let plain = |value: &PayloadValue| {
        matches!(
            value,
            PayloadValue::Number(_)
                | PayloadValue::Bool(_)
                | PayloadValue::Null
                | PayloadValue::Point(_)
                | PayloadValue::Size(_)
                | PayloadValue::Bounds(_)
        )
    };
    match payload {
        EventPayload::None
        | EventPayload::Layout(_)
        | EventPayload::Pan { .. }
        | EventPayload::PanCancelled { .. }
        | EventPayload::Scroll(_)
        | EventPayload::Touch(_)
        | EventPayload::Mouse(_)
        | EventPayload::ContextMenu(_)
        | EventPayload::Wheel(_)
        | EventPayload::Pinch(_)
        | EventPayload::Press(_) => true,
        EventPayload::Value(value) => plain(value),
        EventPayload::Map(entries) => entries.iter().all(|(_, value)| plain(value)),
        _ => false,
    }
}

/// A key as a sensitive input's backend names it for [`key_action`]: only what the table needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKey {
    /// Shift, Control, Alt, the Windows or Command key (left and right), and the lock keys.
    Modifier,
    /// A key that never types on any layout: Enter, Tab, Escape, Backspace, Delete, the arrows,
    /// Home, End, Page Up and Down (the keypad's with Num Lock off too), the function keys, the
    /// Menu key, Insert, Pause, Print Screen, and the browser and media keys.
    Named(Named),
    /// Any other key, by the letter its shortcut names when it has one (`V` for paste).
    Other(Option<char>),
}

/// The named keys [`key_action`] treats apart from the rest of [`FieldKey::Named`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    /// Insert: Shift+Insert pastes on Windows and Linux.
    Insert,
    /// F10: Shift+F10 opens the context menu, as the Menu key does.
    F10,
    /// Any other named key.
    Other,
}

/// What a key pressed in a sensitive input is ([`key_action`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// A modifier or lock key: the system's own, it types nothing.
    Modifier,
    /// The platform's paste chord: a paste request, never typed text.
    Paste,
    /// The platform's select-all chord.
    SelectAll,
    /// A command key or chord that never types.
    Named,
    /// It types the text the layout gives it.
    Type,
    /// It types only if no binding of the app and no command of the field takes it: printable
    /// text with the platform's command modifier held (Ctrl on Windows and Linux, Command on
    /// Apple systems), offered to them first by its key, never by its text.
    BindingOrType,
    /// Any other key: a command, which types nothing.
    Command,
}

/// What `key`, pressed with `modifiers` in a sensitive input on `os`, is. `has_text` says whether
/// the layout gives it printable text with those modifiers. In order: modifier and lock keys; the
/// paste and select-all chords; the named keys, and on Windows any Alt chord without Ctrl or any
/// Windows-key chord; then text, which a held command modifier offers to the bindings first, except
/// on Windows' AltGr level (Ctrl and Alt both held), whose text always types; else a command.
pub fn key_action(
    key: FieldKey,
    has_text: bool,
    modifiers: crate::keymap::Modifiers,
    os: crate::platform::Os,
) -> KeyAction {
    use crate::platform::Os;
    let m = modifiers;
    let apple = matches!(os, Os::MacOs | Os::Ios);
    let command = if apple { m.cmd } else { m.ctrl };
    match key {
        FieldKey::Modifier => return KeyAction::Modifier,
        FieldKey::Other(Some('v')) if command && !m.alt => return KeyAction::Paste,
        FieldKey::Named(Named::Insert) if !apple && m.shift && !m.ctrl && !m.alt => {
            return KeyAction::Paste;
        }
        FieldKey::Other(Some('a')) if command && !m.alt && !m.shift => return KeyAction::SelectAll,
        FieldKey::Named(_) => return KeyAction::Named,
        FieldKey::Other(_) => {}
    }
    if os == Os::Windows && ((m.alt && !m.ctrl) || m.cmd) {
        return KeyAction::Named;
    }
    if !has_text {
        return KeyAction::Command;
    }
    let alt_graph = os == Os::Windows && m.ctrl && m.alt;
    if command && !alt_graph {
        KeyAction::BindingOrType
    } else {
        KeyAction::Type
    }
}

/// Why a sensitive operation did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No backend here edits sensitive inputs ([`supported`]).
    Unsupported,
    /// The input moved on since the ticket's epoch, or is no longer there.
    Stale,
    /// The fill doesn't fit the input's `maxLength`; nothing changed.
    TooLong,
}

/// The draft was consumed and masked in both cases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Took {
    /// Exactly `len` UTF-8 bytes written, with the remaining bytes untouched.
    Draft {
        /// The raw byte count, without trimming.
        len: usize,
    },
    /// The raw draft did not fit; the entire destination was zeroed.
    TooLong,
}

/// A backend's sensitive editors, installed on its main thread ([`install`]).
pub trait Editors {
    /// Reads the committed text once, then clears and hides the input.
    fn take(&self, ticket: Ticket) -> Result<(SensitiveText, SensitiveState), Refused>;
    /// Hides the input, then puts `text` in place of the selection the ticket's epoch saw.
    fn fill(&self, ticket: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused>;
    /// Shows or hides the input's text.
    fn show(&self, ticket: Ticket, shown: bool) -> Result<SensitiveState, Refused>;
    /// Empties and hides the input.
    fn clear(&self, ticket: Ticket) -> Result<SensitiveState, Refused>;

    /// Like `take`, checking the host and `live` again after native calls, just before mutation.
    fn take_if(
        &self,
        _ticket: Ticket,
        _live: &dyn Fn() -> bool,
    ) -> Result<(SensitiveText, SensitiveState), Refused> {
        Err(Refused::Unsupported)
    }
    /// Like `take_if`, writing directly to the caller's buffer. Zero it on any error after writing.
    fn take_into_if(
        &self,
        _ticket: Ticket,
        _into: &mut [u8],
        _live: &dyn Fn() -> bool,
    ) -> Result<(Took, SensitiveState), Refused> {
        Err(Refused::Unsupported)
    }
    /// Like `fill`, checking the host and `live` (including the deadline) just before mutation.
    fn fill_if(
        &self,
        _ticket: Ticket,
        _text: &SensitiveText,
        _live: &dyn Fn() -> bool,
    ) -> Result<SensitiveState, Refused> {
        Err(Refused::Unsupported)
    }
    /// Like `show`, checking group focus, the host and `live` just before revealing.
    fn show_if(
        &self,
        _ticket: Ticket,
        _shown: bool,
        _live: &dyn Fn() -> bool,
    ) -> Result<SensitiveState, Refused> {
        Err(Refused::Unsupported)
    }
}

thread_local! {
    static EDITORS: RefCell<Option<Rc<dyn Editors>>> = const { RefCell::new(None) };
}

static SUPPORTED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(1);

/// Installs this main thread's editors; from then on [`supported`] holds.
pub fn install(editors: Rc<dyn Editors>) {
    EDITORS.with_borrow_mut(|installed| *installed = Some(editors));
    SUPPORTED.store(true, Ordering::Release);
}

/// Whether a backend edits sensitive inputs. Without one, an app offers no sensitive input.
pub fn supported() -> bool {
    SUPPORTED.load(Ordering::Acquire)
}

/// A new epoch, unique in the process, so a ticket never matches another input or incarnation.
pub fn next_epoch() -> u64 {
    EPOCH.fetch_add(1, Ordering::Relaxed)
}

/// Reads the input's text once; see [`Editors::take`].
pub fn take(ticket: Ticket) -> OnMainThread<Result<(SensitiveText, SensitiveState), Refused>> {
    on_main(move |editors| editors.take(ticket))
}

/// Fills the input; see [`Editors::fill`]. A fill that runs at or past `deadline` (on the
/// thread's clock, [`crate::time::now`]) is refused as
/// [`Refused::Stale`] before the input changes. `text` is wiped once the fill ran or was dropped.
pub fn fill(
    ticket: Ticket,
    text: SensitiveText,
    deadline: Instant,
) -> OnMainThread<Result<SensitiveState, Refused>> {
    crate::element::run_on_main_thread(move || {
        if crate::time::now() >= deadline {
            return Err(Refused::Stale);
        }
        with_editors(|editors| editors.fill(ticket, &text))
    })
}

/// Shows or hides the input's text; see [`Editors::show`].
pub fn show(ticket: Ticket, shown: bool) -> OnMainThread<Result<SensitiveState, Refused>> {
    on_main(move |editors| editors.show(ticket, shown))
}

/// Empties and hides the input; see [`Editors::clear`].
pub fn clear(ticket: Ticket) -> OnMainThread<Result<SensitiveState, Refused>> {
    on_main(move |editors| editors.clear(ticket))
}

/// One operation on an editor while its caller still has authority.
pub struct Guarded<F> {
    ticket: Ticket,
    live: F,
}

/// `live` must be cheap, nonblocking and non-reentrant; once false it must stay false.
/// Backends without guarded operations refuse rather than falling back to an unguarded edit.
pub fn guarded<F: Fn() -> bool + Send + 'static>(ticket: Ticket, live: F) -> Guarded<F> {
    Guarded { ticket, live }
}

impl<F: Fn() -> bool + Send + 'static> Guarded<F> {
    /// Consumes and hides the current draft.
    pub fn take(self) -> OnMainThread<Result<(SensitiveText, SensitiveState), Refused>> {
        self.dispatch(|editors, ticket, live| editors.take_if(ticket, live))
    }

    /// Returns the caller's storage even on refusal. It must wipe itself on drop,
    /// including when the main-thread task or its reply is dropped.
    pub fn take_into<B: AsMut<[u8]> + Send + 'static>(
        self,
        mut into: B,
    ) -> OnMainThread<(B, Result<(Took, SensitiveState), Refused>)> {
        crate::element::run_on_main_thread(move || {
            let result = if (self.live)() {
                with_editors(|e| e.take_into_if(self.ticket, into.as_mut(), &self.live))
            } else {
                Err(Refused::Stale)
            };
            (into, result)
        })
    }

    /// Replaces the selection and masks the draft, strictly before `deadline`.
    pub fn fill(
        self,
        text: SensitiveText,
        deadline: Instant,
    ) -> OnMainThread<Result<SensitiveState, Refused>> {
        guarded(self.ticket, move || {
            (self.live)() && crate::time::now() < deadline
        })
        .dispatch(move |editors, ticket, live| editors.fill_if(ticket, &text, live))
    }

    /// Applies an explicit reveal intent. Loss of authority must mask independently.
    pub fn show(self, shown: bool) -> OnMainThread<Result<SensitiveState, Refused>> {
        self.dispatch(move |editors, ticket, live| editors.show_if(ticket, shown, live))
    }

    fn dispatch<R: Send + 'static>(
        self,
        op: impl FnOnce(&dyn Editors, Ticket, &dyn Fn() -> bool) -> Result<R, Refused> + Send + 'static,
    ) -> OnMainThread<Result<R, Refused>> {
        crate::element::run_on_main_thread(move || {
            if !(self.live)() {
                return Err(Refused::Stale);
            }
            with_editors(|editors| op(editors, self.ticket, &self.live))
        })
    }
}

fn on_main<R: Send + 'static>(
    op: impl FnOnce(&dyn Editors) -> Result<R, Refused> + Send + 'static,
) -> OnMainThread<Result<R, Refused>> {
    crate::element::run_on_main_thread(move || with_editors(op))
}

/// Runs `op` with this thread's editors; without any, it fails closed.
fn with_editors<R>(op: impl FnOnce(&dyn Editors) -> Result<R, Refused>) -> Result<R, Refused> {
    let editors = EDITORS.with_borrow(Clone::clone);
    editors.map_or(Err(Refused::Unsupported), |editors| op(&*editors))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARKER: &str = "sk-ant-MARKER-7f3a";

    #[test]
    fn the_key_table_names_what_each_key_can_be_on_windows_and_the_mac() {
        use crate::{keymap::Modifiers, platform::Os};
        let held = |ctrl, alt, shift, cmd| Modifiers {
            ctrl,
            alt,
            shift,
            cmd,
            alt_graph: false,
        };
        let none = held(false, false, false, false);
        let ctrl = held(true, false, false, false);
        let alt = held(false, true, false, false);
        let ctrl_alt = held(true, true, false, false);
        let shift = held(false, false, true, false);
        let cmd = held(false, false, false, true);
        let letter = |c| FieldKey::Other(Some(c));
        let named = FieldKey::Named(Named::Other);
        let cases = [
            // (key, has text, modifiers, Windows, Mac)
            (
                FieldKey::Modifier,
                false,
                ctrl,
                KeyAction::Modifier,
                KeyAction::Modifier,
            ),
            (
                letter('v'),
                false,
                ctrl,
                KeyAction::Paste,
                KeyAction::Command,
            ),
            (letter('v'), false, cmd, KeyAction::Named, KeyAction::Paste),
            (
                FieldKey::Named(Named::Insert),
                false,
                shift,
                KeyAction::Paste,
                KeyAction::Named,
            ),
            (
                letter('a'),
                false,
                ctrl,
                KeyAction::SelectAll,
                KeyAction::Command,
            ),
            (
                letter('a'),
                false,
                cmd,
                KeyAction::Named,
                KeyAction::SelectAll,
            ),
            (named, false, none, KeyAction::Named, KeyAction::Named),
            (
                FieldKey::Named(Named::F10),
                false,
                shift,
                KeyAction::Named,
                KeyAction::Named,
            ),
            // Alt without Ctrl never types on Windows; Option types on the Mac.
            (letter('k'), true, alt, KeyAction::Named, KeyAction::Type),
            // Space types.
            (
                FieldKey::Other(Some(' ')),
                true,
                none,
                KeyAction::Type,
                KeyAction::Type,
            ),
            (
                FieldKey::Other(None),
                true,
                shift,
                KeyAction::Type,
                KeyAction::Type,
            ),
            // Khmer's printing Ctrl level asks the bindings first; Windows' AltGr level types.
            (
                letter(','),
                true,
                ctrl,
                KeyAction::BindingOrType,
                KeyAction::Type,
            ),
            (
                letter('q'),
                true,
                ctrl_alt,
                KeyAction::Type,
                KeyAction::Type,
            ),
            (
                letter('k'),
                true,
                cmd,
                KeyAction::Named,
                KeyAction::BindingOrType,
            ),
            // Ctrl+Alt with no text on a layout without AltGr reaches the bindings.
            (
                letter('k'),
                false,
                ctrl_alt,
                KeyAction::Command,
                KeyAction::Command,
            ),
            (
                letter('k'),
                false,
                ctrl,
                KeyAction::Command,
                KeyAction::Command,
            ),
        ];
        for (key, text, modifiers, windows, mac) in cases {
            assert_eq!(
                key_action(key, text, modifiers, Os::Windows),
                windows,
                "{key:?} {modifiers:?} on Windows"
            );
            assert_eq!(
                key_action(key, text, modifiers, Os::MacOs),
                mac,
                "{key:?} {modifiers:?} on the Mac"
            );
        }
    }

    #[test]
    fn a_wipe_zeroes_the_whole_capacity() {
        let mut buffer = vec![0xAA_u8; 64];
        buffer.truncate(10);
        wipe(&mut buffer);
        assert!(buffer.is_empty());
        let spare = buffer.spare_capacity_mut();
        assert!(spare.len() >= 64);
        // SAFETY: the fixture initialized the first 64 slots.
        let wiped = spare.iter().map(|b| unsafe { b.assume_init() });
        assert!(wiped.take(64).all(|b| b == 0));
        let mut units = vec![0xAAAA_u16; 32];
        units.truncate(3);
        wipe_units(&mut units);
        // SAFETY: the fixture initialized the first 32 slots.
        let wiped = units
            .spare_capacity_mut()
            .iter()
            .map(|u| unsafe { u.assume_init() });
        assert!(wiped.take(32).all(|u| u == 0));
    }

    #[test]
    fn a_dropped_sensitive_text_leaves_its_buffer_zeroed() {
        // The whole capacity holds known bytes, so a wipe that misses any is seen, not undefined.
        let mut bytes = vec![b'x'; 48];
        bytes[..MARKER.len()].copy_from_slice(MARKER.as_bytes());
        bytes.truncate(MARKER.len());
        let mut taken = SensitiveText::new(String::from_utf8(bytes).expect("ASCII"));
        // What dropping it does, with the buffer kept to look at.
        let mut wiped = wipe_text(&mut taken.0);
        assert!(taken.as_str().is_empty());
        assert!(wiped.capacity() >= 48);
        let spare = wiped.spare_capacity_mut();
        // SAFETY: the fixture initialized all 48 slots.
        assert!(
            spare
                .iter()
                .take(48)
                .all(|b| unsafe { b.assume_init() } == 0)
        );
    }

    #[test]
    fn sensitive_text_and_its_carriers_print_no_text() {
        let taken: Result<(SensitiveText, SensitiveState), Refused> = Ok((
            SensitiveText::new(MARKER.to_owned()),
            SensitiveState::default(),
        ));
        let printed = format!("{taken:?} {taken:#?}");
        assert!(!printed.contains(MARKER), "{printed}");
        let bytes = format!("{:?}", MARKER.as_bytes());
        assert!(
            !printed.contains(bytes.trim_matches(['[', ']'])),
            "{printed}"
        );
        assert!(printed.contains("SensitiveText(***)"));
    }

    fn state(fields: Vec<(&'static str, PayloadValue)>) -> Option<SensitiveState> {
        SensitiveState::from_payload(&EventPayload::Map(fields))
    }

    #[test]
    fn a_sensitive_state_has_exactly_its_three_fields() {
        let (filled, shown) = (
            ("filled", PayloadValue::Bool(true)),
            ("shown", PayloadValue::Bool(false)),
        );
        let epoch = |n: f64| ("epoch", PayloadValue::Number(n));
        let visit = |n: f64| ("visit", PayloadValue::Number(n));
        let exact = SensitiveState {
            filled: true,
            shown: false,
            epoch: 9,
            visit: 4,
        };
        assert_eq!(
            state(vec![filled.clone(), shown.clone(), epoch(9.0), visit(4.0)]),
            Some(exact)
        );
        assert_eq!(
            SensitiveState::from_payload(&exact.to_payload()),
            Some(exact)
        );
        for mut malformed in [
            vec![filled.clone(), epoch(9.0)],
            vec![shown.clone(), epoch(9.0)],
            vec![filled.clone(), shown.clone()],
            vec![filled.clone(), shown.clone(), epoch(9.5)],
            vec![filled.clone(), shown.clone(), epoch(-1.0)],
            vec![filled.clone(), shown.clone(), epoch(MAX_EXACT * 2.0)],
            vec![filled.clone(), shown.clone(), epoch(9.0), epoch(10.0)],
            vec![
                filled.clone(),
                shown.clone(),
                epoch(9.0),
                ("text", PayloadValue::Str(MARKER.into())),
            ],
            vec![
                ("filled", PayloadValue::Number(1.0)),
                shown.clone(),
                epoch(9.0),
            ],
        ] {
            malformed.push(visit(4.0));
            assert_eq!(state(malformed.clone()), None, "{malformed:?}");
        }
        for extra in [
            vec![],
            vec![visit(-1.)],
            vec![visit(1.5)],
            vec![visit(MAX_EXACT * 2.)],
            vec![visit(1.), visit(2.)],
        ] {
            let mut fields = vec![filled.clone(), shown.clone(), epoch(9.)];
            fields.extend(extra);
            assert_eq!(state(fields), None);
        }
        assert_eq!(SensitiveState::from_payload(&EventPayload::None), None);
    }

    fn key(name: &str, set: impl Fn(&mut crate::keymap::Modifiers)) -> EventPayload {
        let mut key = crate::KeyEvent::default();
        key.key = crate::element::SharedString::from(name.to_owned());
        key.code = crate::element::SharedString::from("KeyK".to_owned());
        set(&mut key.modifiers);
        EventPayload::Key(key)
    }

    fn sealed_key(kind: EventKind, payload: &EventPayload) -> (String, String) {
        match seal(kind, payload) {
            Some(EventPayload::Key(key)) => (key.key.to_string(), key.code.to_string()),
            other => panic!("a key event still arrives: {other:?}"),
        }
    }

    #[test]
    fn a_sensitive_inputs_events_carry_no_text() {
        let text = EventPayload::Text {
            text: MARKER.into(),
            count: 3,
            stamp: 5,
            splice: None,
        };
        for kind in [
            EventKind::ChangeText,
            EventKind::CompositionChange,
            EventKind::Paste,
            EventKind::TextDrop,
        ] {
            assert_eq!(seal(kind, &text), None, "{kind:?}");
        }
        assert_eq!(
            seal(EventKind::SubmitEditing, &text),
            Some(EventPayload::Text {
                text: String::new(),
                count: 3,
                stamp: 5,
                splice: None,
            })
        );
        let press = |key: &str| EventPayload::Map(vec![("key", PayloadValue::Str(key.into()))]);
        assert_eq!(seal(EventKind::KeyPress, &press("k")), None);
        assert_eq!(
            seal(EventKind::KeyPress, &press("Enter")),
            Some(press("Enter"))
        );
        // A typed key loses its character and its code.
        let none = |_: &mut crate::keymap::Modifiers| {};
        assert_eq!(
            sealed_key(EventKind::KeyDown, &key("k", none)),
            ("Unidentified".into(), String::new())
        );
        assert_eq!(
            sealed_key(EventKind::KeyDown, &key("Enter", none)),
            ("Enter".into(), String::new())
        );
        // A shortcut's press keeps its letter, so Ctrl+V and Ctrl+A still work.
        let ctrl_v = key("v", |m| m.ctrl = true);
        assert_eq!(
            sealed_key(EventKind::KeyDown, &ctrl_v),
            ("v".into(), String::new())
        );
        // Ctrl held at a release or a repeat doesn't make the key typed before it a shortcut.
        assert_eq!(sealed_key(EventKind::KeyUp, &ctrl_v).0, "Unidentified");
        let EventPayload::Key(mut repeat) = ctrl_v else {
            unreachable!()
        };
        repeat.repeat = true;
        assert_eq!(
            sealed_key(EventKind::KeyDown, &EventPayload::Key(repeat)).0,
            "Unidentified"
        );
        assert_eq!(sealed_key(EventKind::KeyUp, &key("Enter", none)).0, "Enter");
        // Ctrl+Alt and AltGr type characters, and so does a shortcut's longer "key".
        for typed in [
            key("@", |m| {
                m.ctrl = true;
                m.alt = true;
            }),
            key("q", |m| {
                m.ctrl = true;
                m.alt = true;
            }),
            key("q", |m| {
                m.ctrl = true;
                m.alt_graph = true;
            }),
            key("sk", |m| m.ctrl = true),
        ] {
            assert_eq!(sealed_key(EventKind::KeyDown, &typed).0, "Unidentified");
        }
    }

    #[test]
    fn a_sensitive_inputs_other_events_pass_only_without_strings() {
        let numbers = EventPayload::Map(vec![
            ("start", PayloadValue::Number(0.0)),
            ("end", PayloadValue::Number(3.0)),
        ]);
        assert_eq!(
            seal(EventKind::SelectionChange, &numbers),
            Some(numbers.clone())
        );
        assert_eq!(
            seal(EventKind::Focus, &EventPayload::None),
            Some(EventPayload::None)
        );
        let string = EventPayload::Map(vec![("start", PayloadValue::Str(MARKER.into()))]);
        assert_eq!(seal(EventKind::SelectionChange, &string), None);
        assert_eq!(
            seal(
                EventKind::Focus,
                &EventPayload::Value(PayloadValue::Str(MARKER.into()))
            ),
            None
        );
        // A metadata event's shape is fixed, and a known kind in another shape goes nowhere.
        let pasted = EventPayload::Text {
            text: MARKER.into(),
            count: 1,
            stamp: 0,
            splice: None,
        };
        assert_eq!(
            seal(EventKind::PasteRequest, &pasted),
            Some(EventPayload::None)
        );
        let mapped = EventPayload::Map(vec![("text", PayloadValue::Str(MARKER.into()))]);
        for kind in [
            EventKind::SubmitEditing,
            EventKind::KeyPress,
            EventKind::KeyDown,
            EventKind::SensitiveChange,
        ] {
            assert_eq!(seal(kind, &mapped), None, "{kind:?}");
        }
    }

    #[test]
    fn a_sensitive_inputs_builder_keeps_no_text_value() {
        use crate::element::{Element as _, input};
        for mut built in [
            input().value(MARKER).sensitive(),
            input().sensitive().value(MARKER),
            input().default_value(MARKER).sensitive(),
            input().sensitive().default_value(MARKER),
            input().sensitive().value(|| MARKER.to_owned()),
        ] {
            let props = built.node().resolved_attrs().props;
            assert!(props.contains(&crate::Prop::Sensitive(true)));
            assert!(!format!("{props:?}").contains(MARKER), "{props:?}");
        }
    }

    struct Fake;

    impl Editors for Fake {
        fn take(&self, _: Ticket) -> Result<(SensitiveText, SensitiveState), Refused> {
            Err(Refused::Stale)
        }
        fn fill(&self, _: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused> {
            Ok(SensitiveState {
                filled: !text.as_str().is_empty(),
                shown: false,
                epoch: 9,
                visit: 4,
            })
        }
        fn show(&self, _: Ticket, _: bool) -> Result<SensitiveState, Refused> {
            Err(Refused::Stale)
        }
        fn clear(&self, _: Ticket) -> Result<SensitiveState, Refused> {
            Err(Refused::Stale)
        }
    }

    #[test]
    fn operations_fail_closed_without_editors_and_reach_installed_ones() {
        let ticket = Ticket { node: 2, epoch: 1 };
        let text = || SensitiveText::new("k".to_owned());
        // Each test thread starts with none installed.
        let without = std::thread::spawn(move || with_editors(|e| e.fill(ticket, &text())))
            .join()
            .expect("the thread ran");
        assert_eq!(without, Err(Refused::Unsupported));
        let with = std::thread::spawn(move || {
            install(Rc::new(Fake));
            with_editors(|e| e.fill(ticket, &text()))
        })
        .join()
        .expect("the thread ran");
        assert_eq!(
            with,
            Ok(SensitiveState {
                filled: true,
                shown: false,
                epoch: 9,
                visit: 4,
            })
        );
    }

    #[test]
    fn guarded_requests_observe_revocation_and_the_fill_deadline_inside_dispatch() {
        use crate::element::{RustCall, RustOp, ToJs, spawn};
        use crate::{ApproxTextEngine, Core, Op, Points, Size};
        use std::sync::{Arc, mpsc};
        use std::time::{Duration, SystemTime};

        let clock = crate::time::Clock::manual(SystemTime::UNIX_EPOCH);
        let _clock = clock.enter();
        let deadline = clock.now() + Duration::from_secs(1);
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(10.), Points(10.)));
        let (sent, heard) = mpsc::channel();
        let permit = Arc::new(());
        let weak = Arc::downgrade(&permit);
        core.apply(Op::Rust(RustOp {
            call: 0,
            run: RustCall::Op(Box::new(move |_| {
                let sent = sent.clone();
                let weak = weak.clone();
                spawn(async move {
                    let ticket = Ticket { node: 1, epoch: 1 };
                    let request = || {
                        let weak = weak.clone();
                        guarded(ticket, move || weak.strong_count() != 0)
                    };
                    let take = request().take();
                    let into = request().take_into([7u8; 8]);
                    let show = request().show(true);
                    let fill =
                        guarded(ticket, || true).fill(SensitiveText::new("test".into()), deadline);
                    let current = guarded(ticket, || true).take();
                    let (returned, result) = into.await.unwrap();
                    assert_eq!(returned, [7; 8]);
                    sent.send([
                        result.map(drop),
                        take.await.unwrap().map(drop),
                        show.await.unwrap().map(drop),
                        fill.await.unwrap().map(drop),
                        current.await.unwrap().map(drop),
                    ])
                    .unwrap();
                });
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }))
        .unwrap();
        core.run_component_tasks();
        drop(permit);
        clock.advance_to(deadline);
        std::thread::scope(|scope| {
            let tasks = core.take_main_thread_tasks();
            scope.spawn(|| {
                let _clock = clock.enter();
                install(Rc::new(Fake));
                for task in tasks {
                    task.run();
                }
            });
        });
        core.run_component_tasks();
        assert_eq!(
            heard.try_recv().unwrap(),
            [
                Err(Refused::Stale),
                Err(Refused::Stale),
                Err(Refused::Stale),
                Err(Refused::Stale),
                Err(Refused::Unsupported)
            ]
        );
    }

    #[test]
    fn epochs_never_repeat() {
        let first = next_epoch();
        let second = next_epoch();
        assert!(second > first && first >= 1);
    }
}
