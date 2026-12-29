use std::f32::consts::TAU;

use super::{Duration, Instant, KumoStyle, Motion, Wake, Words};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Cloud {
    yaw: f32,
    pitch: f32,
    fleece: f32,
    compression: f32,
}

impl Cloud {
    pub(super) fn packed(self) -> [f32; 4] {
        [
            self.yaw.sin(),
            self.pitch.sin(),
            self.fleece,
            self.compression,
        ]
    }
}

#[derive(Debug, Default)]
pub(super) struct Turn {
    breeze: Option<Instant>,
}

impl Turn {
    pub(super) fn step(
        &mut self,
        style: KumoStyle,
        motion: Motion,
        now: Instant,
        words: &mut Words,
        wake: &mut Wake,
    ) {
        if motion == Motion::Reduced || style == KumoStyle::Current {
            *self = Self::default();
            return;
        }
        let [left, right] = words.eyes;
        let dx = f32::midpoint(left[0], right[0]);
        let dy = f32::midpoint(left[1], right[1]) - super::EYE[1];
        words.cloud.yaw = (2.6 * dx).clamp(-0.36, 0.36);
        words.cloud.pitch = (-1.8 * dy - words.pose[2] * 0.45).clamp(-0.27, 0.27);
        for eye in &mut words.eyes {
            eye[0] -= 0.9 * dx;
            eye[1] -= 0.87 * dy;
        }
        if !matches!(style, KumoStyle::Cotton | KumoStyle::CottonOutline) {
            self.breeze = None;
            return;
        }
        words.cloud.compression = ((1.0 - words.pose[1]) * 3.2).clamp(0.0, 1.0);
        let start = *self.breeze.get_or_insert(now);
        let elapsed = now.saturating_duration_since(start);
        let seconds = (elapsed - Duration::from_secs(elapsed.as_secs() / 14 * 14)).as_secs_f32();
        words.cloud.fleece = phase(TAU * seconds / 14.0);
        let next = now + Duration::from_secs_f32(1.0 / 15.0);
        *wake = match *wake {
            Wake::None => Wake::At(next),
            Wake::At(at) => Wake::At(at.min(next)),
            Wake::Frame => Wake::Frame,
        };
    }
}

// The two prevailing winds in cotton() nearly cancel twice each lap. Invert their
// combined travel so the perimeter keeps moving through those turns.
fn phase(angle: f32) -> f32 {
    let (mut low, mut high) = (0.0_f32, TAU);
    let target = angle + 0.4 * 0.7_f32.sin();
    for _ in 0..16 {
        let u = f32::midpoint(low, high);
        if u + 0.4 * (2.0 * u + 0.7).sin() < target {
            low = u;
        } else {
            high = u;
        }
    }
    f32::midpoint(low, high)
}
