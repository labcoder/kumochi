use std::time::{Duration, Instant};

use super::*;
use crate::input::{Effect, NativeKeys};

const CTRL: u64 = 0x1;
const OPT: u64 = 0x20;
const CMD: u64 = 0x8;

fn chord(modifiers: u8) -> Chord {
    Chord::of(ShortcutChord::new(modifiers, None).expect("a valid chord")).expect("two modifiers")
}

/// Left Control and left Option: the chord these tests read unless they name another.
fn control_option() -> Chord {
    chord(1 | 4)
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether secure input is on, as `decode` takes it"
)]
fn decode(prev: Flags, raw: Raw, secure: bool) -> ([Option<Event>; 4], Flags) {
    control_option().decode(prev, raw, secure)
}

fn exact_chord(down: impl FnMut(u16) -> bool, flags: Flags) -> bool {
    control_option().exact(down, flags)
}

fn next_fire(deadline: Option<Instant>, flags: Flags, now: Instant) -> Option<Instant> {
    control_option().next_fire(deadline, flags, now)
}

fn event_time(
    event: Event,
    at: Instant,
    flags: Flags,
    queued: Option<u64>,
    read: Option<fn(Instant) -> Result<Instant, Refusal>>,
) -> EventTime {
    control_option().event_time(event, at, flags, queued, read)
}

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

/// A posted event's key, in the bank past the keyboard's.
fn posted(keycode: u16) -> Key {
    Key::Other(PhysicalKey::new(keycode + 512).expect("a posted keycode fits a slot"))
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
    let mut gesture = NativeKeys::default();
    (0u64..)
        .zip(events)
        .flat_map(|(i, &event)| gesture.handle(event, start + Duration::from_millis(10 * i)))
        .any(|effect| effect == Some(Effect::OpenInput))
}

#[test]
fn no_input_and_unchanged_flags_mean_nothing() {
    assert_eq!(run(&[], false), []);
    assert_eq!(
        decode(Flags(OPT), changed(59, OPT), false),
        ([None; 4], Flags(OPT)),
        "a chord key that reads up and stays up"
    );
}

#[test]
fn the_chords_edges_are_its_flag_bits_changes() {
    assert_eq!(
        run(&TWO_TAPS[..4], false),
        [
            edge(Key::ChordFirst, Edge::Down),
            edge(Key::ChordSecond, Edge::Down),
            edge(Key::ChordSecond, Edge::Up),
            edge(Key::ChordFirst, Edge::Up),
        ]
    );
}

#[test]
fn the_next_event_repairs_a_missed_flags_change() {
    assert_eq!(
        run(&[changed(59, CTRL), changed(60, CTRL | OPT | 0x4)], false),
        [
            edge(Key::ChordFirst, Edge::Down),
            edge(Key::ChordSecond, Edge::Down),
            edge(other(60), Edge::Down),
        ],
        "left Option's make, missed, comes before right Shift's"
    );
    assert_eq!(
        decode(Flags(CTRL | OPT), pressed(0, 0), false),
        (
            [
                Some(Event::Reset),
                Some(edge(other(0), Edge::Down)),
                None,
                None
            ],
            Flags(0)
        ),
        "a key's flags show both releases were missed, which resets before the key"
    );
}

/// One event is one key's edge. A chord key that reads up in another key's event, or goes down
/// again while it reads down, lost its release: nothing heard when it rose, so the keys reset
/// where a release would send a hold. Mutations: take any cleared bit for a release; ignore a
/// chord key's event that changes no bit; count a posted event.
#[test]
fn a_release_nothing_heard_resets_and_a_keys_own_release_is_an_edge() {
    let held = Flags(CTRL | OPT);
    for (raw, events, kept, why) in [
        (
            changed(58, 0),
            vec![Event::Reset],
            0,
            "Option's release shows Control up too",
        ),
        (
            changed(60, OPT | 0x4),
            vec![Event::Reset, edge(other(60), Edge::Down)],
            OPT | 0x4,
            "right Shift's press shows Control up",
        ),
        (
            changed(59, CTRL | OPT),
            vec![Event::Reset],
            CTRL | OPT,
            "Control goes down while it reads down",
        ),
        (
            changed(59, OPT),
            vec![edge(Key::ChordFirst, Edge::Up)],
            OPT,
            "Control's own release",
        ),
        (
            Raw::FlagsChanged {
                keycode: 59,
                flags: Flags(0),
                posted: true,
            },
            vec![],
            CTRL | OPT,
            "a posted Control says nothing of the keyboard's",
        ),
    ] {
        let (decoded, flags) = decode(held, raw, false);
        let decoded: Vec<Event> = decoded.into_iter().flatten().collect();
        assert_eq!((decoded, flags), (events, Flags(kept)), "{why}");
    }
    let (_, one_up) = decode(held, changed(59, OPT), false);
    assert_eq!(
        decode(one_up, changed(58, 0), false),
        (
            [Some(edge(Key::ChordSecond, Edge::Up)), None, None, None],
            Flags(0)
        ),
        "both keys coming up, one event each, are two releases"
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
            ([Some(edge(posted(9), Edge::Down)), None, None, None], held),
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
        ([Some(edge(posted(9), Edge::Up)), None, None, None], held)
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
                Some(edge(posted(55), Edge::Down)),
                Some(edge(posted(55), Edge::Up)),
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
            [Some(edge(Key::ChordSecond, Edge::Up)), None, None, None],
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
    let mut gesture = NativeKeys::default();
    let now = Instant::now();
    for event in cancelled {
        gesture.handle(event, now);
    }
    assert!(!gesture.live.engaged(), "right Control cancels the chord");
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

/// A posted key's edges are in a bank of their own, so a posted release never ends the keyboard's
/// press of the same key, and a posted Esc is still Esc. Mutations: no posted offset; compare
/// against Esc after the offset.
#[test]
fn a_posted_key_has_its_own_bank_and_a_posted_escape_stays_escape() {
    let up = |keycode, posted| Raw::KeyUp {
        keycode,
        flags: Flags(0),
        posted,
    };
    let down = |keycode, posted| Raw::KeyDown {
        keycode,
        repeat: false,
        flags: Flags(0),
        posted,
    };
    assert_eq!(
        run(&[down(9, false), up(9, true)], false),
        [edge(other(9), Edge::Down), edge(posted(9), Edge::Up)]
    );
    let escape = |slot| Key::Escape(PhysicalKey::new(slot).expect("Esc's slot"));
    assert_eq!(
        run(&[down(53, true), down(53, false)], false),
        [
            edge(escape(53 + 512), Edge::Down),
            edge(escape(53), Edge::Down)
        ]
    );
}

/// Mutations: treat source state 0 as the keyboard's; drop the disabled-by-user-input kind.
#[test]
fn the_taps_events_become_raw_events_and_another_source_is_posted() {
    assert_eq!(raw(0xFFFF_FFFE, || (-1, 0, 0, 0)), Some(Raw::TapDisabled));
    assert_eq!(raw(0xFFFF_FFFF, || (-1, 0, 0, 0)), Some(Raw::TapDisabled));
    assert_eq!(
        raw(10, || (9, 1, 0x100, 1)),
        Some(Raw::KeyDown {
            keycode: 9,
            repeat: true,
            flags: Flags(0x100),
            posted: false
        })
    );
    assert_eq!(
        raw(11, || (9, 0, 0, 0)),
        Some(Raw::KeyUp {
            keycode: 9,
            flags: Flags(0),
            posted: true
        }),
        "the combined session state is another process's"
    );
    assert_eq!(
        raw(12, || (59, 0, CTRL, -1)),
        Some(Raw::FlagsChanged {
            keycode: 59,
            flags: Flags(CTRL),
            posted: true
        })
    );
    assert_eq!(raw(1, || (0, 0, 0, 1)), None, "a mouse event");
    assert_eq!(raw(10, || (-1, 0, 0, 1)), None, "no keycode");
}

/// The timer waits for the deadline, and while a chord key is down ticks for the grant at most a
/// quarter second apart; at rest it never fires. Mutations: tick at rest; never tick.
#[test]
fn the_timer_ticks_only_while_a_chord_key_is_down() {
    let now = Instant::now();
    let tick = now + Duration::from_millis(250);
    let soon = now + Duration::from_millis(100);
    let late = now + Duration::from_secs(1);
    assert_eq!(next_fire(None, Flags(0), now), None);
    assert_eq!(next_fire(Some(late), Flags(0x8), now), Some(late));
    assert_eq!(next_fire(None, Flags(CTRL), now), Some(tick));
    assert_eq!(next_fire(Some(late), Flags(OPT), now), Some(tick));
    assert_eq!(next_fire(Some(soon), Flags(CTRL | OPT), now), Some(soon));
}

/// A chord key's press carries its queued tick and a release the chord keys still down; nothing
/// else carries either. Mutation: queue every event's tick.
#[test]
fn only_a_chord_key_s_press_is_queued_and_its_release_says_what_is_held() {
    let at = Instant::now();
    let time = |event, flags| event_time(event, at, Flags(flags), Some(7), Some(Ok));
    assert_eq!(
        time(edge(Key::ChordSecond, Edge::Down), OPT).queued_press,
        Some(7)
    );
    assert_eq!(time(edge(other(0), Edge::Down), 0).queued_press, None);
    assert_eq!(
        time(edge(Key::ChordSecond, Edge::Up), CTRL).queued_press,
        None
    );
    let held = time(edge(Key::ChordSecond, Edge::Up), CTRL).held;
    assert_eq!(held.0, [PhysicalKey::new(59), None, None, None]);
    assert_eq!(time(edge(other(0), Edge::Up), CTRL).held.0, [None; 4]);
    let read = time(Event::Deadline, 0).read_chord;
    assert_eq!(
        read.map(|read| read(at)),
        Some(Ok(at)),
        "the read rides along"
    );
}

/// A tap-disabled notice is decoded from its kind alone, and a kind the tap doesn't listen for is
/// nothing; neither event's fields are read. Mutation: read the fields before the kind.
#[test]
fn only_a_listened_kind_s_fields_are_read() {
    for (kind, expected) in [
        (DISABLED_BY_TIMEOUT, Some(Raw::TapDisabled)),
        (DISABLED_BY_USER_INPUT, Some(Raw::TapDisabled)),
        (14, None),
    ] {
        assert_eq!(
            raw(kind, || panic!("kind {kind:#x}'s fields were read")),
            expected
        );
    }
    assert_eq!(
        raw(KEY_DOWN, || (53, 1, CTRL, 1)),
        Some(Raw::KeyDown {
            keycode: 53,
            repeat: true,
            flags: Flags(CTRL),
            posted: false
        })
    );
}

/// A raw event and its flags print no keycode and no modifier bit. Mutation: derive `Debug`.
#[test]
fn a_raw_event_and_its_flags_print_no_key() {
    let flags = Flags(0x00DE_ADBE);
    let raws = [
        Raw::KeyDown {
            keycode: 4242,
            repeat: false,
            flags,
            posted: true,
        },
        Raw::KeyUp {
            keycode: 4242,
            flags,
            posted: false,
        },
        Raw::FlagsChanged {
            keycode: 4242,
            flags,
            posted: false,
        },
    ];
    for shown in raws
        .iter()
        .map(|raw| format!("{raw:?}"))
        .chain([format!("{flags:?}")])
    {
        for marker in ["4242", "DEADBE", "deadbe", "14593470"] {
            assert!(!shown.contains(marker), "{shown}");
        }
    }
}

/// A chord's keys come from the one sided table in its bits' order, with their Carbon modifiers,
/// and only two modifiers alone make the tap's chord. Mutations: order the keys by keycode; drop
/// a Carbon bit; accept a third modifier or a function key.
#[test]
fn a_chord_takes_its_two_keys_from_the_sided_table() {
    let keys = |chord: Chord| (chord.keys, chord.carbon());
    assert_eq!(keys(control_option()), ([(59, CTRL), (58, OPT)], 0x1800));
    assert_eq!(keys(chord(1 | 64)), ([(59, CTRL), (55, CMD)], 0x1100));
    assert_eq!(keys(chord(4 | 128)), ([(58, OPT), (54, 0x10)], 0x0900));
    assert_eq!(keys(chord(32 | 128)), ([(60, 0x4), (54, 0x10)], 0x0300));
    for (modifiers, function) in [(1 | 4 | 64, None), (1 | 4, Some(6)), (64, Some(6))] {
        let refused = ShortcutChord::new(modifiers, function).expect("a valid chord");
        assert_eq!(Chord::of(refused), None);
    }
}

/// Every saved chord has its keys' Carbon modifiers, once each whichever side. Mutations: read left
/// keys alone; stop at two keys.
#[test]
fn any_chord_has_its_carbon_modifiers_whichever_side() {
    for (modifiers, function, expected) in [
        (1, Some(6), 0x1000),
        (2, Some(6), 0x1000),
        (1 | 2, Some(6), 0x1000),
        (4 | 128, None, 0x0900),
        (32 | 64, Some(6), 0x0300),
        (1 | 4 | 64, Some(6), 0x1900),
    ] {
        let chord = ShortcutChord::new(modifiers, function).expect("a valid chord");
        assert_eq!(carbon(chord), expected, "{modifiers}");
    }
}

/// Left Control and left Command are the gesture's chord as left Control and left Option are, and
/// left Option is then another key. Mutations: keep left Option's bit in the chord; tick or
/// re-arm on it.
#[test]
fn control_and_command_are_a_chord_and_option_is_then_another_key() {
    let chord = chord(1 | 64);
    let mut flags = Flags::default();
    let mut events = Vec::new();
    for raw in [
        changed(59, CTRL),
        changed(55, CTRL | CMD),
        changed(58, CTRL | CMD | OPT),
    ] {
        let (decoded, next) = chord.decode(flags, raw, false);
        events.extend(decoded.into_iter().flatten());
        flags = next;
    }
    assert_eq!(
        events,
        [
            edge(Key::ChordFirst, Edge::Down),
            edge(Key::ChordSecond, Edge::Down),
            edge(other(58), Edge::Down),
        ]
    );
    let none = |_| false;
    assert!(chord.exact(none, Flags(CTRL | CMD)));
    assert!(chord.exact(|keycode| keycode == 55, Flags(CTRL | CMD)));
    assert!(!chord.exact(none, Flags(CTRL | OPT)));
    assert!(!chord.exact(none, Flags(CTRL | CMD | OPT)));
    assert!(!chord.exact(|keycode| keycode == 58, Flags(CTRL | CMD)));
    let now = Instant::now();
    let tick = now + Duration::from_millis(250);
    assert_eq!(chord.next_fire(None, Flags(CMD), now), Some(tick));
    assert_eq!(chord.next_fire(None, Flags(OPT), now), None);
    let up = edge(Key::ChordFirst, Edge::Up);
    let held = chord.event_time(up, now, Flags(CMD), None, None).held;
    assert_eq!(held.0, [None, PhysicalKey::new(55), None, None]);
    // The screen watch is told each chord key by the name a release holds it under.
    assert_eq!(
        chord.physical(edge(Key::ChordSecond, Edge::Down)),
        held.0[1]
    );
    assert_eq!(chord.physical(up), PhysicalKey::new(59));
    assert_eq!(chord.physical(edge(other(55), Edge::Down)), None);
    assert_eq!(chord.physical(Event::Reset), None);
}
