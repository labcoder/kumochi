//! How loud a voice is now, for Kumo to follow. The audio side stores one level for each
//! chunk it already holds, and a frame reads the latest, so nothing per sample crosses threads.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::presence::kumo::Mood;

#[cfg(test)]
#[path = "level_tests.rs"]
mod tests;

/// A chunk this quiet or quieter, in dB below full scale, shows no level.
const QUIET_DBFS: f32 = -50.0;
/// A chunk this loud or louder shows the whole level.
const LOUD_DBFS: f32 = -10.0;

/// The latest level of one voice, from 0 to 1. Clones share it: its audio owner writes, and
/// frames read.
#[derive(Clone, Default)]
pub struct VoiceLevel(Arc<AtomicU32>);

impl VoiceLevel {
    /// The level last stored, or 0 before any.
    pub fn read(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    /// Stores the level of one microphone chunk.
    pub(crate) fn hear(&self, samples: &[i16]) {
        self.store(level(rms_i16(samples)));
    }

    /// Stores the level of one output buffer.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the speaker writes its level in a later change")
    )]
    pub(crate) fn play(&self, out: &[f32]) {
        self.store(level(rms_f32(out)));
    }

    /// Nothing is heard or played any more.
    pub(crate) fn clear(&self) {
        self.store(0.0);
    }

    fn store(&self, level: f32) {
        self.0.store(level.to_bits(), Ordering::Relaxed);
    }
}

impl fmt::Debug for VoiceLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("VoiceLevel").field(&self.read()).finish()
    }
}

/// The level Kumo follows in `mood`: what it hears while listening, what it plays while
/// speaking, and nothing otherwise.
pub fn following(mood: Mood, heard: &VoiceLevel, spoken: &VoiceLevel) -> f32 {
    match mood {
        Mood::Listening => heard.read(),
        Mood::Speaking => spoken.read(),
        _ => 0.0,
    }
}

/// An RMS at full scale 1, mapped linearly in decibels from [`QUIET_DBFS`] to [`LOUD_DBFS`].
fn level(rms: f32) -> f32 {
    if rms.is_nan() {
        return 0.0;
    }
    let dbfs = 20.0 * rms.log10();
    ((dbfs - QUIET_DBFS) / (LOUD_DBFS - QUIET_DBFS)).clamp(0.0, 1.0)
}

fn rms_i16(samples: &[i16]) -> f32 {
    let sum = samples
        .iter()
        .map(|&sample| {
            let x = f32::from(sample) / 32768.0;
            x * x
        })
        .sum();
    root_mean(sum, samples.len())
}

fn rms_f32(out: &[f32]) -> f32 {
    root_mean(out.iter().map(|x| x * x).sum(), out.len())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "an audio buffer's length is far below 2^24"
)]
fn root_mean(sum: f32, len: usize) -> f32 {
    if len == 0 {
        0.0
    } else {
        (sum / len as f32).sqrt()
    }
}
