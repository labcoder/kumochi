use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

use super::{Clock, MAX_MS};

#[test]
fn a_hold_clock_refuses_out_of_range_values_and_keeps_whole_milliseconds() {
    let before = Instant::now();
    let start = before + Duration::from_nanos(1);
    let clock = Clock {
        start,
        fade_ms: NonZeroU32::new(500).expect("positive fade"),
    };
    let ticks = [0, 1, MAX_MS - 1, MAX_MS, MAX_MS + 1];
    assert_eq!(
        ticks.map(|ms| clock.elapsed(start + Duration::from_millis(u64::from(ms)))),
        [Some(0), Some(1), Some(16_777_215), Some(16_777_216), None]
    );
    assert_eq!(clock.elapsed(before), None);
    assert_eq!(clock.elapsed(start + Duration::from_micros(1999)), Some(1));
    let over = Clock {
        fade_ms: NonZeroU32::new(MAX_MS + 1).expect("nonzero"),
        ..clock
    };
    assert_eq!(over.elapsed(start), None);
}
