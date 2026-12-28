//! Host geometry changes re-place existing views without restarting their clocks or preparing.
use std::{
    cell::Cell,
    ops::Bound::{self, Excluded, Included, Unbounded},
};

use kumochi_protocol::message::{MAX_VISIBLE_SCENES, SceneId};
use kumochi_scene::{
    Begin, SceneView,
    geom::Rect,
    layout::{CardBand, CardRect, LayoutState, SurfaceGeometry},
    record::{Others, Rgb, ScreenDisplay, Surface},
    theme::Theme,
};

use super::{Frames, Presenter, paint::Slot, preview::restage_preview};

pub(super) type Obstacle = (CardRect, CardBand);

/// An older drawing as a kept one looks for room: the card it reserves, then the card round what
/// it shows, or the reserved one again while it is still being drawn.
pub(super) type Occupied = [Obstacle; 2];

pub(super) fn finished(view: &SceneView) -> Option<Occupied> {
    let shown = view.card()?;
    Some([view.card_geometry()?, (shown, shown.0.into())])
}

/// The place that holds both, exact when the first holds the second.
pub(super) fn joined(all: Obstacle, next: Obstacle) -> Obstacle {
    let both = all.0.0.union(next.0.0);
    if both == all.0.0 {
        all
    } else {
        (CardRect(both), both.into())
    }
}

/// A drawing's backing: the card round what it shows, and its colors, in stage logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backing {
    /// The card rect, what is drawn plus [`kumochi_scene::layout::CARD_PAD`] each side.
    pub card: CardRect,
    /// Its fill, drawn at [`kumochi_scene::theme::PLATE_OPACITY`]: the drawing palette's surface.
    pub surface: Rgb,
    /// The line inside its edge, drawn at [`kumochi_scene::theme::PLATE_LINE_OPACITY`]: the drawing
    /// palette's line color.
    pub line: Rgb,
    /// Its corner radius.
    pub radius: f32,
}

/// A backing card's corner radius, in stage logical pixels [designer's number].
pub const BACKING_RADIUS: f32 = 12.0;

impl Backing {
    /// The backing of `view` in `theme`, or none when it isn't a standalone diagram. The card is
    /// the one [`SceneView::card`] gives, so the backing and the ink share one place.
    pub(super) fn of(view: &SceneView, theme: &Theme) -> Option<Self> {
        let card = view.card()?;
        view.layout().standalone_diagram().then_some(Self {
            card,
            surface: theme.surface,
            line: theme.line,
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

/// The stage box for a kept drawing. One already `placed` on screen stays while what it shows
/// misses what the older ones show, or while no other place is better. Any other goes where its
/// whole canvas misses their reserved cards at its normal scale, or else what they show, or else
/// at the bottom of the stage if only its empty canvas covers what they show there: a drawing
/// mostly fills its canvas from the top, so it grows away from them. One with no size yet can
/// be made smaller instead. Any other keeps `most`, its scale limit.
fn kept_stage(
    stage: Rect,
    older: impl Iterator<Item = Occupied> + Clone,
    view: &SceneView,
    placed: Option<CardBand>,
    most: Option<f32>,
) -> CardBand {
    let mut whole = CardBand::from(stage);
    whole.most = most.unwrap_or(whole.most);
    if view.card().is_none() {
        return whole;
    }
    let shown = older.clone().map(|[_, shown]| shown);
    let card_in = |band| view.layout().card_in_band(stage, band);
    let misses = |band: &CardBand| {
        let mut shown = shown.clone();
        card_in(*band).is_some_and(|card| shown.all(|(older, _)| !card.0.intersects(older.0)))
    };
    if let Some(placed) = placed.filter(misses) {
        return placed;
    }
    clear_stage(stage, whole, older.map(|[reserved, _]| reserved), view)
        .or_else(|| {
            let (_, canvas) = view.card_geometry().filter(|_| placed != Some(whole))?;
            clear_stage(stage, whole, shown.clone(), view)
                .or_else(|| Some(whole.bottom(canvas)).filter(misses))
        })
        .or(placed.filter(|&band| card_in(band).is_some()))
        .or_else(|| smaller(stage, whole, shown.clone(), view).filter(|_| most.is_none()))
        .unwrap_or(whole)
}

/// The least a drawing is shrunk to, as a share of its usual size.
const LEAST_SIZE: f32 = 0.6;
/// The least its words are shrunk to, in logical pixels.
const LEAST_WORDS: f32 = 12.0;

/// The clear region that keeps a drawing largest, at the size that fits it there, unless that is
/// too small.
fn smaller(
    stage: Rect,
    whole: CardBand,
    older: impl Iterator<Item = Obstacle> + Clone,
    view: &SceneView,
) -> Option<CardBand> {
    let layout = view.layout();
    let best = Cell::new(None::<CardBand>);
    free_region(whole, older, &|region| {
        let better = |region: &CardBand| best.get().is_none_or(|best| region.most > best.most);
        if let Some(region) = layout.fitted(stage, region).filter(better) {
            best.set(Some(region));
        }
        false
    });
    let usual = layout.place_in_band(stage, whole)?.transform.0[0];
    let least = (usual * LEAST_SIZE).max(LEAST_WORDS / layout.smallest_words());
    best.get().filter(|best| best.most >= least)
}

fn clear_stage(
    stage: Rect,
    whole: CardBand,
    older: impl Iterator<Item = Obstacle> + Clone,
    view: &SceneView,
) -> Option<CardBand> {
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
    if let Some(mut current_stage) = view.band() {
        current_stage.most = whole.most;
        if fits(current_stage) {
            return Some(current_stage);
        }
    }
    if fits(whole) {
        return Some(whole);
    }
    free_region(whole, older, &fits)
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
    ) -> impl Iterator<Item = (SceneId, &'a Slot, Occupied, bool)> {
        frames.selected_slots().filter_map(|(peer, slot, picture)| {
            let card = match picture {
                Some(picture) => picture.occupied()?,
                None => self.scenes.get(&peer)?.occupied()?,
            };
            Some((peer, slot, card, picture.is_some()))
        })
    }

    /// Whether the run that began drawing `id` drew `older` too, which its first step there means is
    /// written, and still works on it: a stopped or failed one lets its work go.
    fn siblings(&self, id: SceneId, older: &super::scene::Scene) -> bool {
        let first = self.scenes.get(&id).and_then(|scene| scene.first);
        first.is_some_and(|(run, _)| older.worked_by(run))
    }

    /// Until when a kept drawing's first ink waits to learn how far an older one of its run
    /// reaches, if it does.
    pub(super) fn waits_for_older(&self, id: SceneId) -> Option<std::time::Instant> {
        let scene = self.scenes.get(&id)?;
        let (_, until) = scene.first?;
        let frames = self.frames.borrow();
        let hidden = frames.handing_off().map(|retirement| retirement.successor);
        let waits = self.scenes.range(..id).any(|(peer, older)| {
            (older.unprepared() || hidden == Some(*peer)) && self.siblings(id, older)
        });
        (waits && keeps_others(scene.state.view().header())).then_some(until)
    }

    /// Where a kept drawing goes, given the drawings already on `screen`.
    pub(super) fn stage_for(
        &self,
        id: SceneId,
        begin: &Begin,
        view: &SceneView,
        screen: &[Option<SceneId>],
    ) -> Option<(Rect, CardBand)> {
        let stage = self.drawing_stage.filter(|_| keeps_others(begin))?;
        let frames = self.frames.borrow();
        let successor = frames.handing_off().map(|r| r.successor);
        let shown = screen.contains(&Some(id));
        let obstacles = self
            .card_slots(&frames)
            .filter(|(peer, slot, _, frozen)| {
                *peer < id
                    && if *frozen {
                        Some(id) != successor && slot.draws_ink()
                    } else {
                        occupies_band(*peer, slot, &self.selected_cards)
                            || !shown && self.siblings(id, &self.scenes[peer])
                    }
            })
            .map(|(peer, _, card, _)| (peer, card));
        let mut cards = [None; MAX_VISIBLE_SCENES];
        for (slot, card) in cards.iter_mut().zip(obstacles) {
            *slot = Some(card);
        }
        cards.sort_unstable_by_key(|slot| slot.map(|(peer, _)| peer));
        let older = cards.into_iter().flatten().map(|(_, card)| card);
        let placed = view.band().filter(|_| shown);
        let sized = self.scenes.get(&id).and_then(|scene| scene.most);
        let most = placed.map(|band| band.most).or(sized);
        Some((stage, kept_stage(stage, older, view, placed, most)))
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
            .filter_map(|(_, scene)| scene.occupied());
        Some((stage, kept_stage(stage, older, view, None, None)))
    }

    pub(super) fn refresh_kept_after(&mut self, id: SceneId) {
        let scene = self.scenes.get(&id);
        let shows = scene.is_some_and(|scene| scene.view.card().is_some());
        if let Some(selected) = self
            .selected_cards
            .iter_mut()
            .find(|slot| **slot == Some(id))
        {
            let frames = self.frames.borrow();
            let mut kept = frames.selected_slots().filter(|_| shows);
            if !kept.any(|(peer, slot, _)| peer == id && slot.retains_ink()) {
                *selected = None;
            }
        }
        self.reflow(Excluded(id), self.selected_cards);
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
            self.reflow(Included(id), before);
        }
    }

    /// Finds room again for each kept drawing `from` one on; those in `screen` are already shown.
    /// One about to show for the first time counts, as the older ones can have finished since it
    /// was placed.
    fn reflow(&mut self, mut from: Bound<SceneId>, screen: [Option<SceneId>; MAX_VISIBLE_SCENES]) {
        while let Some((&peer, scene)) = self
            .scenes
            .range((from, Unbounded))
            .find(|(_, scene)| scene.view.card().is_some())
        {
            from = Excluded(peer);
            let begin = scene.state.view().header();
            let Some((stage, band)) = self.stage_for(peer, begin, &scene.view, &screen) else {
                continue;
            };
            let theme = std::sync::Arc::clone(&scene.theme);
            let scene = self.scenes.get_mut(&peer).expect("the peer was just read");
            if self.selected_cards.contains(&Some(peer)) {
                scene.most = Some(band.most);
            }
            let view = &mut scene.view;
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
                Some(picture) => picture.card(),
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
        self.recovery_fits.fill(None);
        let mut frames = self.frames.borrow_mut();
        // A frozen picture keeps its pose on the old stage: it goes rather than show displaced.
        frames.discard_retirement();
        restage_preview(self.preview.as_mut(), stage, &mut frames);
        for (id, scene) in &mut self.scenes {
            if scene.state.view().header().surface == Surface::Overlay {
                scene.most = None;
                scene.view.set_stage(stage);
                frames.reposition(*id, &scene.view, &scene.theme, None);
            }
        }
        drop(frames);
        self.reflow(Unbounded, [None; MAX_VISIBLE_SCENES]);
        true
    }
}
