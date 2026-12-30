// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! Who owns a key while a sensitive field has the focus, and what it types (OSC-1736).
//!
//! Removal decides whose a key is ([`claim`], from the thread's `WH_GETMESSAGE` hook and the
//! outer loop, before `TranslateMessage`); dispatch decides what it means ([`run`], from the
//! window procedure). A key of the field becomes [`WM_NSH_FIELDKEY`] carrying a fresh turn id, so
//! the system never translates it and no character of it is ever queued. One turn is stored at a
//! time; its dispatch takes it by id, and the next key-down removal, the removal of a protected
//! release and [`cancel`] empty it. So a field key acts only in the dispatch that follows its own
//! removal.
//!
//! The field's text comes from one translation at dispatch that changes no state, checked by a
//! probe of the layout's own Space. The only stateful call is a Space with an empty key state,
//! made only when a dead key that is not the field's is pending. A dead key pressed in the field
//! types nothing ([`dead_key_in_field`]).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_core::{
    ROOT_ID,
    sensitive::{FieldKey, KeyAction, Named, key_action},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{
            GetKeyState, GetKeyboardLayout, GetKeyboardState, HKL, MAPVK_VK_TO_CHAR,
            MapVirtualKeyExW,
        },
        WindowsAndMessaging::{
            EndMenu, MSG, PostMessageW, WM_CANCELMODE, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
            WM_SYSKEYUP,
        },
    },
};

use crate::{
    input::{KeyEvent, KeyOrigin, Modifiers},
    surface::Surface,
    window::WM_NSH_FIELDKEY,
};

/// `VK_PACKET`: a Unicode unit injected as a key (the touch keyboard, `SendInput`'s Unicode keys).
const VK_PACKET: u16 = 0xE7;
/// `VK_PROCESSKEY`: a key an input method took.
const VK_PROCESSKEY: u16 = 0xE5;
const VK_SPACE: u16 = 0x20;
/// Space's scan code.
const SPACE_SCAN: u16 = 0x39;
/// Caps Lock, Kana/Hangul, Num Lock and Scroll Lock: the system's own keys, like the modifiers.
const LOCK_KEYS: [u16; 4] = [0x14, 0x15, 0x90, 0x91];
/// The most units one translation may write; a result that fills it is refused.
const UNITS: usize = 16;

/// A key of the field, saved at its removal. It has no `Debug` and wipes what it holds on drop.
pub(crate) struct Turn {
    id: u64,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    time: u32,
    keys: [u8; 256],
    layout: HKL,
    /// The focus interval the key went down in: the field's generation then, if it was live.
    owner: Option<u64>,
    kind: Kind,
}

enum Kind {
    /// A key the field may type or run as a command.
    Field,
    /// An injected unit, read while its key down was current.
    Packet(u16),
    /// A key the field owns that does nothing; `ime` cancels what an input method started.
    Consumed { ime: bool },
    /// The release of a protected press: the system's defaults for it, nothing else.
    Release,
}

impl Drop for Turn {
    fn drop(&mut self) {
        zero(&mut self.keys);
        self.wparam = WPARAM(0);
        self.lparam = LPARAM(0);
        if let Kind::Packet(unit) = &mut self.kind {
            zero(std::slice::from_mut(unit));
        }
    }
}

/// Overwrites `slots` with zeros in writes the compiler keeps.
fn zero<T: Copy + Default>(slots: &mut [T]) {
    for slot in slots {
        // SAFETY: `slot` is an exclusively borrowed, aligned element.
        unsafe { std::ptr::write_volatile(slot, T::default()) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

thread_local! {
    /// The one stored turn.
    static STORE: RefCell<Option<Turn>> = const { RefCell::new(None) };
    /// The last turn id handed out; 0 is never one.
    static LAST: Cell<u64> = const { Cell::new(0) };
    /// How many menu or move/size loops are running on this thread (their own notifications).
    static LOOPS: Cell<u32> = const { Cell::new(0) };
    /// A packet's high surrogate, waiting for the next packet's low one.
    static HALF: Cell<u16> = const { Cell::new(0) };
    /// The press slot of the field key being dispatched: the key that may open a loop.
    static DISPATCHING: Cell<Option<usize>> = const { Cell::new(None) };
}

/// A key message, before `TranslateMessage`: a key the focused sensitive field owns becomes
/// [`WM_NSH_FIELDKEY`] with a new turn id, or 0 when `removed` is false (a peek, which creates no
/// turn). True when it rewrote `msg`. Reads only; never calls into the shell or the field's host.
pub(crate) fn claim(msg: &mut MSG, removed: bool) -> bool {
    let down = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
    if !down && !matches!(msg.message, WM_KEYUP | WM_SYSKEYUP) {
        return false;
    }
    let vk = msg.wParam.0 as u16;
    let bits = msg.lParam.0 as usize;
    let slot = crate::input::slot(vk, ((bits >> 16) & 0xFF) as u16, (bits >> 24) & 1 == 1);
    if !down {
        // A protected press ends at its release's removal, so a release dispatched late can
        // never end a newer press of the same key.
        if crate::input::held(slot).is_none() {
            return false;
        }
        if removed {
            crate::input::retire_press(slot);
        }
        return rewrite(msg, removed, Kind::Release, None);
    }
    if removed {
        empty();
    }
    let packet = vk == VK_PACKET;
    let repeat = !packet && (bits >> 30) & 1 == 1;
    // 1. A held field key comes first, before every exit below, on any window of the thread.
    if let Some(press) = crate::input::held(slot) {
        if repeat {
            let live = !press.ended && owner_now(msg.hwnd) == Ok(Some(press.generation));
            let kind = if live {
                Kind::Field
            } else {
                Kind::Consumed { ime: false }
            };
            return rewrite(msg, removed, kind, Some(press.generation));
        }
        // A fresh press: the old one's release went elsewhere.
        if removed {
            crate::input::retire_press(slot);
        }
    }
    // No sensitive input lives on this thread: every other key is left as it was.
    if !super::any_input() {
        return false;
    }
    let Some(surface) = crate::window::surface_of(msg.hwnd) else {
        return false;
    };
    // 2. A menu or move/size loop gets every new key.
    if LOOPS.get() > 0 {
        return false;
    }
    let window = crate::window::app_window_root(msg.hwnd).unwrap_or(ROOT_ID);
    // 3. Only a sensitive field focused in the receiving root owns keys; an unreadable state consumes.
    let owner = match super::focus_at_removal(&surface, window) {
        Ok(None) => return false,
        Ok(Some(owner)) => owner,
        Err(()) => return rewrite(msg, removed, Kind::Consumed { ime: false }, None),
    };
    // 4. A dialog over the window owns its keys.
    match crate::system::dialog_over(&surface, window) {
        Some(true) => return false,
        Some(false) => {}
        None => return rewrite(msg, removed, Kind::Consumed { ime: false }, None),
    }
    // 5. Modifier and lock keys are the system's.
    if crate::input::is_modifier(vk) || LOCK_KEYS.contains(&vk) {
        return false;
    }
    // 6. Everything else is the field's.
    let kind = if vk == VK_PROCESSKEY {
        Kind::Consumed { ime: true }
    } else if repeat {
        Kind::Consumed { ime: false }
    } else if packet {
        if removed {
            packet_unit().map_or(Kind::Consumed { ime: false }, Kind::Packet)
        } else {
            Kind::Consumed { ime: false }
        }
    } else {
        Kind::Field
    };
    if removed && !repeat {
        let types = matches!(kind, Kind::Field | Kind::Packet(_));
        crate::input::hold_press(slot, vk, owner.filter(|_| types));
    }
    rewrite(msg, removed, kind, owner)
}

/// 7. `msg` becomes [`WM_NSH_FIELDKEY`]: with a new stored turn's id when it was removed, else 0.
fn rewrite(msg: &mut MSG, removed: bool, kind: Kind, owner: Option<u64>) -> bool {
    let id = if removed { store(msg, kind, owner) } else { 0 };
    msg.message = WM_NSH_FIELDKEY;
    msg.wParam = WPARAM(id as usize);
    msg.lParam = LPARAM(0);
    true
}

fn store(msg: &MSG, kind: Kind, owner: Option<u64>) -> u64 {
    if !matches!(kind, Kind::Packet(_) | Kind::Release) {
        HALF.set(0);
    }
    let mut keys = [0u8; 256];
    // SAFETY: a full keyboard-state array as an out value; the state as of this removal.
    if unsafe { GetKeyboardState(&mut keys) }.is_err() && matches!(kind, Kind::Field) {
        return 0;
    }
    let id = LAST.get() + 1;
    let turn = Turn {
        id,
        message: msg.message,
        wparam: msg.wParam,
        lparam: msg.lParam,
        time: msg.time,
        keys,
        // SAFETY: a plain query for this thread's layout.
        layout: unsafe { GetKeyboardLayout(0) },
        owner,
        kind,
    };
    zero(&mut keys);
    STORE.with(|store| match store.try_borrow_mut() {
        Ok(mut store) => {
            LAST.set(id);
            *store = Some(turn);
            id
        }
        Err(_) => 0,
    })
}

/// The live owner of the keys `hwnd` receives, as the hook may read it.
fn owner_now(hwnd: HWND) -> Result<Option<u64>, ()> {
    let surface = crate::window::surface_of(hwnd).ok_or(())?;
    let window = crate::window::app_window_root(hwnd).unwrap_or(ROOT_ID);
    super::focus_at_removal(&surface, window).map(Option::flatten)
}

/// The unit a packet's key down carries, read while it is the current message.
fn packet_unit() -> Option<u16> {
    let mut keys = [0u8; 256];
    // SAFETY: a full keyboard-state array as an out value.
    unsafe { GetKeyboardState(&mut keys) }.ok()?;
    // SAFETY: a plain query for this thread's layout.
    let layout = unsafe { GetKeyboardLayout(0) };
    let mut out = Units::default();
    let written =
        with_translator(|t| t.to_unicode(VK_PACKET, 0, &keys, false, layout, &mut out.buf));
    zero(&mut keys);
    (written == 1).then(|| out.buf[0])
}

/// Takes the stored turn if it is turn `id`; any other id finds nothing.
pub(crate) fn take(id: u64) -> Option<Turn> {
    if id == 0 {
        return None;
    }
    STORE.with(|store| {
        let mut store = store.try_borrow_mut().ok()?;
        store
            .as_ref()
            .is_some_and(|t| t.id == id)
            .then(|| store.take())?
    })
}

fn empty() {
    STORE.with(|store| {
        if let Ok(mut store) = store.try_borrow_mut() {
            store.take();
        }
    });
}

/// Ends every pending field turn: the stored one, a packet's waiting half, and every held press,
/// whose repeats and release are then consumed. Called where the focus generation is renewed, when
/// a dialog covers the window, and when a loop starts.
pub(crate) fn cancel() {
    empty();
    HALF.set(0);
    crate::input::end_presses();
}

/// `WM_ENTERMENULOOP` / `WM_ENTERSIZEMOVE` on `hwnd`: a loop starts.
pub(crate) fn loop_entered(hwnd: HWND, menu: bool) {
    LOOPS.set(LOOPS.get().saturating_add(1));
    cancel();
    // A field key still held, other than the one that opened the loop, would repeat into the
    // loop's own translation wherever the hook does not run there: the loop ends at its entry.
    if crate::input::field_key_held(DISPATCHING.get(), |vk| {
        // SAFETY: a plain query of this thread's key state.
        let state = unsafe { GetKeyState(i32::from(vk)) };
        state < 0
    }) {
        // Each only stops the loop that is starting; one that already ended leaves nothing to do.
        if menu {
            // SAFETY: a plain call for this thread's menu.
            let _ = unsafe { EndMenu() };
        }
        // SAFETY: a plain post to this thread's window; cancelling its mode releases the capture
        // a move or size drag holds.
        let _ = unsafe { PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0)) };
    }
}

/// `WM_EXITMENULOOP` / `WM_EXITSIZEMOVE`: a loop ended.
pub(crate) fn loop_left() {
    LOOPS.set(LOOPS.get().saturating_sub(1));
}

/// The outer message loop got a message: no system loop can be on the stack now, so a loop whose
/// exit notification never came is over.
pub(crate) fn outer_loop() {
    if LOOPS.get() != 0 {
        LOOPS.set(0);
    }
}

/// Runs a turn taken for dispatch. `Some` gives back the original message for the system's
/// default handling, untranslated: a command key nothing in the app took, or a protected release.
pub(crate) fn run(surface: &Rc<Surface>, turn: Turn) -> Option<(u32, WPARAM, LPARAM)> {
    match turn.kind {
        Kind::Release => Some((turn.message, turn.wparam, turn.lparam)),
        Kind::Consumed { ime } => {
            if ime {
                crate::text_input::notify_composition(
                    surface,
                    &crate::text_input::receiving(surface).unwrap_or_else(|| surface.input_root()),
                    windows::Win32::UI::Input::Ime::CPS_CANCEL,
                );
            }
            None
        }
        Kind::Packet(unit) => {
            packet(surface, &turn, unit);
            None
        }
        Kind::Field => {
            let event = turn.event();
            let previous = DISPATCHING.replace(Some(crate::input::press_slot(&event)));
            let result = field(surface, &turn, &event);
            DISPATCHING.set(previous);
            result
        }
    }
}

impl Turn {
    /// The key event of the removed message, with the modifiers as of its removal.
    fn event(&self) -> KeyEvent {
        let bits = self.lparam.0 as usize;
        let held = |vk: usize| self.keys[vk] & 0x80 != 0;
        KeyEvent {
            vk: self.wparam.0 as u16,
            down: true,
            repeat: (bits >> 30) & 1 == 1,
            modifiers: Modifiers {
                shift: held(0x10),
                ctrl: held(0x11),
                alt: held(0x12),
                meta: held(0x5B) || held(0x5C),
            },
            scan: ((bits >> 16) & 0xFF) as u16,
            extended: (bits >> 24) & 1 == 1,
            sys: self.message == WM_SYSKEYDOWN,
            translated: false,
            time: Some(self.time),
        }
    }

    fn count(&self) -> usize {
        usize::from(self.lparam.0 as u16).max(1)
    }
}

fn field(surface: &Rc<Surface>, turn: &Turn, event: &KeyEvent) -> Option<(u32, WPARAM, LPARAM)> {
    let key = field_key(event.vk, turn.keys[0x90] & 1 != 0);
    let modifiers = event.modifiers.core();
    if key_action(key, false, modifiers, nsh_core::platform::Os::Windows) != KeyAction::Command {
        return command(surface, turn, event);
    }
    match with_translator(|t| translate(t, turn)) {
        Translation::Nothing => command(surface, turn, event),
        Translation::Dead => {
            dead_key_in_field(event);
            None
        }
        Translation::Refused => {
            crate::input::hold_edit_key(surface, event);
            None
        }
        Translation::Text(units) => {
            let action = key_action(key, true, modifiers, nsh_core::platform::Os::Windows);
            if action == KeyAction::BindingOrType && virtual_action(surface, event) {
                return None;
            }
            super::type_turn(surface, turn.owner, units.as_slice(), turn.count(), event);
            None
        }
    }
}

/// D12 (OSC-1736), the owner's call, accepted 2026-12-16: **a dead key pressed in the masked field
/// types nothing**, and stores nothing, in the host or the system; paste carries any character. So a
/// character a layout reaches only through a dead key can't be typed here: `'` and `"` on
/// US-International, `^` on German, and on Greek Polytonic even `-` and `_` (Shift+OEM_MINUS
/// then Space). To reverse it, compose here from the layout's own dead-key table, reviewed on its
/// own; replaying the dead key through the system's shared state is not an option (its race).
fn dead_key_in_field(event: &KeyEvent) {
    let _ = event;
}

/// What a command key does: the app's key chain, untranslated; `Some` when nothing took it.
fn command(surface: &Rc<Surface>, turn: &Turn, event: &KeyEvent) -> Option<(u32, WPARAM, LPARAM)> {
    (!crate::input::dispatch_key(surface, *event, KeyOrigin::Native)).then_some((
        turn.message,
        turn.wparam,
        turn.lparam,
    ))
}

/// The actions that name a printable Ctrl chord by its virtual key: the window's shortcuts, the
/// app's bindings, the application menu's shortcuts and the field's own Ctrl commands. Never a
/// raw key listener, a typed binding or a native default, so the chord's text reaches nothing.
fn virtual_action(surface: &Rc<Surface>, event: &KeyEvent) -> bool {
    surface.shortcuts.borrow().iter().any(|f| f(event))
        || crate::keymap::key(surface, event)
        || crate::chrome::shortcut(surface, event, KeyOrigin::Native)
        || crate::text_input::key(surface, event, KeyOrigin::Native)
}

fn packet(surface: &Rc<Surface>, turn: &Turn, unit: u16) {
    let event = turn.event();
    let half = HALF.replace(0);
    let units: &[u16] = match unit {
        0xD800..0xDC00 => {
            HALF.set(unit);
            return;
        }
        0xDC00..0xE000 if half != 0 => &[half, unit],
        0xDC00..0xE000 => return,
        _ => &[unit],
    };
    if printable(units) {
        super::type_turn(surface, turn.owner, units, 1, &event);
    }
}

/// The key the table names for `vk`.
fn field_key(vk: u16, num_lock: bool) -> FieldKey {
    match vk {
        0x2D => FieldKey::Named(Named::Insert),
        0x79 => FieldKey::Named(Named::F10),
        _ if crate::keyboard::never_types(vk) => FieldKey::Named(Named::Other),
        // Keypad keys with Num Lock off are navigation.
        0x60..=0x69 | 0x6E if !num_lock => FieldKey::Named(Named::Other),
        _ => FieldKey::Other(match nsh_core::keymap::Key::from_virtual_key(vk) {
            Some(nsh_core::keymap::Key::Char(c)) => Some(c),
            _ => None,
        }),
    }
}

enum Translation {
    /// No printable text: a command.
    Nothing,
    Dead,
    /// Text that would not go in whole: a lone surrogate, a full buffer, a state never clean.
    Refused,
    Text(Units),
}

/// Translation output on the stack, zeroed on drop.
#[derive(Default)]
pub(super) struct Units {
    pub(super) buf: [u16; UNITS],
    len: usize,
}

impl Units {
    fn as_slice(&self) -> &[u16] {
        &self.buf[..self.len]
    }
}

impl Drop for Units {
    fn drop(&mut self) {
        zero(&mut self.buf);
    }
}

/// Every unit is part of a printable character, and no surrogate is alone.
fn printable(units: &[u16]) -> bool {
    char::decode_utf16(units.iter().copied()).all(|c| c.is_ok_and(|c| !c.is_control()))
}

/// The turn's key translated once, without changing the system's state, then checked: the system
/// is clean when Space with no key held translates to exactly what the layout's table says its Space
/// types. When it is not, a dead key that is not the field's is pending: one stateful Space with an
/// empty key state consumes it, at most twice, and the key is translated again.
fn translate(t: &dyn Translator, turn: &Turn) -> Translation {
    let space = t.space(turn.layout);
    let own = space & 0xFFFF;
    // A layout whose Space is no plain character can never be checked: refused before any write.
    if own == 0 || space & 0x8000_0000 != 0 {
        return Translation::Refused;
    }
    let event = turn.event();
    let none = [0u8; 256];
    for attempt in 0..3 {
        let mut out = Units::default();
        let written = t.to_unicode(
            event.vk,
            event.scan,
            &turn.keys,
            false,
            turn.layout,
            &mut out.buf,
        );
        let mut probe = Units::default();
        let clean = t.to_unicode(
            VK_SPACE,
            SPACE_SCAN,
            &none,
            false,
            turn.layout,
            &mut probe.buf,
        ) == 1
            && u32::from(probe.buf[0]) == own;
        if clean {
            return match written {
                0 => Translation::Nothing,
                w if w < 0 => Translation::Dead,
                w if w as usize >= UNITS => Translation::Refused,
                w => {
                    out.len = w as usize;
                    let units = out.as_slice();
                    if units
                        .iter()
                        .any(|u| char::from_u32(u32::from(*u)).is_some_and(char::is_control))
                    {
                        Translation::Nothing
                    } else if printable(units) {
                        Translation::Text(out)
                    } else {
                        Translation::Refused
                    }
                }
            };
        }
        if attempt < 2 {
            let mut spent = Units::default();
            t.to_unicode(
                VK_SPACE,
                SPACE_SCAN,
                &none,
                true,
                turn.layout,
                &mut spent.buf,
            );
        }
    }
    Translation::Refused
}

/// The system's translation, behind one seam so tests can script a layout.
pub(super) trait Translator {
    /// `ToUnicodeEx` into `out`; `stateful` false passes its no-state-change flag.
    fn to_unicode(
        &self,
        vk: u16,
        scan: u16,
        keys: &[u8; 256],
        stateful: bool,
        layout: HKL,
        out: &mut [u16; UNITS],
    ) -> i32;
    /// `MapVirtualKeyExW(VK_SPACE, MAPVK_VK_TO_CHAR)`: the layout's own unshifted Space.
    fn space(&self, layout: HKL) -> u32;
}

pub(super) struct System;

impl Translator for System {
    fn to_unicode(
        &self,
        vk: u16,
        scan: u16,
        keys: &[u8; 256],
        stateful: bool,
        layout: HKL,
        out: &mut [u16; UNITS],
    ) -> i32 {
        let flags = if stateful {
            0
        } else {
            crate::keyboard::NO_STATE_CHANGE
        };
        crate::keyboard::to_unicode(vk, scan, keys, flags, layout, out)
    }

    fn space(&self, layout: HKL) -> u32 {
        // SAFETY: a plain query of the layout's table.
        unsafe { MapVirtualKeyExW(u32::from(VK_SPACE), MAPVK_VK_TO_CHAR, Some(layout)) }
    }
}

#[cfg(test)]
thread_local! {
    /// A scripted layout, for tests.
    pub(super) static SCRIPT: RefCell<Option<Rc<dyn Translator>>> = RefCell::new(None);
}

fn with_translator<R>(f: impl FnOnce(&dyn Translator) -> R) -> R {
    #[cfg(test)]
    if let Some(script) = SCRIPT.with_borrow(Clone::clone) {
        return f(&*script);
    }
    f(&System)
}

#[cfg(test)]
pub(super) fn stored() -> Option<u64> {
    STORE.with_borrow(|store| store.as_ref().map(|t| t.id))
}

#[cfg(test)]
pub(super) fn loops() -> u32 {
    LOOPS.get()
}

#[cfg(test)]
pub(super) fn pending_half() -> bool {
    HALF.get() != 0
}
