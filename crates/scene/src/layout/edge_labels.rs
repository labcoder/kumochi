use super::{
    LayoutState, PrepareError,
    edges::{Label, original_arcs},
    primitives::{Build, point_bounds},
};
use crate::{
    Op, WireId,
    display::{Item, Prim},
    geom::{Affine, Rect, Vec2},
};
use std::{cmp::Ordering, sync::Arc};

/// Quarter-segment candidates can occupy narrow gaps without changing the drawn curve.
const SUBDIVISIONS: usize = 4;
const FRACTIONS: [f32; SUBDIVISIONS] = [0.0, 0.25, 0.5, 0.75];
const CLEARANCE: f32 = 4.0;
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
    // A larger chip has fewer legal samples, so it claims its place before smaller ones can
    // crowd it out.
    labels.sort_by(|a, b| priority(state, &a.id, &b.id));
    let ink = obstacles(state)?;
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
        chips.push(world.bounds(chip));
        place_chip(state, id, old, chip)?;
    }
    Ok(ink)
}

pub(super) fn follow_detours(
    state: &mut LayoutState,
    labels: &[Label],
    ink: &[Rect],
    original: &[(WireId, Item)],
    build: &Build<'_>,
) -> Result<(), PrepareError> {
    if labels.is_empty() || !original.iter().any(|(_, item)| label_rect(item).is_some()) {
        return Ok(());
    }
    let mut chips = Vec::new();
    let mut moved = Vec::new();
    for label in labels {
        let object = &state.objects[&label.id];
        let Some(chip) = label_rect(&object.item) else {
            continue;
        };
        let world = state.resting_transform(object.item.handle)?;
        if original
            .binary_search_by(|(id, _)| id.cmp(&label.id))
            .is_ok()
        {
            moved.push((label, world, chip));
        } else {
            chips.push(world.bounds(chip));
        }
    }
    for (Label { id, opposite }, world, old) in moved {
        build.check_cancel()?;
        let item = &state.objects[id].item;
        let space = Space {
            world,
            ink,
            chips: &mut chips,
        };
        let protected: &[&Item] = match opposite {
            None => &[item],
            Some(other) => &[item, &state.objects[&state.handles[other]].item],
        };
        let chip = space.choose(item, old.size, protected)?.chip;
        chips.push(world.bounds(chip));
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
                .any(|other| bounds.intersects(grown(*other)))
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

fn label_rect(item: &Item) -> Option<Rect> {
    item.primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
}

fn priority(state: &LayoutState, a: &WireId, b: &WireId) -> Ordering {
    let area = |id| label_rect(&state.objects[id].item).map_or(0.0, |r| r.size.x * r.size.y);
    area(b).total_cmp(&area(a)).then_with(|| a.cmp(b))
}

fn grown(rect: Rect) -> Rect {
    let grow = Vec2::new(CLEARANCE, CLEARANCE);
    Rect {
        origin: rect.origin - grow,
        size: rect.size + grow * 2.0,
    }
}

/// Real and clearance-grown overlap of `bounds` with `chips`, each summed over all chips.
fn chip_overlap(bounds: Rect, chips: &[Rect]) -> (f32, f32) {
    chips.iter().fold((0.0, 0.0), |(real, halo), other| {
        (
            real + intersection(bounds, *other),
            halo + intersection(bounds, grown(*other)),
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
