use std::f32::consts::PI;

use super::{Duration, Instant, KumoRate, Mood, Wake};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Smoke {
    Off,
    Flow,
    Panel,
}

const SECONDS_PER_PUFF: f32 = 0.84;

#[derive(Debug, Default)]
pub(super) struct Drift {
    last: Option<Instant>,
    phase: f32,
}

impl Drift {
    pub(super) fn step(
        &mut self,
        now: Instant,
        smoke: Smoke,
        mood: Mood,
        rate: KumoRate,
        wake: &mut Wake,
    ) -> f32 {
        if smoke == Smoke::Off {
            *self = Self::default();
            return 0.0;
        }
        let flow = smoke == Smoke::Flow
            || matches!(
                mood,
                Mood::Listening | Mood::Thinking | Mood::Working | Mood::Speaking
            );
        let elapsed = self
            .last
            .map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f32())
            / SECONDS_PER_PUFF;
        if flow {
            self.phase = (self.phase + elapsed).fract();
        } else if self.phase > 0.0 {
            let remaining = (1.0 - self.phase).sqrt() - elapsed * 0.5;
            self.phase = if remaining > 0.0 {
                1.0 - remaining * remaining
            } else {
                0.0
            };
        }
        self.last = (flow || self.phase > 0.0).then_some(now);
        if self.last.is_some() && *wake != Wake::Frame {
            let next = now + Duration::from_secs_f32(1.0 / 24.0);
            *wake = match (rate, *wake) {
                (KumoRate::Uncapped, _) => Wake::Frame,
                (_, Wake::At(at)) => Wake::At(at.min(next)),
                _ => Wake::At(next),
            };
        }
        self.phase
    }
}

pub(super) fn sample(mut puffs: [[f32; 4]; 3], phase: f32) -> [[f32; 4]; 3] {
    if phase <= 0.0 {
        return puffs;
    }
    let [near, mid, far] = puffs;
    let t = phase - phase.round();
    let bend = 0.5 * (1.0 - (PI * t).cos());
    for i in 0..3 {
        let advance = (far[i] - near[i]) * 0.5 * t;
        let sway = (mid[i] - f32::midpoint(near[i], far[i])) * bend;
        puffs[0][i] += advance + sway;
        puffs[1][i] += advance - sway;
        puffs[2][i] += advance + sway;
    }
    let fade = t.abs() * 2.0;
    puffs[if t < 0.0 { 0 } else { 2 }][3] *= 1.0 - fade * fade * (3.0 - 2.0 * fade);
    puffs
}
