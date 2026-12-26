use std::time::Instant;

use kumochi_protocol::message::{ControlToBrain, DataToShell, SceneId};
use kumochi_scene::{
    FrameItem, Handle,
    display::{DASH, Prim},
    geom::{Rect, Vec2},
    layout::LayoutState,
    screen::{hidden_screen_label_char, variation_selector},
};

use crate::attach::turns_text;

use super::{Broken, Cut, Effect, Frames, Out, Presenter};

/// The listed card's dismissal sent last. The brain ignores one that names an older revision, but a
/// scene it dismisses gets no more steps, so one that moves on says it ignored this one.
pub(super) struct Dismissal {
    scene: SceneId,
    birth: u64,
    revisions: (u32, u32),
}

/// A live picture's contained card or a single screen mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DismissTarget {
    /// A whole contained drawing.
    Card(SceneId),
    /// One mark within its scene.
    Mark(SceneId, Handle),
}

/// `title` as a listed name shows and says it.
fn one_line(title: &str) -> Option<String> {
    let words = title.split_whitespace().map(|word| {
        let kept = word.chars().filter(|c| !c.is_control() && !turns_text(*c));
        kept.collect::<String>()
    });
    let line = words
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    // Joiners and variation selectors stay for the text that needs them, but don't make a title alone.
    let readable =
        |c: char| !c.is_whitespace() && !hidden_screen_label_char(c) && !variation_selector(c);
    line.contains(readable).then_some(line)
}

impl Presenter {
    /// Keyboard targets in the sample the host has proved it is showing. A drawing still being
    /// drawn is one, whatever steps wait to be shown.
    pub fn dismiss_targets(&self) -> Vec<DismissTarget> {
        let frames = self.frames.borrow();
        self.dismiss_candidates(&frames).collect()
    }

    /// The picker's targets, with the birth each choice must still match.
    pub fn dismiss_entries(&self) -> Vec<(DismissTarget, u64)> {
        self.listable(&self.frames.borrow()).collect()
    }

    /// Whether the picker could list anything, without collecting its rows.
    #[must_use]
    pub fn has_dismiss_target(&self) -> bool {
        self.listable(&self.frames.borrow()).next().is_some()
    }

    fn listable<'a>(
        &'a self,
        frames: &'a Frames,
    ) -> impl Iterator<Item = (DismissTarget, u64)> + 'a {
        self.dismiss_candidates(frames)
            .filter_map(|target| self.dismiss_birth(target).map(|birth| (target, birth)))
    }

    fn dismiss_candidates<'a>(
        &'a self,
        frames: &'a Frames,
    ) -> impl Iterator<Item = DismissTarget> + 'a {
        let live = frames.shown && frames.handing_off().is_none();
        frames
            .slots
            .iter()
            .flatten()
            .rev()
            .filter(move |(_, slot)| live && slot.draws_ink())
            .flat_map(move |(id, slot)| {
                let marks = self.watch.shows(*id);
                let items = if marks { slot.frame.items() } else { &[] };
                let card = !marks && frames.card(*id).is_some() && self.scenes.contains_key(id);
                items
                    .iter()
                    .rev()
                    .filter(|item| complete_mark(item))
                    .map(|item| DismissTarget::Mark(*id, item.handle))
                    .chain(card.then_some(DismissTarget::Card(*id)))
            })
    }

    /// What tells `target`'s drawing from another under the same id, through its later steps. None
    /// for one that is gone or was never on screen.
    #[must_use]
    pub fn dismiss_birth(&self, target: DismissTarget) -> Option<u64> {
        let id = match target {
            DismissTarget::Card(id) => id,
            DismissTarget::Mark(id, handle) => {
                let mut sources = self.scenes.get(&id)?.view.paint_sources();
                if !self.watch.shows(id)
                    || !sources.any(|(mark, prims)| mark == handle && !prims.is_empty())
                {
                    return None;
                }
                id
            }
        };
        self.frames.borrow().birth(id)
    }

    /// A listed drawing's own title on one line, without control or direction characters, or none
    /// when nothing readable is left. It is the model's words: do not log it.
    #[must_use]
    pub fn dismiss_title(&self, target: DismissTarget) -> Option<String> {
        let DismissTarget::Card(id) = target else {
            return None;
        };
        let title = self.scenes.get(&id)?.state.view().header().title.as_ref()?;
        one_line(title.as_str())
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
                let layout = self.scenes.get(&id)?.view.layout();
                let origin = mark_primitives(item, layout)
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
                    if mark_hit(item, mark_primitives(item, layout), point)? {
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
                if plate {
                    return Some(DismissTarget::Card(*id));
                }
                for item in slot.frame.items().iter().filter(|item| complete_mark(item)) {
                    if mark_hit(item, &item.primitives, point)? {
                        return Some(DismissTarget::Card(*id));
                    }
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

    /// Whether `target` is on screen with every step that has arrived, which a pointer needs. A
    /// mark goes from the shell's own picture, so its later steps don't matter.
    #[must_use]
    pub fn dismiss_shown(&self, target: DismissTarget) -> bool {
        let DismissTarget::Card(id) = target else {
            return true;
        };
        self.scenes.get(&id).is_some_and(|scene| {
            let state = scene.state.view();
            self.waiting_step(id).is_none()
                && scene.cut != Cut::Outstanding
                && !scene.skipping
                && (scene.view.activated()..state.revision())
                    .all(|index| state.step(index).is_none())
        })
    }

    /// The last step of `id` that arrived and hasn't applied.
    fn waiting_step(&self, id: SceneId) -> Option<u32> {
        self.held
            .iter()
            .rev()
            .find_map(|(frame, ..)| match **frame {
                DataToShell::SceneStepCommit { scene, index, .. } if scene == id => Some(index),
                _ => None,
            })
            .or_else(|| {
                let lane = self.lane.as_ref().filter(|lane| lane.scene == id)?;
                Some(lane.index)
            })
    }

    /// The newest commit revision of `id` that arrived, and its last applied cut's.
    fn newest_revisions(&self, id: SceneId) -> Option<(u32, u32)> {
        let state = self.scenes.get(&id)?.state.view();
        let revision = self
            .waiting_step(id)
            .map_or(state.revision(), |index| index.saturating_add(1));
        Some((revision, state.cut_revision()))
    }

    /// The dismissal last asked for never went out, so no later step says anything about it.
    pub(super) fn forget_dismissal(&mut self) {
        self.dismissal = None;
    }

    /// Asks for the last dismissal again, once, if a newer revision that arrived since says the
    /// brain ignored it. A cut the brain still owes is waited for, as its revision isn't known yet.
    pub(super) fn dismiss_again(&mut self, out: &mut Out) {
        let Some(Dismissal {
            scene,
            birth,
            revisions,
        }) = self.dismissal
        else {
            return;
        };
        let newest = (self.frames.borrow().birth(scene) == Some(birth))
            .then(|| self.newest_revisions(scene))
            .flatten();
        let owed = self
            .scenes
            .get(&scene)
            .is_some_and(|scene| scene.cut == Cut::Outstanding);
        if newest == Some(revisions) || (newest.is_some() && owed) {
            return;
        }
        self.dismissal = None;
        if let Some(revisions) = newest {
            out.effects.push(dismissal(scene, revisions));
        }
    }

    /// Dismisses what a pointer picked, only as it was presented: never a step that arrived and
    /// isn't [shown](Self::dismiss_shown), and never asked again. The caller must first verify its
    /// exact presentation proof, not just a scene id.
    ///
    /// # Errors
    /// [`Broken`] if applying a pending change finds an invalid scene stream.
    pub fn dismiss_presented(
        &mut self,
        target: DismissTarget,
        now: Instant,
    ) -> Result<Vec<Effect>, Broken> {
        self.dismiss(target, now, |presenter, id| {
            let state = presenter.scenes.get(&id)?.state.view();
            presenter
                .dismiss_shown(target)
                .then(|| (state.revision(), state.cut_revision()))
        })
    }

    /// Dismisses a listed target as it stands now, whatever steps it gained, and asks once more if
    /// the brain had a newer one. The caller must first verify its [birth](Self::dismiss_birth).
    ///
    /// # Errors
    /// [`Broken`] if applying a pending change finds an invalid scene stream.
    pub fn dismiss_listed(
        &mut self,
        target: DismissTarget,
        now: Instant,
    ) -> Result<Vec<Effect>, Broken> {
        self.dismiss(target, now, |presenter, scene| {
            let birth = presenter.frames.borrow().birth(scene)?;
            let revisions = presenter.newest_revisions(scene)?;
            presenter.dismissal = Some(Dismissal {
                scene,
                birth,
                revisions,
            });
            Some(revisions)
        })
    }

    /// `revisions` are the ones a card's request names, by the rule of what chose it.
    fn dismiss(
        &mut self,
        target: DismissTarget,
        now: Instant,
        revisions: impl FnOnce(&mut Self, SceneId) -> Option<(u32, u32)>,
    ) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        self.check_marks(now, &mut out)?;
        match target {
            DismissTarget::Card(scene) => {
                if let Some(revisions) = revisions(self, scene) {
                    out.effects.push(dismissal(scene, revisions));
                }
            }
            DismissTarget::Mark(id, handle) => {
                let up = self.dismiss_birth(target).is_some();
                let mut frames = self.frames.borrow_mut();
                if up
                    && let Some((_, slot)) =
                        frames.slots.iter_mut().flatten().find(|(s, _)| *s == id)
                    && let Some(dismissed) = self.watch.dismiss_mark(id, handle)
                {
                    slot.frame.hide_items(dismissed);
                    frames.invalidated = true;
                }
            }
        }
        self.retire_exhausted_marks(now, &mut out)?;
        Ok(out.finish())
    }
}

fn dismissal(scene: SceneId, (revision, cut_revision): (u32, u32)) -> Effect {
    Effect::Control(ControlToBrain::DismissDrawing {
        scene,
        revision,
        cut_revision,
    })
}

fn complete_mark(item: &FrameItem) -> bool {
    item.opacity > 0.0 && item.draw >= 1.0 && !item.primitives.is_empty()
}

fn mark_primitives<'a>(item: &'a FrameItem, layout: &LayoutState) -> &'a [Prim] {
    let start = if layout.is_spotlight(item.handle) {
        item.primitives.len().saturating_sub(2)
    } else {
        0
    };
    &item.primitives[start..]
}

fn mark_hit(item: &FrameItem, primitives: &[Prim], point: Vec2) -> Option<bool> {
    let Some(inverse) = item
        .transform
        .inverse()
        .filter(|_| item.opacity > 0.0 && item.color.is_none_or(|color| color.opacity > 0.0))
    else {
        return Some(false);
    };
    let point = inverse.point(point);
    let mut unknown = false;
    for primitive in primitives {
        let hit = match primitive {
            Prim::Rect {
                rect,
                radius,
                fill,
                border,
            } => Some(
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
                        })),
            ),
            Prim::Fill { points, color } => Some(color.opacity > 0.0 && polygon(points, point)),
            Prim::Line { color, .. } if color.opacity > 0.0 => {
                let phase = (1.0 - item.flow.rem_euclid(1.0)) * (DASH[0] + DASH[1]);
                primitive.stroke_at(point, phase)
            }
            _ => Some(false),
        };
        match hit {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unknown = true,
        }
    }
    (!unknown).then_some(false)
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

#[cfg(test)]
mod tests {
    use super::one_line;

    /// Mutations: keep control characters; keep direction characters; count a joiner as readable;
    /// count a variation selector as readable; drop the joiners.
    #[test]
    fn a_listed_title_is_one_readable_line_or_none() {
        for (title, line) in [
            (" Rain\n\tcycle ", Some("Rain cycle")),
            ("Ra\u{7}in \u{7} cycle", Some("Rain cycle")),
            ("\u{202e}elcyc\u{202c} \u{2067}rain", Some("elcyc rain")),
            ("دورة المطر", Some("دورة المطر")),
            ("می\u{200c}خواهم", Some("می\u{200c}خواهم")),
            ("\u{7}", None),
            ("\u{202e} \u{2069}", None),
            ("\u{200d}\u{200b}", None),
            ("❤\u{fe0f}", Some("❤\u{fe0f}")),
            ("\u{fe0f}", None),
            ("\u{200d}\u{e0100} \u{180b}", None),
            (" \n", None),
        ] {
            assert_eq!(one_line(title).as_deref(), line, "{title:?}");
        }
    }
}
