use std::time::Instant;

use kumochi_protocol::message::{ControlToBrain, SceneId};
use kumochi_scene::{
    FrameItem, Handle,
    display::Prim,
    geom::{Rect, Vec2},
};

use super::{Broken, Cut, Effect, Out, Presenter};

/// A live picture's contained card or a single screen mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DismissTarget {
    /// A whole contained drawing.
    Card(SceneId),
    /// One mark within its scene.
    Mark(SceneId, Handle),
}

impl Presenter {
    /// Keyboard targets in the sample the host has proved it is showing.
    pub fn dismiss_targets(&self) -> Vec<DismissTarget> {
        let frames = self.frames.borrow();
        if !frames.shown || frames.handing_off().is_some() {
            return Vec::new();
        }
        let mut targets = Vec::new();
        for (id, slot) in frames.slots.iter().flatten().rev() {
            if !slot.draws_ink() {
                continue;
            }
            if self.watch.shows(*id) {
                targets.extend(
                    slot.frame
                        .items()
                        .iter()
                        .rev()
                        .filter(|item| complete_mark(item))
                        .map(|item| DismissTarget::Mark(*id, item.handle)),
                );
            } else if frames.card(*id).is_some() && self.card_dismissal(*id).is_some() {
                targets.push(DismissTarget::Card(*id));
            }
        }
        targets
    }

    /// Topmost target under a logical point in the sample the host has proved it is showing.
    pub fn pick_dismissal(&self, point: Vec2) -> Option<DismissTarget> {
        let frames = self.frames.borrow();
        if !frames.shown || frames.handing_off().is_some() {
            return None;
        }
        for (index, entry) in frames.slots.iter().enumerate().rev() {
            let Some((id, slot)) = entry else { continue };
            if !slot.draws_ink() {
                continue;
            }
            if self.watch.shows(*id) {
                let layout = self.scenes.get(id)?.view.layout();
                for item in slot.frame.items().iter().rev() {
                    let start = if layout.is_spotlight(item.handle) {
                        item.primitives.len().saturating_sub(2)
                    } else {
                        0
                    };
                    if mark_hit(item, &item.primitives[start..], point) {
                        return complete_mark(item)
                            .then_some(DismissTarget::Mark(*id, item.handle));
                    }
                }
            } else {
                let card = frames.card(*id)?;
                if within(card.0, 0.0, point) {
                    let ambiguous = frames.slots[..index].iter().flatten().any(|(older, slot)| {
                        slot.draws_ink()
                            && frames
                                .card(*older)
                                .is_some_and(|card| within(card.0, 0.0, point))
                    });
                    if ambiguous
                        && !slot.frame.items().iter().any(|item| {
                            complete_mark(item) && mark_hit(item, &item.primitives, point)
                        })
                    {
                        return None;
                    }
                    return self.card_dismissal(*id).map(|_| DismissTarget::Card(*id));
                }
            }
        }
        None
    }

    fn card_dismissal(&self, id: SceneId) -> Option<ControlToBrain> {
        let scene = self.scenes.get(&id)?;
        let state = scene.state.view();
        let revision = state.revision();
        if scene.cut == Cut::Outstanding
            || scene.skipping
            || (scene.view.activated()..revision).any(|index| state.step(index).is_some())
        {
            return None;
        }
        Some(ControlToBrain::DismissDrawing {
            scene: id,
            revision,
            cut_revision: state.cut_revision(),
        })
    }

    /// Rechecks membership after applying hard changes and the marks' original deadline.
    /// The caller must first verify its exact presentation proof, not just a scene id.
    ///
    /// # Errors
    /// [`Broken`] if applying a pending change finds an invalid scene stream.
    pub fn dismiss_presented(
        &mut self,
        target: DismissTarget,
        now: Instant,
    ) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        self.check_marks(now, &mut out)?;
        if !out.effects.is_empty() || !out.clear.is_empty() {
            return Ok(out.finish());
        }
        let mut frames = self.frames.borrow_mut();
        if !frames.shown || frames.handing_off().is_some() {
            return Ok(out.finish());
        }
        match target {
            DismissTarget::Card(id) => {
                if frames.card(id).is_some()
                    && frames
                        .slots
                        .iter()
                        .flatten()
                        .any(|(s, slot)| *s == id && slot.draws_ink())
                    && let Some(control) = self.card_dismissal(id)
                {
                    out.effects.push(Effect::Control(control));
                }
            }
            DismissTarget::Mark(id, handle) => {
                if self.watch.shows(id)
                    && let Some((_, slot)) =
                        frames.slots.iter_mut().flatten().find(|(s, _)| *s == id)
                    && slot.draws_ink()
                    && slot
                        .frame
                        .items()
                        .iter()
                        .any(|item| item.handle == handle && complete_mark(item))
                    && let Some(empty) = slot.dismissed.iter_mut().find(|entry| entry.is_none())
                {
                    *empty = Some(handle);
                    slot.hide_dismissed_marks();
                    frames.invalidated = true;
                }
            }
        }
        Ok(out.finish())
    }
}

fn complete_mark(item: &FrameItem) -> bool {
    item.opacity > 0.0 && item.draw >= 1.0 && !item.primitives.is_empty()
}

fn mark_hit(item: &FrameItem, primitives: &[Prim], point: Vec2) -> bool {
    let Some(inverse) = item.transform.inverse().filter(|_| item.opacity > 0.0) else {
        return false;
    };
    let point = inverse.point(point);
    primitives.iter().any(|primitive| match primitive {
        Prim::Rect {
            rect,
            radius,
            fill,
            border,
        } => {
            within(*rect, *radius, point)
                && (fill.is_some_and(|fill| fill.opacity > 0.0)
                    || border.is_some_and(|(color, width)| {
                        let width = width.min(rect.size.x.min(rect.size.y) * 0.5);
                        let inset = Vec2::new(width, width);
                        color.opacity > 0.0
                            && width > 0.0
                            && !within(
                                Rect {
                                    origin: rect.origin + inset,
                                    size: rect.size - inset * 2.0,
                                },
                                (*radius - width).max(0.0),
                                point,
                            )
                    }))
        }
        Prim::Fill { points, color } => color.opacity > 0.0 && polygon(points, point),
        Prim::Line {
            points,
            width,
            color,
            ..
        } => {
            color.opacity > 0.0
                && points.windows(2).any(|pair| {
                    let d = pair[1] - pair[0];
                    let at = point - pair[0];
                    let len_sq = dot(d, d);
                    if len_sq <= 0.0 {
                        return false;
                    }
                    let t = dot(at, d) / len_sq;
                    let offset = at - d * t;
                    (0.0..=1.0).contains(&t) && dot(offset, offset) <= (*width * 0.5).powi(2)
                })
        }
        Prim::Text { .. } => false,
    })
}

fn dot(a: Vec2, b: Vec2) -> f32 {
    a.x * b.x + a.y * b.y
}

fn within(rect: Rect, radius: f32, point: Vec2) -> bool {
    if rect.size.x <= 0.0 || rect.size.y <= 0.0 {
        return false;
    }
    let half = rect.size * 0.5;
    let radius = radius.min(half.x.min(half.y));
    let from = point - rect.center();
    let x = from.x.abs();
    let y = from.y.abs();
    x <= half.x
        && y <= half.y
        && (x - half.x + radius).max(0.0).powi(2) + (y - half.y + radius).max(0.0).powi(2)
            <= radius * radius
}

fn polygon(points: &[Vec2], point: Vec2) -> bool {
    let Some(mut previous) = points.last().copied() else {
        return false;
    };
    let mut inside = false;
    for current in points.iter().copied() {
        if (previous.y > point.y) != (current.y > point.y)
            && point.x
                < (current.x - previous.x) * (point.y - previous.y) / (current.y - previous.y)
                    + previous.x
        {
            inside = !inside;
        }
        previous = current;
    }
    inside
}
