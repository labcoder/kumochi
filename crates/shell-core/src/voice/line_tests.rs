use std::time::Duration;

use kumochi_protocol::geometry::PhysicalRect;

use super::*;

/// The reference machine's display.
const REFERENCE_DISPLAY: [u32; 2] = [2560, 1440];

fn recorder(size: [u32; 2]) -> PathRecorder {
    let display = PhysicalRect {
        origin: [0, 0],
        size,
    };
    PathRecorder::new(PhysicalPoint([0, 0]), 1.0, display)
}

#[test]
fn only_nonexpired_points_of_the_presented_trail_can_be_released() {
    let before = Instant::now();
    let after = |ms| before + Duration::from_millis(ms);
    let samples = [500, 501, 750, 1000, 1001]
        .map(|ms| (PhysicalPoint([i32::try_from(ms).unwrap(), 6]), after(ms)));
    let shown = after(2000);
    let path = visible_path(&samples, shown).unwrap();
    let ink: Vec<_> = path
        .points()
        .iter()
        .map(|sample| (sample.point.0[0], sample.alpha.get()))
        .collect();
    assert_eq!(ink, [(501, 1), (750, 128), (1000, 255), (1001, 255)]);
    assert_eq!(
        visible_path(&samples[..2], shown).unwrap(),
        VisiblePath::default()
    );
    assert_eq!(visible_path(&samples, after(1000)), None);
    assert_eq!(visible_path(&[samples[1], samples[0]], shown), None);
    assert_eq!(
        visible_path(&vec![samples[0]; MAX_PATH_POINTS + 1], shown),
        None
    );
}

#[test]
fn the_presented_trail_head_stays_opaque_even_when_old_enough_to_fade() {
    let before = Instant::now();
    let path = visible_path(
        &[
            (PhysicalPoint([0, 6]), before),
            (PhysicalPoint([1, 6]), before + Duration::from_millis(100)),
        ],
        before + Duration::from_millis(1350),
    )
    .unwrap();
    let alphas: Vec<_> = path
        .points()
        .iter()
        .map(|point| point.alpha.get())
        .collect();
    assert_eq!(alphas, [77, 255]);
}

#[test]
fn the_line_is_the_recorder_s_points_and_then_the_pointer_as_pixel_centres() {
    let start = Instant::now();
    let after = |millis: u64| start + Duration::from_millis(millis);
    let mut sampler = Sampler::new(GestureId(3), recorder(REFERENCE_DISPLAY));
    assert_eq!(sampler.gesture(), GestureId(3));
    assert!(
        !sampler.sample(PhysicalPoint([10, 0]), start),
        "inside the dead zone"
    );
    assert_eq!(sampler.line().len(), 0);
    // One time constant on, the eased line has gone 63.2% of the way: 19 of 30 and 25 of 40.
    assert!(
        sampler.sample(PhysicalPoint([30, 40]), after(12)),
        "50 pixels from where it was"
    );
    let kept = [Vec2::new(0.5, 0.5), Vec2::new(19.5, 25.5)];
    assert_eq!(
        sampler.line(),
        [kept[0], kept[1], Vec2::new(30.5, 40.5)],
        "the line reaches the pointer"
    );
    // In no time nothing more is kept, but the line's end goes where the pointer does.
    assert!(sampler.sample(PhysicalPoint([31, 40]), after(12)));
    assert_eq!(sampler.line(), [kept[0], kept[1], Vec2::new(31.5, 40.5)]);
    assert!(
        !sampler.sample(PhysicalPoint([31, 40]), after(12)),
        "a still pointer changes nothing"
    );
    // A second later the eased line is at the pointer, which isn't drawn twice.
    assert!(sampler.sample(PhysicalPoint([31, 40]), after(1_012)));
    assert_eq!(sampler.line(), [kept[0], kept[1], Vec2::new(31.5, 40.5)]);
    assert!(!sampler.sample(PhysicalPoint([31, 40]), after(2_012)));
    assert_eq!(
        sampler.finish(PhysicalPoint([33, 44])),
        PointerPath(vec![
            PhysicalPoint([0, 0]),
            PhysicalPoint([19, 25]),
            PhysicalPoint([31, 40]),
            PhysicalPoint([33, 44])
        ])
    );
}

#[test]
fn sampling_past_a_full_path_thins_the_line_with_it_and_allocates_nothing() {
    let mut sampler = Sampler::new(GestureId(3), recorder([8192, 100]));
    // A second apart, so the eased line is at every sample and the samples are what is kept.
    let start = Instant::now();
    let at = |step: i32| {
        let now = start + Duration::from_secs(1) * step.unsigned_abs();
        (PhysicalPoint([100 + 2 * step, 0]), now)
    };
    let ((), counts) = crate::allocation::activity(|| {
        // The first sample starts the path with where the pointer was, so 2,046 samples
        // leave it one point short of full.
        for step in 0..2_046 {
            let (point, now) = at(step);
            assert!(sampler.sample(point, now));
        }
        assert_eq!(sampler.line().len(), MAX_PATH_POINTS - 1);
        let (point, now) = at(2_046);
        assert!(sampler.sample(point, now));
    });
    assert_eq!(
        counts,
        [0, 0],
        "the line was reserved when sampling started"
    );
    let line = sampler.line();
    assert_eq!(
        line.len(),
        1_025,
        "every second point of a straight line went"
    );
    assert_eq!(
        [line[0], line[1], line[2], line[1_024]],
        [
            Vec2::new(0.5, 0.5),
            Vec2::new(102.5, 0.5),
            Vec2::new(106.5, 0.5),
            Vec2::new(4_192.5, 0.5)
        ],
        "the first and the newest stay"
    );
}
