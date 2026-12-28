//! The pointer trail's lifetime on the pump: sampling, frozen for capture, then fading out.

use std::time::Instant;

use kumochi_protocol::geometry::{
    DisplayRef, PhysicalPoint, VisiblePath, VisibleTrail, trail_first,
};
use kumochi_protocol::message::GestureId;
use kumochi_render::HoldLine;
use kumochi_shell_core::input::path::PathRecorder;
use kumochi_shell_core::voice::line::{EDGE, Sampler, shrink};

use super::Drawings;

pub(super) struct HeldLine {
    sampler: Sampler,
    start: Instant,
    scale: f32,
    phase: Phase,
    last_read: Option<Instant>,
}

enum Phase {
    Sampling,
    CheckingSecondary,
    Frozen(Instant),
    FrozenOpaque,
    Fading,
}

#[derive(Clone, Copy)]
pub(crate) struct ReleaseTarget {
    point: PhysicalPoint,
    display: DisplayRef,
    scale: f32,
    frozen: Option<GestureId>,
}

impl ReleaseTarget {
    pub(crate) fn has_frozen_ink(self) -> bool {
        self.frozen.is_some()
    }

    pub(crate) fn empty(self) -> VisibleTrail {
        VisibleTrail {
            display: self.display,
            path: VisiblePath::default(),
        }
    }
}

impl std::fmt::Debug for ReleaseTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReleaseTarget")
            .field("frozen", &self.frozen)
            .finish_non_exhaustive()
    }
}

pub(crate) enum Freeze {
    Empty(ReleaseTarget),
    Waiting(ReleaseTarget, Instant),
    Refused,
}

impl Drawings {
    pub(crate) fn begin_line(&mut self, gesture: GestureId) {
        self.stop_line();
        self.line_gesture = Some(gesture);
    }

    pub(crate) fn start_line(&mut self, gesture: GestureId, origin: PhysicalPoint, at: Instant) {
        self.begin_line(gesture);
        let Some((display, scale)) = (self.primary)() else {
            self.stop_line();
            return;
        };
        let recorder = PathRecorder::new(origin, scale, display);
        self.line = Some(HeldLine {
            sampler: Sampler::new(gesture, recorder),
            start: at,
            scale,
            phase: Phase::Sampling,
            last_read: None,
        });
        self.painter.warm_hold(display.size);
        self.painter.want_tick();
    }

    pub(crate) fn stop_line(&mut self) {
        self.painter.set_line(None);
        self.line = None;
        self.line_gesture = None;
        self.points.clear();
    }

    fn display_at(&self, point: PhysicalPoint) -> Option<(DisplayRef, f32)> {
        (self.primary)()
            .filter(|(bounds, _)| bounds.contains(point))
            .or_else(|| (self.display_at)(point))
            .filter(|(bounds, scale)| bounds.contains(point) && scale.is_finite() && *scale > 0.0)
            .map(|(bounds, scale)| (DisplayRef(bounds), scale))
    }

    fn target_current(&self, target: ReleaseTarget) -> bool {
        self.display_at(target.point)
            .is_some_and(|(display, scale)| {
                display == target.display && scale.to_bits() == target.scale.to_bits()
            })
    }

    pub(crate) fn release_current(&self, target: ReleaseTarget) -> bool {
        self.target_current(target)
            && target.frozen.is_none_or(|gesture| {
                self.scales_agree() && self.painter.frozen_hold_valid(gesture)
            })
    }

    pub(crate) fn freeze_line(
        &mut self,
        gesture: GestureId,
        point: PhysicalPoint,
        released_at: Instant,
        now: Instant,
    ) -> Freeze {
        if self.line_gesture != Some(gesture) || self.painter.hold_refused() {
            return Freeze::Refused;
        }
        let Some((display, scale)) = self.display_at(point) else {
            return Freeze::Refused;
        };
        let mut target = ReleaseTarget {
            point,
            display,
            scale,
            frozen: None,
        };
        let agree = self.scales_agree();
        let Some(line) = self.line.as_mut() else {
            return Freeze::Empty(target);
        };
        if !matches!(line.phase, Phase::Sampling) {
            return Freeze::Refused;
        }
        let bounds = line.sampler.display_bounds();
        if !(self.primary)().is_some_and(|(primary, fresh)| {
            primary == bounds && fresh.to_bits() == line.scale.to_bits()
        }) {
            return Freeze::Refused;
        }
        if self.points.is_empty() {
            return Freeze::Empty(target);
        }
        if line.last_read.is_some_and(|at| at >= released_at) {
            return Freeze::Refused;
        }
        let deadline = released_at + 2 * self.hold_interval;
        if display.0 != bounds {
            if !self.painter.hold_in_flight() {
                return Freeze::Empty(target);
            }
            if now >= deadline || !agree {
                return Freeze::Refused;
            }
            line.phase = Phase::CheckingSecondary;
            return Freeze::Waiting(target, deadline);
        }
        if now >= deadline || !agree || !self.painter.freeze_hold(gesture, released_at) {
            return Freeze::Refused;
        }
        line.phase = Phase::Frozen(released_at);
        target.frozen = Some(gesture);
        Freeze::Waiting(target, deadline)
    }

    pub(crate) fn release_ink(
        &mut self,
        gesture: GestureId,
        target: ReleaseTarget,
    ) -> Result<Option<VisibleTrail>, ()> {
        if !self.target_current(target)
            || !self.scales_agree()
            || self.line_gesture != Some(gesture)
            || self.painter.hold_refused()
        {
            return Err(());
        }
        if target.frozen == Some(gesture) {
            let ink = self.painter.visible_hold(gesture);
            if ink.is_some()
                && self.painter.frozen_hold_is_opaque(gesture)
                && let Some(line) = &mut self.line
            {
                line.phase = Phase::FrozenOpaque;
            }
            return Ok(ink);
        }
        if !self
            .line
            .as_ref()
            .is_some_and(|line| matches!(line.phase, Phase::CheckingSecondary))
        {
            return Err(());
        }
        if self.painter.hold_in_flight() {
            return Ok(None);
        }
        self.painter
            .moving_hold_admitted(gesture)
            .then(|| Some(target.empty()))
            .ok_or(())
    }

    pub(crate) fn finish_secondary(&mut self, gesture: GestureId) {
        if self.line_gesture == Some(gesture)
            && self
                .line
                .as_ref()
                .is_some_and(|line| matches!(line.phase, Phase::CheckingSecondary))
        {
            self.stop_line();
        }
    }

    pub(crate) fn resume_fade(&mut self, gesture: GestureId, now: Instant) {
        if self.line_gesture != Some(gesture) {
            return;
        }
        let Some(line) = self.line.as_mut() else {
            return;
        };
        if matches!(line.phase, Phase::FrozenOpaque) {
            self.stop_line();
            return;
        }
        let Phase::Frozen(at) = line.phase else {
            return;
        };
        line.start += now.saturating_duration_since(at);
        line.phase = Phase::Fading;
        self.submit_line();
        self.painter.want_tick();
    }

    fn submit_line(&mut self) {
        let Some(line) = self.line.as_ref() else {
            return;
        };
        let sampler = &line.sampler;
        self.painter.set_hold(HoldLine {
            gesture: sampler.gesture(),
            display: DisplayRef(sampler.display_bounds()),
            start: line.start,
            frozen_at: None,
            width: 2.0 * EDGE * shrink(sampler.display()),
            samples: &self.points,
        });
    }

    pub(super) fn follow_line(&mut self, now: Instant) -> bool {
        let Some(line) = self.line.as_mut() else {
            return false;
        };
        match line.phase {
            Phase::Frozen(_) | Phase::FrozenOpaque | Phase::CheckingSecondary => return false,
            Phase::Fading => {
                let ms = now.saturating_duration_since(line.start).as_millis();
                let ms = u32::try_from(ms).unwrap_or(u32::MAX);
                if self.points.len() - trail_first(&self.points, ms) < 2 {
                    self.stop_line();
                    return false;
                }
            }
            Phase::Sampling => {
                let Some((point, read_at)) = (self.cursor)() else {
                    self.stop_line();
                    return false;
                };
                if let Some((gesture, edge)) = &self.line_end
                    && *gesture == line.sampler.gesture()
                    && edge.get().is_some_and(|at| *at <= read_at)
                {
                    return true;
                }
                line.last_read = Some(read_at);
                if line.sampler.sample(point, now.min(read_at))
                    && !line.sampler.timed(line.start, &mut self.points)
                {
                    self.stop_line();
                    return false;
                }
            }
        }
        if !self.points.is_empty() {
            self.submit_line();
        }
        true
    }

    pub(super) fn line_drawn(&self) -> bool {
        self.line.is_some() && !self.points.is_empty()
    }

    pub(super) fn hold_blocks_dismissal(&self) -> bool {
        !self.points.is_empty()
            && self
                .line
                .as_ref()
                .is_some_and(|line| !matches!(line.phase, Phase::Fading))
    }

    #[cfg(test)]
    pub(crate) fn hold_line(&self) -> Option<HoldLine<'_>> {
        self.painter.hold_line()
    }
}
