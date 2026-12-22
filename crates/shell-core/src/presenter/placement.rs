//! Host geometry changes re-place existing views without restarting their clocks or preparing.
use std::ops::Bound::{Excluded, Unbounded};

use kumochi_protocol::message::{MAX_VISIBLE_SCENES, SceneId};
use kumochi_scene::{
    Begin, SceneView,
    display::Paint,
    geom::Rect,
    layout::{CardBand, CardRect, LayoutState, SurfaceGeometry},
    record::{Others, ScreenDisplay, Surface},
    theme::{PLATE_LINE_OPACITY, PLATE_OPACITY, Theme},
};

use super::{Frames, Presenter, paint::Slot, preview::restage_preview};

type Obstacle = (CardRect, CardBand);

/// A drawing's backing: the card [`LayoutState::place_in_band`] fits for it, and the paint
/// that fills it, in stage logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backing {
    /// The card rect, the placed extent plus [`kumochi_scene::layout::CARD_PAD`] each side.
    pub card: CardRect,
    /// Its fill: the drawing palette's surface at [`PLATE_OPACITY`].
    pub paint: Paint,
    /// The line inside its edge: the drawing palette's line color at [`PLATE_LINE_OPACITY`].
    pub line: Paint,
    /// Its corner radius.
    pub radius: f32,
}

/// A backing card's corner radius, in stage logical pixels [designer's number].
pub const BACKING_RADIUS: f32 = 12.0;

impl Backing {
    /// The backing of `view` in `theme`, or none when it isn't a standalone diagram. The card is
    /// the one [`SceneView::card`] gives, so the backing and the ink share one fit.
    pub(super) fn of(view: &SceneView, theme: &Theme) -> Option<Self> {
        let card = view.card()?;
        view.layout().standalone_diagram().then_some(Self {
            card,
            paint: Paint::from(theme.surface).faded(PLATE_OPACITY),
            line: Paint::from(theme.line).faded(PLATE_LINE_OPACITY),
            radius: BACKING_RADIUS,
        })
    }
}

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
    if let Some(stage) = stage.filter(|_| begin.surface == Surface::Overlay) {
        view.set_stage(stage);
    }
    view.set_screen(begin, display);
    view
}

fn keeps_others(begin: &Begin) -> bool {
    begin.surface == Surface::Overlay && begin.others == Others::Keep
}

fn occupies_band(id: SceneId, slot: &Slot, previously_selected: &[Option<SceneId>]) -> bool {
    slot.draws_ink() || (previously_selected.contains(&Some(id)) && slot.retains_ink())
}

/// The stage box for a kept drawing whose card misses every older card at its normal scale,
/// or the whole stage when none does.
fn kept_stage(
    stage: Rect,
    older: impl Iterator<Item = Obstacle> + Clone,
    view: &SceneView,
) -> CardBand {
    let whole = stage.into();
    if view.card().is_none() {
        return whole;
    }
    let obstacles = older.clone();
    let clear = |card: CardRect| {
        obstacles
            .clone()
            .all(|(occupied, _)| !card.0.intersects(occupied.0))
    };
    let fits = |region| {
        view.layout()
            .place_in_band(stage, region)
            .is_some_and(|placed| clear(placed.card))
    };
    if let Some(current_stage) = view.band().filter(|&band| fits(band)) {
        return current_stage;
    }
    if fits(whole) {
        return whole;
    }
    free_region(whole, older, &fits).unwrap_or(whole)
}

// At most three older cards: search their bands in order without building a list of regions.
fn free_region(
    region: CardBand,
    mut older: impl Iterator<Item = Obstacle> + Clone,
    fits: &impl Fn(CardBand) -> bool,
) -> Option<CardBand> {
    let Some((_, occupied)) = older.find(|(_, card)| region.intersects(*card)) else {
        return fits(region).then_some(region);
    };
    region
        .around(occupied)
        .into_iter()
        .filter(|band| band.has_area())
        .find_map(|band| free_region(band, older.clone(), fits))
}

impl Presenter {
    fn card_slots<'a>(
        &'a self,
        frames: &'a Frames,
    ) -> impl Iterator<Item = (SceneId, &'a Slot, Obstacle, bool)> {
        frames.selected_slots().filter_map(|(peer, slot, picture)| {
            let card = match picture {
                Some(picture) => picture.card_geometry()?,
                None => self.scenes.get(&peer)?.view.card_geometry()?,
            };
            Some((peer, slot, card, picture.is_some()))
        })
    }

    pub(super) fn stage_for(
        &self,
        id: SceneId,
        begin: &Begin,
        view: &SceneView,
    ) -> Option<(Rect, CardBand)> {
        let stage = self.drawing_stage.filter(|_| keeps_others(begin))?;
        let frames = self.frames.borrow();
        let successor = frames.handing_off().map(|r| r.successor);
        let obstacles = self
            .card_slots(&frames)
            .filter(|(peer, slot, _, frozen)| {
                *peer < id
                    && if *frozen {
                        Some(id) != successor && slot.draws_ink()
                    } else {
                        occupies_band(*peer, slot, &self.selected_cards)
                    }
            })
            .map(|(peer, _, card, _)| (peer, card));
        let mut cards = [None; MAX_VISIBLE_SCENES];
        for (slot, card) in cards.iter_mut().zip(obstacles) {
            *slot = Some(card);
        }
        cards.sort_unstable_by_key(|slot| slot.map(|(peer, _)| peer));
        let older = cards.into_iter().flatten().map(|(_, card)| card);
        Some((stage, kept_stage(stage, older, view)))
    }

    pub(super) fn recovery_stage_for(
        &self,
        id: SceneId,
        begin: &Begin,
        view: &SceneView,
    ) -> Option<(Rect, CardBand)> {
        let stage = self.drawing_stage.filter(|_| keeps_others(begin))?;
        let older = self
            .scenes
            .range(..id)
            .filter_map(|(_, scene)| scene.view.card_geometry());
        Some((stage, kept_stage(stage, older, view)))
    }

    pub(super) fn refresh_kept_after(
        &mut self,
        id: SceneId,
        before: Option<Obstacle>,
        after: Option<Obstacle>,
    ) {
        let lost_ink = self
            .selected_cards
            .iter_mut()
            .find(|slot| **slot == Some(id))
            .is_some_and(|selected| {
                let still_selected = after.is_some()
                    && self
                        .frames
                        .borrow()
                        .selected_slots()
                        .any(|(peer, slot, _)| peer == id && slot.retains_ink());
                if !still_selected {
                    *selected = None;
                }
                !still_selected
            });
        if lost_ink || before != after {
            self.reflow_after(id);
        }
    }

    pub(super) fn reflow_selection(&mut self) {
        let next = {
            let frames = self.frames.borrow();
            let mut next = [None; MAX_VISIBLE_SCENES];
            let drawn = self
                .card_slots(&frames)
                .filter(|(_, slot, ..)| slot.draws_ink());
            for (place, (id, ..)) in next.iter_mut().zip(drawn) {
                *place = Some(id);
            }
            next
        };
        let before = std::mem::replace(&mut self.selected_cards, next);
        let earliest = before
            .iter()
            .filter(|id| !next.contains(id))
            .chain(next.iter().filter(|id| !before.contains(id)))
            .flatten()
            .min();
        if let Some(&id) = earliest {
            self.reflow_after(id);
        }
    }

    fn reflow_after(&mut self, id: SceneId) {
        let mut last = id;
        while let Some((&peer, scene)) = self
            .scenes
            .range((Excluded(last), Unbounded))
            .find(|(_, scene)| scene.view.card().is_some())
        {
            last = peer;
            let Some((stage, band)) =
                self.stage_for(peer, scene.state.view().header(), &scene.view)
            else {
                continue;
            };
            let theme = std::sync::Arc::clone(&scene.theme);
            let view = &mut self
                .scenes
                .get_mut(&peer)
                .expect("the peer was just read")
                .view;
            if view.set_band(stage, band) {
                self.frames
                    .borrow_mut()
                    .reposition(peer, view, &theme, None);
            }
        }
    }

    /// The card of each drawing [`Self::on_screen`] names, in the same slot: none for a screen
    /// scene.
    pub fn cards(&self, cards: &mut [Option<CardRect>; MAX_VISIBLE_SCENES]) {
        let frames = self.frames.borrow();
        cards.fill(None);
        if !frames.shown {
            return;
        }
        let drawn = frames
            .selected_slots()
            .filter(|(_, slot, _)| slot.draws_ink());
        for (place, (id, _, picture)) in cards.iter_mut().zip(drawn) {
            *place = match picture {
                Some(picture) => picture.card_geometry().map(|(card, _)| card),
                None => self.scenes.get(&id).and_then(|scene| scene.view.card()),
            };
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
        restage_preview(self.preview.as_mut(), stage, &mut frames);
        let mut older = [None; MAX_VISIBLE_SCENES];
        for (index, (id, scene)) in self.scenes.iter_mut().enumerate() {
            let begin = scene.state.view().header();
            if begin.surface != Surface::Overlay {
                continue;
            }
            scene.view.set_stage(stage);
            if keeps_others(begin) {
                let cards = older[..index].iter().flatten().copied();
                scene
                    .view
                    .set_band(stage, kept_stage(stage, cards, &scene.view));
            }
            if frames.selected_slots().any(|(peer, slot, _)| {
                peer == *id && occupies_band(peer, slot, &self.selected_cards)
            }) {
                older[index] = scene.view.card_geometry();
            }
            frames.reposition(*id, &scene.view, &scene.theme, None);
        }
        true
    }
}
