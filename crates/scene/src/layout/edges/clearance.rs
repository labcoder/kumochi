use super::{Affine, Arc, Build, Handle, LayoutState, Op, Placed, PrepareError, Prim, Rect, Vec2};
use crate::{WireId, display::Item, record::Head};

pub(in crate::layout) fn route(
    state: &mut LayoutState,
    build: &Build<'_>,
) -> Result<Vec<(WireId, Item)>, PrepareError> {
    let edges: Vec<_> = state
        .objects
        .iter()
        .filter(|(_, object)| {
            matches!(&*object.source, Op::Edge(edge) if edge.label.is_none())
                && object.item.opacity > 0.0
                && object.item.transform == Affine::default()
        })
        .map(|(id, _)| id.clone())
        .collect();
    if edges.is_empty() {
        return Ok(Vec::new());
    }
    let obstacles: Vec<_> = state
        .objects
        .values()
        .filter(|node| matches!(&*node.source, Op::Node(_)) && node.item.opacity > 0.0)
        .map(|node| Ok((node.item.handle, state.world_bounds(node)?)))
        .collect::<Result<_, PrepareError>>()?;
    let mut original = Vec::new();
    let mut blocked = Vec::new();
    for id in edges {
        build.check_cancel()?;
        let object = &state.objects[&id];
        let Op::Edge(edge) = &*object.source else {
            unreachable!("unlabelled edge");
        };
        let Prim::Line { points, .. } = &object.item.primitives[0] else {
            unreachable!("edge starts with its curve");
        };
        let head = super::head_style(state, object.item.handle);
        if let Some(points) = detour(
            state,
            object,
            [&edge.from, &edge.to],
            points,
            head,
            &obstacles,
            &mut blocked,
        )? {
            let object = state.objects.get_mut(&id).expect("edge exists");
            original.push((id, object.item.clone()));
            super::set_curve(&mut object.item, &points, head, None)?;
        }
    }
    Ok(original)
}

fn detour(
    state: &LayoutState,
    edge: &Placed,
    ends: [&WireId; 2],
    original: &[Vec2],
    head: Head,
    obstacles: &[(Handle, Rect)],
    blocked: &mut Vec<(f32, f32)>,
) -> Result<Option<Arc<[Vec2]>>, PrepareError> {
    let [Some(from), Some(to)] = ends.map(|id| state.handle(id)) else {
        return Ok(None);
    };
    let world = state.resting_transform(edge.item.handle)?;
    let Prim::Line { width, .. } = edge.item.primitives[0] else {
        unreachable!("edge starts with its curve");
    };
    let scale = world.0[0].hypot(world.0[1]);
    let margin = (width * 0.5 + 1.0) * scale;
    let padding = Vec2::new(2.0 * margin, 2.0 * margin);
    let bounds = world.bounds(edge.item.bounds);
    let footprint = Rect::centered(bounds.center(), bounds.size + padding);
    let others = || {
        obstacles
            .iter()
            .filter(|(id, _)| *id != from && *id != to)
            .map(|(_, rect)| *rect)
    };
    if !others().any(|rect| footprint.intersects(rect)) {
        return Ok(None);
    }
    let Some(local) = world.inverse() else {
        return Ok(None);
    };
    let points: Vec<_> = original.iter().map(|p| world.point(*p)).collect();
    let pieces = f32::from(super::curve_pieces());
    let gain = |n: u16| {
        let t = f32::from(n) / pieces;
        4.0 * t * (1.0 - t)
    };
    let chord = points[points.len() - 1] - points[0];
    let horizontal = chord.x.abs() >= chord.y.abs();
    for swap in [!horizontal, horizontal] {
        let axes = |p: Vec2| if swap { Vec2::new(p.y, p.x) } else { p };
        let min = axes(bounds.origin).x;
        let max = axes(bounds.max()).x;
        blocked.clear();
        for rect in others().map(|r| Rect::centered(r.center(), r.size + padding)) {
            let (low, high) = (axes(rect.origin), axes(rect.max()));
            if high.x < min || low.x > max {
                continue;
            }
            for (pair, n) in points.windows(2).zip(0_u16..) {
                blocked.extend(blocked_offsets(
                    [axes(pair[0]), axes(pair[1])],
                    [low, high],
                    [gain(n), gain(n + 1)],
                ));
            }
        }
        let Some(candidates) = nearest_offsets(blocked) else {
            return Ok(None);
        };
        for offset in candidates.into_iter().filter(|s| s.is_finite()) {
            let shift = axes(Vec2::new(0.0, offset));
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
                return Ok(Some(candidate));
            }
        }
    }
    Ok(None)
}

fn nearest_offsets(blocked: &mut [(f32, f32)]) -> Option<[f32; 2]> {
    const GAP: f32 = 0.25;
    if !blocked.iter().any(|&(lo, hi)| lo <= 0.0 && hi >= 0.0) {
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
    let mut offsets = [high + GAP, low - GAP];
    offsets.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
    Some(offsets)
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
            let distance = y - (b.y - a.y).mul_add(t, a.y);
            let gain = (gain_b - gain_a).mul_add(t, gain_a);
            if gain == 0.0 {
                f32::INFINITY.copysign(distance)
            } else {
                distance / gain
            }
        })
    };
    let [a, b] = limits(low.y);
    let [c, d] = limits(high.y);
    Some((a.min(b), c.max(d)))
}

fn delta(transform: Affine, point: Vec2) -> Vec2 {
    let [a, b, c, d, _, _] = transform.0;
    Vec2::new(a * point.x + c * point.y, b * point.x + d * point.y)
}

#[cfg(test)]
mod tests {
    use super::nearest_offsets;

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
            Some([f32::INFINITY, f32::NEG_INFINITY])
        );
    }
}
