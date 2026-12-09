//! The Mac's keyboard clock and the re-arm read the gesture recovers through.

use std::time::{Duration, Instant};

use kumochi_protocol::message::GestureId;

use super::keyboard_ticks;
use crate::input::hold::{Fence, Intent};
use crate::input::{Edge, Event, Gesture, Key};
use crate::platform::delivery::EventTime;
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
