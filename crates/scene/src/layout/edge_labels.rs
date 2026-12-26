use super::{
    LayoutState, PrepareError, Unplaced, compound,
    edges::{Label, clearance::resting_world, original_arcs},
    primitives::{Build, point_bounds},
    screen::{grow, meets, share_inside},
    state::Placed,
};
use crate::{
    Handle, Op, WireId,
    display::{Item, Prim},
    geom::{Affine, Rect, Vec2},
};
use std::{cmp::Ordering, collections::BTreeMap, sync::Arc};

/// Quarter-segment candidates can occupy narrow gaps without changing the drawn curve.
const SUBDIVISIONS: usize = 4;
const FRACTIONS: [f32; SUBDIVISIONS] = [0.0, 0.25, 0.5, 0.75];
pub(super) const CLEARANCE: f32 = 4.0;
/// How far a label may sit from the middle of its line: past the widest box that can lie beside it.
const REACH: f32 = 120.0;
/// The sides of its line a label tries, in order.
const SIDES: [Vec2; 4] = [
    Vec2::new(0.0, -1.0),
    Vec2::new(1.0, 0.0),
    Vec2::new(0.0, 1.0),
    Vec2::new(-1.0, 0.0),
];
/// How finely a label beside its line steps away from what it would cover.
const STEP: f32 = 6.0;
/// How much farther a label may go to keep it and its line together.
const CROSSING: f32 = 48.0;
/// Two boxes stacked at the usual gap leave a one-line label this much on each side.
const BESIDE_CLEARANCE: f32 = 3.0;
const _: () = assert!(
    crate::path::PROCEDURAL_CURVE_PIECES > 0
        && crate::path::PROCEDURAL_CURVE_PIECES.is_multiple_of(2),
    "label candidates require a positive even number of curve pieces"
);

pub(super) fn separate(
    state: &mut LayoutState,
    before: &LayoutState,
    labels: &mut [Label],
    build: &Build<'_>,
) -> Result<Vec<Rect>, PrepareError> {
    if labels.is_empty() {
        return Ok(Vec::new());
    }
    // An earlier step's label keeps its place. In one step a larger chip has fewer legal samples,
    // so it claims its place before smaller ones can crowd it out.
    labels.sort_by(|a, b| priority(state, &a.id, &b.id));
    let ink = obstacles(state)?;
    let mut around = around(state)?;
    let mut chips = Vec::<Rect>::new();
    // shortcut: revisiting every label makes placement quadratic in label count; add a spatial index if any legal scene's measured preparation exceeds 50 ms or preparation is on the M2 or B9 critical path.
    let mut labels = labels.iter().peekable();
    while let Some(Label { id, opposite }) = labels.next() {
        build.check_cancel()?;
        let object = &state.objects[id];
        let Some(old) = label_rect(&object.item) else {
            continue;
        };
        let world = state.resting_transform(object.item.handle)?;
        let mut space = Space {
            world,
            ink: &ink,
            chips: &mut chips,
        };
        let split = line(&object.item)[0] != object.anchors[0];
        let protected: &[&Item] = match (split, *opposite) {
            (false, None) => &[],
            (true, None) => &[&object.item],
            (_, Some(other)) => &[&object.item, &state.objects[&state.handles[&other]].item],
        };
        let placement = space.choose(&object.item, old.size, protected)?;
        let chip = if split
            && let Some(other) = *opposite
            && (!placement.clear || placement.chip != midpoint(&object.item, old.size))
        {
            space.choose_ports(
                state,
                before,
                (id, other),
                labels.peek().copied(),
                &placement,
                build,
            )?
        } else {
            placement.chip
        };
        let chip = if let Some((strokes, art)) = &mut around {
            // Choosing ports may have redrawn both lines of a pair, which share a space.
            for handle in opposite.iter().chain([&state.objects[id].item.handle]) {
                strokes.insert(
                    *handle,
                    stroke(&state.objects[&state.handles[handle]], world)?,
                );
            }
            space.beside(&state.objects[id].item, chip, strokes, art)?
        } else {
            chip
        };
        chips.push(world.bounds(chip));
        place_chip(state, id, old, chip)?;
    }
    Ok(ink)
}

pub(super) fn follow_detours(
    state: &mut LayoutState,
    labels: &[Label],
    ink: &[Rect],
    original: &mut Vec<(WireId, Item)>,
    build: &Build<'_>,
) -> Result<(), PrepareError> {
    if labels.is_empty() || !original.iter().any(|(_, item)| label_rect(item).is_some()) {
        return Ok(());
    }
    let around = around(state)?;
    let mut labels: Vec<_> = labels
        .iter()
        .map(|label| {
            let detoured = original.binary_search_by(|(id, _)| id.cmp(&label.id));
            (label, detoured.is_ok())
        })
        .collect();
    // Within a step, the labels whose lines didn't change keep their places.
    labels.sort_by_key(|(label, detoured)| (step(state, &label.id), *detoured));
    let mut chips = Vec::new();
    let mut moved = Vec::<Rect>::new();
    for (Label { id, opposite }, detoured) in labels {
        build.check_cancel()?;
        let item = &state.objects[id].item;
        let Some(old) = label_rect(item) else {
            continue;
        };
        let world = state.resting_transform(item.handle)?;
        let bounds = world.bounds(old);
        if !detoured {
            let near = grow(bounds, CLEARANCE);
            if !moved.iter().any(|other| near.intersects(*other)) {
                chips.push(bounds);
                continue;
            }
            // An earlier label took this place when its line went around a box.
            original.push((id.clone(), item.clone()));
        }
        let space = Space {
            world,
            ink,
            chips: &mut chips,
        };
        let protected: &[&Item] = match opposite {
            None => &[item],
            Some(other) => &[item, &state.objects[&state.handles[other]].item],
        };
        let mut chip = space.choose(item, old.size, protected)?.chip;
        if let Some((strokes, art)) = &around {
            chip = space.beside(item, chip, strokes, art)?;
        }
        chips.push(world.bounds(chip));
        moved.push(world.bounds(chip));
        place_chip(state, id, old, chip)?;
    }
    Ok(())
}

fn place_chip(
    state: &mut LayoutState,
    id: &WireId,
    old: Rect,
    chip: Rect,
) -> Result<(), PrepareError> {
    let item = &mut state
        .objects
        .get_mut(id)
        .expect("labelled edge exists")
        .item;
    let mut bounds = point_bounds(line(item))?.union(chip);
    for primitive in &*item.primitives {
        if let Prim::Fill { points, .. } = primitive {
            bounds = bounds.union(point_bounds(points)?);
        }
    }
    if chip != old {
        let delta = chip.origin - old.origin;
        for primitive in Arc::make_mut(&mut item.primitives) {
            match primitive {
                Prim::Rect { rect, .. } => *rect = chip,
                Prim::Text { origin, .. } => *origin = *origin + delta,
                _ => {}
            }
        }
    }
    item.bounds = bounds;
    Ok(())
}

struct Space<'a> {
    world: Affine,
    ink: &'a [Rect],
    chips: &'a mut Vec<Rect>,
}

struct Placement {
    chip: Rect,
    clear: bool,
}

impl Space<'_> {
    fn choose(
        &self,
        edge: &Item,
        size: Vec2,
        protected: &[&Item],
    ) -> Result<Placement, PrepareError> {
        let points = line(edge);
        let curve_middle = points.len() / 2;
        let middle = curve_middle * SUBDIVISIONS;
        let candidates = std::iter::once(middle)
            .chain((1..middle).flat_map(|offset| [middle - offset, middle + offset]));
        let mut masked = None;
        // Real overlap first, then spacing, among samples clear of nodes and text.
        let mut clear_of_ink: Option<(f32, f32, Rect)> = None;
        for index in candidates {
            let segment = index / SUBDIVISIONS;
            let t = FRACTIONS[index % SUBDIVISIONS];
            let candidate =
                Rect::centered(points[segment] * (1.0 - t) + points[segment + 1] * t, size);
            let bounds = self.world.bounds(candidate);
            if !candidate.within_canvas() || !bounds.within_canvas() {
                continue;
            }
            if self
                .ink
                .iter()
                .any(|other| bounds.intersects(grow(*other, CLEARANCE)))
            {
                continue;
            }
            let (real, halo) = chip_overlap(bounds, self.chips);
            if halo == 0.0 {
                if covers_head(candidate, protected)? {
                    masked.get_or_insert(candidate);
                    continue;
                }
                return Ok(Placement {
                    chip: candidate,
                    clear: true,
                });
            }
            if clear_of_ink
                .is_none_or(|(best_real, best_halo, _)| (real, halo) < (best_real, best_halo))
            {
                clear_of_ink = Some((real, halo, candidate));
            }
        }
        // shortcut: a curve that runs through a node and between other labels can leave no sample clear of both; keep the least overlapping sample clear of nodes and text until post-D1 routing can make space.
        let chip = masked
            .or(clear_of_ink.map(|(_, _, candidate)| candidate))
            .unwrap_or_else(|| Rect::centered(points[curve_middle], size));
        Ok(Placement { chip, clear: false })
    }

    /// `chip` where it is when it covers no box or label, leaves half of its own line in view,
    /// or three quarters once it has slid far from the middle.
    /// Otherwise the nearest free place beside the line, if there is one.
    fn beside(
        &self,
        edge: &Item,
        chip: Rect,
        strokes: &Strokes,
        art: &[Rect],
    ) -> Result<Rect, PrepareError> {
        let own = &strokes[&edge.handle];
        let bounds = self.world.bounds(chip);
        let free = !self
            .ink
            .iter()
            .chain(&*self.chips)
            .any(|other| bounds.intersects(*other));
        let points = line(edge);
        let middle = points[points.len() / 2];
        let slid = chip.center() - middle;
        let slid = slid.x.hypot(slid.y);
        let reach = if free { REACH * 0.5 } else { REACH };
        let hidden = own.hidden(bounds);
        if free && (hidden <= 0.25 || hidden <= 0.5 && slid <= reach) {
            return Ok(chip);
        }
        let path = point_bounds(points)?;
        let far = chip.size + Vec2::new(REACH, REACH);
        let near = self.world.bounds(Rect {
            origin: path.origin - far,
            size: path.size + far * 2.0,
        });
        let blocks: Vec<_> = self
            .ink
            .iter()
            .chain(&*self.chips)
            .chain(art.iter().filter(|rect| !rect.intersects(own.bounds)))
            .map(|rect| grow(*rect, BESIDE_CLEARANCE))
            .filter(|rect| rect.intersects(near))
            .collect();
        // A line drawn later never moves an earlier label.
        let others: Vec<_> = strokes
            .iter()
            .filter(|(handle, stroke)| {
                **handle != edge.handle
                    && handle.revision() <= edge.handle.revision()
                    && stroke.bounds.intersects(near)
            })
            .map(|(_, stroke)| stroke)
            .collect();
        let half = chip.size * 0.5;
        let mut best = (reach + CROSSING, chip);
        let from = points.len() / 2;
        for index in std::iter::once(from).chain((1..from).flat_map(|n| [from - n, from + n])) {
            let at = points[index];
            for side in SIDES {
                let gap = side.x.abs() * half.x + side.y.abs() * half.y + CLEARANCE;
                let mut away = (at - middle).x.hypot((at - middle).y);
                let mut center = at + side * gap;
                while away < best.0.min(reach) {
                    let candidate = Rect::centered(center, chip.size);
                    let bounds = self.world.bounds(candidate);
                    if candidate.within_canvas()
                        && bounds.within_canvas()
                        && !blocks.iter().any(|other| bounds.intersects(*other))
                        && !own.meets(bounds)
                    {
                        // Nothing may come between a label and its line either.
                        let link = self.world.bounds(Rect::centered(
                            (at + center) * 0.5,
                            Vec2::new((center.x - at.x).abs(), (center.y - at.y).abs())
                                + Vec2::new(1.0, 1.0),
                        ));
                        let crosses = others.iter().any(|o| o.meets(bounds) || o.meets(link));
                        let apart = blocks.iter().any(|other| link.intersects(*other));
                        let cost = if crosses || apart {
                            away + CROSSING
                        } else {
                            away
                        };
                        if cost < best.0 && !(free && crosses) {
                            best = (cost, candidate);
                        }
                    }
                    away += STEP;
                    center = center + side * STEP;
                }
            }
        }
        Ok(best.1)
    }

    fn leaves_room(
        &mut self,
        heads: &[&Item; 2],
        chip: Rect,
        size: Vec2,
    ) -> Result<bool, PrepareError> {
        self.chips.push(self.world.bounds(chip));
        let other = self.choose(heads[1], size, heads);
        self.chips.pop();
        Ok(other?.clear)
    }

    fn choose_ports(
        &mut self,
        state: &mut LayoutState,
        before: &LayoutState,
        (id, opposite): (&WireId, crate::Handle),
        next: Option<&Label>,
        split: &Placement,
        build: &Build<'_>,
    ) -> Result<Rect, PrepareError> {
        let other = &state.handles[&opposite];
        let heads = [&state.objects[id].item, &state.objects[other].item];
        let partner = label_rect(heads[1]);
        let placed = partner.filter(|_| priority(state, other, id).is_lt());
        if placed.is_some_and(|chip| chip != midpoint(heads[1], chip.size)) {
            return Ok(split.chip);
        }
        let adjacent = partner.filter(|_| next.is_some_and(|label| label.id == *other));
        if split.clear {
            if placed.is_some() || partner.is_none() {
                return Ok(split.chip);
            }
            if let Some(chip) = adjacent {
                build.check_cancel()?;
                if self.leaves_room(&heads, split.chip, chip.size)? {
                    return Ok(split.chip);
                }
            }
        }
        build.check_cancel()?;
        let Some(pair) = original_arcs(state, id, other)? else {
            return Ok(split.chip);
        };
        let heads = [&pair[0], &pair[1]];
        if let Some(chip) = placed
            && (chip != midpoint(heads[1], chip.size) || covers_head(chip, &heads)?)
        {
            return Ok(split.chip);
        }
        let placement = self.choose(&pair[0], split.chip.size, &heads)?;
        if !placement.clear {
            return Ok(split.chip);
        }
        if split.clear
            && let Some(chip) = adjacent
        {
            build.check_cancel()?;
            if !self.leaves_room(&heads, placement.chip, chip.size)? {
                return Ok(split.chip);
            }
        }
        for mut item in pair {
            let key = &state.handles[&item.handle];
            if let Some(old) = before.objects.get(key)
                && old.item.handle == item.handle
                && old.item.primitives == item.primitives
            {
                item.primitives = Arc::clone(&old.item.primitives);
            }
            state.objects.get_mut(key).expect("edge exists").item = item;
        }
        Ok(placement.chip)
    }
}

type Strokes = BTreeMap<Handle, Stroke>;

/// An edge's line at rest in the scene.
struct Stroke {
    points: Vec<Vec2>,
    bounds: Rect,
}

impl Stroke {
    fn meets(&self, rect: Rect) -> bool {
        self.bounds.intersects(grow(rect, 1.0))
            && self
                .points
                .windows(2)
                .any(|pair| meets(pair[0], pair[1], rect))
    }

    /// The share of the line that `rect` covers.
    fn hidden(&self, rect: Rect) -> f32 {
        let (mut whole, mut hidden) = (0.0, 0.0);
        for pair in self.points.windows(2) {
            let delta = pair[1] - pair[0];
            let length = delta.x.hypot(delta.y);
            whole += length;
            hidden += length * share_inside(pair[0], pair[1], rect);
        }
        hidden / f32::max(whole, f32::EPSILON)
    }
}

fn stroke(object: &Placed, world: Affine) -> Result<Stroke, PrepareError> {
    let points: Vec<_> = line(&object.item)
        .iter()
        .map(|point| world.point(*point))
        .collect();
    let bounds = point_bounds(&points)?;
    Ok(Stroke { points, bounds })
}

/// What [`Space::beside`] looks at: every arrow's line, and the art. A drawing left as it was has
/// none: only a new place needs them, and a line that isn't settled yet may still be off limits.
fn around(state: &LayoutState) -> Result<Option<(Strokes, Vec<Rect>)>, PrepareError> {
    match state.unplaced {
        Unplaced::Move => Ok(Some((strokes(state)?, art(state)?))),
        Unplaced::Leave => Ok(None),
    }
}

fn strokes(state: &LayoutState) -> Result<Strokes, PrepareError> {
    let mut bases = BTreeMap::new();
    state
        .objects
        .values()
        .filter(|object| matches!(&*object.source, Op::Edge(_)))
        .map(|object| {
            let world = resting_world(state, object, &mut bases)?;
            Ok((object.item.handle, stroke(object, world)?))
        })
        .collect()
}

/// What a label beside its line keeps off, besides nodes and titles.
fn art(state: &LayoutState) -> Result<Vec<Rect>, PrepareError> {
    let mut bases = BTreeMap::new();
    state
        .objects
        .values()
        .filter(|object| {
            object.title.is_none()
                && !matches!(&*object.source, Op::Node(_))
                && compound::solid(object)
        })
        .map(|object| Ok(resting_world(state, object, &mut bases)?.bounds(object.item.bounds)))
        .collect()
}

fn midpoint(item: &Item, size: Vec2) -> Rect {
    let points = line(item);
    Rect::centered(points[points.len() / 2], size)
}

fn line(item: &Item) -> &[Vec2] {
    let Prim::Line { points, .. } = &item.primitives[0] else {
        unreachable!("edge starts with its curve");
    };
    points
}

fn covers_head(chip: Rect, edges: &[&Item]) -> Result<bool, PrepareError> {
    for primitive in edges.iter().flat_map(|edge| edge.primitives.iter()) {
        if let Prim::Fill { points, .. } = primitive
            && chip.intersects(point_bounds(points)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The rectangle behind an arrow's label or a callout's words.
pub(super) fn label_rect(item: &Item) -> Option<Rect> {
    item.primitives
        .iter()
        .rev()
        .find_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
}

fn priority(state: &LayoutState, a: &WireId, b: &WireId) -> Ordering {
    let area = |id| label_rect(&state.objects[id].item).map_or(0.0, |r| r.size.x * r.size.y);
    step(state, a)
        .cmp(&step(state, b))
        .then_with(|| area(b).total_cmp(&area(a)))
        .then_with(|| a.cmp(b))
}

/// The step whose labels go first. A drawing left as it was orders them all as one step.
fn step(state: &LayoutState, id: &WireId) -> u32 {
    match state.unplaced {
        Unplaced::Move => state.objects[id].item.handle.revision(),
        Unplaced::Leave => 0,
    }
}

/// Real and clearance-grown overlap of `bounds` with `chips`, each summed over all chips.
fn chip_overlap(bounds: Rect, chips: &[Rect]) -> (f32, f32) {
    chips.iter().fold((0.0, 0.0), |(real, halo), other| {
        (
            real + intersection(bounds, *other),
            halo + intersection(bounds, grow(*other, CLEARANCE)),
        )
    })
}

fn intersection(a: Rect, b: Rect) -> f32 {
    let x = (a.max().x.min(b.max().x) - a.origin.x.max(b.origin.x)).max(0.0);
    let y = (a.max().y.min(b.max().y) - a.origin.y.max(b.origin.y)).max(0.0);
    x * y
}

fn obstacles(state: &LayoutState) -> Result<Vec<Rect>, PrepareError> {
    let mut occupied = Vec::<Rect>::new();
    for object in state.objects.values() {
        let world = state.resting_transform(object.item.handle)?;
        let ink = if matches!(&*object.source, Op::Node(_)) {
            Some(object.item.bounds)
        } else if matches!(&*object.source, Op::Callout(_)) && state.unplaced == Unplaced::Move {
            label_rect(&object.item)
        } else {
            object.title.and_then(|size| {
                object.item.primitives.iter().find_map(|primitive| {
                    if let Prim::Text {
                        origin, max_width, ..
                    } = primitive
                    {
                        Some(Rect {
                            origin: *origin
                                + Vec2::new((max_width.unwrap_or(size.x) - size.x) * 0.5, 0.0)
                                - Vec2::new(4.0, 2.0),
                            size: size + Vec2::new(8.0, 4.0),
                        })
                    } else {
                        None
                    }
                })
            })
        };
        if let Some(ink) = ink {
            occupied.push(world.bounds(ink));
        }
        if object.title.is_some()
            && let Some((frame, width)) =
                object
                    .item
                    .primitives
                    .iter()
                    .find_map(|primitive| match primitive {
                        Prim::Rect {
                            rect,
                            border: Some((_, width)),
                            ..
                        } => Some((*rect, *width)),
                        _ => None,
                    })
        {
            let half = Vec2::new(width * 0.5, width * 0.5);
            for strip in [
                Rect {
                    origin: frame.origin - half,
                    size: Vec2::new(frame.size.x + width, width),
                },
                Rect {
                    origin: frame.origin - half,
                    size: Vec2::new(width, frame.size.y + width),
                },
                Rect {
                    origin: Vec2::new(frame.origin.x, frame.max().y) - half,
                    size: Vec2::new(frame.size.x + width, width),
                },
                Rect {
                    origin: Vec2::new(frame.max().x, frame.origin.y) - half,
                    size: Vec2::new(width, frame.size.y + width),
                },
            ] {
                occupied.push(world.bounds(strip));
            }
        }
    }
    Ok(occupied)
}
