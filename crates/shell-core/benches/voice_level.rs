//! The audio side's voice level per chunk, in release; `cargo xtask bench voice` builds and runs
//! it. Each timed call is new on the audio path, so its whole time is the change's: `hear` at a
//! 48 kHz chunk and at the largest the wire allows (192 kHz), and `play` over a stereo callback
//! buffer of 480 frames (a 10 ms shared-mode period at 48 kHz) and of 1,024 frames, beside the
//! timer's own cost.
#![expect(
    clippy::print_stdout,
    reason = "timing samples are the benchmark output"
)]

use std::hint::black_box;
use std::time::{Duration, Instant};

use kumochi_shell_core::voice::level::VoiceLevel;

/// Chunks timed at each size, after as many unrecorded warm-up chunks.
const CHUNKS: usize = 200_000;

/// p50 and p99 in nanoseconds.
fn spread(walls: &mut [Duration]) -> [u128; 2] {
    walls.sort_unstable();
    [50, 99].map(|q| walls[(walls.len() - 1) * q / 100].as_nanos())
}

fn main() {
    let mut walls = Vec::with_capacity(CHUNKS);
    for _ in 0..CHUNKS {
        let started = Instant::now();
        black_box(started);
        walls.push(started.elapsed());
    }
    let [p50, p99] = spread(&mut walls);
    println!("voice timer chunks={CHUNKS} p50_ns={p50} p99_ns={p99}");
    let slot = VoiceLevel::default();
    for samples in [960u16, 3_840] {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "a sine of amplitude 12000 stays inside i16"
        )]
        let chunk: Vec<i16> = (0..samples)
            .map(|k| (12_000.0 * (f32::from(k % 48) * std::f32::consts::TAU / 48.0).sin()) as i16)
            .collect();
        for counted in [false, true] {
            walls.clear();
            for _ in 0..CHUNKS {
                let started = Instant::now();
                slot.hear_for_tests(black_box(&chunk));
                walls.push(started.elapsed());
            }
            if counted {
                let [p50, p99] = spread(&mut walls);
                println!(
                    "voice hear samples={samples} chunks={CHUNKS} p50_ns={p50} p99_ns={p99} level={}",
                    black_box(slot.read())
                );
            }
        }
    }
    for frames in [480u16, 1_024] {
        let out: Vec<f32> = (0..frames)
            .flat_map(|k| {
                let x = 0.366 * (f32::from(k % 48) * std::f32::consts::TAU / 48.0).sin();
                [x, x]
            })
            .collect();
        for counted in [false, true] {
            walls.clear();
            for _ in 0..CHUNKS {
                let started = Instant::now();
                slot.play_for_tests(black_box(&out));
                walls.push(started.elapsed());
            }
            if counted {
                let [p50, p99] = spread(&mut walls);
                println!(
                    "voice play frames={frames} channels=2 buffers={CHUNKS} p50_ns={p50} p99_ns={p99} level={}",
                    black_box(slot.read())
                );
            }
        }
    }
}
