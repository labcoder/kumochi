use super::{
    PrepareError, Unplaced, compound, edge_labels,
    edges::clearance::resting_world,
    primitives::{Build, anchor, layout_error, target},
    screen::{Leader, first_clear, grow, meets, surrounds},
    state::{LayoutState, Placed},
};
use crate::{
    ErrorCode, Handle, Op,
    display::{Item, Paint, Prim, TextStyle},
    geom::{Affine, Rect, Vec2},
    record::{Align, Callout, Side},
};
use std::{collections::BTreeMap, sync::Arc};

#[expect(
    clippy::too_many_lines,
    reason = "keep callout fitting and its leader geometry in the same placement operation"
)]
pub(super) fn build(
    build: &mut Build<'_>,
    op: &Arc<Op>,
    callout: &Callout,
    handle: Handle,
    parent: Option<Handle>,
    state: &LayoutState,
    cached: Option<&Placed>,
) -> Result<Placed, PrepareError> {
    let style = TextStyle {
        size: build.theme.font_size,
        bold: false,
    };
    let width = callout.max_width.map_or(220.0, crate::Finite::get);
    let text_size = build.measure(&callout.text, style, Some(width))?;
    let pad = Vec2::new(12.0, 9.0);
    let size = text_size + pad * 2.0;
    if size.x > build.viewport.size.x || size.y > build.viewport.size.y {
        return Err(layout_error(ErrorCode::OutOfRange));
    }
    let (target, target_rect) = if let Some(previous) = cached {
        (
            previous.anchors[0],
            Rect {
                origin: previous.anchors[0],
                size: Vec2::default(),
            },
        )
    } else {
        target(state, &callout.target, parent)?
    };
    let mut center = if let Some(previous) = cached {
        previous.anchors[1]
    } else if let Some(at) = &callout.at {
        anchor(state, at, parent)?.0
    } else {
        let at_side = |side| side_center(target_rect, size, side);
        let named = callout.side.filter(|side| *side != Side::Center);
        let usual = named.unwrap_or(Side::Right);
        // Left in place, a callout keeps its named side, or takes the first of four on the canvas.
        let (tries, (taken, strokes)) = match (state.unplaced, named) {
            (Unplaced::Move, _) => (SIDES.len(), occupied(state, parent, target_rect)?),
            (Unplaced::Leave, None) => (4, Default::default()),
            (Unplaced::Leave, Some(_)) => (1, Default::default()),
        };
        let sides = std::iter::once(usual)
            .chain(SIDES.into_iter().filter(|side| *side != usual))
            .take(tries);
        let fits = |rect: &Rect| {
            surrounds(build.viewport, *rect) && !taken.iter().any(|other| rect.intersects(*other))
        };
        let route = |rect: Rect, center| {
            let tip = target_rect.edge_toward(rect.center());
            let from = rect.edge_toward(tip);
            let clear = !taken.iter().any(|other| meets(from, tip, *other))
                && !strokes.iter().any(|&(a, b)| meets(a, b, rect));
            (center, clear)
        };
        let places = sides.map(at_side).map(|at| (Rect::centered(at, size), at));
        first_clear(places, &fits, &route).map_or_else(|| at_side(usual), |(_, center)| center)
    };
    let half = size * 0.5;
    center.x = center
        .x
        .min(build.viewport.max().x - half.x)
        .max(build.viewport.origin.x + half.x);
    center.y = center
        .y
        .min(build.viewport.max().y - half.y)
        .max(build.viewport.origin.y + half.y);
    let rect = Rect::centered(center, size);
    let tip = if target_rect.size.x > 1.0 && target_rect.size.y > 1.0 {
        target_rect.edge_toward(center)
    } else {
        target
    };
    let from = rect.edge_toward(tip);
    let color = build.color(callout.color.as_ref());
    let mut primitives = vec![
        Prim::Line {
            points: Arc::from([from, tip]),
            closed: false,
            color,
            width: 2.0,
            dashed: false,
        },
        Prim::Rect {
            rect: Rect::centered(tip, Vec2::new(8.0, 8.0)),
            radius: 4.0,
            fill: Some(color),
            border: None,
        },
        Prim::Rect {
            rect,
            radius: 8.0,
            fill: Some(Paint::from(build.theme.surface_raised).faded(0.96)),
            border: Some((color, 1.5)),
        },
    ];
    primitives.push(Prim::Text {
        origin: rect.origin + pad,
        text: callout.text.clone(),
        style,
        color: build.theme.fg.into(),
        max_width: Some(width),
        align: Align::Left,
    });
    let bounds = rect.union(Rect::centered(tip, Vec2::new(8.0, 8.0)));
    if !bounds.within_canvas() {
        return Err(layout_error(ErrorCode::OutOfRange));
    }
    let mut placed = Placed::new(
        Item {
            handle,
            parent,
            primitives: primitives.into(),
            bounds,
            transform: Affine::default(),
            opacity: callout.opacity.map_or(1.0, crate::Finite::get),
            halo: crate::state::object::Kind::Callout.haloed(),
            grounded: true,
        },
        Arc::clone(op),
        cached,
    );
    placed.anchors = [tip, center];
    Ok(placed)
}

const SIDES: [Side; 8] = [
    Side::Right,
    Side::Top,
    Side::Left,
    Side::Bottom,
    Side::TopRight,
    Side::BottomRight,
    Side::TopLeft,
    Side::BottomLeft,
];

/// What is drawn around `target`, in `parent`'s space: the rectangles a callout keeps off, and the
/// strokes it would rather not hide. A thing `target` lies in, such as a backdrop, is neither.
fn occupied(
    state: &LayoutState,
    parent: Option<Handle>,
    target: Rect,
) -> Result<(Vec<Rect>, Vec<Leader>), PrepareError> {
    let (mut taken, mut strokes) = (Vec::new(), Vec::new());
    let space = parent.map_or(Ok(Affine::default()), |parent| {
        state.resting_transform(parent)
    })?;
    let Some(inverse) = space.inverse() else {
        return Ok((taken, strokes));
    };
    let inner = grow(target, -0.5);
    let mut bases = BTreeMap::new();
    for object in state.objects.values() {
        let linked = matches!(&*object.source, Op::Callout(_) | Op::Edge(_));
        if !linked && !compound::solid(object) {
            continue;
        }
        let local = inverse.compose(resting_world(state, object, &mut bases)?);
        let body = if linked {
            edge_labels::label_rect(&object.item)
        } else {
            Some(object.item.bounds)
        };
        taken.extend(
            body.map(|body| local.bounds(body))
                .filter(|body| !surrounds(*body, inner))
                .map(|body| grow(body, edge_labels::CLEARANCE)),
        );
        if linked && let Some(Prim::Line { points, .. }) = object.item.primitives.first() {
            strokes.extend(
                points
                    .windows(2)
                    .map(|pair| (local.point(pair[0]), local.point(pair[1]))),
            );
        }
    }
    Ok((taken, strokes))
}

fn side_center(target: Rect, size: Vec2, placement: Side) -> Vec2 {
    let center = target.center();
    let half = (target.size + size) * 0.5 + Vec2::new(40.0, 40.0);
    match placement {
        Side::Right | Side::Center => center + Vec2::new(half.x, -20.0),
        Side::Left => center + Vec2::new(-half.x, -20.0),
        Side::Top => center + Vec2::new(20.0, -half.y),
        Side::Bottom => center + Vec2::new(20.0, half.y),
        Side::TopLeft => center + Vec2::new(-half.x, -half.y),
        Side::TopRight => center + Vec2::new(half.x, -half.y),
        Side::BottomLeft => center + Vec2::new(-half.x, half.y),
        Side::BottomRight => center + Vec2::new(half.x, half.y),
    }
}
