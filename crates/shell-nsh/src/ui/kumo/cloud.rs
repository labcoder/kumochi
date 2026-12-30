//! Pointer-driven gaze and turn for the five responsive looks, and Cotton's breeze.

use std::f32::consts::TAU;

use super::{Duration, Input, Instant, KumoStyle, Motion, Wake, Words};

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

#[derive(Default)]
pub(super) struct Turn {
    breeze: Option<Instant>,
    target: [f32; 2],
    eyes: [f32; 2],
    body: [f32; 2],
    moving: Option<Instant>,
}

impl std::fmt::Debug for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Turn")
            .field("moving", &self.moving.is_some())
            .finish_non_exhaustive()
    }
}

impl Turn {
    #[expect(
        clippy::float_cmp,
        reason = "an unchanged pointer must not start a new frame clock"
    )]
    pub(super) fn look(&mut self, target: [f32; 2], now: Instant) -> bool {
        if self.target == target {
            return false;
        }
        self.target = target;
        if self.moving.is_some() {
            return false;
        }
        self.moving = Some(now);
        true
    }

    fn follow(&mut self, now: Instant, wake: &mut Wake) {
        let Some(last) = self.moving else { return };
        let seconds = now.saturating_duration_since(last).as_secs_f32();
        let mut moving = false;
        for (offset, lag) in [(&mut self.eyes, 0.045), (&mut self.body, 0.105)] {
            let remaining = (-seconds / lag).exp();
            for (current, target) in offset.iter_mut().zip(self.target) {
                let gap = (*current - target) * remaining;
                *current = if gap.abs() > 0.002 {
                    moving = true;
                    target + gap
                } else {
                    target
                };
            }
        }
        self.moving = moving.then_some(now);
        if moving {
            *wake = Wake::Frame;
        }
    }

    pub(super) fn step(&mut self, input: Input, now: Instant, words: &mut Words, wake: &mut Wake) {
        let style = input.style;
        if style == KumoStyle::Current {
            *self = Self::default();
            return;
        }
        if input.averted {
            words.eyes = [-0.2, 0.2].map(|x| [x, 0.4, 0.069, 0.018]);
            let bend = if style == KumoStyle::Skylight {
                1.0
            } else {
                0.024
            };
            words.lids = [[0.0, 0.0, 0.0, bend]; 2];
            words.lid_support = 0.0;
            self.look([0.0; 2], now);
            self.eyes = [0.0; 2];
        }
        if input.motion == Motion::Reduced || !input.shader {
            *self = Self::default();
            return;
        }
        self.follow(now, wake);
        if style == KumoStyle::Skylight {
            words.cloud.yaw = 0.36 * self.body[0];
            words.cloud.pitch = 0.27 * self.body[1];
            for eye in &mut words.eyes {
                eye[0] += 0.042 * self.eyes[0];
                eye[1] -= 0.024 * self.eyes[1];
            }
            drift_wake(now, wake);
            return;
        }
        let [left, right] = words.eyes;
        let dx = f32::midpoint(left[0], right[0]);
        let dy = f32::midpoint(left[1], right[1]) - super::EYE[1];
        words.cloud.yaw = (2.6 * dx + 0.34 * self.body[0]).clamp(-0.36, 0.36);
        words.cloud.pitch =
            (-1.8 * dy - words.pose[2] * 0.45 + 0.23 * self.body[1]).clamp(-0.27, 0.27);
        for eye in &mut words.eyes {
            eye[0] += 0.051 * self.eyes[0] - 0.9 * dx;
            eye[1] -= 0.033 * self.eyes[1] + 0.87 * dy;
        }
        if !matches!(style, KumoStyle::Cotton | KumoStyle::CottonOutline) {
            self.breeze = None;
            return;
        }
        words.cloud.compression = ((1.0 - words.pose[1]) * 3.2).clamp(0.0, 1.0);
        let start = *self.breeze.get_or_insert(now);
        let elapsed = now.saturating_duration_since(start);
        let seconds = Duration::new(elapsed.as_secs() % 14, elapsed.subsec_nanos()).as_secs_f32();
        words.cloud.fleece = phase(TAU * seconds / 14.0);
        drift_wake(now, wake);
    }
}

fn drift_wake(now: Instant, wake: &mut Wake) {
    let next = now + Duration::from_secs_f32(1.0 / 15.0);
    *wake = match *wake {
        Wake::None => Wake::At(next),
        Wake::At(at) => Wake::At(at.min(next)),
        Wake::Frame => Wake::Frame,
    };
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
