use std::time::Duration;

use kumochi_protocol::geometry::{PathPoint, PhysicalRect};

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

/// The stage presented the line this sampler holds at `now`, as the painter hands it over:
/// the points, their times and the clock.
fn presented(sampler: &mut Sampler, now: Instant) {
    let line: Vec<[f32; 2]> = sampler.line().iter().map(|at| [at.x, at.y]).collect();
    let born: Vec<u32> = sampler.born().collect();
    let clock = sampler.elapsed(now);
    sampler.shown(&line, &born, clock);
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
    // The GPUI shell draws the line whole and opaque, so its release is the whole path.
    assert_eq!(
        sampler.finish(PhysicalPoint([33, 44])),
        PointerPath(vec![
            PathPoint::opaque(PhysicalPoint([0, 0])),
            PathPoint::opaque(PhysicalPoint([19, 25])),
            PathPoint::opaque(PhysicalPoint([31, 40])),
            PathPoint::opaque(PhysicalPoint([33, 44])),
        ])
    );
}

/// Each point's alpha follows the clock, and the release reads the clock of the last frame the
/// line was drawn at. Mutation: stamp the line once, or finish at another clock.
#[test]
fn the_line_s_alpha_follows_the_clock_and_the_release_keeps_its_last_frame() {
    let mut sampler = Sampler::fading(GestureId(3), recorder(REFERENCE_DISPLAY));
    let start = Instant::now();
    let after = |millis: u64| start + Duration::from_millis(millis);
    assert!(sampler.sample(PhysicalPoint([100, 0]), after(0)));
    let faded = |sampler: &Sampler, millis| sampler.faded(after(millis)).collect::<Vec<_>>();
    assert_eq!(faded(&sampler, 0), [255, 255]);
    assert_eq!(faded(&sampler, 750), [128, 128]);
    assert_eq!(faded(&sampler, 1_500), [0, 0]);
    sampler.frame(after(750));
    presented(&mut sampler, after(750));
    assert!(!sampler.sample(PhysicalPoint([100, 0]), after(1_500)));
    let released = sampler.finish(PhysicalPoint([104, 0]));
    assert_eq!(released.0.len(), 2);
    assert!(
        released.0.iter().all(|point| point.alpha == 128),
        "each point at the alpha the last frame drew it at, not the release's clock"
    );
    assert_eq!(
        released.0.iter().map(|point| point.at).collect::<Vec<_>>(),
        [PhysicalPoint([0, 0]), PhysicalPoint([100, 0])],
        "the key-up pointer adds no point it didn't draw"
    );
}

/// A fading release before the stage showed anything carries no ink: the user saw none.
/// Mutation: build the release from the newest sample instead of the shown line.
#[test]
fn a_release_before_the_first_show_carries_no_ink() {
    let mut sampler = Sampler::fading(GestureId(3), recorder(REFERENCE_DISPLAY));
    let start = Instant::now();
    assert!(sampler.sample(PhysicalPoint([100, 0]), start));
    sampler.frame(start);
    assert_eq!(
        sampler.finish(PhysicalPoint([100, 0])),
        PointerPath(Vec::new())
    );
}

/// A point kept after the last drawn frame never reaches the release: the release carries the
/// line the user last saw. Mutation: build the release from the newest sample instead.
#[test]
fn a_point_added_after_the_last_frame_is_not_released() {
    let mut sampler = Sampler::fading(GestureId(3), recorder(REFERENCE_DISPLAY));
    let start = Instant::now();
    let after = |millis: u64| start + Duration::from_millis(millis);
    assert!(sampler.sample(PhysicalPoint([100, 0]), after(0)));
    sampler.frame(after(0));
    presented(&mut sampler, after(0));
    assert!(sampler.sample(PhysicalPoint([200, 0]), after(500)));
    let released = sampler.finish(PhysicalPoint([200, 0]));
    assert_eq!(
        released.0.iter().map(|point| point.at).collect::<Vec<_>>(),
        [PhysicalPoint([0, 0]), PhysicalPoint([100, 0])],
        "only what was drawn"
    );
}

/// With no cursor to read, the fade still follows the clock the frame was handed at.
#[test]
fn a_frame_without_a_sample_still_moves_the_release_s_clock() {
    let mut sampler = Sampler::fading(GestureId(3), recorder(REFERENCE_DISPLAY));
    let start = Instant::now();
    let after = |millis: u64| start + Duration::from_millis(millis);
    assert!(sampler.sample(PhysicalPoint([100, 0]), after(0)));
    sampler.frame(after(0));
    sampler.frame(after(750));
    presented(&mut sampler, after(750));
    let released = sampler.finish(PhysicalPoint([100, 0]));
    assert!(
        released.0.iter().all(|point| point.alpha == 128),
        "the last frame's clock, not the sample's"
    );
}

/// A release across a path that filled and thinned carries exactly the line the last frame
/// drew, point for point.
#[test]
fn a_release_across_thinning_carries_the_drawn_line() {
    let start = Instant::now();
    let mut sampler = Sampler::fading(GestureId(3), recorder([8192, 100]));
    // A sample every 16 ms, the least time between kept points: the path fills and thins.
    let step = Duration::from_millis(16);
    let place = |at: u32| i32::try_from(100 + 2 * at).expect("small");
    for at in 0..2_100u32 {
        let now = start + step * at;
        assert!(sampler.sample(PhysicalPoint([place(at), 0]), now));
        sampler.frame(now);
    }
    let drawn: Vec<(PhysicalPoint, u8)> = sampler
        .line()
        .iter()
        .zip(sampler.faded(sampler.drawn()))
        .map(|(at, alpha)| (pixel(*at), alpha))
        .collect();
    assert!(drawn.len() > 1, "the drawn line has points");
    let drawn_at = sampler.drawn();
    presented(&mut sampler, drawn_at);
    let released: Vec<(PhysicalPoint, u8)> = sampler
        .finish(PhysicalPoint([place(2_099), 0]))
        .0
        .into_iter()
        .map(|point| (point.at, point.alpha))
        .collect();
    assert_eq!(released, drawn);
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
