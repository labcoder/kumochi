use super::{Focused, Seen, neutral};
use crate::input::shortcut::{Event, Key, Modifier, Wants};
use crate::input::{Edge, PhysicalKey, TalkHeld};
use crate::platform::mac_keys::{Flags, Raw};
use kumochi_protocol::message::ShortcutChord;
use std::time::Instant;

/// One millisecond of the keyboard clock.
const MS: u64 = 1_000_000;
/// When the attempt started, on the keyboard clock.
const ORIGIN: u64 = 1_000 * MS;
/// A fresh event, stamped 100 ms into the attempt and read 1 ms later, with the editor's window
/// key and secure input off.
const NOW: Seen = Seen {
    front: true,
    secure: false,
    stamp: Some(ORIGIN + 100 * MS),
    now: ORIGIN + 101 * MS,
};
/// An event after `NOW`.
const LATER: Seen = Seen {
    stamp: Some(ORIGIN + 200 * MS),
    now: ORIGIN + 201 * MS,
    ..NOW
};

fn id(keycode: u16) -> PhysicalKey {
    PhysicalKey::new(keycode).expect("a keycode")
}

fn held<const N: usize>(keycodes: [u16; N]) -> TalkHeld {
    let mut held = [None; 4];
    for (slot, keycode) in held.iter_mut().zip(keycodes) {
        *slot = Some(id(keycode));
    }
    TalkHeld(held)
}

fn key(keycode: u16, key: Key, edge: Edge, down: TalkHeld) -> Event {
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
    Focused::start(ORIGIN, || true).0
}

#[test]
fn a_practice_deadline_needs_exact_foreground_keyboard_evidence() {
    let due = Instant::now();
    let seen = Seen { stamp: None, ..NOW };
    assert_eq!(
        reading().deadline(due, seen, || Flags(0x1), |code| [59, 97].contains(&code)),
        Some(Event::Deadline {
            due,
            held: held([59, 97])
        })
    );
    for (flags, down) in [(0x1, &[59, 97, 0][..]), (0x1, &[97]), (0x41, &[59, 97])] {
        assert_eq!(
            reading().deadline(due, seen, || Flags(flags), |code| down.contains(&code)),
            Some(Event::Uncertain)
        );
    }
    for (front, secure) in [(false, false), (true, true)] {
        assert_eq!(
            reading().deadline(
                due,
                Seen {
                    front,
                    secure,
                    ..seen
                },
                || panic!("no flags while unfocused or secure"),
                |_| panic!("no key query while unfocused or secure"),
            ),
            Some(Event::Uncertain)
        );
    }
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
/// `Uncertain` again; take a stamp from the future.
#[test]
fn what_the_editor_cannot_trust_ends_the_attempt_once() {
    let posted = Raw::KeyDown {
        keycode: 122,
        repeat: false,
        flags: Flags(0),
        posted: true,
    };
    let at = |ms| Seen {
        stamp: Some(NOW.now - ms * MS),
        ..NOW
    };
    let lost = [
        one(press(53, 0), NOW, &[]),
        one(posted, NOW, &[122]),
        one(flags(59, 0x1), at(51), &[]),
        one(flags(59, 0x1), Seen { stamp: None, ..NOW }, &[]),
        one(
            flags(59, 0x1),
            Seen {
                stamp: Some(NOW.now + 1),
                ..NOW
            },
            &[],
        ),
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
    assert_eq!(lost, [Some(Event::Uncertain); 10]);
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
    let (mut focused, told) = Focused::start(ORIGIN, || false);
    let down = |_| false;
    assert_eq!(told, None);
    assert_eq!(focused.read(flags(59, 0x1), NOW, || false, down), None);
    assert_eq!(focused.read(release(53, 0x1), NOW, || false, down), None);
    assert_eq!(
        focused.read(flags(59, 0), NOW, || true, down),
        Some(Event::Neutral)
    );
    assert_eq!(
        focused.read(flags(59, 0x1), LATER, || true, down),
        Some(key(
            59,
            Key::Modifier(Modifier::LeftControl),
            Edge::Down,
            held([59])
        ))
    );
    assert_eq!(Focused::start(ORIGIN, || true).1, Some(Event::Neutral));
    assert_eq!(
        Focused::start(ORIGIN, || false)
            .0
            .read(Raw::Lifecycle, NOW, || true, down),
        Some(Event::Uncertain)
    );
}

/// A key the keyboard stamped at or before the attempt started reading was pressed for something
/// else and ends it, as Windows refuses one queued before its generation; reading starts again at
/// the neutral proof. Mutations: drop the origin check; keep the start as the origin at neutral.
#[test]
fn a_key_stamped_before_the_attempt_read_ends_it() {
    let left_control = Some(key(
        59,
        Key::Modifier(Modifier::LeftControl),
        Edge::Down,
        held([59]),
    ));
    let stamped = |stamp| Seen {
        stamp: Some(stamp),
        now: stamp + MS,
        ..NOW
    };
    assert_eq!(one(flags(59, 0x1), stamped(ORIGIN + 1), &[]), left_control);
    assert_eq!(
        one(flags(59, 0x1), stamped(ORIGIN), &[]),
        Some(Event::Uncertain)
    );

    let down = |_| false;
    let (mut focused, _) = Focused::start(ORIGIN, || false);
    assert_eq!(
        focused.read(flags(59, 0), NOW, || true, down),
        Some(Event::Neutral)
    );
    assert_eq!(
        focused.read(flags(59, 0x1), stamped(NOW.now), || true, down),
        Some(Event::Uncertain),
        "pressed before the neutral proof was read"
    );
    let (mut focused, _) = Focused::start(ORIGIN, || false);
    focused.read(flags(59, 0), NOW, || true, down);
    assert_eq!(
        focused.read(flags(59, 0x1), stamped(NOW.now + 1), || true, down),
        left_control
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

const LEFT_CONTROL: Key = Key::Modifier(Modifier::LeftControl);
const F6: Key = Key::Function(6);
const F6_CODE: u16 = 97;
/// Every key, as while the chord is down.
const ALL: Wants = Wants::Keys(None);

/// Left Control+F6 heard from any app, reading since `ORIGIN`.
fn live() -> Focused {
    let mut live = Focused::live(ShortcutChord::new(1, Some(6)).expect("a chord"));
    let start = Seen {
        stamp: None,
        now: ORIGIN,
        ..NOW
    };
    assert_eq!(live.rearm(start, || true), Some(Event::Neutral));
    live
}

/// The saved chord hears its own keys alone while none is down, and any other key ends it once one
/// is; it hears nothing while it waits for neutral. A chord key counts however late the tap reads
/// it. Mutations: tell every key while idle; ignore others while held; keep the editor's 50 ms.
#[test]
fn the_saved_chord_hears_only_its_own_keys_until_one_is_down() {
    let none = |_: u16| false;
    let mut live = live();
    assert_eq!(
        live.hear(press(0, 0), NOW, Wants::Chord, |code| code == 0),
        None
    );
    assert_eq!(live.hear(press(53, 0), NOW, Wants::Chord, none), None);
    assert_eq!(live.hear(flags(61, 0x40), NOW, Wants::Chord, none), None);
    assert_eq!(live.hear(flags(59, 0x1), NOW, Wants::Neutral, none), None);
    let late = Seen {
        now: NOW.now + 900 * MS,
        ..NOW
    };
    assert_eq!(
        live.hear(flags(59, 0x1), late, Wants::Chord, |code| code == 59),
        Some(key(59, LEFT_CONTROL, Edge::Down, held([59])))
    );
    for other in [press(0, 0x1), press(53, 0x1), flags(61, 0x41)] {
        assert_eq!(live.hear(other, LATER, ALL, none), Some(Event::Uncertain));
    }
    let hidden = Seen {
        secure: true,
        ..LATER
    };
    assert_eq!(
        live.hear(flags(59, 0x1), hidden, Wants::Chord, none),
        Some(Event::Uncertain)
    );
}

/// With both keys pressed or released at once the keyboard is already ahead of the first event: a
/// press may find the other chord key down, and a release may find it up, but a press with any
/// key outside the chord down is refused. Mutations: need the exact keys on a press; prove a
/// release's function key by the keyboard; allow any key.
#[test]
fn both_chord_keys_may_change_in_the_same_instant() {
    let mut live = live();
    let both = |code: u16| [59, F6_CODE].contains(&code);
    assert_eq!(
        live.hear(flags(59, 0x1), NOW, Wants::Chord, both),
        Some(key(59, LEFT_CONTROL, Edge::Down, held([59])))
    );
    assert_eq!(
        live.hear(press(F6_CODE, 0x1), LATER, ALL, both),
        Some(key(F6_CODE, F6, Edge::Down, held([59, F6_CODE])))
    );
    assert_eq!(
        live.hear(flags(59, 0), LATER, ALL, |_| false),
        Some(key(59, LEFT_CONTROL, Edge::Up, held([F6_CODE])))
    );
    assert_eq!(
        live.hear(release(F6_CODE, 0), LATER, ALL, |_| false),
        Some(key(F6_CODE, F6, Edge::Up, held([])))
    );
    assert_eq!(
        self::live().hear(flags(59, 0x1), NOW, Wants::Chord, |code| [59, 0]
            .contains(&code)),
        Some(Event::Uncertain)
    );
}

/// A saved chord's key that goes down again with no release between lost that release. The
/// gesture ends there: taken for a repeat, the key's next release would send what the microphone
/// heard in between. Mutation: tell the second press as the key's.
#[test]
fn a_saved_chord_key_pressed_again_without_its_release_ends_the_gesture() {
    let both = |code: u16| [59, F6_CODE].contains(&code);
    let mut live = live();
    live.hear(flags(59, 0x1), NOW, Wants::Chord, both);
    assert_eq!(
        live.hear(press(F6_CODE, 0x1), LATER, ALL, both),
        Some(key(F6_CODE, F6, Edge::Down, held([59, F6_CODE])))
    );
    assert_eq!(
        live.hear(press(F6_CODE, 0x1), LATER, ALL, both),
        Some(Event::Uncertain),
        "the function key"
    );
    let mut live = self::live();
    live.hear(flags(59, 0x1), NOW, Wants::Chord, both);
    assert_eq!(
        live.hear(flags(59, 0x1), LATER, ALL, both),
        Some(Event::Uncertain),
        "the modifier"
    );
}

/// An autorepeat of a held chord key still tells nothing, and the key's release after it is still
/// its release. Mutation: end the gesture on any second down.
#[test]
fn an_autorepeat_of_a_saved_chord_key_tells_nothing() {
    let both = |code: u16| [59, F6_CODE].contains(&code);
    let mut live = live();
    live.hear(flags(59, 0x1), NOW, Wants::Chord, both);
    live.hear(press(F6_CODE, 0x1), LATER, ALL, both);
    let repeat = Raw::KeyDown {
        keycode: F6_CODE,
        repeat: true,
        flags: Flags(0x1),
        posted: false,
    };
    assert_eq!(live.hear(repeat, LATER, ALL, both), None);
    assert_eq!(
        live.hear(release(F6_CODE, 0x1), LATER, ALL, |code| code == 59),
        Some(key(F6_CODE, F6, Edge::Up, held([59])))
    );
}

/// fn may be down beside a chord with a function key, which a Mac keyboard can need it for, and
/// beside no other. Mutations: refuse fn always; allow it always.
#[test]
fn fn_may_be_down_only_beside_a_chord_with_a_function_key() {
    let fn_and = |code| move |down: u16| [63, code].contains(&down);
    let fn_flag = 0x80_0000;
    assert_eq!(
        live().hear(flags(59, 0x1 | fn_flag), NOW, Wants::Chord, fn_and(59)),
        Some(key(59, LEFT_CONTROL, Edge::Down, held([59])))
    );
    let mut modifiers = Focused::live(ShortcutChord::new(1 | 4, None).expect("a chord"));
    let start = Seen {
        stamp: None,
        now: ORIGIN,
        ..NOW
    };
    modifiers.rearm(start, || true);
    assert_eq!(
        modifiers.hear(flags(59, 0x1 | fn_flag), NOW, Wants::Chord, fn_and(59)),
        Some(Event::Uncertain)
    );
}

/// The saved chord starts over only at a proved neutral with nothing hidden, and a key stamped at
/// or before the event that proved it doesn't count. Mutations: rearm without the proof; rearm
/// under secure input; keep the old origin.
#[test]
fn the_saved_chord_starts_over_only_after_a_proved_neutral() {
    let mut live = live();
    assert_eq!(live.rearm(LATER, || false), None);
    let hidden = Seen {
        secure: true,
        ..LATER
    };
    assert_eq!(live.rearm(hidden, || true), None);
    assert_eq!(live.rearm(LATER, || true), Some(Event::Neutral));
    let down = |code| code == 59;
    assert_eq!(
        live.hear(flags(59, 0x1), LATER, Wants::Chord, down),
        Some(Event::Uncertain)
    );
}

/// Practice reads its chord's keys changing in the same instant as the saved chord does, where an
/// entry being set needs the keyboard to bear each one out. Mutation: practise without the chord.
#[test]
fn practice_allows_both_keys_to_change_in_the_same_instant() {
    let chord = ShortcutChord::new(1, Some(6)).ok();
    let read = |chord, raw, down: &[u16]| {
        let mut focused = reading().practising(chord);
        focused.read(
            press(F6_CODE, 0x1),
            NOW,
            || true,
            |code| [59, F6_CODE].contains(&code),
        );
        focused.read(raw, LATER, || true, |code| down.contains(&code))
    };
    let control_up = flags(59, 0);
    assert_eq!(
        read(chord, control_up, &[]),
        Some(key(59, LEFT_CONTROL, Edge::Up, held([F6_CODE])))
    );
    assert_eq!(
        read(None, control_up, &[]),
        Some(key(59, LEFT_CONTROL, Edge::Up, held([])))
    );
}

/// fn pressed or down beside a chord with no function key is another key, at a press or a release,
/// and so is any other key still down at a release. Mutations: skip fn's own event for every
/// chord; check other keys only at a press.
#[test]
fn another_key_at_a_release_cancels_and_fn_is_one_without_a_function_key() {
    let mut modifiers = Focused::live(ShortcutChord::new(1 | 4, None).expect("a chord"));
    let start = Seen { now: ORIGIN, ..NOW };
    modifiers.rearm(start, || true);
    let fn_flag = 0x80_0000;
    let pressed = flags(63, 0x1 | 0x20 | fn_flag);
    assert_eq!(
        modifiers.hear(pressed, NOW, ALL, |_| true),
        Some(Event::Uncertain)
    );
    assert_eq!(live().hear(pressed, NOW, ALL, |_| true), None);
    let released = flags(59, 0x20 | fn_flag);
    assert_eq!(
        modifiers.hear(released, NOW, ALL, |code| [58, 63].contains(&code)),
        Some(Event::Uncertain)
    );
    assert_eq!(
        live().hear(release(F6_CODE, 0x1), NOW, ALL, |code| [59, 0]
            .contains(&code)),
        Some(Event::Uncertain)
    );
}

/// Ordinary typing reads no key state while the saved chord is idle. Mutation: decode the key
/// before asking whose it is.
#[test]
fn another_key_reads_no_key_state_while_the_saved_chord_is_idle() {
    for raw in [press(0, 0), release(0, 0), press(122, 0), flags(56, 0x2)] {
        let told = live().hear(raw, NOW, Wants::Chord, |_| panic!("no key-state read"));
        assert_eq!(told, None);
    }
}

/// Keys pressed before the chord was proved neutral don't count, however late the tap reads them
/// or an older event asks for the proof. Mutation: start from the asking event's stamp.
#[test]
fn keys_still_waiting_when_neutral_is_proved_never_count() {
    let mut live = live();
    let asked = Seen {
        stamp: Some(ORIGIN + 10 * MS),
        ..LATER
    };
    assert_eq!(live.rearm(asked, || true), Some(Event::Neutral));
    let waiting = Seen {
        stamp: NOW.stamp,
        now: LATER.now + MS,
        ..NOW
    };
    assert_eq!(
        live.hear(flags(59, 0x1), waiting, Wants::Chord, |_| false),
        Some(Event::Uncertain)
    );
    let fresh = Seen {
        stamp: Some(LATER.now + MS),
        ..waiting
    };
    assert_eq!(
        live.hear(flags(59, 0x1), fresh, Wants::Chord, |code| code == 59),
        Some(key(59, LEFT_CONTROL, Edge::Down, held([59])))
    );
}

/// The saved chord's deadline tells which of its keys are still down, since a release may still
/// wait for the tap; another key, or keys that may be hidden, end it. Mutations: end it as an
/// editor's; let another key by; read hidden keys.
#[test]
fn a_saved_chord_s_deadline_tells_its_keys_still_down() {
    let due = Instant::now();
    let read = |seen, flags, down: &[u16]| {
        live().deadline(due, seen, || Flags(flags), |code| down.contains(&code))
    };
    for (flags, down, still) in [
        (0x1, &[59, F6_CODE][..], held([59, F6_CODE])),
        (0x1, &[59], held([59])),
        (0x1, &[], held([])),
        (0, &[F6_CODE], held([F6_CODE])),
        (0, &[], held([])),
    ] {
        let told = Event::Deadline { due, held: still };
        assert_eq!(read(LATER, flags, down), Some(told));
    }
    let hidden = Seen {
        secure: true,
        ..LATER
    };
    for (seen, flags, down) in [
        (LATER, 0x1, &[59, F6_CODE, 0][..]),
        (LATER, 0x41, &[59, 61, F6_CODE]),
        (hidden, 0x1, &[59, F6_CODE]),
    ] {
        assert_eq!(read(seen, flags, down), Some(Event::Uncertain));
    }
}
