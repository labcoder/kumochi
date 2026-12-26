//! Edge outlines, sampled curves and the narrow visible-link bow pass.
use super::{
    PrepareError,
    primitives::{
        Build, arrow_head, label_plate, plate_bounds, point_bounds, reference, text_origin,
    },
    state::{LayoutState, Placed},
};
use crate::{
    Handle, Op, WireId,
    display::{Item, Prim, TextStyle},
    geom::{Affine, Rect, Vec2},
    mermaid::Extra,
    record::{Align, Direction, Head, NodeShape},
};
use std::{collections::BTreeMap, sync::Arc};

pub(super) mod clearance;

/// Where a ray from `rect`'s center toward `toward` leaves the outline of the node `id`: its
/// diamond or ellipse inscribed in `rect`, else `rect` itself.
fn port(state: &LayoutState, id: &crate::WireId, rect: Rect, toward: Vec2) -> Vec2 {
    let shape = state
        .objects
        .get(id)
        .and_then(|object| match &*object.source {
            Op::Node(node) => Some(node.shape),
            _ => None,
        });
    let center = rect.center();
    let delta = toward - center;
    let half = rect.size * 0.5;
    let reach = match shape {
        Some(NodeShape::Diamond) => (delta.x / half.x).abs() + (delta.y / half.y).abs(),
        Some(NodeShape::Circle) => (delta.x / half.x).hypot(delta.y / half.y),
        _ => return rect.edge_toward(toward),
    };
    if reach.is_normal() {
        center + delta * reach.recip()
    } else {
        rect.edge_toward(toward)
    }
}

pub(super) fn build<'a>(
    source: &Arc<Op>,
    handle: Handle,
    (parent, direction): (Option<Handle>, Direction),
    state: &LayoutState,
    build: &mut Build<'_>,
    cached: Option<&Placed>,
    siblings: impl IntoIterator<Item = &'a WireId>,
) -> Result<Placed, PrepareError> {
    let Op::Edge(edge) = &**source else {
        unreachable!("edge builder receives an edge");
    };
    let [a, b] = if let Some(old) = cached {
        // shortcut: a later step can grow a group's frame past an arrow that meets it; move the
        // arrow's end once a growing group no longer covers its neighbours.
        old.anchors
    } else {
        let from = super::primitives::reference(state, &edge.from, parent)?;
        let to = super::primitives::reference(state, &edge.to, parent)?;
        [
            port(state, &edge.from, from, to.center()),
            port(state, &edge.to, to, from.center()),
        ]
    };
    let points = if let Some(old) = cached {
        let Prim::Line { points, .. } = &old.item.primitives[0] else {
            unreachable!("edge starts with its curve");
        };
        Arc::clone(points)
    } else {
        let bow = if edge.label.is_none() {
            skipped_bow(state, edge, [a, b], parent, direction, siblings)?
        } else {
            0.0
        };
        curve([a, b], direction, bow)
    };
    let (head, thick) = match state.extra(handle) {
        Some(Extra::Link { head, thick }) => (*head, *thick),
        _ => (Head::End, false),
    };
    let heads = heads(&points, head);
    let label_middle = points[points.len() / 2];
    let mut bounds = point_bounds(&points)?;
    for head in &heads {
        bounds = bounds.union(point_bounds(head)?);
    }
    let color = build.color(edge.color.as_ref());
    let mut primitives = vec![Prim::Line {
        points,
        closed: false,
        color,
        width: if thick { 3.5 } else { 2.0 },
        dashed: edge.dash,
    }];
    primitives.extend(heads.into_iter().map(|head| Prim::Fill {
        points: head.into(),
        color,
    }));
    if let Some(label) = &edge.label {
        let style = TextStyle {
            size: build.theme.font_size - 1.0,
            bold: false,
        };
        let size = build.measure(label, style, Some(180.0))?;
        let ink = Rect::centered(label_middle, size);
        let chip = plate_bounds(ink);
        bounds = bounds.union(chip);
        primitives.push(label_plate(chip, build.theme.surface.into()));
        primitives.push(Prim::Text {
            origin: text_origin(ink, Some(180.0), Align::Center),
            text: label.clone(),
            style,
            color: build.theme.fg.into(),
            max_width: Some(180.0),
            align: Align::Center,
        });
    }
    let mut placed = Placed::new(
        Item {
            handle,
            parent,
            primitives: primitives.into(),
            bounds,
            transform: Affine::default(),
            opacity: edge.opacity.map_or(1.0, crate::Finite::get),
            halo: crate::state::object::Kind::Edge.haloed(),
            grounded: false,
        },
        Arc::clone(source),
        cached,
    );
    placed.anchors = [a, b];
    placed.edge_direction = cached.map_or(direction, |old| old.edge_direction);
    Ok(placed)
}

fn curve([a, b]: [Vec2; 2], direction: Direction, bow: f32) -> Arc<[Vec2]> {
    let middle = (a + b) * 0.5;
    let control = if direction == Direction::Right {
        Vec2::new(middle.x, a.y)
    } else {
        Vec2::new(a.x, middle.y)
    } + if direction == Direction::Right {
        Vec2::new(0.0, 2.0 * bow)
    } else {
        Vec2::new(2.0 * bow, 0.0)
    };
    quadratic([a, b], control)
}

fn curve_pieces() -> u16 {
    u16::try_from(crate::path::PROCEDURAL_CURVE_PIECES).expect("procedural curve count fits u16")
}

fn quadratic([a, b]: [Vec2; 2], control: Vec2) -> Arc<[Vec2]> {
    let mut points = Vec::new();
    let pieces = curve_pieces();
    for n in 0..=pieces {
        let t = f32::from(n) / f32::from(pieces);
        points.push(a * (1.0 - t).powi(2) + control * (2.0 * (1.0 - t) * t) + b * t.powi(2));
    }
    points.into()
}

fn heads(points: &[Vec2], head: Head) -> Vec<[Vec2; 3]> {
    let last = points.len() - 1;
    let mut heads = Vec::new();
    if matches!(head, Head::End | Head::Both) {
        heads.push(arrow_head(points[last - 1], points[last]));
    }
    if matches!(head, Head::Start | Head::Both) {
        heads.push(arrow_head(points[1], points[0]));
    }
    heads
}

fn lane_bow(from: Rect, to: Rect, direction: Direction) -> f32 {
    let extent = match direction {
        Direction::Right => from.size.y.max(to.size.y),
        Direction::Down => from.size.x.max(to.size.x),
    };
    extent * 0.5 + 12.0
}

fn chip_size(edge: &Placed) -> Option<Vec2> {
    edge.item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(rect.size),
            _ => None,
        })
}

fn reciprocal_shift(state: &LayoutState, first: &Placed, second: &Placed) -> Option<f32> {
    let (Op::Edge(out), Op::Edge(back)) = (&*first.source, &*second.source) else {
        unreachable!("edge pair")
    };
    let [a, b] = first.anchors;
    if out.from == out.to
        || out.from != back.to
        || out.to != back.from
        || first.edge_direction != second.edge_direction
        || second.anchors != [b, a]
    {
        return None;
    }
    let from = &state.objects[&out.from];
    let to = &state.objects[&out.to];
    if [first, second, from, to].iter().any(|object| {
        object.item.parent != first.item.parent
            || object.item.transform != Affine::default()
            || object.rest.transform() != Affine::default()
    }) {
        return None;
    }
    let along_across = |p: Vec2| match first.edge_direction {
        Direction::Right => p,
        Direction::Down => Vec2::new(p.y, p.x),
    };
    let [a, b] = [a, b].map(along_across);
    if a.y.to_bits() != b.y.to_bits() {
        return None;
    }
    let side = |node: &Placed, port: Vec2, other: Vec2| {
        let Prim::Rect {
            rect,
            radius,
            border: Some((_, width)),
            ..
        } = node.item.primitives.first()?
        else {
            return None;
        };
        let face = along_across(if port.x < other.x {
            rect.max()
        } else {
            rect.origin
        })
        .x;
        if !matches!(&*node.source, Op::Node(n) if n.shape == NodeShape::Box)
            || port.y.to_bits() != along_across(rect.center()).y.to_bits()
            || !(face.next_down()..=face.next_up()).contains(&port.x)
        {
            return None;
        }
        let span = along_across(rect.size).y - 2.0 * radius;
        Some((face, span, width * 0.5 + (face - port.x).abs()))
    };
    let (face_a, span_a, border_a) = side(from, a, b)?;
    let (face_b, span_b, border_b) = side(to, b, a)?;
    let shift = (span_a.min(span_b) * 0.25).min(18.0);
    if (face_b - face_a).abs() < super::diagram::RANK_GAP || shift < 8.0 {
        return None;
    }
    let gap = (b.x - a.x).abs();
    let rise = lane_bow(from.item.bounds, to.item.bounds, first.edge_direction) - shift;
    let tangent = Vec2::new(gap, 4.0 * (1.0 - 1.0 / f32::from(curve_pieces())) * rise);
    let [_, left, right] = arrow_head(tangent, Vec2::default());
    if left.x.min(right.x) <= border_a.max(border_b) {
        return None;
    }
    let reach = Vec2::new(left.x.max(right.x), left.y.abs().max(right.y.abs()));
    let clear = [first, second]
        .into_iter()
        .filter_map(chip_size)
        .all(|size| {
            let half = along_across(size) * 0.5;
            reach.x + half.x < gap * 0.5 || reach.y + half.y < rise
        });
    clear.then_some(shift)
}

fn split_curve(edge: &Placed, bow: f32, shift: f32) -> Arc<[Vec2]> {
    let signed = shift.copysign(bow);
    let offset = match edge.edge_direction {
        Direction::Right => Vec2::new(0.0, signed),
        Direction::Down => Vec2::new(signed, 0.0),
    };
    let mut points = curve(edge.anchors, edge.edge_direction, bow);
    let pieces = curve_pieces();
    for (point, n) in Arc::make_mut(&mut points).iter_mut().zip(0..=pieces) {
        let t = f32::from(n) / f32::from(pieces);
        *point = *point + offset * (1.0 - 2.0 * t).powi(2);
    }
    points
}

pub(super) struct Label {
    pub id: WireId,
    pub opposite: Option<Handle>,
}

pub(super) struct Routes {
    pub labels: Vec<Label>,
    pub skipped: Vec<Handle>,
    pub parallel: BTreeMap<[Handle; 2], Vec<Handle>>,
}

fn endpoint_key(mut ends: [Handle; 2]) -> [Handle; 2] {
    ends.sort_unstable();
    ends
}

#[expect(
    clippy::too_many_lines,
    reason = "the indexed edge pairs and labels are updated in one routing pass"
)]
pub(super) fn route(state: &mut LayoutState, build: &Build<'_>) -> Result<Routes, PrepareError> {
    let mut pairs = BTreeMap::<_, Vec<_>>::new();
    let mut incident = BTreeMap::new();
    let mut nodes = BTreeMap::<_, Vec<_>>::new();
    let mut labels = Vec::new();
    let mut skipped = Vec::new();
    let mut parallel_groups = BTreeMap::new();
    for (id, object) in &state.objects {
        let Op::Edge(edge) = &*object.source else {
            if matches!(&*object.source, Op::Node(_)) {
                nodes
                    .entry(object.item.parent)
                    .or_default()
                    .push(&state.handles[&object.item.handle]);
            }
            continue;
        };
        if edge.label.is_some() {
            labels.push(Label {
                id: id.clone(),
                opposite: None,
            });
        }
        let ends = [&edge.from, &edge.to].map(|id| {
            let node = state.objects.get(id)?;
            let id = &state.handles[&node.item.handle];
            *incident.entry(id).or_insert(0) += 1;
            Some(id)
        });
        if let [Some(a), Some(b)] = ends
            && object.item.transform == Affine::default()
        {
            let key = if a <= b { (a, b) } else { (b, a) };
            pairs
                .entry(key)
                .or_default()
                .push(&state.handles[&object.item.handle]);
        }
    }
    for ((from, to), ids) in pairs {
        let siblings = nodes.get(&state.objects[from].item.parent);
        let lane_height = ids
            .iter()
            .filter_map(|&id| chip_size(&state.objects[id]))
            .map(|size| size.y)
            .fold(0.0_f32, f32::max);
        if from != to && ids.len() > 1 {
            parallel_groups.insert(
                endpoint_key([from, to].map(|id| state.objects[id].item.handle)),
                ids.iter()
                    .map(|&id| state.objects[id].item.handle)
                    .collect(),
            );
        }
        let parallel = ids.len() > 1 && lane_height > 0.0;
        let shift = if parallel
            && let [a, b] = ids.as_slice()
            && incident[from] == 2
            && incident[to] == 2
        {
            reciprocal_shift(state, &state.objects[*a], &state.objects[*b])
        } else {
            None
        };
        for (index, &id) in ids.iter().enumerate() {
            build.check_cancel()?;
            let object = &state.objects[id];
            let Op::Edge(edge) = &*object.source else {
                unreachable!("edge pair")
            };
            let direction = object.edge_direction;
            let parent = object.item.parent;
            let is_loop = edge.from == edge.to;
            let bow = if is_loop {
                0.0
            } else if parallel {
                let from = reference(state, &edge.from, parent)?;
                let to = reference(state, &edge.to, parent)?;
                let lane = f32::from(u16::try_from(index / 2 + 1).expect("edge cap fits u16"));
                lane_bow(from, to, direction) * lane * if index % 2 == 0 { -1.0 } else { 1.0 }
            } else {
                let bow = skipped_bow(
                    state,
                    edge,
                    object.anchors,
                    parent,
                    direction,
                    siblings.into_iter().flatten().copied(),
                )?;
                if bow != 0.0 && edge.label.is_none() {
                    skipped.push(object.item.handle);
                }
                bow
            };
            let chip_size = chip_size(object);
            let points = if is_loop {
                // shortcut: the node-only fit can leave long loop labels past the host's right edge; include edge bounds or flip lanes when the native painter proves clipping.
                self_loop(
                    reference(state, &edge.from, parent)?,
                    chip_size,
                    lane_height,
                    index,
                )
            } else if let Some(shift) = shift {
                if let Ok(i) = labels.binary_search_by(|label| label.id.cmp(id)) {
                    labels[i].opposite = Some(state.objects[ids[1 - index]].item.handle);
                }
                split_curve(object, bow, shift)
            } else {
                curve(object.anchors, direction, bow)
            };
            let head = head_style(state, object.item.handle);
            let object = state.objects.get_mut(id).expect("edge exists");
            set_curve(&mut object.item, &points, head, chip_size)?;
            if is_loop {
                object.anchors = [points[0], points[points.len() - 1]];
            }
        }
    }
    skipped.sort_unstable();
    Ok(Routes {
        labels,
        skipped,
        parallel: parallel_groups,
    })
}

fn head_style(state: &LayoutState, handle: Handle) -> Head {
    match state.extra(handle) {
        Some(Extra::Link { head, .. }) => *head,
        _ => Head::End,
    }
}

fn set_curve(
    item: &mut Item,
    points: &Arc<[Vec2]>,
    head: Head,
    size: Option<Vec2>,
) -> Result<(), PrepareError> {
    let heads = heads(points, head);
    let mut bounds = point_bounds(points)?;
    for head in &heads {
        bounds = bounds.union(point_bounds(head)?);
    }
    if let Some(size) = size {
        bounds = bounds.union(Rect::centered(points[points.len() / 2], size));
    }
    if let Some(primitives) = repaint_curve(&item.primitives, points, heads) {
        item.primitives = primitives;
    }
    item.bounds = bounds;
    Ok(())
}

pub(super) fn original_arcs(
    state: &LayoutState,
    id: &WireId,
    other: &WireId,
) -> Result<Option<[Item; 2]>, PrepareError> {
    let first = &state.objects[id];
    let second = &state.objects[other];
    let Op::Edge(edge) = &*first.source else {
        unreachable!("edge pair")
    };
    let from = reference(state, &edge.from, first.item.parent)?;
    let to = reference(state, &edge.to, first.item.parent)?;
    let bow = lane_bow(from, to, first.edge_direction) * if id < other { -1.0 } else { 1.0 };
    let mut pair = [first.item.clone(), second.item.clone()];
    for ((object, lane), item) in [(first, bow), (second, -bow)].into_iter().zip(&mut pair) {
        let points = curve(object.anchors, object.edge_direction, lane);
        set_curve(
            item,
            &points,
            head_style(state, item.handle),
            chip_size(object),
        )?;
    }
    let envelope = |a: &Item, b: &Item| from.union(to).union(a.bounds).union(b.bounds);
    Ok((envelope(&first.item, &second.item) == envelope(&pair[0], &pair[1])).then_some(pair))
}

fn self_loop(from: Rect, chip_size: Option<Vec2>, lane_height: f32, index: usize) -> Arc<[Vec2]> {
    // shortcut: stacked loops near the canvas edge can still fail with OutOfRange under peak scale, rotation, translation or motion; use the validator's peak envelope if a real scene hits this.
    let lane = f32::from(u8::try_from(index.min(8)).expect("lane is capped at eight"));
    let offset = (2.0 * lane * (lane_height + 12.0))
        .min((crate::limits::MAX_COORD - lane_height - from.max().y - from.size.y - 24.0).max(0.0));
    let control = from.max()
        + Vec2::new(
            from.size
                .x
                .max(from.size.x * 0.25 + chip_size.map_or(0.0, |size| size.x) + 24.0),
            from.size.y + 24.0,
        );
    quadratic(
        [
            Vec2::new(from.max().x, from.center().y),
            Vec2::new(from.center().x, from.max().y),
        ],
        control + Vec2::new(0.0, offset),
    )
}

fn repaint_curve(
    primitives: &[Prim],
    points: &Arc<[Vec2]>,
    heads: Vec<[Vec2; 3]>,
) -> Option<Arc<[Prim]>> {
    let Prim::Line {
        points: old,
        closed,
        color,
        width,
        dashed,
    } = &primitives[0]
    else {
        unreachable!("edge starts with its curve");
    };
    let changed = **old != **points
        || !primitives
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Fill { points, .. } => Some(&**points),
                _ => None,
            })
            .eq(heads.iter().map(<[Vec2; 3]>::as_slice));
    changed.then(|| {
        std::iter::once(Prim::Line {
            points: if **old == **points {
                Arc::clone(old)
            } else {
                Arc::clone(points)
            },
            closed: *closed,
            color: *color,
            width: *width,
            dashed: *dashed,
        })
        .chain(heads.into_iter().map(|head| Prim::Fill {
            points: head.into(),
            color: *color,
        }))
        .chain(
            primitives
                .iter()
                .skip(1)
                .filter(|primitive| !matches!(primitive, Prim::Fill { .. }))
                .cloned(),
        )
        .collect()
    })
}

fn skipped_bow<'a>(
    state: &LayoutState,
    edge: &crate::record::Edge,
    [a, b]: [Vec2; 2],
    parent: Option<Handle>,
    direction: Direction,
    siblings: impl IntoIterator<Item = &'a WireId>,
) -> Result<f32, PrepareError> {
    let from = &state.objects[&edge.from];
    let to = &state.objects[&edge.to];
    if !aligned([a, b], direction)
        || from.item.parent != to.item.parent
        || from
            .rank
            .zip(to.rank)
            .is_none_or(|(a, b)| a.abs_diff(b) <= 1)
    {
        return Ok(0.0);
    }
    let axes = |p: Vec2| match direction {
        Direction::Right => p,
        Direction::Down => Vec2::new(p.y, p.x),
    };
    let siblings = siblings.into_iter().filter(|&id| {
        id != &edge.from
            && id != &edge.to
            && state.objects.get(id).is_some_and(|node| {
                node.item.parent == from.item.parent
                    && matches!(&*node.source, Op::Node(_))
                    && (edge.label.is_some() || node.item.opacity > 0.0)
            })
    });
    let obstacles = siblings.map(|id| reference(state, id, parent));
    if edge.label.is_none() {
        return clearance::aligned(
            [a, b].map(axes),
            obstacles.map(|bounds| {
                bounds.map(|rect| Rect {
                    origin: axes(rect.origin),
                    size: axes(rect.size),
                })
            }),
        );
    }
    let span = Rect::centered(
        (a + b) * 0.5,
        Vec2::new((b.x - a.x).abs(), (b.y - a.y).abs()),
    );
    let mut bow = 0.0_f32;
    for bounds in obstacles {
        let bounds = bounds?;
        if span.intersects(bounds) {
            bow = bow.max(axes(bounds.size).y * 0.5 + 12.0);
        }
    }
    Ok(-bow)
}

fn aligned([a, b]: [Vec2; 2], direction: Direction) -> bool {
    match direction {
        Direction::Right => (a.y - b.y).abs() <= f32::EPSILON,
        Direction::Down => (a.x - b.x).abs() <= f32::EPSILON,
    }
}

#[cfg(test)]
mod tests {
    use super::{curve, heads, repaint_curve};
    use crate::{
        display::Prim,
        geom::{Rect, Vec2},
        record::{Direction, Head},
        theme::Theme,
    };
    use std::sync::Arc;

    #[test]
    fn repaint_replaces_any_old_head_count_and_preserves_other_geometry() {
        let start = Vec2::new(0.0, 0.0);
        let end = Vec2::new(16.0, 0.0);
        let points = curve([start, end], Direction::Right, 0.0);
        let color = Theme::default().line.into();
        let line = Prim::Line {
            points: Arc::clone(&points),
            closed: false,
            color,
            width: 2.0,
            dashed: true,
        };
        let chip = Prim::Rect {
            rect: Rect::centered(Vec2::new(8.0, 0.0), Vec2::new(2.0, 2.0)),
            radius: 1.0,
            fill: Some(color),
            border: None,
        };
        for count in [0, 1, 2, 3] {
            let mut old = vec![line.clone()];
            old.extend((0..count).map(|_| Prim::Fill {
                points: Arc::from([Vec2::new(-100.0, -100.0); 3]),
                color,
            }));
            old.push(chip.clone());
            let new = repaint_curve(&old, &points, heads(&points, Head::Both))
                .expect("repaint wrong heads");
            assert_eq!(new.len(), 4);
            assert!(new.contains(&line), "the stroke is unchanged");
            assert!(new.contains(&chip), "the chip is unchanged");
            for (anchor, direction) in [(start, 1.0), (end, -1.0)] {
                let wings: Vec<_> = new
                    .iter()
                    .filter_map(|primitive| match primitive {
                        Prim::Fill {
                            points,
                            color: actual,
                        } if *actual == color && points.len() == 3 && points.contains(&anchor) => {
                            Some(points.iter().copied().filter(|point| *point != anchor))
                        }
                        _ => None,
                    })
                    .flatten()
                    .collect();
                assert_eq!(wings.len(), 2, "one filled head at {anchor:?}");
                assert!(wings.iter().all(|p| direction * (p.x - anchor.x) > 0.0));
                assert!(wings.iter().any(|p| p.y > anchor.y));
                assert!(wings.iter().any(|p| p.y < anchor.y));
            }
            assert_eq!(
                repaint_curve(&new, &points, heads(&points, Head::Both)),
                None
            );
        }
    }
}
