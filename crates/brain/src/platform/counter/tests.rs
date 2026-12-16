use super::*;

#[test]
fn a_stamps_age_is_its_ticks_over_the_frequency_and_a_later_stamp_has_none() {
    assert_eq!(
        age(25_000_000, 10_000_000, 10_000_000),
        Some(Duration::from_millis(1_500))
    );
    assert_eq!(
        age(10_000_000, 10_000_000, 10_000_000),
        Some(Duration::ZERO)
    );
    assert_eq!(age(10_000_000, 10_000_000, 10_000_001), None);
}

#[test]
fn a_deadline_stamps_round_down_and_one_now_or_past_has_nothing_left() {
    assert_eq!(
        stamp(10_000_000, 10_000_000, Duration::from_millis(1_500)),
        Some(25_000_000)
    );
    assert_eq!(
        stamp(10_000_000, 10_000_000, Duration::from_nanos(199)),
        Some(10_000_001)
    );
    assert_eq!(stamp(u64::MAX, 10_000_000, Duration::from_nanos(100)), None);
    assert_eq!(
        left(10_000_000, 10_000_000, 25_000_000),
        Some(Duration::from_millis(1_500))
    );
    assert_eq!(
        left(10_000_000, 3, 10_000_001),
        Some(Duration::from_nanos(333_333_333))
    );
    assert_eq!(left(10_000_000, 10_000_000, 10_000_000), None);
    assert_eq!(left(10_000_001, 10_000_000, 10_000_000), None);
}

#[test]
fn a_nanosecond_counter_stamps_and_reads_exact_nanoseconds_and_refuses_overflow() {
    assert_eq!(stamp(10, NANOS, Duration::ZERO), Some(10));
    assert_eq!(stamp(10, NANOS, Duration::from_nanos(1)), Some(11));
    assert_eq!(stamp(10, NANOS, Duration::new(1, 1)), Some(1_000_000_011));
    assert_eq!(
        stamp(u64::MAX - 1, NANOS, Duration::from_nanos(1)),
        Some(u64::MAX)
    );
    assert_eq!(stamp(u64::MAX, NANOS, Duration::from_nanos(1)), None);
    assert_eq!(stamp(0, NANOS, Duration::MAX), None);
    assert_eq!(left(10, NANOS, 1_000_000_011), Some(Duration::new(1, 1)));
    assert_eq!(left(10, NANOS, 11), Some(Duration::from_nanos(1)));
    assert_eq!(left(10, NANOS, 10), None);
}

#[test]
fn a_span_in_ticks_rounds_up_and_a_stamp_in_frame_units_rounds_down() {
    assert_eq!(
        ticks(Duration::from_millis(100), 10_000_000),
        Some(1_000_000)
    );
    assert_eq!(ticks(Duration::from_nanos(1), 3), Some(1));
    assert_eq!(ticks(Duration::ZERO, 3), Some(0));
    assert_eq!(ticks(Duration::MAX, u64::MAX), None);
    assert_eq!(hns(25_000_000, 10_000_000), Some(25_000_000));
    assert_eq!(hns(1, 3), Some(3_333_333));
    assert_eq!(hns(3, 3), Some(10_000_000));
    assert_eq!(hns(u64::MAX, 1), None);
}

#[test]
fn a_draw_time_a_frame_must_reach_rounds_up() {
    assert_eq!(hns_up(1, 3), Some(3_333_334));
    assert_eq!(hns_up(3, 3), Some(10_000_000));
    assert_eq!(hns_up(25_000_000, 10_000_000), Some(25_000_000));
    assert_eq!(hns_up(u64::MAX, 1), None);
}
