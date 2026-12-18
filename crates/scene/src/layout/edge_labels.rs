use super::{
    LayoutState, PrepareError,
    primitives::{Build, point_bounds},
};
use crate::{
    Op,
    display::Prim,
    geom::{Rect, Vec2},
};
use std::sync::Arc;

/// Quarter-segment candidates can occupy narrow gaps without changing the drawn curve.
const SUBDIVISIONS: usize = 4;
const FRACTIONS: [f32; SUBDIVISIONS] = [0.0, 0.25, 0.5, 0.75];
const CLEARANCE: f32 = 4.0;
const _: () = assert!(
    crate::path::PROCEDURAL_CURVE_PIECES > 0
        && crate::path::PROCEDURAL_CURVE_PIECES.is_multiple_of(2),
    "label candidates require a positive even number of curve pieces"
);

pub(super) fn separate(state: &mut LayoutState, build: &Build<'_>) -> Result<(), PrepareError> {
    let mut ids: Vec<_> = state
        .objects
        .iter()
        .filter(|(_, object)| matches!(&*object.source, Op::Edge(edge) if edge.label.is_some()))
        .map(|(id, _)| id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    // A larger chip has fewer legal samples, so it claims its place before smaller ones can
    // crowd it out.
    ids.sort_by(|a, b| chip_area(state, b).total_cmp(&chip_area(state, a)));
    let ink = obstacles(state)?;
    let mut chips = Vec::<Rect>::new();
    // shortcut: revisiting every label makes placement quadratic in label count; add a spatial index if any legal scene's measured preparation exceeds 50 ms or preparation is on the M2 or B9 critical path.
    for id in ids {
        build.check_cancel()?;
        let object = &state.objects[&id];
        let Some(old) = object
            .item
            .primitives
            .iter()
            .find_map(|primitive| match primitive {
                Prim::Rect { rect, .. } => Some(*rect),
                _ => None,
            })
        else {
            continue;
        };
        let Prim::Line { points, .. } = &object.item.primitives[0] else {
            unreachable!("edge starts with its curve");
        };
        let world = state.resting_transform(object.item.handle)?;
        let curve_middle = points.len() / 2;
        let middle = curve_middle * SUBDIVISIONS;
        let candidates = std::iter::once(middle)
            .chain((1..middle).flat_map(|offset| [middle - offset, middle + offset]));
        let mut free = None;
        // Real overlap first, then spacing, among samples clear of nodes and text.
        let mut clear_of_ink: Option<(f32, f32, Rect)> = None;
        for index in candidates {
            let segment = index / SUBDIVISIONS;
            let t = FRACTIONS[index % SUBDIVISIONS];
            let candidate = Rect::centered(
                points[segment] * (1.0 - t) + points[segment + 1] * t,
                old.size,
            );
            let bounds = world.bounds(candidate);
            if !candidate.within_canvas() || !bounds.within_canvas() {
                continue;
            }
            if ink.iter().any(|other| bounds.intersects(grown(*other))) {
                continue;
            }
            let (real, halo) = chip_overlap(bounds, &chips);
            if halo == 0.0 {
                free = Some(candidate);
                break;
            }
            if clear_of_ink
                .is_none_or(|(best_real, best_halo, _)| (real, halo) < (best_real, best_halo))
            {
                clear_of_ink = Some((real, halo, candidate));
            }
        }
        // shortcut: a curve that runs through a node and between other labels can leave no sample clear of both; keep the least overlapping sample clear of nodes and text until post-D1 routing can make space.
        let chip = free
            .or(clear_of_ink.map(|(_, _, candidate)| candidate))
            .unwrap_or_else(|| Rect::centered(points[curve_middle], old.size));
        chips.push(world.bounds(chip));
        let mut bounds = point_bounds(points)?.union(chip);
        for primitive in &*object.item.primitives {
            if let Prim::Fill { points, .. } = primitive {
                bounds = bounds.union(point_bounds(points)?);
            }
        }
        if chip == old && bounds == object.item.bounds {
            continue;
        }
        let object = state.objects.get_mut(&id).expect("labelled edge exists");
        let delta = chip.origin - old.origin;
        if chip != old {
            for primitive in Arc::make_mut(&mut object.item.primitives) {
                match primitive {
                    Prim::Rect { rect, .. } => *rect = chip,
                    Prim::Text { origin, .. } => *origin = *origin + delta,
                    _ => {}
                }
            }
        }
        object.item.bounds = bounds;
    }
    Ok(())
}

fn chip_area(state: &LayoutState, id: &crate::WireId) -> f32 {
    state.objects[id]
        .item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(rect.size.x * rect.size.y),
            _ => None,
        })
        .unwrap_or_default()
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
