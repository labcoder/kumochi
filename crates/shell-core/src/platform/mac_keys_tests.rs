use std::time::{Duration, Instant};

use super::*;
use crate::input::{Effect, Gesture};

const CTRL: u64 = 0x1;
const OPT: u64 = 0x20;

fn changed(keycode: u16, bits: u64) -> Raw {
    Raw::FlagsChanged {
        keycode,
        flags: Flags(bits),
        posted: false,
    }
}

fn pressed(keycode: u16, bits: u64) -> Raw {
    Raw::KeyDown {
        keycode,
        repeat: false,
        flags: Flags(bits),
        posted: false,
    }
}

fn other(keycode: u16) -> Key {
    Key::Other(PhysicalKey::new(keycode).expect("a Mac keycode fits a slot"))
}

fn edge(key: Key, edge: Edge) -> Event {
    Event::Key { key, edge }
}

/// Every event `raws` decode to, in order, from no flags.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether secure input is on, as `decode` takes it"
)]
fn run(raws: &[Raw], secure: bool) -> Vec<Event> {
    let mut flags = Flags::default();
    let mut events = Vec::new();
    for &raw in raws {
        let (decoded, next) = decode(flags, raw, secure);
        events.extend(decoded.into_iter().flatten());
        flags = next;
    }
    events
}

/// The chord tapped twice, its keys a few milliseconds apart.
const TWO_TAPS: [Raw; 8] = [
    Raw::FlagsChanged {
        keycode: 59,
        flags: Flags(CTRL),
        posted: false,
    },
    Raw::FlagsChanged {
        keycode: 58,
        flags: Flags(CTRL | OPT),
        posted: false,
    },
    Raw::FlagsChanged {
        keycode: 58,
        flags: Flags(CTRL),
        posted: false,
    },
    Raw::FlagsChanged {
        keycode: 59,
        flags: Flags(0),
        posted: false,
    },
    Raw::FlagsChanged {
        keycode: 59,
        flags: Flags(CTRL),
        posted: false,
    },
    Raw::FlagsChanged {
        keycode: 58,
        flags: Flags(CTRL | OPT),
        posted: false,
    },
    Raw::FlagsChanged {
        keycode: 58,
        flags: Flags(CTRL),
        posted: false,
    },
    Raw::FlagsChanged {
        keycode: 59,
        flags: Flags(0),
        posted: false,
    },
];

/// Whether `events`, 10 ms apart, open input through the shared gesture.
fn opens(events: &[Event]) -> bool {
    let start = Instant::now();
    let mut gesture = Gesture::default();
    (0u64..)
        .zip(events)
        .flat_map(|(i, &event)| gesture.handle(event, start + Duration::from_millis(10 * i)))
        .any(|effect| effect == Some(Effect::OpenInput))
}

#[test]
fn no_input_and_unchanged_flags_mean_nothing() {
    assert_eq!(run(&[], false), []);
    assert_eq!(
        decode(Flags(CTRL), changed(59, CTRL), false),
        ([None; 4], Flags(CTRL))
    );
}

#[test]
fn the_chords_edges_are_its_flag_bits_changes() {
    assert_eq!(
        run(&TWO_TAPS[..4], false),
        [
            edge(Key::LeftControl, Edge::Down),
            edge(Key::LeftAlt, Edge::Down),
            edge(Key::LeftAlt, Edge::Up),
            edge(Key::LeftControl, Edge::Up),
        ]
    );
}

#[test]
fn the_next_event_repairs_a_missed_flags_change() {
    assert_eq!(
        run(&[changed(59, CTRL), changed(60, CTRL | OPT | 0x4)], false),
        [
            edge(Key::LeftControl, Edge::Down),
            edge(Key::LeftAlt, Edge::Down),
            edge(other(60), Edge::Down),
        ],
        "left Option's make, missed, comes before right Shift's"
    );
    assert_eq!(
        decode(Flags(CTRL | OPT), pressed(0, 0), false),
        (
            [
                Some(edge(Key::LeftControl, Edge::Up)),
                Some(edge(Key::LeftAlt, Edge::Up)),
                Some(edge(other(0), Edge::Down)),
                None
            ],
            Flags(0)
        ),
        "a key's flags end both missed releases before the key"
    );
}

/// Mutation: diff a posted event's flags.
#[test]
fn a_posted_event_gives_only_its_own_keys_and_keeps_the_keyboards_flags() {
    let held = Flags(CTRL | OPT);
    let paste = Raw::KeyDown {
        keycode: 9,
        repeat: false,
        flags: Flags(0x10_0000),
        posted: true,
    };
    for secure in [false, true] {
        assert_eq!(
            decode(held, paste, secure),
            ([Some(edge(other(9), Edge::Down)), None, None, None], held),
            "a posted Cmd+V cancels as a key and releases nothing"
        );
    }
    let released = Raw::KeyUp {
        keycode: 9,
        flags: Flags(0),
        posted: true,
    };
    assert_eq!(
        decode(held, released, false),
        ([Some(edge(other(9), Edge::Up)), None, None, None], held)
    );
    let command = Raw::FlagsChanged {
        keycode: 55,
        flags: Flags(0x10_0000),
        posted: true,
    };
    assert_eq!(
        decode(held, command, false),
        (
            [
                Some(edge(other(55), Edge::Down)),
                Some(edge(other(55), Edge::Up)),
                None,
                None
            ],
            held
        ),
        "a posted modifier has no side bit to read, so it goes down and up"
    );
    let control = Raw::FlagsChanged {
        keycode: 59,
        flags: Flags(0),
        posted: true,
    };
    assert_eq!(decode(held, control, true), ([None; 4], held));
    assert_eq!(
        decode(held, changed(58, CTRL), false),
        (
            [Some(edge(Key::LeftAlt, Edge::Up)), None, None, None],
            Flags(CTRL)
        ),
        "the keyboard's next change still diffs against its own flags"
    );
}

/// Mutation: make right Control one of the chord's keys.
#[test]
fn right_control_right_option_fn_and_caps_lock_are_other_keys() {
    let cases = [
        (
            changed(62, CTRL | 0x2000),
            vec![edge(other(62), Edge::Down)],
        ),
        (changed(61, CTRL | 0x40), vec![edge(other(61), Edge::Down)]),
        (
            changed(63, CTRL | 0x80_0000),
            vec![edge(other(63), Edge::Down)],
        ),
        (
            changed(57, CTRL | 0x1_0000),
            vec![edge(other(57), Edge::Down), edge(other(57), Edge::Up)],
        ),
    ];
    for (raw, expected) in cases {
        assert_eq!(run(&[changed(59, CTRL), raw], false)[1..], expected);
    }
    assert_eq!(
        decode(Flags(CTRL | 0x2000), changed(62, CTRL), false).0,
        [Some(edge(other(62), Edge::Up)), None, None, None],
        "right Control's own bit gives its release"
    );
    let cancelled = run(&[changed(59, CTRL), changed(62, CTRL | 0x2000)], false);
    let mut gesture = Gesture::default();
    let now = Instant::now();
    for event in cancelled {
        gesture.handle(event, now);
    }
    assert!(!gesture.engaged(), "right Control cancels the chord");
}

/// Mutation: let an autorepeat through as a press.
#[test]
fn an_autorepeat_is_no_edge() {
    let repeat = |keycode| Raw::KeyDown {
        keycode,
        repeat: true,
        flags: Flags(0),
        posted: false,
    };
    assert_eq!(decode(Flags(0), repeat(0), false), ([None; 4], Flags(0)));
    assert_eq!(decode(Flags(0), repeat(53), false), ([None; 4], Flags(0)));
}

#[test]
fn escape_has_its_own_slot_and_a_release_before_its_press_passes_through() {
    let escape = Key::Escape(PhysicalKey::new(53).expect("Escape's keycode fits a slot"));
    assert_eq!(
        run(
            &[
                Raw::KeyUp {
                    keycode: 0,
                    flags: Flags(0),
                    posted: false,
                },
                changed(58, 0),
                pressed(53, 0),
                Raw::KeyUp {
                    keycode: 53,
                    flags: Flags(0),
                    posted: false,
                },
            ],
            false
        ),
        [
            edge(other(0), Edge::Up),
            edge(escape, Edge::Down),
            edge(escape, Edge::Up),
        ],
        "a release never seen down passes; left Option's release with its bit already clear is nothing"
    );
}

#[test]
fn a_disabled_tap_and_sleep_reset_and_keep_the_flags() {
    for raw in [Raw::TapDisabled, Raw::Lifecycle] {
        for secure in [false, true] {
            assert_eq!(
                decode(Flags(CTRL), raw, secure),
                ([Some(Event::Reset), None, None, None], Flags(CTRL))
            );
        }
    }
}

/// Mutation: drop the secure input branch.
#[test]
fn under_secure_input_the_chords_edges_and_deadline_reset_and_other_keys_pass() {
    assert_eq!(
        decode(Flags(0), changed(59, CTRL), true),
        ([Some(Event::Reset), None, None, None], Flags(CTRL)),
        "at the make"
    );
    assert_eq!(
        decode(Flags(0), changed(60, CTRL | OPT | 0x4), true).0,
        [
            Some(Event::Reset),
            Some(edge(other(60), Edge::Down)),
            None,
            None
        ],
        "two edges at once reset once, and right Shift still goes down"
    );
    assert_eq!(
        decode(Flags(CTRL | OPT), Raw::Deadline, true),
        ([Some(Event::Reset), None, None, None], Flags(CTRL | OPT)),
        "at the deadline"
    );
    assert_eq!(
        decode(Flags(CTRL | OPT), Raw::Deadline, false).0,
        [Some(Event::Deadline), None, None, None]
    );
    assert_eq!(
        decode(Flags(CTRL | OPT), pressed(0, CTRL | OPT), true).0,
        [Some(edge(other(0), Edge::Down)), None, None, None],
        "a plain key during it"
    );
}

#[test]
fn under_secure_input_a_double_tap_opens_nothing() {
    let plain = run(&TWO_TAPS, false);
    assert!(opens(&plain), "the same taps open input without it");
    let secure = run(&TWO_TAPS, true);
    assert_eq!(secure, [Event::Reset; 8]);
    assert!(!opens(&secure));
}

/// Mutation: accept the chord with another modifier's bit set.
#[test]
fn the_exact_chord_is_left_control_and_left_option_alone() {
    let none = |_| false;
    assert!(exact_chord(none, Flags(CTRL | OPT)));
    assert!(
        exact_chord(|keycode| keycode == 59 || keycode == 58, Flags(CTRL | OPT)),
        "the chord's own keys may read down"
    );
    assert!(
        exact_chord(none, Flags(CTRL | OPT | 0x1_0000)),
        "Caps Lock's light is no key down"
    );
    assert!(!exact_chord(none, Flags(CTRL)));
    assert!(!exact_chord(none, Flags(OPT)));
    for bit in [0x2000, 0x40, 0x2, 0x4, 0x8, 0x10, 0x80_0000] {
        assert!(!exact_chord(none, Flags(CTRL | OPT | bit)), "{bit:#x}");
    }
    assert!(!exact_chord(|keycode| keycode == 0, Flags(CTRL | OPT)));
    assert!(!exact_chord(|keycode| keycode == 127, Flags(CTRL | OPT)));
}
