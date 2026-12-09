//! The Mac's keyboard clock, the re-arm read the gesture recovers through, and the grant the tap
//! is made under.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use kumochi_protocol::message::GestureId;

use super::{Flags, KeysRefused, MacKeys, Raw, Tap, admit, exact, keyboard_ticks};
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

/// What the keys delivered, and each time they told `lost`, in order.
type Log = Rc<RefCell<Vec<Result<Event, KeysRefused>>>>;

/// Keys with no tap, timer or observer, logging to `log`.
fn logged(log: &Log) -> Rc<Tap> {
    let (delivered, lost) = (Rc::clone(log), Rc::clone(log));
    Tap::new(
        Box::new(move |event, _| {
            delivered.borrow_mut().push(Ok(event));
            None
        }),
        Box::new(move |why| lost.borrow_mut().push(Err(why))),
        Flags(0),
    )
}

/// A key typed with the chord's flags: left Control and left Option go down before it.
const TYPED: Raw = Raw::KeyDown {
    keycode: 0,
    repeat: false,
    flags: Flags(0x21),
    posted: false,
};

/// Mutations: tell `lost` before the `Reset`; drop `lose`'s guard; drop `hear`'s guard.
#[test]
fn lost_keys_reset_then_tell_lost_once_and_deliver_nothing_more() {
    let log = Log::default();
    let tap = logged(&log);
    tap.lose(KeysRefused::NotGranted);
    assert_eq!(
        *log.borrow(),
        [Ok(Event::Reset), Err(KeysRefused::NotGranted)]
    );
    tap.lose(KeysRefused::Disabled);
    tap.hear(TYPED, None);
    assert_eq!(
        tap.prev.get(),
        Flags(0),
        "lost keys decode nothing, so nothing sets the timer again"
    );
    drop(MacKeys { tap });
    assert_eq!(log.borrow().len(), 2, "nothing more, not even at the drop");
}

/// Mutation: no `Reset` as the keys drop.
#[test]
fn keys_dropped_while_heard_end_the_gesture() {
    let log = Log::default();
    drop(MacKeys { tap: logged(&log) });
    assert_eq!(*log.borrow(), [Ok(Event::Reset)]);
}

/// The first delivery loses the keys, once. Mutation: no `gone` check between one event's
/// deliveries.
#[test]
fn keys_lost_by_a_delivery_deliver_nothing_more_of_that_event() {
    let log = Log::default();
    let delivered = Rc::clone(&log);
    let slot: Rc<Cell<Option<Weak<Tap>>>> = Rc::default();
    let losing = Rc::clone(&slot);
    let tap = Tap::new(
        Box::new(move |event, _| {
            delivered.borrow_mut().push(Ok(event));
            if let Some(tap) = losing.take().as_ref().and_then(Weak::upgrade) {
                tap.lose(KeysRefused::NotGranted);
            }
            None
        }),
        Box::new(|_| {}),
        Flags(0),
    );
    slot.set(Some(Rc::downgrade(&tap)));
    tap.hear(TYPED, None);
    assert_eq!(
        *log.borrow(),
        [
            Ok(Event::Key {
                key: Key::LeftControl,
                edge: Edge::Down
            }),
            Ok(Event::Reset)
        ],
        "the loss's Reset, then nothing of left Option or the key"
    );
}
