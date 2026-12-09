//! The Mac's keyboard clock, the re-arm read the gesture recovers through, and the grant the tap
//! is made under.

use std::time::{Duration, Instant};

use kumochi_protocol::message::GestureId;

use super::{Flags, KeysRefused, admit, exact, keyboard_ticks};
use crate::input::hold::{Fence, Intent};
use crate::input::{Edge, Event, Gesture, Key};
use crate::platform::delivery::{EventTime, Refusal};
use crate::platform::microphone::CollectionGate;

#[test]
fn the_keyboard_clock_is_nonzero_and_counts_nanoseconds() {
    let before = keyboard_ticks();
    std::thread::sleep(Duration::from_millis(5));
    let after = keyboard_ticks();
    assert_ne!(before, 0, "0 is the unread stamp no readiness check admits");
    assert!(
        after - before >= 5_000_000,
        "5 ms apart is at least 5,000,000 ticks: {before} then {after}"
    );
}

#[test]
fn a_clean_chord_after_a_reset_or_esc_re_arms_the_gesture() {
    for stop in [Event::Reset, Event::Escape] {
        let mut fence = Fence::new(CollectionGate::default());
        let mut gesture = Gesture::default();
        let start = Instant::now();
        let at = EventTime::new(start).with_keyboard_read(Ok);
        assert_eq!(at.recovery_time(), Ok(start), "the Mac's layout is current");
        fence.reduce_with_keyboard_read(&mut gesture, stop, start, None, || Some(1), || None);
        assert!(gesture.blocked(), "{stop:?} blocks the gesture");
        let mut press = |key, queued| {
            fence.reduce_with_keyboard_read(
                &mut gesture,
                Event::Key {
                    key,
                    edge: Edge::Down,
                },
                start,
                Some(queued),
                || Some(1),
                || at.recovery_time().ok(),
            )
        };
        press(Key::LeftControl, 10);
        let delivery = press(Key::LeftAlt, 20);
        assert!(
            matches!(
                delivery.intents,
                [Some(Intent::Warm(GestureId(1))), None, None]
            ),
            "after {stop:?} the chord warms the next hold"
        );
        assert!(!gesture.blocked());
    }
}

/// Without the grant nothing is made, since a tap made then may prompt. Mutation: make the tap
/// first.
#[test]
fn without_the_grant_the_tap_is_never_made() {
    let mut made = 0;
    let refused = admit(
        || false,
        || {
            made += 1;
            Ok(())
        },
    );
    assert_eq!((refused, made), (Err(KeysRefused::NotGranted), 0));
    let failed = admit::<()>(
        || true,
        || {
            made += 1;
            Err(KeysRefused::Tap)
        },
    );
    assert_eq!((failed, made), (Err(KeysRefused::Tap), 1));
}

/// The re-arm read passes only the exact chord, and refuses anything else as the chord check.
/// Mutation: refuse as unread.
#[test]
fn the_re_arm_read_refuses_anything_but_the_exact_chord_as_the_chord() {
    let chord = Flags(0x21);
    assert!(exact(|_| false, chord).is_ok());
    assert_eq!(exact(|keycode| keycode == 0, chord), Err(Refusal::Chord));
    assert_eq!(exact(|_| false, Flags(0x1)), Err(Refusal::Chord));
    assert_eq!(Refusal::Chord.line(), "rearm refused check=chord");
}
