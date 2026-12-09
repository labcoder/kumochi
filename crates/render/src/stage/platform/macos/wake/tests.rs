//! The stage thread's signal on the Mac's one semaphore, with no device.

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use super::{Signal, Timer, wait};
use crate::stage::platform::Woke;

const LONG: Duration = Duration::from_secs(5);
const SHORT: Duration = Duration::from_millis(100);

/// What wakes a wait of `within` at most on `signal`, with no watch.
fn woken(signal: &Signal, within: Duration) -> Option<Woke> {
    let mut timer = Timer::new().expect("a timer");
    let now = Instant::now();
    timer.arm(Some(now + within), now);
    wait(signal, &mut timer, None)
}

#[test]
fn raises_before_the_wait_wake_it_once() {
    let signal = Signal::new().expect("a signal");
    signal.raise();
    signal.raise();
    assert_eq!(
        woken(&signal, LONG),
        Some(Woke::Signal),
        "a raise before the wait wakes it"
    );
    assert_eq!(
        woken(&signal, SHORT),
        Some(Woke::Timer),
        "two raises before the wait count once"
    );
}

#[test]
fn a_raise_from_another_thread_wakes_the_wait_asleep_before_it() {
    let signal = Arc::new(Signal::new().expect("a signal"));
    let raiser = thread::spawn({
        let signal = Arc::clone(&signal);
        move || {
            thread::sleep(SHORT);
            signal.raise();
        }
    });
    let asleep = Instant::now();
    assert_eq!(woken(&signal, LONG), Some(Woke::Signal));
    assert!(
        asleep.elapsed() < LONG,
        "the raise, not the due, ended the wait"
    );
    raiser.join().expect("the raise");
}
