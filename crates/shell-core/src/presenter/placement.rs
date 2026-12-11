//! Host geometry changes re-place existing views without restarting their clocks or preparing.
use std::ops::Bound::{Excluded, Unbounded};

use kumochi_protocol::message::{MAX_VISIBLE_SCENES, SceneId};
use kumochi_scene::{
    Begin, SceneView,
    geom::Rect,
    layout::{CardRect, LayoutState, SurfaceGeometry, place},
    record::{Others, ScreenDisplay, Surface},
};

use crate::presence::stage::machine::free_bands;

use super::Presenter;

/// A scene's view at rest, placed where its surface goes: an ordinary scene in the host's
/// stage, a screen scene on the overlay's display. Whether a screen scene could be placed is
/// judged at its first mark.
pub(super) fn resting_view(
    rest: &LayoutState,
    activated: u32,
    stage: Option<Rect>,
    begin: &Begin,
    display: Option<ScreenDisplay>,
) -> SceneView {
    let mut view = SceneView::new(rest, activated);
    if let Some(stage) = stage {
        view.set_stage(stage);
    }
    view.set_screen(begin, display);
    view
}

fn keeps_others(begin: &Begin) -> bool {
    begin.surface == Surface::Overlay && begin.others == Others::Keep
}

/// The stage box for a kept drawing whose card misses every older card at its normal scale,
/// or the whole stage when none does.
fn kept_stage(stage: Rect, older: &[CardRect], view: &SceneView) -> Rect {
    let Some(current) = view.card() else {
        return stage;
    };
    let clear = |card: CardRect| older.iter().all(|occupied| !card.0.intersects(occupied.0));
    let extent = view.layout().fit_extent();
    let scale = |band| place(extent, band, view.layout().presentation_scale()).transform.0[0];
    let preferred = place(extent, stage, view.layout().presentation_scale());
    if let Some(current_stage) = view.stage()
        && clear(current)
        && scale(current_stage) >= preferred.transform.0[0]
    {
        return current_stage;
    }
    if clear(preferred.card) {
        return stage;
    }
    free_regions(stage, older)
        .into_iter()
        .find(|region| scale(*region) >= preferred.transform.0[0])
        .unwrap_or(stage)
}

/// The stage less each older card in turn, as overlapping bands in a fixed order; a card placed
/// inside one misses them all.
fn free_regions(stage: Rect, older: &[CardRect]) -> Vec<Rect> {
    let mut regions = vec![stage];
    for CardRect(occupied) in older {
        let mut next = Vec::with_capacity(regions.len() * 4);
        for region in regions {
            if region.intersects(*occupied) {
                next.extend(
                    free_bands(region, *occupied)
                        .into_iter()
                        .filter(|band| band.size.x > 0.0 && band.size.y > 0.0),
                );
            } else {
                next.push(region);
            }
        }
        regions = next;
    }
    regions
}

impl Presenter {
    fn older_cards(&self, id: SceneId) -> Vec<CardRect> {
        self.scenes
            .range(..id)
            .filter_map(|(_, scene)| scene.view.card())
            .collect()
    }

    pub(super) fn stage_for(&self, id: SceneId, begin: &Begin, view: &SceneView) -> Option<Rect> {
        let stage = self.drawing_stage.filter(|_| keeps_others(begin))?;
        let older = self.older_cards(id);
        Some(if older.is_empty() {
            stage
        } else {
            kept_stage(stage, &older, view)
        })
    }

    pub(super) fn refresh_kept_after(
        &mut self,
        id: SceneId,
        before: Option<CardRect>,
        after: Option<CardRect>,
    ) {
        if after.is_none() || before == after {
            return;
        }
        let mut last = id;
        while let Some((&peer, scene)) = self
            .scenes
            .range((Excluded(last), Unbounded))
            .find(|(_, scene)| scene.view.card().is_some())
        {
            last = peer;
            let Some(stage) = self.stage_for(peer, scene.state.view().header(), &scene.view) else {
                continue;
            };
            let view = &mut self
                .scenes
                .get_mut(&peer)
                .expect("the peer was just read")
                .view;
            if view.set_stage(stage) {
                self.frames.borrow_mut().reposition(peer, view);
            }
        }
    }

    /// The card of each drawing [`Self::on_screen`] names, in the same slot: none for a screen
    /// scene.
    pub fn cards(&self, cards: &mut [Option<CardRect>; MAX_VISIBLE_SCENES]) {
        let frames = self.frames.borrow();
        for (card, id) in cards.iter_mut().zip(frames.on_screen()) {
            *card = id.and_then(|id| {
                frames
                    .frozen_card(id)
                    .or_else(|| self.scenes.get(&id)?.view.card())
            });
        }
    }

    pub fn placement_due(&self, now: std::time::Instant) -> bool {
        self.scenes.values().any(|scene| {
            scene.cut == super::Cut::Open
                && !scene.skipping
                && scene.pending_consumption.is_none()
                && scene.ready.front().is_some_and(|head| {
                    self.fenced.is_none_or(|fence| head.run > fence)
                        && scene
                            .activation
                            .due(scene.state.view(), head.step.index)
                            .is_ok_and(|due| due <= scene.activation.time(now))
                })
        })
    }

    pub fn set_stage(&mut self, stage: Rect) -> bool {
        if !matches!(self.surface, SurfaceGeometry::Overlay { .. })
            || self.drawing_stage == Some(stage)
        {
            return false;
        }
        self.drawing_stage = Some(stage);
        let mut frames = self.frames.borrow_mut();
        // A frozen picture keeps its pose on the old stage: it goes rather than show displaced.
        frames.discard_retirement();
        let mut older = Vec::new();
        for (id, scene) in &mut self.scenes {
            scene.view.set_stage(stage);
            if !older.is_empty() && keeps_others(scene.state.view().header()) {
                scene
                    .view
                    .set_stage(kept_stage(stage, &older, &scene.view));
            }
            older.extend(scene.view.card());
            frames.reposition(*id, &scene.view);
        }
        true
    }
}
