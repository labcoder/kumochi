//! His gaze and turn toward the pointer.

use super::{Duration, Input, Instant, Motion, Wake, Words};

/// How often he is drawn at rest, as his lobes and mist drift.
const DRIFT: f32 = 1.0 / 15.0;

/// Both eyes while a private field has focus, closed and level.
pub(super) const CLOSED: [[f32; 4]; 2] = [[-0.2, 0.4, 0.069, 0.018], [0.2, 0.4, 0.069, 0.018]];

#[derive(Default)]
pub(super) struct Turn {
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

impl Words {
    pub(super) fn close_eyes(&mut self) {
        self.form.averted = true;
        self.eyes = CLOSED;
        self.lids = [[0.0, 0.0, 0.0, 1.0]; 2];
    }
}

impl Turn {
    pub(super) fn moving(&self) -> bool {
        self.moving.is_some()
    }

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
        if input.averted {
            words.close_eyes();
            self.look([0.0; 2], now);
            self.eyes = [0.0; 2];
        }
        if input.motion == Motion::Reduced || !input.shader {
            *self = Self::default();
            return;
        }
        self.follow(now, wake);
        words.turn = [(0.36 * self.body[0]).sin(), (0.27 * self.body[1]).sin()];
        for eye in &mut words.eyes {
            eye[0] += 0.042 * self.eyes[0];
            eye[1] -= 0.024 * self.eyes[1];
        }
        let next = now + Duration::from_secs_f32(DRIFT);
        *wake = match *wake {
            Wake::None => Wake::At(next),
            Wake::At(at) => Wake::At(at.min(next)),
            Wake::Frame => Wake::Frame,
        };
    }
}
