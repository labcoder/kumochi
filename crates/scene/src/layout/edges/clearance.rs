use super::{
    Affine, Arc, Build, Handle, LayoutState, Op, Placed, PrepareError, Prim, Rect, Routes, Vec2,
};
use crate::{ErrorCode, WireId, display::Item, layout::primitives::layout_error, record::Head};
use std::collections::{BTreeMap, btree_map::Entry};

const LIMIT: f32 = crate::layout::diagram::RANK_GAP;

struct Obstructions<'a> {
    nodes: &'a [(Handle, Rect)],
    lanes: &'a [(Vec2, f32)],
}

fn can_reuse(before: &LayoutState, after: &LayoutState) -> bool {
    if before.revision == before.cut_revision {
        return false;
    }
    let mut old = inputs(before);
    let mut has_edges = false;
    for (id, object) in inputs(after) {
        let Some((old_id, previous)) = old.next() else {
            return false;
        };
        if id != old_id
            || !Arc::ptr_eq(&object.source, &previous.source)
            || object.item.handle != previous.item.handle
            || object.item.parent != previous.item.parent
            || object.item.transform != previous.item.transform
            || object.item.opacity.to_bits() != previous.item.opacity.to_bits()
            || object.rest != previous.rest
            || object.motion.as_ref().map(Arc::as_ptr) != previous.motion.as_ref().map(Arc::as_ptr)
            || object.rank != previous.rank
            || object.anchors != previous.anchors
            || object.edge_direction != previous.edge_direction
            || object.title != previous.title
            || (!matches!(&*object.source, Op::Diagram(_))
                && (object.item.bounds != previous.item.bounds
                    || !Arc::ptr_eq(&object.item.primitives, &previous.item.primitives)))
        {
            return false;
        }
        has_edges |= matches!(&*object.source, Op::Edge(_));
    }
    has_edges && old.next().is_none()
}

fn inputs(state: &LayoutState) -> impl Iterator<Item = (&WireId, &Placed)> {
    state.objects.iter().filter(|(_, object)| {
        object.item.parent.is_some()
            || matches!(
                &*object.source,
                Op::Diagram(_) | Op::Node(_) | Op::Edge(_) | Op::Table(_) | Op::Chart(_)
            )
    })
}

pub(in crate::layout) fn reuse(state: &mut LayoutState, before: &LayoutState) -> bool {
    if !can_reuse(before, state) {
        return false;
    }
    for (id, object) in &mut state.objects {
        if matches!(&*object.source, Op::Edge(_) | Op::Diagram(_)) {
            object.item = before.objects[id].item.clone();
        }
    }
    true
}

pub(super) fn aligned(
    [a, b]: [Vec2; 2],
    obstacles: impl Iterator<Item = Result<Rect, PrepareError>>,
) -> Result<f32, PrepareError> {
    let start = a.x.min(b.x);
    let run = (a.x - b.x).abs();
    if run <= f32::EPSILON {
        return Ok(0.0);
    }
    let mut blocked = Vec::new();
    let pieces = f32::from(super::curve_pieces());
    let sampled_gain = |t: f32| {
        let lo = (t * pieces).floor() / pieces;
        let hi = lo + pieces.recip();
        4.0 * (t * (1.0 - t) - (t - lo) * (hi - t))
    };
    for rect in obstacles {
        let rect = rect?;
        let near = rect.origin - Vec2::new(4.0, 4.0);
        let far = rect.max() + Vec2::new(4.0, 4.0);
        let low = near.y - a.y;
        let high = far.y - a.y;
        if far.x < start || near.x > start + run || low > LIMIT || high < -LIMIT {
            continue;
        }
        let t0 = ((near.x - start) / run).clamp(0.0, 1.0);
        let t1 = ((far.x - start) / run).clamp(0.0, 1.0);
        let min = sampled_gain(t0).min(sampled_gain(t1));
        let max = sampled_gain(0.5_f32.clamp(t0, t1));
        blocked.push((
            offset_at(low, min).min(offset_at(low, max)),
            offset_at(high, min).max(offset_at(high, max)),
        ));
    }
    Ok(nearest_offsets(&mut blocked)
        .and_then(|offsets| bounded_offsets(offsets, LIMIT).next())
        .unwrap_or(0.0))
}

fn routing_order(state: &LayoutState, routes: &Routes) -> (Vec<WireId>, bool) {
    let mut edges: Vec<_> = state
        .objects
        .iter()
        .filter(|(_, object)| {
            matches!(&*object.source, Op::Edge(_))
                && object.item.opacity > 0.0
                && object.item.transform == Affine::default()
        })
        .map(|(id, _)| id.clone())
        .collect();
    let by_revision = routes.parallel.values().any(|peers| {
        peers
            .windows(2)
            .any(|pair| pair[0].revision() != pair[1].revision())
    });
    if by_revision {
        edges.sort_by_cached_key(|id| state.objects[id].item.handle.revision());
    }
    (edges, by_revision)
}

pub(in crate::layout) fn route(
    state: &mut LayoutState,
    build: &Build<'_>,
    routes: &Routes,
) -> Result<Vec<(WireId, Item)>, PrepareError> {
    let (edges, by_revision) = routing_order(state, routes);
    if edges.is_empty() {
        return Ok(Vec::new());
    }
    let mut bases = BTreeMap::new();
    let obstacles = node_obstacles(state, &mut bases)?;
    let mut original = Vec::new();
    let mut blocked = Vec::new();
    let mut lanes = Vec::new();
    for id in edges {
        build.check_cancel()?;
        let object = &state.objects[&id];
        let Op::Edge(edge) = &*object.source else {
            unreachable!("edge collected by the routing pass");
        };
        let [Some(from), Some(to)] = [&edge.from, &edge.to].map(|id| state.objects.get(id)) else {
            continue;
        };
        let head = super::head_style(state, object.item.handle);
        let world = resting_world(state, object, &mut bases)?;
        let endpoints = [from.item.handle, to.item.handle];
        let peers = routes.parallel.get(&super::endpoint_key(endpoints));
        let skipped = routes.skipped.binary_search(&object.item.handle).is_ok();
        let retry = skipped && stroke_blocked(&object.item, world, endpoints, &obstacles);
        if skipped && !retry && peers.is_none() {
            continue;
        }
        let fallback = if retry {
            let mut ordinary = object.item.clone();
            let points = super::curve(object.anchors, object.edge_direction, 0.0);
            super::set_curve(&mut ordinary, &points, head, None)?;
            Some(ordinary)
        } else {
            None
        };
        lanes.clear();
        for &handle in peers
            .into_iter()
            .flatten()
            .filter(|&&peer| peer != object.item.handle)
        {
            let peer_id = &state.handles[&handle];
            let peer = &state.objects[peer_id];
            let age = handle.revision().cmp(&object.item.handle.revision());
            if peer.item.opacity > 0.0 && !age.is_gt() {
                let world = resting_world(state, peer, &mut bases)?;
                let (points, width) = stroke(&peer.item);
                let middle = if age.is_eq()
                    && peer_id > &id
                    && routes.skipped.binary_search(&handle).is_ok()
                    && stroke_blocked(&peer.item, world, endpoints, &obstacles)
                {
                    let ordinary = super::curve(peer.anchors, peer.edge_direction, 0.0);
                    ordinary[ordinary.len() / 2]
                } else {
                    points[points.len() / 2]
                };
                lanes.push((
                    world.point(middle),
                    (width * 0.5 + 1.0) * world.0[0].hypot(world.0[1]),
                ));
            }
        }
        let mut search = |lanes: &[_]| {
            detour(
                object,
                world,
                [from, to],
                fallback.as_ref().unwrap_or(&object.item),
                head,
                Obstructions {
                    nodes: &obstacles,
                    lanes,
                },
                &mut blocked,
            )
        };
        let points = search(&lanes);
        let points = if points.is_none() && !lanes.is_empty() {
            search(&[])
        } else {
            points
        };
        if let Some(points) = points {
            let object = state.objects.get_mut(&id).expect("edge exists");
            original.push((id, fallback.unwrap_or_else(|| object.item.clone())));
            let size = super::chip_size(object);
            super::set_curve(&mut object.item, &points, head, size)?;
        } else if let Some(fallback) = fallback {
            state.objects.get_mut(&id).expect("edge exists").item = fallback;
        }
    }
    if by_revision {
        original.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    }
    Ok(original)
}

fn node_obstacles(
    state: &LayoutState,
    bases: &mut BTreeMap<Handle, Affine>,
) -> Result<Vec<(Handle, Rect)>, PrepareError> {
    state
        .objects
        .values()
        .filter(|node| matches!(&*node.source, Op::Node(_)) && node.item.opacity > 0.0)
        .map(|node| {
            let bounds = resting_world(state, node, bases)?.bounds(node.item.bounds);
            if !bounds.within_canvas() {
                return Err(layout_error(ErrorCode::OutOfRange));
            }
            Ok((node.item.handle, bounds))
        })
        .collect()
}

/// `object`'s transform at rest in the scene, with its ancestors' kept in `bases`.
pub(in crate::layout) fn resting_world(
    state: &LayoutState,
    object: &Placed,
    bases: &mut BTreeMap<Handle, Affine>,
) -> Result<Affine, PrepareError> {
    let base = match object.item.parent {
        Some(parent) => match bases.entry(parent) {
            Entry::Occupied(base) => *base.get(),
            Entry::Vacant(base) => *base.insert(state.resting_transform(parent)?),
        },
        None => Affine::default(),
    };
    Ok(base
        .compose(object.item.transform)
        .compose(object.rest.transform()))
}

fn others(obstacles: &[(Handle, Rect)], ends: [Handle; 2]) -> impl Iterator<Item = Rect> {
    obstacles
        .iter()
        .filter(move |(id, _)| !ends.contains(id))
        .map(|(_, rect)| *rect)
}

fn stroke(item: &Item) -> (&[Vec2; crate::path::PROCEDURAL_CURVE_PIECES + 1], f32) {
    let Prim::Line { points, width, .. } = &item.primitives[0] else {
        unreachable!("edge starts with its curve");
    };
    (
        points.as_ref().try_into().expect("sampled quadratic"),
        *width,
    )
}

fn stroke_blocked(
    item: &Item,
    world: Affine,
    ends: [Handle; 2],
    obstacles: &[(Handle, Rect)],
) -> bool {
    let (local, width) = stroke(item);
    let margin = (width * 0.5 + 1.0) * world.0[0].hypot(world.0[1]);
    let bounds = world.bounds(item.bounds);
    let pad = Vec2::new(margin, margin);
    let footprint = Rect::centered(bounds.center(), bounds.size + pad * 2.0);
    let mut points = None;
    others(obstacles, ends).any(|rect| {
        footprint.intersects(rect)
            && points
                .get_or_insert_with(|| local.map(|p| world.point(p)))
                .windows(2)
                .any(|pair| {
                    blocked_offsets(
                        [pair[0], pair[1]],
                        [rect.origin - pad, rect.max() + pad],
                        [1.0; 2],
                    )
                    .is_some_and(blocks_zero)
                })
    })
}

fn detour(
    edge: &Placed,
    world: Affine,
    [from, to]: [&Placed; 2],
    item: &Item,
    head: Head,
    Obstructions { nodes, lanes }: Obstructions<'_>,
    blocked: &mut Vec<(f32, f32)>,
) -> Option<Arc<[Vec2]>> {
    let (original, width) = stroke(item);
    let scale = world.0[0].hypot(world.0[1]);
    let margin = (width * 0.5 + 1.0) * scale;
    let padding = Vec2::new(2.0 * margin, 2.0 * margin);
    let bounds = world.bounds(item.bounds);
    let footprint = Rect::centered(bounds.center(), bounds.size + padding);
    let others = || others(nodes, [from.item.handle, to.item.handle]);
    if lanes.is_empty() && !others().any(|rect| footprint.intersects(rect)) {
        return None;
    }
    let local = world.inverse()?;
    let points = original.map(|p| world.point(p));
    let (limit, prior) = if from.item.parent == to.item.parent
        && super::aligned(edge.anchors, edge.edge_direction)
    {
        let bow = original[original.len() / 2] - (edge.anchors[0] + edge.anchors[1]) * 0.5;
        (LIMIT * scale, delta(world, bow))
    } else {
        (LIMIT * 3.0, Vec2::default())
    };
    let reach = if lanes.is_empty() {
        limit
    } else {
        limit + prior.x.hypot(prior.y)
    };
    let chord = points[points.len() - 1] - points[0];
    let horizontal = chord.x.abs() >= chord.y.abs();
    for swap in [!horizontal, horizontal] {
        let axes = |p: Vec2| if swap { Vec2::new(p.y, p.x) } else { p };
        collect_intervals(
            &points.map(axes),
            [bounds.origin, bounds.max()].map(axes),
            others().map(|rect| [rect.origin, rect.max()].map(axes)),
            margin,
            reach,
            blocked,
        );
        if !lanes.is_empty() {
            let normal = if chord == Vec2::default() {
                match edge.edge_direction {
                    super::Direction::Right => Vec2::new(0.0, 1.0),
                    super::Direction::Down => Vec2::new(1.0, 0.0),
                }
            } else {
                Vec2::new(-chord.y, chord.x)
            };
            let across = axes(normal).y;
            let length = normal.x.hypot(normal.y);
            let middle = points[points.len() / 2];
            for &(peer, radius) in lanes {
                let d = peer - middle;
                let center = d.x * normal.x + d.y * normal.y;
                let room = (margin + radius + 4.0) * length;
                if across.abs() <= f32::EPSILON {
                    if center.abs() < room {
                        blocked.push((f32::NEG_INFINITY, f32::INFINITY));
                    }
                } else {
                    let a = (center - room) / across;
                    let b = (center + room) / across;
                    blocked.push((a.min(b), a.max(b)));
                }
            }
        }
        let candidates = nearest_offsets(blocked)?;
        for offset in bounded_offsets(candidates, reach) {
            let shift = axes(Vec2::new(0.0, offset));
            let total = prior + shift;
            if total.x.hypot(total.y) > limit {
                continue;
            }
            let candidate: Arc<[_]> = original
                .iter()
                .zip(0_u16..)
                .map(|(&p, n)| p + delta(local, shift * gain(n)))
                .collect();
            if let Ok(bounds) = super::point_bounds(&candidate)
                && world.bounds(bounds).within_canvas()
                && super::heads(&candidate, head).into_iter().all(|tip| {
                    super::point_bounds(&tip).is_ok_and(|r| {
                        let r = world.bounds(r);
                        r.within_canvas() && !others().any(|node| r.intersects(node))
                    })
                })
            {
                return Some(candidate);
            }
        }
    }
    None
}

fn gain(n: u16) -> f32 {
    let t = f32::from(n) / f32::from(super::curve_pieces());
    4.0 * t * (1.0 - t)
}

fn collect_intervals(
    points: &[Vec2],
    [min, max]: [Vec2; 2],
    obstacles: impl Iterator<Item = [Vec2; 2]>,
    margin: f32,
    limit: f32,
    blocked: &mut Vec<(f32, f32)>,
) {
    let pad = Vec2::new(margin, margin);
    let reach = limit + margin;
    blocked.clear();
    for [low, high] in obstacles {
        if high.x + margin < min.x
            || low.x - margin > max.x
            || high.y + reach < min.y
            || low.y - reach > max.y
        {
            continue;
        }
        let [low, high] = [low - pad, high + pad];
        for (pair, n) in points.windows(2).zip(0_u16..) {
            let [a, b] = [pair[0], pair[1]];
            if a.y.max(b.y) + limit < low.y || a.y.min(b.y) - limit > high.y {
                continue;
            }
            if let Some((lo, hi)) = blocked_offsets([a, b], [low, high], [gain(n), gain(n + 1)])
                && lo <= limit
                && hi >= -limit
            {
                blocked.push((lo, hi));
            }
        }
    }
}

fn bounded_offsets(offsets: [f32; 2], limit: f32) -> impl Iterator<Item = f32> {
    offsets
        .into_iter()
        .filter(move |offset| offset.abs() <= limit)
}

fn nearest_offsets(blocked: &mut [(f32, f32)]) -> Option<[f32; 2]> {
    const GAP: f32 = 0.25;
    if !blocked.iter().copied().any(blocks_zero) {
        return None;
    }
    blocked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut intervals = blocked.iter().copied();
    let (mut low, mut high) = intervals.next()?;
    for (lo, hi) in intervals {
        if lo <= high + GAP {
            high = high.max(hi);
        } else if high >= 0.0 {
            break;
        } else {
            (low, high) = (lo, hi);
        }
    }
    let mut offsets = [low - GAP, high + GAP];
    offsets.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
    Some(offsets)
}

fn blocks_zero((low, high): (f32, f32)) -> bool {
    low <= 0.0 && high >= 0.0
}

fn blocked_offsets(
    [a, b]: [Vec2; 2],
    [low, high]: [Vec2; 2],
    [gain_a, gain_b]: [f32; 2],
) -> Option<(f32, f32)> {
    if a.x.max(b.x) < low.x || a.x.min(b.x) > high.x {
        return None;
    }
    let dx = b.x - a.x;
    let clip = if dx == 0.0 {
        [0.0, 1.0]
    } else {
        [(low.x - a.x) / dx, (high.x - a.x) / dx].map(|t| t.clamp(0.0, 1.0))
    };
    let limits = |y: f32| {
        clip.map(|t| {
            let distance = y - (a.y * (1.0 - t) + b.y * t);
            let gain = gain_a * (1.0 - t) + gain_b * t;
            offset_at(distance, gain)
        })
    };
    let [a, b] = limits(low.y);
    let [c, d] = limits(high.y);
    Some((a.min(b), c.max(d)))
}

fn offset_at(distance: f32, gain: f32) -> f32 {
    if gain == 0.0 {
        f32::INFINITY.copysign(distance)
    } else {
        distance / gain
    }
}

fn delta(transform: Affine, point: Vec2) -> Vec2 {
    let [a, b, c, d, _, _] = transform.0;
    Vec2::new(a * point.x + c * point.y, b * point.x + d * point.y)
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, Rect, Vec2, aligned, bounded_offsets, nearest_offsets};

    #[test]
    fn nearby_clear_gap_is_kept_without_searching_farther_lanes() {
        let mut blocked = [(1.5, 8.0), (-6.0, -2.0), (-3.0, 1.0)];
        assert_eq!(nearest_offsets(&mut blocked), Some([1.25, -6.25]));
    }

    #[test]
    fn a_blocked_port_has_no_finite_detour() {
        let mut blocked = [(f32::NEG_INFINITY, f32::INFINITY), (1.5, 8.0)];
        assert_eq!(
            nearest_offsets(&mut blocked),
            Some([f32::NEG_INFINITY, f32::INFINITY])
        );
    }

    #[test]
    fn an_aligned_skip_tries_the_other_side_before_keeping_the_stroke() {
        let anchors = [Vec2::default(), Vec2::new(256.0, 0.0)];
        let rect = |y, height| Rect {
            origin: Vec2::new(68.0, y),
            size: Vec2::new(120.0, height),
        };
        let crossed = rect(-12.0, 24.0);
        let above = rect(-100.0, 80.0);
        let below = rect(20.0, 80.0);
        let detour = aligned(anchors, [crossed, above].into_iter().map(Ok)).expect("bounds");
        assert_eq!(detour.to_bits(), (16.0_f32 / 0.75 + 0.25).to_bits());
        let detour = aligned(anchors, [crossed, above, below].into_iter().map(Ok)).expect("bounds");
        assert_eq!(detour.to_bits(), 0.0_f32.to_bits());
    }

    #[test]
    fn an_offset_at_the_rank_gap_is_allowed_but_one_over_is_not() {
        let mut offsets = bounded_offsets([LIMIT, -LIMIT.next_up()], LIMIT);
        assert_eq!(offsets.next().map(f32::to_bits), Some(LIMIT.to_bits()));
        assert_eq!(offsets.next(), None);
    }
}
