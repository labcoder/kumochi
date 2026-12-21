use kumochi_protocol::{
    geometry::{DisplayRef, PhysicalRect, TrailSample},
    message::GestureId,
};

use crate::{
    Gpu, GpuFailure, HoldLine, Mesh, View,
    stage::{Clock, FrameBuf, Hold, HoldPaint},
};
use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

use super::{OPEN_BYTES, shared};

const IMAGE: [u32; 2] = [24, 16];
const OPAQUE: [u8; 4] = [0x93, 0x14, 0xff, 0xff];
const CLEAR: [u8; 4] = [0; 4];
const COVERAGE_BYTES: u64 = 24 * 16 * 8 + 16;
const POINTS: [[f32; 2]; 3] = [[4.0, 8.0], [20.0, 8.0], [4.0, 8.0]];

fn hold(start: Instant, revision: u64, births: &[u32]) -> Hold<'_> {
    Hold {
        revision,
        clock: Clock {
            start,
            fade_ms: NonZeroU32::new(500).expect("positive fade"),
        },
        points: &POINTS,
        births,
        width: 8.0,
        first: 0,
        plateau_ms: 0,
        frozen: false,
    }
}

#[test]
fn a_live_hold_prunes_expired_geometry_and_interpolates_the_release_alphas() {
    let _one_at_a_time = shared();
    let mut gpu =
        Gpu::software(OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES).expect("software adapter");
    let target = gpu.target(24, 16).expect("target");
    let start = Instant::now();
    let display = DisplayRef(PhysicalRect {
        origin: [-24, 0],
        size: IMAGE,
    });
    let samples = [
        TrailSample {
            offset: [2, 0],
            born_ms: 0,
        },
        TrailSample {
            offset: [4, 8],
            born_ms: 100,
        },
        TrailSample {
            offset: [20, 8],
            born_ms: 100,
        },
    ];
    let line = HoldLine {
        gesture: GestureId(1),
        display,
        start,
        frozen_at: None,
        samples: &samples,
        width: 8.0,
    };
    let frozen = HoldLine {
        frozen_at: Some(start + Duration::from_millis(1499)),
        ..line
    };
    let thawed = HoldLine {
        start: start + Duration::from_millis(201),
        ..line
    };
    let mut before_expiry = None;
    let mut mesh = Mesh::new();
    for (stroke, revision, stage_ms, elapsed, middle) in [
        (line, 1, 1499, 1499, 153),
        (line, 1, 1500, 1500, 153),
        (line, 1, 1550, 1550, 141),
        (frozen, 1, 1600, 1499, 153),
        (frozen, 1, 1700, 1499, 153),
        (thawed, 2, 1701, 1500, 153),
    ] {
        assert_eq!(
            gpu.write_live_hold(
                &mut mesh,
                stroke,
                revision,
                start + Duration::from_millis(stage_ms),
                IMAGE
            ),
            Some(Ok(HoldPaint::Timed(elapsed))),
            "the receipt follows the frozen clock, not its later stage time"
        );
        gpu.draw(
            &target,
            &FrameBuf::new(),
            None,
            &[],
            View {
                origin: [0.0; 2],
                scale: 1.0,
            },
        )
        .expect("hold submitted");
        let pixels = gpu.read(&target);
        if elapsed >= 1500 {
            assert_eq!(
                pixels[3 * 24 + 3],
                CLEAR,
                "the expired prefix contributes no bridge"
            );
            assert_eq!(gpu.line_len(), 36, "the new suffix still holds one segment");
        } else {
            assert_eq!(gpu.line_len(), 72, "the old suffix held two segments");
        }
        assert!(
            pixels[8 * 24 + 12][3].abs_diff(middle) <= 2,
            "the midpoint interpolates the endpoint alphas"
        );
        assert_eq!(pixels[8 * 24 + 21], OPAQUE, "the head remains opaque");
        if elapsed == 1499 {
            if let Some(expected) = &before_expiry {
                assert_eq!(&pixels, expected, "the frozen frame keeps its exact pixels");
            } else {
                before_expiry = Some(pixels);
            }
        }
    }
    let line = HoldLine {
        display: DisplayRef(PhysicalRect {
            size: [7680, 4320],
            ..thawed.display.0
        }),
        ..thawed
    };
    assert_eq!(
        gpu.write_live_hold(
            &mut mesh,
            line,
            3,
            thawed.start + Duration::from_millis(1501),
            IMAGE
        ),
        Some(Err(())),
        "a trail for a different display is not a budget fallback"
    );
    assert_eq!(gpu.line_len(), 0);
}

#[test]
fn a_hold_draws_its_opaque_stroke_when_the_mask_cannot_fit() {
    let _one_at_a_time = shared();
    let limit = OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES - 1;
    let mut gpu = Gpu::software(limit).expect("software adapter");
    let target = gpu.target(24, 16).expect("target");
    let start = Instant::now();
    let frozen = start + Duration::from_millis(2000);
    let samples = [
        TrailSample {
            offset: [4, 8],
            born_ms: 0,
        },
        TrailSample {
            offset: [20, 8],
            born_ms: 100,
        },
    ];
    let line = HoldLine {
        gesture: GestureId(1),
        display: DisplayRef(PhysicalRect {
            origin: [0, 0],
            size: IMAGE,
        }),
        start,
        frozen_at: Some(frozen),
        samples: &samples,
        width: 8.0,
    };
    assert_eq!(
        gpu.write_live_hold(&mut Mesh::new(), line, 1, frozen, IMAGE),
        Some(Ok(HoldPaint::Opaque))
    );
    assert_eq!(
        gpu.charged(),
        limit + 1 - COVERAGE_BYTES,
        "no mask was charged"
    );
    let draw = |gpu: &mut Gpu| {
        gpu.draw(
            &target,
            &FrameBuf::new(),
            None,
            &[],
            View {
                origin: [0.0; 2],
                scale: 1.0,
            },
        )
        .expect("hold submitted");
        gpu.read(&target)[8 * 24 + 12]
    };
    assert_eq!(draw(&mut gpu), OPAQUE);
    gpu.clear_live_hold();
    assert_eq!(draw(&mut gpu), CLEAR);
}

#[test]
fn the_mask_interpolates_between_births_and_keeps_each_cap_at_its_birth() {
    let _one_at_a_time = shared();
    let mut gpu =
        Gpu::software(OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES).expect("software adapter");
    let target = gpu.target(24, 16).expect("target");
    let start = Instant::now();
    let points = [[4.5, 8.0], [20.5, 8.0]];
    let stroke = Hold {
        points: &points,
        ..hold(start, 1, &[0, 500])
    };
    gpu.write_hold_mask(stroke, start + Duration::from_millis(500), IMAGE)
        .expect("different births");
    gpu.draw(
        &target,
        &FrameBuf::new(),
        None,
        &[],
        View {
            origin: [0.0; 2],
            scale: 1.0,
        },
    )
    .expect("mask submits");
    let pixels = gpu.read(&target);
    assert_eq!(pixels[7 * 24 + 3], CLEAR, "the first cap expired");
    assert!(
        (127..=128).contains(&pixels[7 * 24 + 12][3]),
        "the middle is halfway between births"
    );
    assert_eq!(pixels[7 * 24 + 21], OPAQUE, "the second cap is new");
    assert!(
        [[127; 4], [128; 4]].contains(&pixels[10 * 24 + 23]),
        "the round rim covers two of four samples there"
    );
    assert_eq!(
        pixels[11 * 24 + 23],
        CLEAR,
        "the cap does not fill the corner of the quad"
    );
    gpu.release_target(target).expect("its own target");
}

#[test]
fn the_mask_keeps_the_strongest_sample_and_does_not_rebuild_on_the_clock() {
    let _one_at_a_time = shared();
    let mut gpu =
        Gpu::software(OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES).expect("software adapter");
    let target = gpu.target(24, 16).expect("target");
    let frame = FrameBuf::new();
    let draw = |gpu: &mut Gpu| {
        gpu.draw(
            &target,
            &frame,
            None,
            &[],
            View {
                origin: [0.0; 2],
                scale: 1.0,
            },
        )
        .expect("mask submits");
        let pixels = gpu.read(&target);
        [[9, 7], [9, 11], [9, 13]].map(|[x, y]| pixels[y * 24 + x])
    };
    let start = Instant::now();
    gpu.write_hold_mask(hold(start, 1, &[0; 3]), start, IMAGE)
        .expect("mesh and full-target mask fit");
    assert_eq!(draw(&mut gpu), [OPAQUE, [0xff; 4], CLEAR]);
    assert_eq!(gpu.charged(), OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES);
    let half = start + Duration::from_millis(250);
    let clock_only = Hold {
        points: &[],
        births: &[],
        ..hold(start, 1, &[0; 3])
    };
    gpu.write_hold_mask(clock_only, half, IMAGE)
        .expect("only a new clock");
    let [core, rim, outside] = draw(&mut gpu);
    assert!(
        [[73, 10, 127, 127], [74, 10, 128, 128]].contains(&core),
        "the core wins without building up on retraces: {core:?}"
    );
    assert_eq!(rim, [core[3]; 4]);
    assert_eq!(outside, CLEAR);
    assert_eq!(
        gpu.write_hold_mask(clock_only, start, IMAGE),
        Err(GpuFailure::Mismatch),
        "an older clock does not replace the admitted one"
    );
    assert_eq!(draw(&mut gpu), [core, rim, outside]);
    let frozen = Hold {
        frozen: true,
        ..clock_only
    };
    gpu.write_hold_mask(frozen, start, IMAGE)
        .expect("key-up can freeze before a later queued moving frame without uploading geometry");
    assert_eq!(draw(&mut gpu), [OPAQUE, [0xff; 4], CLEAR]);
    assert_eq!(
        gpu.write_hold_mask(clock_only, half, IMAGE),
        Err(GpuFailure::Mismatch)
    );
    gpu.write_hold_mask(frozen, start, IMAGE)
        .expect("the same frozen clock still has its mesh");
    let later = start + Duration::from_millis(500);
    gpu.write_hold_mask(hold(start, 2, &[0, 500, 500]), later, IMAGE)
        .expect("a later revision replaces the previous mesh");
    assert_eq!(draw(&mut gpu)[0], OPAQUE, "the new retrace is still opaque");
    assert_eq!(
        gpu.write_hold_mask(hold(start, 3, &[0, 500, 501]), later, IMAGE),
        Err(GpuFailure::Mismatch)
    );
    assert_eq!(draw(&mut gpu), [CLEAR; 3], "refusal clears the old mask");
    assert_eq!(
        gpu.charged(),
        OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES,
        "a same-size hold can reuse the idle mask"
    );
    let another = gpu
        .target(1, 1)
        .expect("budget pressure evicts the idle mask");
    assert_eq!(gpu.charged(), OPEN_BYTES + 24 * 16 * 20 + 20);
    gpu.release_target(another).expect("its own target");
    gpu.release_target(target).expect("its own target");
}

#[test]
fn a_new_rim_stays_opaque_where_it_crosses_a_fading_core() {
    let _one_at_a_time = shared();
    let mut gpu =
        Gpu::software(OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES).expect("software adapter");
    let target = gpu.target(24, 16).expect("target");
    let start = Instant::now();
    let points = [
        [3.0, 8.0],
        [22.0, 8.0],
        [22.0, 14.0],
        [14.0, 14.0],
        [14.0, 2.0],
    ];
    let crossing = Hold {
        points: &points,
        ..hold(start, 1, &[0, 0, 250, 250, 250])
    };
    gpu.write_hold_mask(crossing, start + Duration::from_millis(250), IMAGE)
        .expect("an older horizontal core and a fresh vertical rim");
    gpu.draw(
        &target,
        &FrameBuf::new(),
        None,
        &[],
        View {
            origin: [0.0; 2],
            scale: 1.0,
        },
    )
    .expect("mask submits");
    let pixel = gpu.read(&target)[7 * 24 + 10];
    assert!(
        [[201, 137, 255, 255], [201, 138, 255, 255]].contains(&pixel),
        "the fresh rim fills the alpha left by the half-faded core: {pixel:?}"
    );
    gpu.release_target(target).expect("its own target");
}

#[test]
fn the_mask_refuses_before_allocating_past_its_budget() {
    let _one_at_a_time = shared();
    let mut gpu = Gpu::software(OPEN_BYTES + COVERAGE_BYTES - 1).expect("software adapter");
    let start = Instant::now();
    assert_eq!(
        gpu.write_hold_mask(hold(start, 1, &[0; 3]), start, IMAGE),
        Err(GpuFailure::Budget)
    );
    assert_eq!((gpu.charged(), gpu.line_len()), (OPEN_BYTES, 0));
}
