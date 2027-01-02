//! Skylight's lobe weights, eyes and light for the presenter's current state.

use std::f32::consts::PI;

use kumochi_shell_core::presence::kumo::{Presentation, QUIET_BEND, eased};

use super::{DONE, Duration, Facts, Instant, Mood, Motion, Run, TAU, Words, between};

#[cfg(test)]
mod tests;

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn bump(t: f32, start: f32, peak: f32, end: f32) -> f32 {
    if t <= peak {
        smooth((t - start) / (peak - start))
    } else {
        1.0 - smooth((t - peak) / (end - peak))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Form {
    waves: Waves,
    gather: [f32; 3],
    pub(super) phase: f32,
    pub(super) overcast: f32,
    pub(super) averted: bool,
}

impl Form {
    fn new(time: Duration, sample: Sample) -> Self {
        let pair = Duration::new(time.as_secs() % 35, time.subsec_nanos());
        let seconds = pair
            .checked_sub(Duration::from_millis(17_500))
            .unwrap_or(pair);
        Self {
            waves: sample.waves,
            gather: sample.gather,
            phase: seconds.as_secs_f32() * (TAU / 17.5),
            overcast: sample.glow[3],
            averted: false,
        }
    }

    pub(super) fn movement(self) -> [f32; 4] {
        let [sin, cos] = self.waves.bob;
        [sin, cos, self.waves.pulse, f32::from(!self.averted)]
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the resolved native dark flag"
    )]
    /// The pose's words in the order `kumo.wgsl` indexes them, first in `w`.
    pub(super) fn packed(self, words: Words, header: f32, dusk: bool) -> [[f32; 4]; 8] {
        let [x, y, width, height] = words.eyes[0];
        let [left, smile, droop, bend] = words.lids[0];
        let [sin, cos] = self.waves.thought;
        let [rise, puff, fold] = self.gather;
        let [.., height_above_floor, opacity] = words.pose;
        let [x_phase, y_phase] = self.waves.work;
        [
            [x_phase, y_phase, height_above_floor, opacity],
            [x + 0.2, y - 0.4, width, height],
            [left, words.lids[1][0], droop, smile],
            [sin, cos, words.drift, bend],
            [rise, puff, fold, if dusk { -1.0 } else { header }],
            words.light,
            words.glow,
            words.fx,
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Waves {
    thought: [f32; 2],
    work: [f32; 2],
    pulse: f32,
    bob: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    waves: Waves,
    eye: [f32; 4],
    lids: [f32; 2],
    glow: [f32; 4],
    light: [f32; 4],
    gather: [f32; 3],
}

impl Sample {
    fn target(state: Mood, age: Duration, level: f32, motion: Motion, bob: [f32; 2]) -> Self {
        let t = age.as_secs_f32();
        let seconds = Duration::new(age.as_secs() % 100, age.subsec_nanos()).as_secs_f32();
        let mut sample = Self {
            waves: Waves::default(),
            eye: [0.0, 0.0, 0.052, 0.101],
            lids: [0.0; 2],
            glow: [0.04, 0.51, 0.385, 0.0],
            light: [147.0, 208.0, 255.0, 0.0],
            gather: [0.0; 3],
        };
        match state {
            Mood::Ready => {}
            Mood::Listening => {
                let v = if motion == Motion::Full { level } else { 0.38 };
                let (sin, cos) = (PI * t).sin_cos();
                sample.eye = [0.0, 0.023, 0.057, 0.121 * (1.0 + 0.3 * v)];
                sample.glow = [0.05 * cos, 0.47 + 0.032 * sin, 0.36 + 0.09 * v, 0.0];
                sample.light = [85.0, 225.0, 229.0, 0.60 + 0.88 * v];
            }
            Mood::Thinking => {
                sample.waves.thought = (TAU * 0.49 * seconds).sin_cos().into();
                sample.eye = [0.064, 0.048, 0.052, 0.09275];
                sample.lids = [0.28, 0.645];
                sample.glow = [
                    0.098 * bump(t, 0.0, 1.23, 2.62),
                    0.54 + 0.061 * bump(t, 0.18, 1.32, 2.55),
                    0.36,
                    0.0,
                ];
                sample.light = [87.0, 178.0, 255.0, 1.08];
                sample.gather = [
                    bump(t, 0.0, 0.81, 2.85),
                    bump(t, 0.12, 1.46, 3.28),
                    bump(t, 0.9, 2.45, 3.84),
                ];
            }
            Mood::Working => {
                sample.eye = [0.0, -0.0456, 0.052, 0.09275];
                sample.lids = [0.5; 2];
                sample.waves.work = (PI * seconds).sin_cos().into();
                sample.waves.pulse = (TAU * seconds).sin();
                if motion == Motion::Full {
                    sample.waves.bob = bob;
                }
                sample.glow = [0.0, 0.4, 0.45, 0.0];
                sample.light = [104.0, 211.0, 255.0, 0.81];
            }
            Mood::NeedsYou => {
                sample.eye[3] = 0.134;
                sample.glow = [0.014, 0.522, 0.383, 0.0];
                let pulse = if t < 4.0 { (0.75 * PI * t).sin() } else { 0.0 };
                sample.light = [255.0, 175.0, 84.0, 1.0 + 0.6 * pulse * pulse];
            }
            Mood::Failed => {
                sample.lids = [0.55; 2];
                sample.eye[1] = -0.04;
                sample.glow[3] = 1.0;
            }
            Mood::Done => {
                let u = (t / DONE.as_secs_f32()).min(1.0);
                sample.eye[3] = 0.0618;
                sample.glow = [0.0, 0.49 + 0.17 * u, 0.385 + 0.18 * u, 0.0];
                sample.light = [255.0, 197.0, 114.0, 1.36 * (1.0 - u)];
            }
            Mood::Speaking => {
                let v = if motion == Motion::Full { level } else { 0.42 };
                sample.eye = [0.0, 0.012 + 0.02 * v, 0.052, 0.108 * (1.0 - 0.39 * v)];
                sample.glow = [0.073 * (3.0 * t).cos(), 0.419 + 0.065 * v, 0.392, 0.0];
                sample.light = [122.0, 176.0, 255.0, 0.55 + 0.73 * v];
            }
            Mood::Quiet => sample.eye = [0.0, 0.0, 0.064, 0.012],
            Mood::Offline => sample.eye = [0.0, 0.0, 0.062, 0.020],
        }
        for channel in &mut sample.light[..3] {
            *channel /= 255.0;
        }
        sample
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "an ongoing Gather eases back in only after a rest"
    )]
    fn blend(&mut self, from: Self, age: f32, resuming: bool) {
        fn mix<const N: usize>(a: [f32; N], b: &mut [f32; N], t: f32) {
            for (start, end) in a.into_iter().zip(b) {
                *end = between(start, *end, t);
            }
        }
        let k = eased(age);
        mix(from.waves.work, &mut self.waves.work, k);
        mix(from.waves.thought, &mut self.waves.thought, k);
        mix(from.waves.bob, &mut self.waves.bob, k);
        self.waves.pulse = between(from.waves.pulse, self.waves.pulse, k);
        mix(from.eye, &mut self.eye, k);
        mix(from.lids, &mut self.lids, k);
        mix(from.light, &mut self.light, k);
        mix(from.glow, &mut self.glow, k);
        if resuming || from.gather.iter().any(|&amount| amount > 0.0) {
            mix(from.gather, &mut self.gather, smooth(age / 0.62));
        }
    }
}

#[derive(Debug)]
pub(super) struct Skylight {
    start: Instant,
    held: Duration,
    event_held: Duration,
    drift: Option<Instant>,
    from: Option<(Instant, Sample)>,
    shown: Option<(Mood, Instant, Sample)>,
}

impl Skylight {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            start: now,
            held: Duration::ZERO,
            event_held: Duration::ZERO,
            drift: Some(now),
            from: None,
            shown: None,
        }
    }

    pub(super) fn steady(&self, now: Instant) -> bool {
        self.from.is_none()
            && self.shown.is_some_and(|(state, since, _)| {
                let limit = match state {
                    Mood::Working => Duration::from_secs(1),
                    Mood::Thinking => Duration::from_millis(3840),
                    _ => return false,
                };
                now.saturating_duration_since(since) >= limit
            })
    }

    pub(super) fn hold(&mut self, delay: Duration) {
        self.held += delay;
        self.event_held += delay;
    }

    pub(super) fn hide(&mut self) {
        self.held = Duration::ZERO;
        self.event_held = Duration::ZERO;
        self.shown = None;
        self.from = None;
    }

    pub(super) fn draw(
        &mut self,
        now: Instant,
        facts: Facts,
        shown: &Presentation,
        motion: Motion,
        words: &mut Words,
    ) {
        let full = motion == Motion::Full;
        let entered = shown.face_since.unwrap_or(self.start);
        let held = Duration::new(self.held.as_secs() % 2, self.held.subsec_nanos());
        let bob = (PI * (shown.pose.time % 2.0 - held.as_secs_f32()))
            .sin_cos()
            .into();
        if let Some((state, at, mut last)) = self.shown
            && (state != shown.state || self.drift.is_none())
        {
            self.event_held = Duration::ZERO;
            if state == Mood::Working && self.drift.is_some() {
                let mut leaving = last;
                leaving.waves.bob = bob;
                if let Some((since, from)) = self.from {
                    leaving.blend(
                        from,
                        now.saturating_duration_since(since).as_secs_f32(),
                        false,
                    );
                }
                last.waves.bob = leaving.waves.bob;
            }
            if state == Mood::Done && entered.saturating_duration_since(at) >= DONE {
                last.light[3] = 0.0;
            }
            let since = if self.drift.is_none() { now } else { entered };
            self.from = Some((since, last));
        }
        let event = match (shown.state, facts.run) {
            (Mood::Done, Run::Done(at)) | (Mood::NeedsYou, Run::NeedsYou(at)) => at,
            _ => entered,
        };
        let elapsed = if full {
            now.saturating_duration_since(*self.drift.get_or_insert(now))
                .saturating_sub(self.held)
        } else {
            self.drift = None;
            self.held = Duration::ZERO;
            self.event_held = Duration::ZERO;
            Duration::ZERO
        };
        let age = if full {
            now.saturating_duration_since(event)
                .saturating_sub(self.event_held)
        } else {
            Duration::ZERO
        };
        let mut sample = Sample::target(shown.state, age, shown.pose.voice_level, motion, bob);
        if full
            && let Some((since, from)) = self.from
            && let age = now.saturating_duration_since(since).as_secs_f32()
            && age < 1.0
        {
            sample.blend(from, age, since > entered);
        } else {
            self.from = None;
        }
        self.shown = Some((shown.state, event, sample));
        let [x, y, width, height] = sample.eye;
        let height = between(height, 0.28 * width, shown.pose.blink) * shown.eye_scale.y;
        let width = width * shown.eye_scale.x;
        words.eyes = [-0.2, 0.2].map(|side| [side + x, 0.4 + y, width, height]);
        for (lid, amount) in words.lids.iter_mut().zip(sample.lids) {
            lid[0] = amount + shown.extra_lid;
            lid[3] = (lid[3] / (QUIET_BEND * super::RATIO)).clamp(-1.0, 1.0);
        }
        words.light = sample.light;
        words.glow[..3].copy_from_slice(&sample.glow[..3]);
        words.form = Form::new(elapsed, sample);
        if !full && shown.state == Mood::Speaking {
            words.fx[1] = 0.25 + 0.75 * 0.42;
        }
    }
}
