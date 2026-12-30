// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! A sensitive field's own keys through the thread's message loop (OSC-1736): removal, the hook's
//! rewrite, translation and dispatch, one step at a time, with a scripted layout.

use std::collections::VecDeque;

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{GetKeyboardState, SetKeyboardState},
        WindowsAndMessaging::{
            MSG, PM_REMOVE, PeekMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            SWP_SHOWWINDOW, SendMessageW, SetWindowPos, WM_CANCELMODE, WM_CHAR, WM_ENTERMENULOOP,
            WM_EXITMENULOOP, WM_KEYDOWN, WM_KEYUP,
        },
    },
};

use super::{
    pump::{
        any_char_queued, drain_messages, key_bits, next_key, peek_key, post, translate_and_dispatch,
    },
    *,
};
use crate::window::WM_NSH_FIELDKEY;

const VK_PACKET: u16 = 0xE7;

/// A layout the test writes: what each key types, what Space is, and a dead key pending from
/// elsewhere that `pending` stateful Spaces clear.
struct Layout {
    keys: Vec<(u16, i32, Vec<u16>)>,
    space: u16,
    pending: Cell<u32>,
    packets: RefCell<VecDeque<u16>>,
    stateful: Cell<u32>,
}

impl Layout {
    fn new(keys: &[(u16, &str)]) -> Self {
        Self {
            keys: keys
                .iter()
                .map(|(vk, text)| {
                    let units: Vec<u16> = text.encode_utf16().collect();
                    (*vk, units.len() as i32, units)
                })
                .collect(),
            space: 0x20,
            pending: Cell::new(0),
            packets: RefCell::default(),
            stateful: Cell::new(0),
        }
    }

    fn dead(mut self, vk: u16) -> Self {
        self.keys.push((vk, -1, vec![0xB4]));
        self
    }

    fn units(mut self, vk: u16, units: Vec<u16>) -> Self {
        self.keys.push((vk, units.len() as i32, units));
        self
    }
}

impl turn::Translator for Layout {
    fn to_unicode(
        &self,
        vk: u16,
        _scan: u16,
        keys: &[u8; 256],
        stateful: bool,
        _layout: windows::Win32::UI::Input::KeyboardAndMouse::HKL,
        out: &mut [u16; 16],
    ) -> i32 {
        if stateful {
            self.stateful.set(self.stateful.get() + 1);
        }
        if vk == VK_PACKET {
            return match self.packets.borrow_mut().pop_front() {
                Some(unit) => {
                    out[0] = unit;
                    1
                }
                None => 0,
            };
        }
        if vk == 0x20 && keys.iter().all(|k| *k == 0) {
            if self.pending.get() > 0 {
                if stateful {
                    self.pending.set(self.pending.get() - 1);
                }
                out[0] = 0xB4;
                out[1] = self.space;
                return 2;
            }
            out[0] = self.space;
            return 1;
        }
        let Some((_, result, units)) = self.keys.iter().find(|k| k.0 == vk) else {
            return 0;
        };
        let n = units.len().min(out.len());
        out[..n].copy_from_slice(&units[..n]);
        *result
    }

    fn space(&self, _layout: windows::Win32::UI::Input::KeyboardAndMouse::HKL) -> u32 {
        u32::from(self.space)
    }
}

/// The thread's key state while it lives, with `vks` held; the old state comes back on drop.
struct Held([u8; 256]);

impl Held {
    fn new(vks: &[u16]) -> Self {
        let mut old = [0u8; 256];
        // SAFETY: a full keyboard-state array as an out value.
        unsafe { GetKeyboardState(&mut old) }.expect("the key state");
        let mut state = old;
        for vk in vks {
            state[usize::from(*vk)] |= 0x80;
        }
        // SAFETY: a full keyboard-state array for this thread.
        unsafe { SetKeyboardState(&state) }.expect("the key state set");
        Self(old)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: as in `new`.
        let _ = unsafe { SetKeyboardState(&self.0) };
    }
}

/// A focused sensitive field in the surface's own window, owning its keys, with `layout`.
struct Typing {
    s: Rc<Surface>,
    hwnd: HWND,
    field: NshView,
    input: Rc<InputState>,
    layout: Rc<Layout>,
}

impl Typing {
    fn new(id: NodeId, max_length: Option<u32>, layout: Layout) -> Self {
        let s = Surface::new(Default::default());
        s.record_events();
        // The surface's own window, shown as the app's is: the hook gets its keys, the input
        // method is detached from it, and a field in its root is admitted.
        let hwnd = crate::window::create(&s, "NSH sensitive typing test", (300, 150), None, false)
            .expect("the test window");
        // SAFETY: a plain call on the test's own window; it shows without activating.
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        }
        .expect("the test window shown");
        assert!(
            crate::window::is_paintable(hwnd),
            "the test window is shown"
        );
        let (field, input) = sensitive_input(&s, id, max_length);
        focus(&field);
        drain_messages(hwnd);
        s.take_events();
        let layout = Rc::new(layout);
        let script: Rc<dyn turn::Translator> = layout.clone();
        turn::SCRIPT.with_borrow_mut(|s| *s = Some(script));
        let t = Self {
            s,
            hwnd,
            field,
            input,
            layout,
        };
        t.assert_owns();
        t
    }

    /// The owner check a typing key meets passes: the positive control every test starts from.
    fn assert_owns(&self) {
        let generation = focus_at_removal(&self.s, self.s.input_root().id())
            .expect("a readable focus")
            .expect("a sensitive field focused")
            .expect("a live focus interval");
        assert!(
            self.input.owns_turn(&self.s, &self.field, generation),
            "the field owns its keys"
        );
    }

    /// Posts a key message and removes it, as the loop does: the thread's hook has run on it.
    fn remove(&self, message: u32, vk: u16, bits: isize) -> MSG {
        post(self.hwnd, message, usize::from(vk), bits);
        next_key(self.hwnd).expect("the key message")
    }

    fn down(&self, vk: u16) -> MSG {
        self.remove(WM_KEYDOWN, vk, key_bits(scan(vk), false))
    }

    fn up(&self, vk: u16) -> MSG {
        self.remove(WM_KEYUP, vk, key_bits(scan(vk), true) | (1 << 31))
    }

    /// Translates and dispatches `msg`, a field key: nothing is translated or queued.
    fn dispatch(&self, msg: &MSG) {
        assert_eq!(msg.message, WM_NSH_FIELDKEY, "the field owns the key");
        assert!(!any_char_queued(self.hwnd));
        assert!(
            !translate_and_dispatch(msg),
            "a field key is never translated"
        );
        assert!(
            !any_char_queued(self.hwnd),
            "a field key queues no character"
        );
    }

    /// A press and release of `vk`.
    fn tap(&self, vk: u16) {
        let down = self.down(vk);
        self.dispatch(&down);
        let up = self.up(vk);
        self.dispatch(&up);
    }

    fn draft(&self) -> String {
        draft_of(&self.input)
    }
}

impl Drop for Typing {
    fn drop(&mut self) {
        turn::SCRIPT.with_borrow_mut(|s| *s = None);
        turn::cancel();
        blur_all(&self.s);
    }
}

fn draft_of(input: &InputState) -> String {
    input
        .with_editor(|e| e.with_text_wiped(String::from_utf16_lossy))
        .flatten()
        .unwrap_or_default()
}

/// A made-up scan code per key, so each key has its own press slot.
fn scan(vk: u16) -> usize {
    usize::from(vk & 0x7F) + 1
}

const LETTERS: [(u16, &str); 6] = [
    (0x5A, "z"),
    (0x51, "q"),
    (0x37, "7"),
    (0x4B, "K"),
    (0x58, "x"),
    (0x41, "a"),
];

#[test]
fn a_field_key_types_in_its_own_dispatch_and_is_never_a_queued_character() {
    let t = Typing::new(201, None, Layout::new(&LETTERS));
    for vk in [0x5A, 0x51, 0x37, 0x4B, 0x58] {
        t.tap(vk);
        assert_eq!(turn::stored(), None, "a dispatched turn is gone");
    }
    assert_eq!(t.draft(), MARKER);
    let events = t.s.take_events();
    assert!(
        events
            .iter()
            .filter(|(id, _, _)| *id == 201)
            .all(|(_, kind, _)| *kind == EventKind::SensitiveChange),
        "observers hear only the field's state"
    );
    let shown = format!("{events:?}");
    assert!(!shown.contains(MARKER));
    assert!(
        !shown
            .as_bytes()
            .windows(MARKER.len())
            .any(|w| w == MARKER.as_bytes())
    );
}

#[test]
fn a_key_removed_for_a_field_dies_when_the_focus_moves_before_its_dispatch() {
    let t = Typing::new(202, None, Layout::new(&LETTERS));
    let (second, other) = sensitive_input(&t.s, 203, None);
    let (ordinary, plain) = mount_input(&t.s, 204, ROOT_ID, InputConfig::default());
    for target in [&second, &ordinary] {
        let down = t.down(0x5A);
        assert_eq!(down.message, WM_NSH_FIELDKEY);
        focus(target);
        assert_eq!(turn::stored(), None, "the focus change ended the turn");
        assert!(!translate_and_dispatch(&down));
        let up = t.up(0x5A);
        let _ = translate_and_dispatch(&up);
        assert!(!any_char_queued(t.hwnd));
        assert_eq!(t.draft(), "");
        assert_eq!(draft_of(&other), "");
        assert_eq!(plain.text(), "");
        focus(&t.field);
    }
}

#[test]
fn a_queued_character_never_enters_the_field_and_still_enters_an_ordinary_one() {
    let t = Typing::new(205, None, Layout::new(&LETTERS));
    for unit in [u32::from('a'), 0xD83D, 0xDE00] {
        post(t.hwnd, WM_CHAR, unit as usize, 0);
    }
    drain_messages(t.hwnd);
    char_input(&t.s, "b");
    assert_eq!(t.draft(), "");
    // A high surrogate queued for the field is not paired with a low one after it.
    post(t.hwnd, WM_CHAR, 0xD83D, 0);
    drain_messages(t.hwnd);
    let (ordinary, plain) = mount_input(&t.s, 206, ROOT_ID, InputConfig::default());
    focus(&ordinary);
    post(t.hwnd, WM_CHAR, 0xDE00, 0);
    post(t.hwnd, WM_CHAR, usize::from(b'a'), 0);
    drain_messages(t.hwnd);
    // Half a character on its own is dropped.
    assert_eq!(plain.text(), "a");
}

#[test]
fn an_unowned_repeat_is_consumed() {
    let t = Typing::new(207, None, Layout::new(&LETTERS));
    let repeat = t.remove(WM_KEYDOWN, 0x5A, key_bits(scan(0x5A), true));
    t.dispatch(&repeat);
    assert_eq!(t.draft(), "");
    assert!(
        t.s.take_events()
            .iter()
            .all(|(_, kind, _)| *kind != EventKind::KeyDown)
    );
}

#[test]
fn a_saved_key_down_acts_only_in_the_dispatch_after_its_own_removal() {
    let t = Typing::new(208, None, Layout::new(&LETTERS));
    // (a) Its release was removed before it was dispatched.
    let saved = t.down(0x5A);
    let up = t.up(0x5A);
    t.dispatch(&up);
    t.dispatch(&saved);
    assert_eq!(
        t.draft(),
        "",
        "a down dispatched after its release's removal types nothing"
    );
    // (b) An identical down removed after a refocus.
    let saved = t.down(0x5A);
    let (other, _) = sensitive_input(&t.s, 209, None);
    focus(&other);
    focus(&t.field);
    let fresh = t.down(0x5A);
    t.dispatch(&saved);
    assert_eq!(t.draft(), "", "the saved down types nothing");
    t.dispatch(&fresh);
    assert_eq!(t.draft(), "z", "the new down types once");
    let up = t.up(0x5A);
    t.dispatch(&up);
}

#[test]
fn a_packet_types_the_unit_read_at_its_removal() {
    let t = Typing::new(210, None, Layout::new(&LETTERS));
    let packet = |unit: u16| {
        t.layout.packets.borrow_mut().push_back(unit);
        t.remove(WM_KEYDOWN, VK_PACKET, key_bits(0, false))
    };
    let release = || t.remove(WM_KEYUP, VK_PACKET, key_bits(0, true) | (1 << 31));
    // Two packets, each dispatched after the other was removed.
    let first = packet(u16::from(b'a'));
    let second = packet(u16::from(b'b'));
    t.dispatch(&first);
    t.dispatch(&second);
    assert_eq!(t.draft(), "b");
    let up = release();
    t.dispatch(&up);
    // A pair as down, up, down, up types one scalar.
    for unit in [0xD83D, 0xDE00] {
        let down = packet(unit);
        t.dispatch(&down);
        let up = release();
        t.dispatch(&up);
    }
    assert_eq!(t.draft(), "b\u{1F600}");
    // A half followed by another key, or by a refocus, types nothing.
    let half = packet(0xD83D);
    t.dispatch(&half);
    assert!(turn::pending_half());
    t.tap(0x5A);
    assert!(!turn::pending_half());
    let low = packet(0xDE00);
    t.dispatch(&low);
    let half = packet(0xD83D);
    t.dispatch(&half);
    blur_all(&t.s);
    focus(&t.field);
    assert!(!turn::pending_half());
    let low = packet(0xDE00);
    t.dispatch(&low);
    assert_eq!(t.draft(), "b\u{1F600}z");
}

#[test]
fn a_loop_entered_with_a_field_key_held_ends_and_consumes_its_repeats() {
    let t = Typing::new(211, None, Layout::new(&LETTERS));
    let down = t.down(0x5A);
    t.dispatch(&down);
    assert_eq!(t.draft(), "z");
    let _held = Held::new(&[0x5A]);
    // SAFETY: a plain send to the test's own window, as the system's menu loop sends it.
    unsafe { SendMessageW(t.hwnd, WM_ENTERMENULOOP, Some(WPARAM(0)), Some(LPARAM(0))) };
    assert_eq!(turn::loops(), 1);
    let mut cancel = MSG::default();
    // SAFETY: a removal from this thread's queue.
    let ended = unsafe {
        PeekMessageW(
            &mut cancel,
            Some(t.hwnd),
            WM_CANCELMODE,
            WM_CANCELMODE,
            PM_REMOVE,
        )
    };
    assert!(ended.as_bool(), "the loop ends at its entry");
    // The held key's repeat is the field's, and does nothing; a new key is the loop's.
    let repeat = t.remove(WM_KEYDOWN, 0x5A, key_bits(scan(0x5A), true));
    t.dispatch(&repeat);
    let arrow = t.remove(WM_KEYDOWN, 0x28, key_bits(0x50, false));
    assert_eq!(
        arrow.message, WM_KEYDOWN,
        "a key pressed in the loop is the loop's"
    );
    // SAFETY: as above.
    unsafe { SendMessageW(t.hwnd, WM_EXITMENULOOP, Some(WPARAM(0)), Some(LPARAM(0))) };
    assert_eq!(turn::loops(), 0);
    assert_eq!(t.draft(), "z");
    // A loop whose exit never came is over once the outer loop runs again.
    // SAFETY: as above.
    unsafe { SendMessageW(t.hwnd, WM_ENTERMENULOOP, Some(WPARAM(0)), Some(LPARAM(0))) };
    turn::outer_loop();
    assert_eq!(turn::loops(), 0);
    drain_messages(t.hwnd);
}

#[test]
fn a_dead_key_pressed_in_the_field_types_nothing_and_stores_nothing() {
    let t = Typing::new(212, None, Layout::new(&LETTERS).dead(0xDE));
    t.tap(0xDE);
    assert_eq!(t.draft(), "");
    t.tap(0x5A);
    assert_eq!(t.draft(), "z", "the next key types its own text");
    assert_eq!(t.layout.stateful.get(), 0, "no stateful translation");
}

#[test]
fn a_space_that_types_another_character_still_checks_clean() {
    let mut layout = Layout::new(&LETTERS);
    layout.space = 0x17D2;
    let t = Typing::new(213, None, layout);
    t.tap(0x5A);
    assert_eq!(t.draft(), "z");
}

#[test]
fn a_foreign_dead_key_is_spent_once_and_never_composed_into_the_field() {
    let t = Typing::new(214, None, Layout::new(&LETTERS));
    t.layout.pending.set(1);
    t.tap(0x5A);
    assert_eq!(t.draft(), "z");
    assert_eq!(t.layout.stateful.get(), 1);
    // A prefix that will not clear types nothing.
    t.layout.pending.set(5);
    t.layout.stateful.set(0);
    t.tap(0x5A);
    assert_eq!(t.draft(), "z");
    assert_eq!(t.layout.stateful.get(), 2);
}

#[test]
fn a_printing_ctrl_chord_asks_the_bindings_first_and_altgr_always_types() {
    let t = Typing::new(215, None, Layout::new(&[(0xBC, "\u{17D2}"), (0x51, "@")]));
    let fired = Rc::new(Cell::new(0));
    let bound = Rc::new(Cell::new(false));
    {
        let (fired, bound) = (fired.clone(), bound.clone());
        t.s.shortcuts.borrow_mut().push(Box::new(move |event| {
            let hit = bound.get() && event.modifiers.ctrl && matches!(event.vk, 0xBC | 0x51);
            if hit {
                fired.set(fired.get() + 1);
            }
            hit
        }));
    }
    {
        let _ctrl = Held::new(&[0x11]);
        t.tap(0xBC);
        assert_eq!(t.draft(), "\u{17D2}", "nothing binds it: it types");
        bound.set(true);
        t.tap(0xBC);
        assert_eq!(t.draft(), "\u{17D2}", "a binding takes it: nothing types");
        assert_eq!(fired.get(), 1);
    }
    let _alt_graph = Held::new(&[0x11, 0x12]);
    t.tap(0x51);
    assert_eq!(t.draft(), "\u{17D2}@");
    assert_eq!(fired.get(), 1, "AltGr text never reaches the bindings");
}

#[test]
fn a_peek_makes_no_turn_and_a_claimed_message_is_never_claimed_again() {
    let t = Typing::new(216, None, Layout::new(&LETTERS));
    post(t.hwnd, WM_KEYDOWN, 0x5A, key_bits(scan(0x5A), false));
    let peeked = peek_key(t.hwnd).expect("the key");
    assert_eq!(
        (peeked.message, peeked.wParam),
        (WM_NSH_FIELDKEY, WPARAM(0))
    );
    assert_eq!(turn::stored(), None);
    let mut removed = next_key(t.hwnd).expect("the key");
    let id = turn::stored().expect("a turn");
    assert_eq!(removed.wParam, WPARAM(id as usize));
    let before = (removed.message, removed.wParam, removed.lParam);
    assert!(!turn::claim(&mut removed, true));
    assert_eq!((removed.message, removed.wParam, removed.lParam), before);
    assert_eq!(turn::stored(), Some(id));
    t.dispatch(&removed);
    assert_eq!(t.draft(), "z");
    let up = t.up(0x5A);
    t.dispatch(&up);
}

#[test]
fn a_typing_edit_goes_in_whole_or_not_at_all() {
    let short = Typing::new(217, Some(4), Layout::new(&[(0x4C, "\u{FDFA}abcd")]));
    short.tap(0x4C);
    assert_eq!(short.draft(), "", "past the limit, nothing goes in");
    drop(short);
    let full: Vec<u16> = (0..16).map(|_| u16::from(b'f')).collect();
    let layout = Layout::new(&[(0x5A, "z"), (0x4C, "\u{FDFA}abcd")]).units(0x46, full);
    let t = Typing::new(218, None, layout);
    t.tap(0x4C);
    assert_eq!(t.draft(), "\u{FDFA}abcd", "a five-unit result types whole");
    t.tap(0x46);
    assert_eq!(
        t.draft(),
        "\u{FDFA}abcd",
        "a result filling the buffer types nothing"
    );
    let three = t.remove(WM_KEYDOWN, 0x5A, key_bits(scan(0x5A), false) + 2);
    t.dispatch(&three);
    assert_eq!(
        t.draft(),
        "\u{FDFA}abcdzzz",
        "a repeat count of 3 types three copies"
    );
    let up = t.up(0x5A);
    t.dispatch(&up);
}

#[test]
fn a_field_whose_input_method_stayed_attached_types_nothing() {
    let t = Typing::new(219, None, Layout::new(&LETTERS));
    t.input.ime_off.set(false);
    t.tap(0x5A);
    assert_eq!(t.draft(), "");
}

#[test]
fn a_take_or_clear_ends_every_key_turn_of_the_field() {
    let t = Typing::new(220, None, Layout::new(&LETTERS));
    let mut log = Log::new();
    // A key removed before the clear, dispatched after it.
    t.tap(0x5A);
    let removed = t.down(0x5A);
    let state = heard(&t.s, &mut log, 220);
    assert!(WindowsEditors.clear(ticket(220, state)).is_ok());
    t.dispatch(&removed);
    assert_eq!(
        t.draft(),
        "",
        "the key removed before the clear types nothing"
    );
    let up = t.up(0x5A);
    t.dispatch(&up);
    // A key held through a take.
    let down = t.down(0x51);
    t.dispatch(&down);
    assert_eq!(t.draft(), "q");
    let state = heard(&t.s, &mut log, 220);
    assert_eq!(
        text(WindowsEditors.take(ticket(220, state))),
        Ok("q".into())
    );
    let repeat = t.remove(WM_KEYDOWN, 0x51, key_bits(scan(0x51), true));
    t.dispatch(&repeat);
    assert_eq!(
        t.draft(),
        "",
        "its repeats type nothing into the next draft"
    );
    let up = t.up(0x51);
    t.dispatch(&up);
}
