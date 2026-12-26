use super::{
    Build, Geometry, LayoutState, Placed, PrepareError, anchor, arrow_head, invariant,
    point_bounds, rect_corners, reference_bounds, shape_contour, shape_radius, shape_rect,
};
use crate::{
    Handle, Op,
    display::Prim,
    geom::{Affine, Rect, Vec2},
    layout::Rest,
    path::PROCEDURAL_CURVE_PIECES,
    record::{Anchor, Head, Line, ShapeKind},
};
use std::sync::Arc;

const MIN_PLAIN_LINE: f32 = 3.0;

pub(super) fn line(
    build: &Build<'_>,
    line: &Line,
    default_head: Head,
    state: &LayoutState,
    parent: Option<Handle>,
    cached: Option<&Placed>,
) -> Result<Geometry, PrepareError> {
    let head = line.head.unwrap_or(default_head);
    let (points, anchors) = if let Some(old) = cached {
        let Some(Prim::Line { points, .. }) = old.item.primitives.last() else {
            return Err(invariant());
        };
        (Arc::clone(points), old.anchors)
    } else {
        let (from, source) = endpoint(state, &line.from, parent)?;
        let (to, destination) = endpoint(state, &line.to, parent)?;
        let mut points = route(line, from, to);
        let visible = if source.is_some() || destination.is_some() {
            trim(&mut points, [source, destination], state, parent, head)
        } else {
            &points
        };
        (Arc::from(visible), [from, to])
    };
    let color = build.color(line.color.as_ref());
    let mut bounds = point_bounds(&points)?;
    let mut primitives = Vec::new();
    if matches!(head, Head::Start | Head::Both) {
        let head = arrow_head(points[1], points[0]);
        bounds = bounds.union(point_bounds(&head)?);
        primitives.push(Prim::Fill {
            points: head.into(),
            color,
        });
    }
    if matches!(head, Head::End | Head::Both) {
        let head = arrow_head(points[points.len() - 2], points[points.len() - 1]);
        bounds = bounds.union(point_bounds(&head)?);
        primitives.push(Prim::Fill {
            points: head.into(),
            color,
        });
    }
    primitives.push(Prim::Line {
        points,
        closed: false,
        color,
        width: line.width.map_or(2.0, crate::Finite::get),
        dashed: line.dash,
    });
    Ok(Geometry {
        bounds,
        anchors,
        primitives,
        grounded: false,
    })
}

fn endpoint<'a>(
    state: &'a LayoutState,
    value: &Anchor,
    parent: Option<Handle>,
) -> Result<(Vec2, Option<&'a Placed>), PrepareError> {
    let Anchor::Ref(id) = value else {
        return Ok((anchor(state, value, parent)?.0, None));
    };
    let object = state.objects.get(id).ok_or_else(invariant)?;
    Ok((
        reference_bounds(state, object, parent)?.center(),
        matches!(&*object.source, Op::Shape(_)).then_some(object),
    ))
}

fn route(line: &Line, from: Vec2, to: Vec2) -> Vec<Vec2> {
    let bend = line.bend.filter(|bend| bend.get().abs() > 0.001);
    let capacity = if line.via.is_empty() && bend.is_some() {
        PROCEDURAL_CURVE_PIECES + 1
    } else {
        line.via.len() + 2
    };
    let mut points = Vec::with_capacity(capacity);
    points.push(from);
    if !line.via.is_empty() {
        points.extend(
            line.via
                .iter()
                .map(|point| Vec2::new(point[0].get(), point[1].get())),
        );
    } else if let Some(bend) = bend {
        let delta = to - from;
        let middle = (from + to) * 0.5;
        let control = middle + Vec2::new(-delta.y, delta.x) * (bend.get() * 0.5);
        let pieces = u16::try_from(PROCEDURAL_CURVE_PIECES).expect("curve count fits u16");
        for index in 1..pieces {
            let t = f32::from(index) / f32::from(pieces);
            points
                .push(from * (1.0 - t).powi(2) + control * (2.0 * (1.0 - t) * t) + to * t.powi(2));
        }
    }
    points.push(to);
    points
}

fn trim<'a>(
    points: &'a mut [Vec2],
    [source, destination]: [Option<&Placed>; 2],
    state: &LayoutState,
    parent: Option<Handle>,
    head: Head,
) -> &'a [Vec2] {
    let last = points.len() - 1;
    let forward = (0..last).map(|i| [points[i], points[i + 1]]);
    let backward = (0..last).rev().map(|i| [points[i + 1], points[i]]);
    let (Some((mut first_leg, from_t, from)), Some((reverse_leg, to_t, to))) = (
        port(source, state, parent, forward),
        port(destination, state, parent, backward),
    ) else {
        return points;
    };
    let mut last_leg = last - reverse_leg - 1;
    let span = to - from;
    if first_leg > last_leg
        || (first_leg == last_leg
            && (from_t >= 1.0 - to_t
                || (matches!(head, Head::None) && span.x.hypot(span.y) < MIN_PLAIN_LINE)))
        || (from == to && points[first_leg + 1..=last_leg].iter().all(|&p| p == from))
    {
        return points;
    }
    if source.is_some() {
        while first_leg < last_leg && points[first_leg + 1] == from {
            first_leg += 1;
        }
    }
    if destination.is_some() {
        while first_leg < last_leg && points[last_leg] == to {
            last_leg -= 1;
        }
    }
    points[first_leg] = from;
    points[last_leg + 1] = to;
    &points[first_leg..=last_leg + 1]
}

fn port(
    object: Option<&Placed>,
    state: &LayoutState,
    parent: Option<Handle>,
    mut legs: impl Iterator<Item = [Vec2; 2]>,
) -> Option<(usize, f64, Vec2)> {
    let first = legs.next()?;
    let unchanged = Some((0, 0.0, first[0]));
    let Some(object) = object else {
        return unchanged;
    };
    let Op::Shape(shape) = &*object.source else {
        return unchanged;
    };
    let rect = shape_rect(shape, object.anchors[0]);
    if shape.kind != ShapeKind::Polygon && (rect.size.x <= 0.0 || rect.size.y <= 0.0) {
        return unchanged;
    }
    let square = shape.kind == ShapeKind::Rect && shape_radius(shape, rect.size) <= f32::EPSILON;
    let core = if square {
        Some(rect)
    } else if shape.kind == ShapeKind::Polygon {
        None
    } else {
        Some(Rect::centered(rect.center(), rect.size * 0.5))
    };
    let corners;
    let generated;
    let contour = if square {
        corners = rect_corners(rect);
        &corners[..]
    } else if let Some(points) = object.item.primitives.iter().find_map(|prim| match prim {
        Prim::Fill { points, .. }
        | Prim::Line {
            points,
            closed: true,
            ..
        } => Some(&**points),
        _ => None,
    }) {
        points
    } else {
        generated = shape_contour(shape, rect);
        &generated
    };
    if shape.kind == ShapeKind::Polygon && !has_area(contour) {
        return unchanged;
    }
    let basis = if parent == object.item.parent {
        if object.item.transform == Affine::default() && object.rest == Rest::default() {
            Affine::default()
        } else {
            object
                .item
                .transform
                .compose(object.rest.transform())
                .inverse()?
        }
    } else {
        let world = parent.map_or(Some(Affine::default()), |handle| {
            state.resting_transform(handle).ok()
        })?;
        state
            .resting_transform(object.item.handle)
            .ok()?
            .inverse()?
            .compose(world)
    };
    let basis = (basis != Affine::default()).then_some(basis);
    std::iter::once(first)
        .chain(legs)
        .enumerate()
        .find_map(|(leg, [a, b])| {
            let [local_a, local_b] = basis.map_or([a, b], |basis| [basis.point(a), basis.point(b)]);
            if core.is_some_and(|rect| contains(rect, local_b)) {
                return None;
            }
            let t = if square && contains(rect, local_a) {
                let max = rect.max();
                axis_exit(local_a.x, local_b.x, rect.origin.x, max.x).min(axis_exit(
                    local_a.y,
                    local_b.y,
                    rect.origin.y,
                    max.y,
                ))
            } else {
                last_crossing_to_exterior(contour, local_a, local_b)?
            };
            Some((leg, t, along(a, b, t)))
        })
}

fn contains(rect: Rect, p: Vec2) -> bool {
    let max = rect.max();
    p.x >= rect.origin.x && p.x <= max.x && p.y >= rect.origin.y && p.y <= max.y
}

fn axis_exit(from: f32, to: f32, low: f32, high: f32) -> f64 {
    let side = if to < low {
        low
    } else if to > high {
        high
    } else {
        return 1.0;
    };
    (f64::from(side) - f64::from(from)) / (f64::from(to) - f64::from(from))
}

fn has_area(contour: &[Vec2]) -> bool {
    let a = contour[0];
    let Some(&b) = contour.iter().find(|&&p| p != a) else {
        return false;
    };
    let [x, y] = relative(b, a);
    contour.iter().any(|&p| {
        let [px, py] = relative(p, a);
        x * py - y * px != 0.0
    })
}

fn relative(p: Vec2, a: Vec2) -> [f64; 2] {
    [
        f64::from(p.x) - f64::from(a.x),
        f64::from(p.y) - f64::from(a.y),
    ]
}

fn last_crossing_to_exterior(contour: &[Vec2], a: Vec2, b: Vec2) -> Option<f64> {
    let [dx, dy] = relative(b, a);
    let length_sq = dx * dx + dy * dy;
    if length_sq == 0.0 || !length_sq.is_finite() {
        return None;
    }
    let along = |[x, y]: [f64; 2]| dx * x + dy * y;
    let across = |[x, y]: [f64; 2]| dx * y - dy * x;
    let mut prev = relative(*contour.last()?, a);
    let mut prev_side = across(prev);
    let mut inside = false;
    let mut last = 0.0_f64;
    for &point in contour {
        let next = relative(point, a);
        let next_side = across(next);
        let crosses = (prev_side > 0.0) != (next_side > 0.0);
        if prev_side == 0.0 && next_side == 0.0 {
            let (start, end) = (along(prev), along(next));
            if start.min(end) <= length_sq {
                let hit = start.max(end);
                if hit >= length_sq {
                    return None;
                }
                last = last.max(hit);
            }
        } else if crosses || prev_side == 0.0 || next_side == 0.0 {
            let start = along(prev);
            let hit = start + (along(next) - start) * (prev_side / (prev_side - next_side));
            if hit > length_sq {
                inside ^= crosses;
            } else if hit < length_sq {
                last = last.max(hit);
            } else {
                return None;
            }
        }
        prev = next;
        prev_side = next_side;
    }
    (!inside).then_some(last / length_sq)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "only intersections on the segment are interpolated between two f32 points"
)]
fn along(a: Vec2, b: Vec2, t: f64) -> Vec2 {
    let [dx, dy] = relative(b, a);
    Vec2::new(
        (f64::from(a.x) + dx * t) as f32,
        (f64::from(a.y) + dy * t) as f32,
    )
}
