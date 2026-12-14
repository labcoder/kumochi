use std::time::Duration;

use super::{Focused, Seen, neutral};
use crate::input::shortcut::{Event, Key, Modifier};
use crate::input::{Edge, PhysicalKey, TalkHeld};
use crate::platform::mac_keys::{Flags, Raw};

/// A fresh event, read with the editor's window key and secure input off.
const NOW: Seen = Seen {
    front: true,
    secure: false,
    age: Some(Duration::from_millis(1)),
};

fn id(keycode: u16) -> PhysicalKey {
    PhysicalKey::new(keycode).expect("a keycode")
}

fn held<const N: usize>(keycodes: [u16; N]) -> TalkHeld<4> {
    let mut held = [None; 4];
    for (slot, keycode) in held.iter_mut().zip(keycodes) {
        *slot = Some(id(keycode));
    }
    TalkHeld(held)
}

fn key(keycode: u16, key: Key, edge: Edge, down: TalkHeld<4>) -> Event {
    Event::Key {
        id: id(keycode),
        key,
        edge,
        held: down,
    }
}

fn flags(keycode: u16, flags: u64) -> Raw {
    Raw::FlagsChanged {
        keycode,
        flags: Flags(flags),
        posted: false,
    }
}

fn press(keycode: u16, flags: u64) -> Raw {
    Raw::KeyDown {
        keycode,
        repeat: false,
        flags: Flags(flags),
        posted: false,
    }
}

fn release(keycode: u16, flags: u64) -> Raw {
    Raw::KeyUp {
        keycode,
        flags: Flags(flags),
        posted: false,
    }
}

/// An attempt that has proved neutral.
fn reading() -> Focused {
    Focused::start(|| true).0
}

/// What a reading attempt tells for `raw` alone, with `down` reading the function keys.
fn one(raw: Raw, seen: Seen, down: &[u16]) -> Option<Event> {
    reading().read(raw, seen, || true, |code| down.contains(&code))
}

/// Each sided modifier is its own key, read by its keycode and its device bit, Command as the
/// Win bits; right Option is distrusted. Mutations: swap a side; read right Option as left;
/// prove held from the event's keycode instead of the flags.
#[test]
fn sided_modifiers_are_read_by_keycode_and_device_bit_with_command_as_win() {
    let sides = [
        (59, 0x1, Modifier::LeftControl),
        (62, 0x2000, Modifier::RightControl),
        (58, 0x20, Modifier::LeftAlt),
        (56, 0x2, Modifier::LeftShift),
        (60, 0x4, Modifier::RightShift),
        (55, 0x8, Modifier::LeftWin),
        (54, 0x10, Modifier::RightWin),
    ];
    for (keycode, bit, side) in sides {
        let key_ = Key::Modifier(side);
        assert_eq!(
            one(flags(keycode, bit), NOW, &[]),
            Some(key(keycode, key_, Edge::Down, held([keycode])))
        );
        assert_eq!(
            one(flags(keycode, 0), NOW, &[]),
            Some(key(keycode, key_, Edge::Up, held([])))
        );
    }
    assert_eq!(
        one(flags(55, 0x8 | 0x1), NOW, &[]),
        Some(key(
            55,
            Key::Modifier(Modifier::LeftWin),
            Edge::Down,
            held([59, 55])
        )),
        "left Control was down already"
    );
    assert_eq!(one(flags(61, 0x40), NOW, &[]), Some(Event::Uncertain));
}

/// F1 to F20 are function keys proved down by the keyboard, any other key is `Other`, and a
/// repeat or the gesture's deadline tells nothing. Mutations: number the F-keys from 0; drop the
/// keyboard's proof; tell a repeat.
#[test]
fn function_keys_are_numbered_and_proved_by_the_keyboard() {
    for (keycode, n) in [(122, 1), (111, 12), (105, 13), (90, 20)] {
        assert_eq!(
            one(press(keycode, 0x1), NOW, &[keycode]),
            Some(key(
                keycode,
                Key::Function(n),
                Edge::Down,
                held([59, keycode])
            ))
        );
        assert_eq!(
            one(release(keycode, 0x1), NOW, &[]),
            Some(key(keycode, Key::Function(n), Edge::Up, held([59])))
        );
    }
    assert_eq!(
        one(press(0, 0), NOW, &[]),
        Some(key(0, Key::Other, Edge::Down, held([])))
    );
    let repeat = Raw::KeyDown {
        keycode: 122,
        repeat: true,
        flags: Flags(0),
        posted: false,
    };
    assert_eq!(one(repeat, NOW, &[122]), None);
    assert_eq!(one(Raw::Deadline, NOW, &[]), None);
}

/// Anything the editor can't trust ends the attempt with one `Uncertain`: Esc, another process's
/// event, a stale or unstamped key, secure input, a window no longer key, a disabled or resigned
/// tap, and a fifth key held. Mutations: let a posted event through; allow 51 ms; tell
/// `Uncertain` again.
#[test]
fn what_the_editor_cannot_trust_ends_the_attempt_once() {
    let posted = Raw::KeyDown {
        keycode: 122,
        repeat: false,
        flags: Flags(0),
        posted: true,
    };
    let at = |ms| Seen {
        age: Some(Duration::from_millis(ms)),
        ..NOW
    };
    let lost = [
        one(press(53, 0), NOW, &[]),
        one(posted, NOW, &[122]),
        one(flags(59, 0x1), at(51), &[]),
        one(flags(59, 0x1), Seen { age: None, ..NOW }, &[]),
        one(
            flags(59, 0x1),
            Seen {
                secure: true,
                ..NOW
            },
            &[],
        ),
        one(
            flags(59, 0x1),
            Seen {
                front: false,
                ..NOW
            },
            &[],
        ),
        one(Raw::TapDisabled, NOW, &[]),
        one(Raw::Lifecycle, NOW, &[]),
        one(press(122, 0x1 | 0x2000 | 0x20 | 0x2), NOW, &[122]),
    ];
    assert_eq!(lost, [Some(Event::Uncertain); 9]);
    assert_eq!(
        one(flags(59, 0x1), at(50), &[]),
        Some(key(
            59,
            Key::Modifier(Modifier::LeftControl),
            Edge::Down,
            held([59])
        ))
    );

    let mut focused = reading();
    let down = |_| false;
    assert_eq!(
        focused.read(press(53, 0), NOW, || true, down),
        Some(Event::Uncertain)
    );
    assert_eq!(focused.read(flags(59, 0x1), NOW, || true, down), None);
}

/// Before neutral is proved no key counts and Esc held on entry may still go up; the first event
/// that finds the keys neutral tells `Neutral` and the attempt reads from the next. A tap that
/// stops seeing keys ends it even then. Mutations: count keys before neutral; lose on Esc
/// before neutral.
#[test]
fn nothing_counts_until_neutral_and_esc_held_on_entry_may_go_up() {
    let (mut focused, told) = Focused::start(|| false);
    let down = |_| false;
    assert_eq!(told, None);
    assert_eq!(focused.read(flags(59, 0x1), NOW, || false, down), None);
    assert_eq!(focused.read(release(53, 0x1), NOW, || false, down), None);
    assert_eq!(
        focused.read(flags(59, 0), NOW, || true, down),
        Some(Event::Neutral)
    );
    assert_eq!(
        focused.read(flags(59, 0x1), NOW, || true, down),
        Some(key(
            59,
            Key::Modifier(Modifier::LeftControl),
            Edge::Down,
            held([59])
        ))
    );
    assert_eq!(Focused::start(|| true).1, Some(Event::Neutral));
    assert_eq!(
        Focused::start(|| false)
            .0
            .read(Raw::Lifecycle, NOW, || true, down),
        Some(Event::Uncertain)
    );
}

/// Neutral needs every modifier and key up, but not Caps Lock's latch. Mutations: ignore the
/// flags; count Caps Lock.
#[test]
fn neutral_needs_every_key_up_but_not_the_caps_lock_latch() {
    let none = |_| false;
    assert!(neutral(Flags(0), none));
    assert!(neutral(Flags(0x1_0000), none), "Caps Lock's latch");
    for bit in [0x1, 0x2000, 0x20, 0x40, 0x2, 0x4, 0x8, 0x10, 0x80_0000] {
        assert!(!neutral(Flags(bit), none), "{bit:#x}");
    }
    assert!(!neutral(Flags(0), |code| code == 0));
    assert!(!neutral(Flags(0), |code| code == 127));
}
