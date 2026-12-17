//! A bounded, presentation-only bridge after the brain has committed replacement.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{ControlToBrain, MAX_VISIBLE_SCENES, RunId, SceneId};
use kumochi_scene::{
    SceneView,
    budget::Usage,
    deferred::Deferred,
    display::PaintWork,
    layout::{CardBand, CardRect, LayoutState},
    limits::MAX_RESIDENT_BYTES,
};

use super::{Activation, BOUND, Broken, Effect, Frames, Out, Presenter, paint::Slot, scene::Scene};

pub(super) struct FrozenPicture {
    pub(super) id: SceneId,
    pub(super) slot: Slot,
    geometry: (LayoutState, SceneView),
    usage: Usage,
    bytes: usize,
    work: PaintWork,
}

pub(super) struct Retirement {
    pub(super) successor: SceneId,
    pub(super) run: Option<RunId>,
    pub(super) expires: Instant,
    pub(super) epoch: Option<u64>,
    pub(super) pictures: [Option<FrozenPicture>; MAX_VISIBLE_SCENES],
    /// The scenes whose pictures were frozen; it outlives the handoff that drops the pictures.
    kept: [Option<Kept>; MAX_VISIBLE_SCENES],
}

#[derive(Clone, Copy)]
struct Kept {
    id: SceneId,
    surface: kumochi_scene::record::Surface,
}

/// A replacement waiting for its successor's first paint: the pictures it replaced stay on
/// screen until then, and leave at `until` whether or not it came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Replacement {
    /// The scene that takes their place.
    pub successor: SceneId,
    /// The scenes whose pictures were frozen, less any that failed since.
    pub replaced: [Option<SceneId>; MAX_VISIBLE_SCENES],
    /// The retirement's own expiry.
    pub until: Instant,
}

impl std::fmt::Debug for FrozenPicture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FrozenPicture { .. }")
    }
}

impl FrozenPicture {
    pub(super) fn card_geometry(&self) -> Option<(CardRect, CardBand)> {
        self.geometry.1.card_geometry()
    }
}

impl std::fmt::Debug for Retirement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Retirement")
            .field("pictures", &self.pictures.iter().flatten().count())
            .finish_non_exhaustive()
    }
}

impl Retirement {
    pub(super) fn bytes(&self) -> usize {
        self.pictures.iter().flatten().map(|p| p.bytes).sum()
    }

    pub(super) fn work(&self) -> PaintWork {
        self.pictures
            .iter()
            .flatten()
            .fold(PaintWork::default(), |sum, p| sum + p.work)
    }
}

impl Frames {
    pub(super) fn successor(&self) -> Option<SceneId> {
        self.retirement.as_ref().map(|r| r.successor)
    }

    pub(super) fn handing_off(&self) -> Option<&Retirement> {
        self.retirement.as_ref().filter(|r| r.epoch.is_none())
    }

    /// The replacement waiting for its successor's first paint, from the replacement until the
    /// retirement ends: the successor's first paint, its expiry or a discard. None when it froze
    /// no picture, or every one it froze has failed.
    #[must_use]
    pub fn swap(&self) -> Option<Replacement> {
        let retirement = self.retirement.as_ref()?;
        retirement
            .kept
            .iter()
            .any(Option::is_some)
            .then_some(Replacement {
                successor: retirement.successor,
                replaced: retirement.kept.map(|kept| kept.map(|picture| picture.id)),
                until: retirement.expires,
            })
    }

    pub(super) fn discard_retirement(&mut self) {
        if let Some(retirement) = self.retirement.take() {
            let bytes = retirement.bytes();
            if retirement.pictures.iter().any(Option::is_some) {
                self.invalidated = true;
                drop(Deferred::new(retirement.pictures, bytes));
            }
        }
    }

    pub(super) fn expire_retirement(&mut self, now: Instant) {
        if self.retirement.as_ref().is_some_and(|r| now >= r.expires) {
            self.discard_retirement();
        }
    }

    pub(super) fn retirement_bytes(&self) -> usize {
        self.retirement.as_ref().map_or(0, Retirement::bytes)
    }

    pub(super) fn retirement_work(&self) -> PaintWork {
        self.retirement
            .as_ref()
            .map_or_else(PaintWork::default, Retirement::work)
    }

    pub(super) fn bind_successor(&mut self, id: SceneId, run: RunId) {
        if let Some(retirement) = &mut self.retirement
            && retirement.successor == id
            && retirement.run.is_none()
        {
            retirement.run = Some(run);
        }
    }

    pub(super) fn guards_successor(&self, id: SceneId) -> bool {
        self.retirement.as_ref().is_some_and(|r| {
            r.successor == id
                && r.epoch.is_some_and(|epoch| self.epoch(id) == Some(epoch))
                && self.painted(id).is_none()
        })
    }

    pub(super) fn handoff(&mut self) {
        let Some(retirement) = &self.retirement else {
            return;
        };
        let successor = retirement.successor;
        if retirement.epoch.is_some() {
            if self.painted(successor).is_some() {
                self.discard_retirement();
            }
            return;
        }
        let Some(epoch) = self.slots.iter().flatten().find_map(|(id, slot)| {
            (*id == successor
                && slot.sampled.is_some()
                && !slot.failed.get()
                && !slot.frame.items().is_empty())
            .then_some(slot.epoch)
        }) else {
            return;
        };
        let retirement = self.retirement.as_mut().expect("the attempt was just read");
        retirement.epoch = Some(epoch);
        if retirement.pictures.iter().any(Option::is_some) {
            let bytes = retirement.bytes();
            let pictures = std::mem::take(&mut retirement.pictures);
            drop(Deferred::new(pictures, bytes));
        }
        self.invalidated = true;
    }

    /// The stage may retain the old pictures after handoff, until the successor actually paints.
    pub(super) fn retains_overlay(&self) -> bool {
        self.shown
            && self.retirement.as_ref().is_some_and(|retirement| {
                (retirement.epoch.is_none() || self.painted(retirement.successor).is_none())
                    && retirement
                        .kept
                        .iter()
                        .flatten()
                        .any(|kept| kept.surface == kumochi_scene::record::Surface::Overlay)
            })
    }

    pub(super) fn retire_failed_pictures(&mut self) {
        self.retire_pictures(|_, picture| picture.is_some_and(|p| p.slot.failed.get()));
    }

    fn retire_pictures(&mut self, remove: impl Fn(Kept, Option<&FrozenPicture>) -> bool) -> bool {
        let Some(retirement) = &mut self.retirement else {
            return false;
        };
        let mut removed = false;
        for (kept, picture) in retirement.kept.iter_mut().zip(&mut retirement.pictures) {
            if kept.is_some_and(|entry| remove(entry, picture.as_ref())) {
                *kept = None;
                if let Some(picture) = picture.take() {
                    let bytes = picture.bytes;
                    drop(Deferred::new(picture, bytes));
                }
                removed = true;
            }
        }
        self.invalidated |= removed;
        removed
    }
}

impl Presenter {
    pub(super) fn clear_frozen_overlays(&mut self) {
        let mut frames = self.frames.borrow_mut();
        if frames.retire_pictures(|kept, _| kept.surface == kumochi_scene::record::Surface::Overlay)
            && frames.swap().is_none()
            && frames
                .successor()
                .is_some_and(|id| !self.scenes.contains_key(&id))
        {
            // Keep a live successor's first-paint guard even when no old pictures remain.
            frames.discard_retirement();
        }
    }

    pub(super) fn replaced(
        &mut self,
        scenes: &[SceneId],
        successor: SceneId,
        now: Instant,
        out: &mut Out,
    ) -> Result<(), Broken> {
        if scenes.is_empty()
            || scenes.len() > MAX_VISIBLE_SCENES
            || scenes.contains(&successor)
            || scenes
                .iter()
                .enumerate()
                .any(|(at, id)| scenes[..at].contains(id))
            || self.scenes.contains_key(&successor)
        {
            return Err(Broken::Scenes);
        }
        if self.cleared.contains(&successor) {
            // A selective clear can overtake a marker held behind its victim's admission.
            return self.removed(scenes, now, out);
        }
        self.frames.borrow_mut().discard_retirement();
        let effect = self.assembler.remove(scenes);
        let mut retirement = Retirement {
            successor,
            run: None,
            expires: now + Duration::from_millis(250),
            epoch: None,
            pictures: std::array::from_fn(|_| None),
            kept: [None; MAX_VISIBLE_SCENES],
        };
        // The shown screen scene's run keeps its watch for a successor that is its screen scene.
        if self.watch.replaced(scenes, successor) {
            super::screen::left();
        }
        for (index, (place, id)) in retirement.pictures.iter_mut().zip(scenes).enumerate() {
            self.remember(*id);
            let Some(mut scene) = self.scenes.remove(id) else {
                continue;
            };
            scene.halt();
            let bytes = scene.held().saturating_sub(Activation::BYTES);
            let mut usage = scene.state.view().usage();
            usage.scenes = 0;
            let work = scene.paint;
            let screen = scene.screen;
            let surface = scene.state.view().header().surface;
            let Scene {
                state, rest, view, ..
            } = scene;
            state.release(&mut self.global).expect(BOUND);
            let slot = self.frames.borrow_mut().take(*id);
            let sampled = slot.as_ref().is_some_and(|slot| {
                slot.sampled.is_some() && !slot.failed.get() && !slot.frame.items().is_empty()
            });
            // A screen scene's marks go with it: no picture of them outlives the scene.
            if sampled && !screen {
                *place = Some(FrozenPicture {
                    id: *id,
                    slot: slot.expect("the sampled slot was just read"),
                    geometry: (rest, view),
                    usage,
                    bytes,
                    work,
                });
            } else {
                drop(Deferred::new((rest, view, slot), bytes));
            }
            if place.is_some() {
                retirement.kept[index] = Some(Kept { id: *id, surface });
            }
        }
        self.frames.borrow_mut().retirement = Some(retirement);
        self.make_room(self.residency(), self.paint_work());
        out.credit(effect.credit);
        match effect.batch {
            Some(batch) if matches!(self.phase, super::Phase::Assembling) => {
                self.recover(batch, now, out)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn make_room(&mut self, bytes: usize, work: PaintWork) {
        let fits = {
            let frames = self.frames.borrow();
            frames.retirement.as_ref().is_none_or(|r| {
                let charges = r
                    .pictures
                    .each_ref()
                    .map(|p| p.as_ref().map_or_else(Usage::default, |p| p.usage));
                let pictures = r.pictures.iter().flatten().count();
                let displayed = self.scenes.len()
                    - usize::from(self.scenes.contains_key(&r.successor))
                    + pictures;
                bytes <= MAX_RESIDENT_BYTES
                    && work.within_limits()
                    && displayed <= MAX_VISIBLE_SCENES
                    && self.global.check_retained(&charges).is_ok()
            })
        };
        if !fits {
            self.frames.borrow_mut().discard_retirement();
        }
    }

    pub fn discard_replacement(&mut self) {
        self.frames.borrow_mut().discard_retirement();
    }

    pub(super) fn discard_owned_replacement(&mut self, run: RunId) {
        let mut frames = self.frames.borrow_mut();
        if frames
            .retirement
            .as_ref()
            .is_some_and(|retirement| retirement.run == Some(run))
        {
            frames.discard_retirement();
        }
    }

    /// A refused host clears current scenes as failures, not as an explicit user clear.
    pub fn refuse_all(&mut self, now: Instant) -> Result<Vec<Effect>, Broken> {
        let mut out = Out::default();
        for effect in self.clear(now)? {
            if let Effect::Control(ControlToBrain::ClearDrawing { scene_ids }) = effect {
                out.effects.extend(
                    scene_ids
                        .into_iter()
                        .map(|scene| Effect::Control(ControlToBrain::SceneFailed { scene })),
                );
            } else {
                out.effects.push(effect);
            }
        }
        Ok(out.finish())
    }
}
