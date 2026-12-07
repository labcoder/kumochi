//! The level's mapping: RMS, decibels onto 0 to 1, and what a slot reads.

use super::{VoiceLevel, following, level, rms_f32, rms_i16};
use crate::presence::kumo::Mood;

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

#[test]
fn listening_follows_what_it_hears_and_speaking_what_it_plays() {
    let (heard, spoken) = (VoiceLevel::default(), VoiceLevel::default());
    heard.hear(&[i16::MIN; 960]);
    // An RMS of 0.1 is -20 dBFS.
    spoken.play(&[0.1; 960]);
    assert_eq!(
        following(Mood::Listening, &heard, &spoken).to_bits(),
        1.0f32.to_bits(),
        "listening"
    );
    let speaking = following(Mood::Speaking, &heard, &spoken);
    assert!(close(speaking, 0.75), "{speaking}");
    for mood in [Mood::Ready, Mood::Thinking, Mood::Working, Mood::Offline] {
        assert_eq!(
            following(mood, &heard, &spoken).to_bits(),
            0.0f32.to_bits(),
            "{mood:?}"
        );
    }
}
