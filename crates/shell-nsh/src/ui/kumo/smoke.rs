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
    pub(super) fn hold(&mut self, delay: Duration) {
        if let Some(last) = &mut self.last {
            *last += delay;
        }
    }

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
        let elapsed = self.last.map_or(0.0, |at| {
            let elapsed = now.saturating_duration_since(at);
            if flow {
                Duration::new(elapsed.as_secs() % 21, elapsed.subsec_nanos()).as_secs_f32()
            } else {
                elapsed.as_secs_f32()
            }
        }) / SECONDS_PER_PUFF;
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
