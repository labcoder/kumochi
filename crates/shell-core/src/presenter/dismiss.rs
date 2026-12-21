use std::time::Instant;

use kumochi_protocol::message::{ControlToBrain, SceneId};
use kumochi_scene::{
    FrameItem, Handle,
    display::{DASH, Prim},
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

    /// A sampled position to help distinguish targets in the keyboard list.
    pub fn dismiss_target_position(&self, target: DismissTarget) -> Option<Vec2> {
        let frames = self.frames.borrow();
        match target {
            DismissTarget::Card(id) => Some(frames.card(id)?.0.center()),
            DismissTarget::Mark(id, handle) => {
                let (_, slot) = frames
                    .slots
                    .iter()
                    .flatten()
                    .find(|(scene, _)| *scene == id)?;
                let item = slot
                    .frame
                    .items()
                    .iter()
                    .find(|item| item.handle == handle)?;
                let spotlit = self.scenes.get(&id)?.view.layout().is_spotlight(handle);
                let origin = mark_primitives(item, spotlit)
                    .iter()
                    .find_map(|prim| match prim {
                        Prim::Rect { rect, .. } => Some(rect.center()),
                        Prim::Fill { points, .. } | Prim::Line { points, .. } => {
                            points.get(points.len() / 2).copied()
                        }
                        Prim::Text { origin, .. } => Some(*origin),
                    })?;
                Some(item.transform.point(origin))
            }
        }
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
                let Some(scene) = self.scenes.get(id) else {
                    continue;
                };
                let layout = scene.view.layout();
                for item in slot.frame.items().iter().rev() {
                    if mark_hit(
                        item,
                        mark_primitives(item, layout.is_spotlight(item.handle)),
                        point,
                    ) {
                        return complete_mark(item)
                            .then_some(DismissTarget::Mark(*id, item.handle));
                    }
                }
            } else {
                let Some(card) = frames.card(*id) else {
                    continue;
                };
                let plate = frames.backing(*id).is_some_and(|backing| {
                    within(card.0, backing.radius, point)
                        && backing.paint.opacity > 0.0
                        && slot
                            .frame
                            .items()
                            .iter()
                            .any(|item| item.diagram && item.opacity > 0.0 && item.draw > 0.0)
                        && !frames.slots[..index].iter().flatten().any(|(older, slot)| {
                            slot.draws_ink()
                                && frames
                                    .card(*older)
                                    .is_some_and(|older| older.0.intersects(card.0))
                        })
                });
                if plate
                    || slot
                        .frame
                        .items()
                        .iter()
                        .any(|item| complete_mark(item) && mark_hit(item, &item.primitives, point))
                {
                    return self.card_dismissal(*id).map(|_| DismissTarget::Card(*id));
                }
                if within(card.0, 0.0, point)
                    && (!slot.frame.views().is_empty()
                        || slot.frame.items().iter().any(|item| {
                            item.opacity > 0.0
                                && (item.draw < 1.0
                                    || item
                                        .primitives
                                        .iter()
                                        .any(|primitive| matches!(primitive, Prim::Text { .. })))
                        }))
                {
                    return None;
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
                if let Some((_, slot)) = frames.slots.iter_mut().flatten().find(|(s, _)| *s == id)
                    && slot.draws_ink()
                    && slot
                        .frame
                        .items()
                        .iter()
                        .any(|item| item.handle == handle && complete_mark(item))
                    && let Some(dismissed) = self.watch.dismiss_mark(id, handle)
                {
                    slot.frame.hide_items(dismissed);
                    frames.invalidated = true;
                }
            }
        }
        drop(frames);
        self.retire_exhausted_marks(now, &mut out)?;
        Ok(out.finish())
    }
}

fn complete_mark(item: &FrameItem) -> bool {
    item.opacity > 0.0 && item.draw >= 1.0 && !item.primitives.is_empty()
}

fn mark_primitives(item: &FrameItem, spotlit: bool) -> &[Prim] {
    let start = if spotlit {
        item.primitives.len().saturating_sub(2)
    } else {
        0
    };
    &item.primitives[start..]
}

fn mark_hit(item: &FrameItem, primitives: &[Prim], point: Vec2) -> bool {
    let Some(inverse) = item
        .transform
        .inverse()
        .filter(|_| item.opacity > 0.0 && item.color.is_none_or(|color| color.opacity > 0.0))
    else {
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
            closed,
            width,
            color,
            dashed,
        } => {
            let period = DASH[0] + DASH[1];
            let phase = (1.0 - item.flow.rem_euclid(1.0)) * period;
            let mut along = 0.0;
            color.opacity > 0.0
                && points
                    .iter()
                    .zip(points.iter().cycle().skip(1))
                    .take(points.len().saturating_sub(usize::from(!closed)))
                    .any(|(&from, &to)| {
                        let d = to - from;
                        let at = point - from;
                        let len_sq = dot(d, d);
                        if len_sq <= 0.0 {
                            return false;
                        }
                        let t = dot(at, d) / len_sq;
                        let length = len_sq.sqrt();
                        let distance = along + t * length;
                        along += length;
                        let offset = at - d * t;
                        (0.0..=1.0).contains(&t)
                            && dot(offset, offset) <= (*width * 0.5).powi(2)
                            && (!dashed || (distance + phase).rem_euclid(period) < DASH[0])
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
