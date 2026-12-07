//! The level's mapping: RMS, decibels onto 0 to 1, and what a slot reads.

use super::{VoiceLevel, level, rms_f32, rms_i16};

fn close(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= 1e-5
}

/// Twenty whole periods of a 48-sample sine of `amplitude`.
fn sine(amplitude: f32) -> Vec<f32> {
    (0..960u16)
        .map(|k| amplitude * (std::f32::consts::TAU * f32::from(k % 48) / 48.0).sin())
        .collect()
}

#[test]
fn a_sines_rms_is_its_amplitude_over_root_two() {
    let float = rms_f32(&sine(0.5));
    assert!(close(float, 0.5 / std::f32::consts::SQRT_2), "{float}");
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the sine stays inside i16 at 16384"
    )]
    let pcm: Vec<i16> = sine(16384.0).iter().map(|&x| x.round() as i16).collect();
    let int = rms_i16(&pcm);
    assert!(close(int, 0.5 / std::f32::consts::SQRT_2), "{int}");
}

#[test]
fn minus_50_to_minus_10_dbfs_maps_onto_0_to_1() {
    let at = |dbfs: f32| level(10f32.powf(dbfs / 20.0));
    assert!(close(at(-50.0), 0.0), "{}", at(-50.0));
    assert!(close(at(-30.0), 0.5), "{}", at(-30.0));
    assert!(close(at(-20.0), 0.75), "{}", at(-20.0));
    assert!(close(at(-10.0), 1.0), "{}", at(-10.0));
    assert_eq!(level(0.0).to_bits(), 0.0f32.to_bits(), "silence");
    assert_eq!(rms_i16(&[]).to_bits(), 0.0f32.to_bits(), "an empty chunk");
}

#[test]
fn full_scale_reads_1_and_nan_reads_0_until_cleared() {
    let slot = VoiceLevel::default();
    assert_eq!(slot.read().to_bits(), 0.0f32.to_bits(), "a new slot");
    let reader = slot.clone();
    slot.hear(&[i16::MIN; 960]);
    assert_eq!(reader.read().to_bits(), 1.0f32.to_bits(), "full scale");
    slot.play(&[0.5, f32::NAN]);
    assert_eq!(reader.read().to_bits(), 0.0f32.to_bits(), "NaN");
    slot.hear(&[i16::MAX; 960]);
    slot.clear();
    assert_eq!(reader.read().to_bits(), 0.0f32.to_bits(), "cleared");
}

/// Chunks timed at each size, after as many unrecorded warm-up chunks.
const CHUNKS: usize = 200_000;

/// The audio side's cost per chunk, in nanoseconds. Each call is new, so its whole time is the
/// change's: `hear` at a 48 kHz chunk and at the largest the wire allows (192 kHz).
#[test]
#[ignore = "a release measurement of the audio side's level, run by cargo xtask bench voice"]
fn the_voice_level_per_chunk() {
    use std::hint::black_box;
    use std::time::{Duration, Instant};

    let p = |walls: &mut [Duration]| {
        walls.sort_unstable();
        [50, 99].map(|q| walls[(walls.len() - 1) * q / 100].as_nanos())
    };
    let mut walls = Vec::with_capacity(CHUNKS);
    for _ in 0..CHUNKS {
        let started = Instant::now();
        black_box(started);
        walls.push(started.elapsed());
    }
    let [p50, p99] = p(&mut walls);
    eprintln!("voice timer chunks={CHUNKS} p50_ns={p50} p99_ns={p99}");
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
                slot.hear(black_box(&chunk));
                walls.push(started.elapsed());
            }
            if counted {
                let [p50, p99] = p(&mut walls);
                eprintln!(
                    "voice hear samples={samples} chunks={CHUNKS} p50_ns={p50} p99_ns={p99} level={}",
                    black_box(slot.read())
                );
            }
        }
    }
}
