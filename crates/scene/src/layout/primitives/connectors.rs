use super::{
    Build, Geometry, LayoutState, Placed, PrepareError, anchor, arrow_head, invariant,
    point_bounds, rect_corners, reference_bounds, shape_contour, shape_radius, shape_rect,
};
use crate::{
    Handle, Op,
    display::Prim,
    geom::{Affine, Vec2},
    path::PROCEDURAL_CURVE_PIECES,
    record::{Anchor, Head, Line, ShapeKind},
};
use std::sync::Arc;

pub(super) fn line(
    build: &Build<'_>,
    line: &Line,
    default_head: Head,
    state: &LayoutState,
    parent: Option<Handle>,
    cached: Option<&Placed>,
) -> Result<Geometry, PrepareError> {
    let (points, anchors) = if let Some(old) = cached {
        let Some(Prim::Line { points, .. }) = old.item.primitives.last() else {
            return Err(invariant());
        };
        (Arc::clone(points), old.anchors)
    } else {
        let (from, source) = endpoint(state, &line.from, parent)?;
        let (to, destination) = endpoint(state, &line.to, parent)?;
        let mut points = route(line, from, to);
        if source.is_some() || destination.is_some() {
            trim(&mut points, [source, destination], state, parent);
        }
        (points.into(), [from, to])
    };
    let color = build.color(line.color.as_ref());
    let head = line.head.unwrap_or(default_head);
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
    let mut points = vec![from];
    if !line.via.is_empty() {
        points.extend(
            line.via
                .iter()
                .map(|point| Vec2::new(point[0].get(), point[1].get())),
        );
    } else if let Some(bend) = line.bend.filter(|bend| bend.get().abs() > 0.001) {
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

fn trim(
    points: &mut Vec<Vec2>,
    [source, destination]: [Option<&Placed>; 2],
    state: &LayoutState,
    parent: Option<Handle>,
) {
    let last = points.len() - 1;
    let forward = (0..last).map(|i| [points[i], points[i + 1]]);
    let backward = (0..last).rev().map(|i| [points[i + 1], points[i]]);
    let (Some((mut first_leg, from_t, from)), Some((reverse_leg, to_t, to))) = (
        port(source, state, parent, forward),
        port(destination, state, parent, backward),
    ) else {
        return;
    };
    let mut last_leg = last - reverse_leg - 1;
    if first_leg > last_leg
        || (first_leg == last_leg && from_t >= 1.0 - to_t)
        || (from == to && points[first_leg + 1..=last_leg].iter().all(|&p| p == from))
    {
        return;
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
    points.truncate(last_leg + 2);
    points.drain(..first_leg);
    points[0] = from;
    let last = points.len() - 1;
    points[last] = to;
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
    let corners;
    let generated;
    let contour = if shape.kind == ShapeKind::Rect && shape_radius(shape, rect.size) <= f32::EPSILON
    {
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
        object
            .item
            .transform
            .compose(object.rest.transform())
            .inverse()?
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
    std::iter::once(first)
        .chain(legs)
        .enumerate()
        .find_map(|(leg, [a, b])| {
            let t = last_crossing_to_exterior(contour, basis.point(a), basis.point(b))?;
            Some((leg, t, along(a, b, t)))
        })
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
    let project = |p| {
        let [x, y] = relative(p, a);
        (dx * x + dy * y, dx * y - dy * x)
    };
    let mut prev = project(*contour.last()?);
    let mut inside = false;
    let mut last = -1.0_f64;
    for &point in contour {
        let next = project(point);
        if prev.1 == 0.0 && next.1 == 0.0 {
            if prev.0.min(next.0) <= length_sq {
                let hit = prev.0.max(next.0);
                if hit >= length_sq {
                    return None;
                }
                last = last.max(hit);
            }
        } else if prev.1.min(next.1) <= 0.0 && prev.1.max(next.1) >= 0.0 {
            let hit = prev.0 + (next.0 - prev.0) * (prev.1 / (prev.1 - next.1));
            if hit > length_sq {
                inside ^= (prev.1 > 0.0) != (next.1 > 0.0);
            } else if hit < length_sq {
                last = last.max(hit);
            } else {
                return None;
            }
        }
        prev = next;
    }
    (!inside && last >= 0.0).then_some(last / length_sq)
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
