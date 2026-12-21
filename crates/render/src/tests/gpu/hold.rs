use crate::{
    Gpu, GpuFailure, Mesh, View,
    stage::{Clock, FrameBuf, Hold},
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
    }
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
    gpu.write_hold_mask(
        &mut Mesh::new(),
        stroke,
        start + Duration::from_millis(500),
        IMAGE,
    )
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
    let mut mesh = Mesh::new();
    gpu.write_hold_mask(&mut mesh, hold(start, 1, &[0; 3]), start, IMAGE)
        .expect("mesh and full-target mask fit");
    assert_eq!(draw(&mut gpu), [OPAQUE, [0xff; 4], CLEAR]);
    assert_eq!(gpu.charged(), OPEN_BYTES + 24 * 16 * 20 + COVERAGE_BYTES);
    let mut unused = Mesh::new();
    let half = start + Duration::from_millis(250);
    gpu.write_hold_mask(&mut unused, hold(start, 1, &[0; 3]), half, IMAGE)
        .expect("only a new clock");
    assert!(unused.indices().is_empty(), "clock updates do not rebuild");
    let [core, rim, outside] = draw(&mut gpu);
    assert!(
        (127..=128).contains(&core[3]),
        "retraces and both layers must not increase coverage: {core:?}"
    );
    assert_eq!([core[2], rim[0], rim[1], rim[2], rim[3]], [core[3]; 5]);
    assert!(
        core[0] > core[1] && core[1] > 0 && core[0] < core[2],
        "the core wins: {core:?}"
    );
    assert_eq!(outside, CLEAR);
    assert_eq!(
        gpu.write_hold_mask(&mut unused, hold(start, 1, &[0; 3]), start, IMAGE),
        Err(GpuFailure::Mismatch),
        "an older clock does not replace the admitted one"
    );
    assert_eq!(draw(&mut gpu), [core, rim, outside]);
    let later = start + Duration::from_millis(500);
    gpu.write_hold_mask(&mut mesh, hold(start, 2, &[0, 500, 500]), later, IMAGE)
        .expect("a later revision replaces the previous mesh");
    assert_eq!(draw(&mut gpu)[0], OPAQUE, "the new retrace is still opaque");
    assert_eq!(
        gpu.write_hold_mask(&mut mesh, hold(start, 3, &[0, 500, 501]), later, IMAGE),
        Err(GpuFailure::Mismatch)
    );
    assert_eq!(draw(&mut gpu), [CLEAR; 3], "refusal clears the old mask");
    gpu.release_target(target).expect("its own target");
}

#[test]
fn the_mask_refuses_before_allocating_past_its_budget() {
    let _one_at_a_time = shared();
    let mut gpu = Gpu::software(OPEN_BYTES + COVERAGE_BYTES - 1).expect("software adapter");
    let start = Instant::now();
    assert_eq!(
        gpu.write_hold_mask(&mut Mesh::new(), hold(start, 1, &[0; 3]), start, IMAGE),
        Err(GpuFailure::Budget)
    );
    assert_eq!((gpu.charged(), gpu.line_len()), (OPEN_BYTES, 0));
}
