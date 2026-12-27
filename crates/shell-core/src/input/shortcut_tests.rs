use super::capture::{Capture, Outcome};
use super::{Event, Key, Live, Modifier, Practice, Practiced, Reduction, Shortcut, Wants};
use crate::input::{Edge, Effect, NativeKeys, PhysicalKey, TalkHeld};
use kumochi_protocol::message::ShortcutChord;
use std::time::{Duration, Instant};

const CTRL: Key = Key::Modifier(Modifier::LeftControl);
const ALT: Key = Key::Modifier(Modifier::LeftAlt);
const WIN: Key = Key::Modifier(Modifier::RightWin);
const F6: Key = Key::Function(6);
const NO_EFFECTS: [Option<Effect>; 3] = [None; 3];
const LISTENING: [Option<Effect>; 3] = [Some(Effect::Listening), None, None];
const RESTING: [Option<Effect>; 3] = [Some(Effect::Resting), None, None];
const HOLD_END: [Option<Effect>; 3] = [Some(Effect::HoldEnded), Some(Effect::Resting), None];
const HOLD_ON_RELEASE: [Option<Effect>; 3] = [
    Some(Effect::HoldStarted),
    Some(Effect::HoldEnded),
    Some(Effect::Resting),
];

fn id(n: u16) -> PhysicalKey {
    PhysicalKey::new(n).unwrap()
}

fn held(keys: &[u16]) -> TalkHeld {
    let mut slots = [None; 4];
    for (slot, key) in slots.iter_mut().zip(keys) {
        *slot = Some(id(*key));
    }
    TalkHeld(slots)
}

fn key(key: Key, owner: u16, edge: Edge, down: &[u16]) -> Event {
    Event::Key {
        id: id(owner),
        key,
        edge,
        held: held(down),
    }
}

fn at(t: Instant, ms: u64) -> Instant {
    t + Duration::from_millis(ms)
}

fn armed(chord: ShortcutChord, t: Instant) -> Shortcut {
    let mut shortcut = Shortcut::new(chord, 1);
    assert_eq!(shortcut.reduce(1, Event::Neutral, t), Reduction::default());
    shortcut
}

fn ctrl_f6(t: Instant) -> Shortcut {
    let mut shortcut = armed(ShortcutChord::new(1, Some(6)).unwrap(), t);
    assert_eq!(
        shortcut.reduce(1, key(CTRL, 1, Edge::Down, &[1]), t),
        Reduction::default()
    );
    assert_eq!(
        shortcut
            .reduce(1, key(F6, 2, Edge::Down, &[2, 1]), t)
            .effects,
        LISTENING
    );
    shortcut
}

#[test]
fn capture_waits_for_every_release_and_does_not_count_repeats() {
    let mut capture = Capture::default();
    for (event, outcome) in [
        (key(CTRL, 1, Edge::Down, &[1]), None),
        (Event::Neutral, None),
        (key(CTRL, 1, Edge::Down, &[1]), None),
        (key(F6, 2, Edge::Down, &[1, 2]), None),
        (key(F6, 2, Edge::Down, &[1, 2]), None),
        (key(CTRL, 1, Edge::Up, &[2]), None),
        (
            key(F6, 2, Edge::Up, &[]),
            Some(Outcome::Accepted(ShortcutChord::new(1, Some(6)).unwrap())),
        ),
        (Event::Uncertain, None),
    ] {
        assert_eq!(capture.observe(event), outcome);
    }
}

#[test]
fn capture_refuses_the_final_combination_and_stays_refused() {
    let shift = Key::Modifier(Modifier::LeftShift);
    for edges in [
        &[key(CTRL, 1, Edge::Down, &[1]), key(CTRL, 1, Edge::Up, &[])][..],
        &[
            key(CTRL, 1, Edge::Down, &[1]),
            key(ALT, 2, Edge::Down, &[1, 2]),
            key(shift, 3, Edge::Down, &[1, 2, 3]),
            key(shift, 3, Edge::Up, &[1, 2]),
        ],
        &[
            key(CTRL, 1, Edge::Down, &[1]),
            key(Key::Other, 2, Edge::Down, &[1, 2]),
        ],
        &[
            key(CTRL, 1, Edge::Down, &[1]),
            key(CTRL, 513, Edge::Up, &[1]),
        ],
        &[
            key(CTRL, 1, Edge::Down, &[1]),
            key(ALT, 2, Edge::Down, &[1]),
        ],
    ] {
        let mut capture = Capture::default();
        assert_eq!(capture.observe(Event::Neutral), None);
        for (index, &event) in edges.iter().enumerate() {
            let refused = (index + 1 == edges.len()).then_some(Outcome::Refused);
            assert_eq!(capture.observe(event), refused);
        }
        assert_eq!(capture.observe(Event::Neutral), None);
        assert_eq!(capture.observe(key(CTRL, 1, Edge::Down, &[1])), None);
        assert_eq!(capture.observe(key(ALT, 2, Edge::Down, &[1, 2])), None);
        assert_eq!(capture.observe(key(CTRL, 1, Edge::Up, &[2])), None);
        assert_eq!(capture.observe(key(ALT, 2, Edge::Up, &[])), None);
    }
}

#[test]
fn capture_coverage_loss_discards_even_a_frozen_candidate() {
    let mut capture = Capture::default();
    for event in [
        Event::Neutral,
        key(CTRL, 1, Edge::Down, &[1]),
        key(ALT, 2, Edge::Down, &[1, 2]),
        key(ALT, 2, Edge::Up, &[1]),
    ] {
        assert_eq!(capture.observe(event), None);
    }
    assert_eq!(capture.observe(Event::Uncertain), Some(Outcome::Cancelled));
    assert_eq!(capture.observe(key(CTRL, 1, Edge::Up, &[])), None);
}

#[test]
fn practice_acknowledges_a_proven_hold_before_any_release() {
    let t = Instant::now();
    let mut practice = Practice::new(ShortcutChord::new(1, Some(6)).unwrap());
    assert_eq!(practice.observe(Event::Neutral, t), None);
    assert_eq!(practice.observe(key(CTRL, 1, Edge::Down, &[1]), t), None);
    assert_eq!(practice.observe(key(F6, 2, Edge::Down, &[1, 2]), t), None);
    let due = at(t, 300);
    let proof = Event::Deadline {
        due,
        held: held(&[1, 2]),
    };
    assert_eq!(practice.deadline(), Some(due));
    assert_eq!(practice.observe(proof, at(t, 299)), None);
    assert_eq!(practice.observe(proof, due), Some(Practiced::HoldDetected));
    assert_eq!(practice.deadline(), None);
    assert_eq!(practice.observe(proof, at(t, 301)), None);
    assert_eq!(
        practice.observe(key(F6, 2, Edge::Up, &[1]), at(t, 301)),
        None
    );
    assert_eq!(
        practice.observe(key(CTRL, 1, Edge::Up, &[]), at(t, 302)),
        Some(Practiced::Held)
    );
}

#[test]
fn practice_cancels_even_after_acknowledging_a_hold() {
    let t = Instant::now();
    let mut practice = Practice::new(ShortcutChord::new(1, Some(6)).unwrap());
    let due = at(t, 300);
    for (event, time, outcome) in [
        (Event::Neutral, t, None),
        (key(CTRL, 1, Edge::Down, &[1]), t, None),
        (key(F6, 2, Edge::Down, &[1, 2]), t, None),
        (
            Event::Deadline {
                due,
                held: held(&[1, 2]),
            },
            due,
            Some(Practiced::HoldDetected),
        ),
        (Event::Uncertain, at(t, 301), Some(Practiced::Cancelled)),
        (key(F6, 2, Edge::Up, &[1]), at(t, 302), None),
        (key(CTRL, 1, Edge::Up, &[]), at(t, 303), None),
    ] {
        assert_eq!(practice.observe(event, time), outcome);
    }
}

#[test]
fn practice_reports_only_completed_gestures_and_never_a_cancelled_hold() {
    let t = Instant::now();
    let mut practice = Practice::new(ShortcutChord::new(1, Some(6)).unwrap());
    for (event, ms, result) in [
        (Event::Neutral, 0, None),
        (key(CTRL, 1, Edge::Down, &[1]), 1, None),
        (key(F6, 2, Edge::Down, &[1, 2]), 2, None),
        (key(F6, 2, Edge::Up, &[1]), 302, None),
        (Event::Uncertain, 310, Some(Practiced::Cancelled)),
        (key(CTRL, 1, Edge::Up, &[]), 311, None),
    ] {
        assert_eq!(practice.observe(event, at(t, ms)), result);
    }

    for (release, second, expected) in [
        (302, false, Practiced::Held),
        (50, true, Practiced::DoubleTap),
    ] {
        let mut practice = Practice::new(ShortcutChord::new(1, Some(6)).unwrap());
        assert_eq!(practice.observe(Event::Neutral, t), None);
        for pass in 0..=u64::from(second) {
            let start = pass * 100;
            let end = start + release;
            for (event, ms, result) in [
                (key(CTRL, 1, Edge::Down, &[1]), start + 1, None),
                (key(F6, 2, Edge::Down, &[1, 2]), start + 2, None),
                (key(F6, 2, Edge::Up, &[1]), end, None),
                (
                    key(CTRL, 1, Edge::Up, &[]),
                    end + 1,
                    (pass == u64::from(second)).then_some(expected),
                ),
            ] {
                assert_eq!(practice.observe(event, at(t, ms)), result);
            }
        }
    }
}

#[test]
fn custom_release_at_299_is_a_tap_but_300_starts_and_ends_the_hold() {
    let t = Instant::now();
    for (ms, effects) in [(299, RESTING), (300, HOLD_ON_RELEASE)] {
        let mut shortcut = ctrl_f6(t);
        assert_eq!(shortcut.deadline(), Some(at(t, 300)));
        assert_eq!(
            shortcut.reduce(1, key(F6, 2, Edge::Up, &[1]), at(t, ms)),
            Reduction {
                effects,
                ..Reduction::default()
            }
        );
    }
}

#[test]
fn only_a_fresh_trigger_starts_the_exact_custom_chord() {
    let t = Instant::now();
    let chord = ShortcutChord::new(1 | 4, Some(6)).unwrap();
    let mut early = armed(chord, t);
    let rejected = early.reduce(1, key(F6, 3, Edge::Down, &[3]), t);
    assert!(rejected.cancelled);
    assert_eq!(rejected.effects, NO_EFFECTS);
    assert_eq!(early.deadline(), None);

    for order in [[(CTRL, 1), (ALT, 2)], [(ALT, 2), (CTRL, 1)]] {
        let mut shortcut = armed(chord, t);
        let mut press = |event, ms| shortcut.reduce(1, event, at(t, ms));
        assert_eq!(
            press(key(order[0].0, order[0].1, Edge::Down, &[order[0].1]), 0).effects,
            NO_EFFECTS
        );
        assert_eq!(
            press(key(order[1].0, order[1].1, Edge::Down, &[1, 2]), 0).effects,
            NO_EFFECTS
        );
        assert_eq!(
            press(key(F6, 3, Edge::Down, &[1, 2, 3]), 0).effects,
            LISTENING
        );
        assert_eq!(press(key(CTRL, 1, Edge::Up, &[2, 3]), 1).effects, RESTING);
        assert_eq!(
            press(key(CTRL, 1, Edge::Down, &[1, 2, 3]), 2).effects,
            NO_EFFECTS
        );
        assert_eq!(
            press(key(F6, 3, Edge::Down, &[1, 2, 3]), 3).repeat,
            Some(id(3))
        );
        assert_eq!(press(key(F6, 3, Edge::Up, &[1, 2]), 4).effects, NO_EFFECTS);
        assert_eq!(
            press(key(F6, 3, Edge::Down, &[1, 2, 3]), 5).effects,
            LISTENING
        );
        assert_eq!(
            press(key(F6, 3, Edge::Up, &[1, 2]), 6).effects,
            [Some(Effect::Resting), Some(Effect::OpenInput), None]
        );
    }
}

#[test]
fn other_devices_and_lost_input_do_not_supply_missing_releases() {
    let t = Instant::now();
    for rejected in [key(F6, 514, Edge::Up, &[1]), Event::Uncertain] {
        let mut shortcut = ctrl_f6(t);
        let due = at(t, 300);
        assert_eq!(
            shortcut
                .reduce(
                    1,
                    Event::Deadline {
                        due,
                        held: held(&[1, 2])
                    },
                    due
                )
                .effects,
            [Some(Effect::HoldStarted), None, None]
        );
        assert_eq!(
            shortcut.reduce(1, rejected, at(t, 301)),
            Reduction {
                effects: HOLD_END,
                cancelled: true,
                repeat: None
            }
        );
        for event in [
            Event::Uncertain,
            key(F6, 2, Edge::Up, &[1]),
            Event::Neutral,
            key(CTRL, 1, Edge::Down, &[1]),
            key(F6, 2, Edge::Down, &[1, 2]),
        ] {
            assert_eq!(shortcut.reduce(1, event, at(t, 302)), Reduction::default());
        }
        assert_eq!(shortcut.deadline(), None);
        assert_eq!(
            shortcut.reduce(2, Event::Neutral, at(t, 303)),
            Reduction::default()
        );
        assert_eq!(
            shortcut
                .reduce(2, key(CTRL, 1, Edge::Down, &[1]), at(t, 304))
                .effects,
            NO_EFFECTS
        );
        assert_eq!(
            shortcut.reduce(1, Event::Uncertain, at(t, 305)),
            Reduction::default()
        );
        assert_eq!(
            shortcut.reduce(1, key(F6, 2, Edge::Down, &[1, 2]), at(t, 305)),
            Reduction::default()
        );
        assert_eq!(
            shortcut
                .reduce(2, key(F6, 2, Edge::Down, &[1, 2]), at(t, 306))
                .effects,
            LISTENING
        );
    }
}

#[test]
fn uncertified_match_or_deadline_cannot_commit() {
    let t = Instant::now();
    let chord = ShortcutChord::new(1 | 128, None).unwrap();
    for evidence in [Event::Uncertain, key(CTRL, 1, Edge::Down, &[1])] {
        let mut shortcut = armed(chord, t);
        assert_eq!(
            shortcut.reduce(1, key(WIN, 2, Edge::Down, &[2]), t).effects,
            NO_EFFECTS
        );
        assert_eq!(
            shortcut.reduce(1, evidence, at(t, 1)),
            Reduction {
                cancelled: true,
                ..Reduction::default()
            }
        );
        assert_eq!(shortcut.deadline(), None);
        assert_eq!(
            shortcut.reduce(1, key(Key::Other, 3, Edge::Down, &[1, 2]), at(t, 350)),
            Reduction::default()
        );
    }
    for proof in [&[1][..], &[1, 1][..], &[1, 514][..]] {
        let mut shortcut = ctrl_f6(t);
        let due = at(t, 300);
        assert_eq!(
            shortcut.reduce(
                1,
                Event::Deadline {
                    due,
                    held: held(proof)
                },
                due
            ),
            Reduction {
                effects: RESTING,
                cancelled: true,
                repeat: None
            }
        );
        assert_eq!(
            shortcut.reduce(
                1,
                Event::Deadline {
                    due,
                    held: held(&[1, 2])
                },
                at(t, 301)
            ),
            Reduction::default()
        );
    }
}

#[test]
fn modifier_only_chord_is_sided_and_four_keys_can_own_a_hold() {
    let t = Instant::now();
    let chord = ShortcutChord::new(1 | 2 | 64 | 128, None).unwrap();
    let mut shortcut = armed(chord, t);
    let left_win = Key::Modifier(Modifier::LeftWin);
    let right_ctrl = Key::Modifier(Modifier::RightControl);
    for (key, owner, down) in [
        (WIN, 4, &[4][..]),
        (CTRL, 1, &[1, 4]),
        (left_win, 3, &[1, 3, 4]),
    ] {
        assert_eq!(
            shortcut.reduce(1, self::key(key, owner, Edge::Down, down), t),
            Reduction::default()
        );
    }
    assert_eq!(
        shortcut
            .reduce(1, key(right_ctrl, 2, Edge::Down, &[1, 2, 3, 4]), t)
            .effects,
        LISTENING
    );
    assert_eq!(
        shortcut
            .reduce(1, key(right_ctrl, 2, Edge::Up, &[1, 3, 4]), at(t, 300))
            .effects,
        HOLD_ON_RELEASE
    );
}

#[test]
fn only_still_held_owners_can_supply_repeat_exemptions() {
    for (owner, proof) in [(515, &[1, 2, 3][..]), (3, &[1, 2][..])] {
        let t = Instant::now();
        let chord = ShortcutChord::new(1 | 4, Some(6)).unwrap();
        let mut shortcut = armed(chord, t);
        for event in [
            key(CTRL, 1, Edge::Down, &[1]),
            key(ALT, 2, Edge::Down, &[1, 2]),
            key(F6, 3, Edge::Down, &[1, 2, 3]),
        ] {
            shortcut.reduce(1, event, t);
        }
        let release = shortcut.reduce(1, key(CTRL, 1, Edge::Up, &[2, 3]), at(t, 300));
        assert_eq!(release.effects, HOLD_ON_RELEASE);
        assert_eq!(release.repeat, None);
        let remaining = shortcut.held().0;
        assert_eq!(remaining.iter().flatten().count(), 2);
        assert!(remaining.contains(&Some(id(2))));
        assert!(remaining.contains(&Some(id(3))));
        assert_eq!(
            shortcut
                .reduce(1, key(F6, 3, Edge::Down, &[2, 3]), at(t, 301))
                .repeat,
            Some(id(3))
        );
        assert_eq!(
            shortcut.reduce(1, key(CTRL, 1, Edge::Down, &[1, 2, 3]), at(t, 302)),
            Reduction::default()
        );
        assert_eq!(
            shortcut.reduce(1, key(F6, owner, Edge::Down, proof), at(t, 303)),
            Reduction {
                cancelled: true,
                ..Reduction::default()
            }
        );
    }
}

#[test]
fn queued_neutral_and_keys_cannot_arm_a_replacement() {
    let t = Instant::now();
    let mut shortcut = Shortcut::new(ShortcutChord::new(1, Some(6)).unwrap(), 8);
    let pair = [
        key(CTRL, 1, Edge::Down, &[1]),
        key(F6, 2, Edge::Down, &[1, 2]),
    ];
    for event in [Event::Neutral, pair[0], pair[1]] {
        assert_eq!(shortcut.reduce(7, event, t), Reduction::default());
    }
    assert_eq!(shortcut.deadline(), None);
    for (event, effects) in [
        (Event::Neutral, NO_EFFECTS),
        (pair[0], NO_EFFECTS),
        (pair[1], LISTENING),
    ] {
        assert_eq!(shortcut.reduce(8, event, at(t, 1)).effects, effects);
    }
}

#[test]
fn custom_tap_interval_is_strict_and_a_stale_deadline_cannot_hold() {
    let t = Instant::now();
    for (ms, open) in [(299, Some(Effect::OpenInput)), (300, None)] {
        let mut shortcut = ctrl_f6(t);
        let old = at(t, 300);
        assert_eq!(
            shortcut
                .reduce(1, key(F6, 2, Edge::Up, &[1]), at(t, 1))
                .effects,
            RESTING
        );
        assert_eq!(
            shortcut
                .reduce(1, key(F6, 2, Edge::Down, &[1, 2]), at(t, 150))
                .effects,
            LISTENING
        );
        let released = at(t, 1 + ms);
        assert_eq!(
            shortcut.reduce(
                1,
                Event::Deadline {
                    due: old,
                    held: held(&[])
                },
                released
            ),
            Reduction::default()
        );
        assert_eq!(
            shortcut
                .reduce(1, key(F6, 2, Edge::Up, &[1]), released)
                .effects,
            [Some(Effect::Resting), open, None]
        );
    }
}

#[test]
fn fixture_chord_shape_and_input_diagnostics_are_redacted() {
    for (mask, function) in [(1, None), (1 | 16, Some(6)), (0, Some(1))] {
        assert_eq!(
            ShortcutChord::new(mask, function),
            Err(kumochi_protocol::message::InvalidShortcutChord)
        );
    }
    let mut gesture = NativeKeys::default();
    let legacy = crate::input::Event::Key {
        key: crate::input::Key::Other(id(973)),
        edge: Edge::Down,
    };
    assert_eq!(gesture.handle(legacy, Instant::now()), NO_EFFECTS);
    let custom = key(Key::Function(24), 973, Edge::Down, &[973]);
    let mut live = live(Instant::now());
    live.observe(
        key(CTRL, 973, Edge::Down, &[973]),
        Instant::now(),
        Some(8192),
    );
    for debug in [
        format!("{live:?}"),
        format!("{legacy:?}"),
        format!("{gesture:?}"),
        format!("{custom:?}"),
    ] {
        for sentinel in ["973", "Other", "8192", "Function", "24"] {
            assert!(!debug.contains(sentinel), "{debug}");
        }
    }
}

#[test]
fn altgr_apparent_left_ctrl_cancels_when_right_alt_arrives() {
    let t = Instant::now();
    let chord = ShortcutChord::new(1 | 128, None).unwrap();
    for right_alt in [key(Key::Other, 3, Edge::Down, &[1, 2]), Event::Uncertain] {
        let mut shortcut = armed(chord, t);
        assert_eq!(
            shortcut.reduce(1, key(WIN, 2, Edge::Down, &[2]), t).effects,
            NO_EFFECTS
        );
        assert_eq!(
            shortcut
                .reduce(1, key(CTRL, 1, Edge::Down, &[1, 2]), at(t, 1))
                .effects,
            LISTENING
        );
        assert_eq!(
            shortcut.reduce(1, right_alt, at(t, 2)),
            Reduction {
                effects: RESTING,
                cancelled: true,
                repeat: None
            }
        );
        assert_eq!(shortcut.deadline(), None);
        for event in [
            key(CTRL, 1, Edge::Up, &[2]),
            Event::Deadline {
                due: at(t, 301),
                held: held(&[1, 2]),
            },
            key(CTRL, 1, Edge::Down, &[1, 2]),
            key(CTRL, 1, Edge::Up, &[2]),
        ] {
            assert_eq!(shortcut.reduce(1, event, at(t, 301)), Reduction::default());
        }
    }
}

#[test]
fn esc_cancels_a_custom_tap_or_hold_and_its_releases_cannot_finish_it() {
    let t = Instant::now();
    let due = at(t, 300);
    for esc in [key(Key::Other, 9, Edge::Down, &[1, 2]), Event::Uncertain] {
        for (holding, effects) in [(false, RESTING), (true, HOLD_END)] {
            let mut shortcut = ctrl_f6(t);
            if holding {
                assert_eq!(
                    shortcut
                        .reduce(
                            1,
                            Event::Deadline {
                                due,
                                held: held(&[1, 2])
                            },
                            due
                        )
                        .effects,
                    [Some(Effect::HoldStarted), None, None]
                );
            }
            assert_eq!(
                shortcut.reduce(1, esc, at(t, 301)),
                Reduction {
                    effects,
                    cancelled: true,
                    repeat: None
                }
            );
            for event in [
                key(F6, 2, Edge::Up, &[1]),
                key(F6, 2, Edge::Down, &[1, 2]),
                key(F6, 2, Edge::Up, &[1]),
                key(CTRL, 1, Edge::Up, &[]),
            ] {
                assert_eq!(shortcut.reduce(1, event, at(t, 302)), Reduction::default());
            }
            assert_eq!(shortcut.deadline(), None);
        }
    }
}

/// A live left Ctrl+F6 that has proved neutral.
fn live(t: Instant) -> Live {
    let mut live = Live::new(ShortcutChord::new(1, Some(6)).unwrap());
    assert_eq!(live.wants(), Wants::Neutral);
    live.observe(Event::Neutral, t, None);
    live
}

/// The live chord asks for its own keys while idle, for every key while one of them is down or a
/// first tap waits, and for a neutral after any doubt, when no key counts. Mutations: want every
/// key while idle; forget the waiting tap; keep reading after a doubt.
#[test]
fn a_live_chord_asks_for_what_its_state_needs() {
    let t = Instant::now();
    let mut live = live(t);
    assert_eq!(live.wants(), Wants::Chord);
    for (event, ms, wants) in [
        (key(CTRL, 1, Edge::Down, &[1]), 1, Wants::Keys(None)),
        (
            key(F6, 2, Edge::Down, &[1, 2]),
            2,
            Wants::Keys(Some(at(t, 302))),
        ),
        (
            key(F6, 2, Edge::Up, &[1]),
            50,
            Wants::Keys(Some(at(t, 350))),
        ),
        (
            key(CTRL, 1, Edge::Up, &[]),
            60,
            Wants::Keys(Some(at(t, 350))),
        ),
    ] {
        live.observe(event, at(t, ms), None);
        assert_eq!(live.wants(), wants);
    }
    let due = at(t, 350);
    live.observe(
        Event::Deadline {
            due,
            held: held(&[]),
        },
        due,
        None,
    );
    assert_eq!(live.wants(), Wants::Chord, "the lone tap ran out");

    live.observe(key(CTRL, 1, Edge::Down, &[1]), at(t, 400), None);
    live.observe(Event::Uncertain, at(t, 401), None);
    assert_eq!(live.wants(), Wants::Neutral);
    let late = live.observe(key(F6, 2, Edge::Down, &[1, 2]), at(t, 402), None);
    assert_eq!((late, live.pressed()), (Reduction::default(), false));
    live.observe(Event::Neutral, at(t, 403), None);
    assert_eq!(live.wants(), Wants::Chord);
    live.observe(key(CTRL, 1, Edge::Down, &[1]), at(t, 404), None);
    let again = live.observe(key(F6, 2, Edge::Down, &[1, 2]), at(t, 405), None);
    assert_eq!(again.effects, LISTENING);
}

/// The first press is the earliest queued of the keys down, and unknown when any one's is. A
/// release still counts its own key's, since it can start the hold. Mutations: take the latest;
/// skip an unknown press; keep a released key's; forget it at its release.
#[test]
fn a_live_chord_s_first_press_is_its_earliest_held_key_s() {
    let t = Instant::now();
    let press = |ctrl, f6| {
        let mut live = live(t);
        live.observe(key(CTRL, 1, Edge::Down, &[1]), t, ctrl);
        live.observe(key(F6, 2, Edge::Down, &[1, 2]), t, f6);
        live
    };
    assert_eq!(live(t).first_press(), None);
    assert_eq!(press(Some(40), Some(55)).first_press(), Some(40));
    assert_eq!(press(None, Some(55)).first_press(), None);
    assert_eq!(press(Some(40), None).first_press(), None);
    let mut tapped = press(Some(40), Some(55));
    tapped.observe(key(CTRL, 1, Edge::Up, &[2]), at(t, 1), Some(70));
    assert_eq!(tapped.first_press(), Some(40));
    tapped.observe(key(F6, 2, Edge::Up, &[]), at(t, 2), Some(71));
    assert_eq!(tapped.first_press(), Some(55));
}

/// Keyboard ticks are coarser than the deadline's clock, so a key read after a deadline can be
/// stamped before it; it counts as no earlier. Mutation: pass the key's own time through.
#[test]
fn a_live_key_stamped_before_the_last_event_still_ends_the_hold() {
    let t = Instant::now();
    let mut live = live(t);
    live.observe(key(CTRL, 1, Edge::Down, &[1]), t, None);
    live.observe(key(F6, 2, Edge::Down, &[1, 2]), t, None);
    let due = at(t, 300);
    live.observe(
        Event::Deadline {
            due,
            held: held(&[1, 2]),
        },
        at(t, 305),
        None,
    );
    let released = live.observe(key(F6, 2, Edge::Up, &[1]), at(t, 301), None);
    let ended = [None, Some(Effect::HoldEnded), Some(Effect::Resting)];
    assert_eq!((released.effects, released.cancelled), (ended, false));
}

#[test]
fn a_hold_started_by_a_repeat_waits_for_a_good_read_before_counting_missing_keys() {
    let t = Instant::now();
    let mut live = live(t);
    live.observe(key(CTRL, 1, Edge::Down, &[1]), t, None);
    let press = key(F6, 2, Edge::Down, &[1, 2]);
    live.observe(press, t, None);
    let start = live.observe(press, at(t, 300), None);
    assert!(start.effects.contains(&Some(Effect::HoldStarted)));
    for (ms, keys) in [
        (550, &[1][..]),
        (800, &[]),
        (1050, &[1, 2]),
        (1300, &[]),
        (1550, &[]),
    ] {
        let due = at(t, ms);
        assert_eq!(live.wants(), Wants::Keys(Some(due)));
        let proof = Event::Deadline {
            due,
            held: held(keys),
        };
        assert_eq!(live.observe(proof, due, None).cancelled, ms == 1550);
    }
}

/// A live hold proves its keys every quarter second until the release. A proof that only misses
/// keys waits for a missing key's release still to be read; the next cancels whatever is down, and
/// so does a new press or another key's release, since none can undo a lost release. Another key
/// cancels at once, and only a neutral starts over. Mutations: never ask again; cancel at the first
/// miss; forgive every miss; forgive another key; let a later proof clear the doubt; let a new press
/// by; let another key's release by.
#[test]
fn a_live_hold_whose_keys_go_missing_twice_is_cancelled() {
    let t = Instant::now();
    let proof = |ms, down: &[u16]| Event::Deadline {
        due: at(t, ms),
        held: held(down),
    };
    let holding = || {
        let mut live = live(t);
        live.observe(key(CTRL, 1, Edge::Down, &[1]), t, None);
        live.observe(key(F6, 2, Edge::Down, &[1, 2]), t, None);
        live.observe(proof(300, &[1, 2]), at(t, 300), None);
        assert_eq!(live.wants(), Wants::Keys(Some(at(t, 550))));
        live
    };
    let cancelled = Reduction {
        effects: HOLD_END,
        cancelled: true,
        repeat: None,
    };
    for down in [&[][..], &[1], &[2]] {
        let mut live = holding();
        assert_eq!(
            live.observe(proof(550, down), at(t, 550), None),
            Reduction::default(),
            "a release may still be read"
        );
        assert_eq!(live.wants(), Wants::Keys(Some(at(t, 800))));
        for again in [down, &[1, 2]] {
            let mut live = live;
            assert_eq!(live.observe(proof(800, again), at(t, 800), None), cancelled);
            assert_eq!(live.wants(), Wants::Neutral);
        }
    }
    for doubt in [
        proof(550, &[1, 3]),
        proof(550, &[1, 2, 3]),
        Event::Uncertain,
    ] {
        assert_eq!(holding().observe(doubt, at(t, 550), None), cancelled);
    }

    let mut live = holding();
    let press = key(F6, 2, Edge::Down, &[1, 2]);
    assert_eq!(live.admit(press, at(t, 540)), press);
    live.observe(proof(550, &[1, 2]), at(t, 550), None);
    live.observe(proof(800, &[1]), at(t, 800), None);
    assert_eq!(live.admit(press, at(t, 810)), Event::Uncertain);
    let other = key(CTRL, 1, Edge::Up, &[2]);
    assert_eq!(live.admit(other, at(t, 810)), Event::Uncertain);
    let release = key(F6, 2, Edge::Up, &[1]);
    assert_eq!(live.admit(release, at(t, 1049)), release);
    assert_eq!(live.admit(release, at(t, 1050)), Event::Uncertain);
    let released = live.observe(release, at(t, 810), None);
    assert_eq!(
        (released.effects, released.cancelled),
        (
            [None, Some(Effect::HoldEnded), Some(Effect::Resting)],
            false
        )
    );
    assert_eq!(live.wants(), Wants::Keys(None), "released, so not asked");
}

/// A key read while no proof is owed counts, however late. Mutation: refuse it at the due time.
#[test]
fn a_late_release_counts_when_no_key_was_missing() {
    let t = Instant::now();
    let mut live = live(t);
    live.observe(key(CTRL, 1, Edge::Down, &[1]), t, None);
    live.observe(key(F6, 2, Edge::Down, &[1, 2]), t, None);
    let due = at(t, 300);
    let held = held(&[1, 2]);
    live.observe(Event::Deadline { due, held }, due, None);
    let release = key(F6, 2, Edge::Up, &[1]);
    assert_eq!(live.admit(release, at(t, 5000)), release);
}
