//! Nested diagram clusters: membership, endpoint ancestry and inherited direction.
//!
//! A diagram without a `box` inside another diagram is one member of its parent's ranking,
//! placed by its own transform. Boxed diagrams keep their explicit placement.

use super::{
    PrepareError, SurfaceGeometry, diagram,
    primitives::{layout_error, plate_bounds, text_origin},
    state::{LayoutState, Placed},
};
use crate::{
    ErrorCode, Handle, Op, WireId,
    display::Prim,
    geom::{Affine, Rect, Vec2},
    limits::MAX_OBJECT_DEPTH,
    mermaid::Extra,
    record::Direction,
    state::{object, work::Motion},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Space between a cluster's contents and the rectangle its parent ranks.
pub(super) const PAD: f32 = 16.0;

/// Breathing room inside a titled group's frame, half the inter-cluster padding.
const FRAME_PAD: f32 = PAD * 0.5;

fn get(state: &LayoutState, handle: Handle) -> Option<&Placed> {
    state
        .handles
        .get(&handle)
        .and_then(|id| state.objects.get(id))
}

/// Whether the parent diagram's ranking places this object.
pub(super) fn is_cluster(state: &LayoutState, object: &Placed) -> bool {
    let Op::Diagram(diagram) = &*object.source else {
        return false;
    };
    diagram.bounds.is_none()
        && match object.item.parent {
            Some(parent) => {
                get(state, parent).is_some_and(|p| matches!(&*p.source, Op::Diagram(_)))
            }
            None => diagram.title.is_some(),
        }
}

/// The nearest declared direction among diagram ancestors, else the surface default, and
/// whether a compiled flow runs it backwards.
pub(super) fn direction(
    state: &LayoutState,
    mut group: Option<Handle>,
    surface: SurfaceGeometry,
) -> (Direction, bool) {
    for _ in 0..=MAX_OBJECT_DEPTH {
        let Some(object) = group.and_then(|handle| get(state, handle)) else {
            break;
        };
        let Op::Diagram(diagram) = &*object.source else {
            break;
        };
        if let Some(dir) = diagram.dir {
            let reverse = matches!(
                state.extra(object.item.handle),
                Some(Extra::Group { reverse: true, .. })
            );
            return (dir, reverse);
        }
        group = object.item.parent;
    }
    let dir = match surface {
        SurfaceGeometry::Inline { .. } => Direction::Down,
        SurfaceGeometry::Overlay { .. } => Direction::Right,
    };
    (dir, false)
}

/// Number of ancestors, so deeper groups are placed before the groups that rank them.
pub(super) fn depth(state: &LayoutState, mut group: Option<Handle>) -> usize {
    let mut depth = 0;
    while depth <= MAX_OBJECT_DEPTH
        && let Some(handle) = group
    {
        group = get(state, handle).and_then(|object| object.item.parent);
        depth += 1;
    }
    depth
}

/// Each member holding `id` with the group it sits in, from `id` up to its root and bounded
/// by the depth limit; `parents` covers nodes not yet placed.
pub(super) fn ancestry(
    state: &LayoutState,
    parents: &BTreeMap<WireId, (Handle, Option<Handle>)>,
    id: &WireId,
) -> Vec<(Handle, Option<Handle>)> {
    let mut chain = Vec::new();
    let mut current = parents.get(id).copied().or_else(|| {
        state
            .objects
            .get(id)
            .map(|object| (object.item.handle, object.item.parent))
    });
    while chain.len() <= MAX_OBJECT_DEPTH
        && let Some((handle, parent)) = current
    {
        chain.push((handle, parent));
        current = parent
            .and_then(|parent| get(state, parent))
            .map(|object| (object.item.handle, object.item.parent));
    }
    chain
}

/// Whether `id` is strictly below `group` without crossing a non-cluster diagram.
pub(super) fn inside(state: &LayoutState, id: &WireId, group: Handle) -> bool {
    let mut current = state.objects.get(id);
    for _ in 0..=MAX_OBJECT_DEPTH {
        let Some(object) = current else {
            return false;
        };
        if matches!(&*object.source, Op::Diagram(_)) && !is_cluster(state, object) {
            return false;
        }
        if object.item.parent == Some(group) {
            return true;
        }
        current = object.item.parent.and_then(|parent| get(state, parent));
    }
    false
}

/// The slot a member occupies in its parent's space. A node detached by Stop keeps its
/// original local slot; its inherited transform isn't a placement in the new ranking.
pub(super) fn member_rect(object: &Placed) -> Rect {
    if let Op::Node(node) = &*object.source
        && node.parent.is_some() == object.item.parent.is_some()
        && object.item.transform != Affine::default()
    {
        return object.item.transform.bounds(object.item.bounds);
    }
    if !matches!(&*object.source, Op::Diagram(_)) {
        return object.item.bounds;
    }
    let contents = object.item.transform.bounds(object.item.bounds);
    Rect {
        origin: contents.origin - Vec2::new(PAD, PAD),
        size: contents.size + Vec2::new(2.0 * PAD, 2.0 * PAD),
    }
}

/// New things with no position of their own that move together.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Batch {
    /// One untitled diagram, chart or table.
    Alone(Handle),
    /// The step's ungrouped boxes and titled groups, which share one ranking.
    Loose,
    /// The boxes and groups a step adds directly to a diagram drawn earlier.
    Added(Handle),
}

/// A resting rectangle nothing should cover: a box, a titled frame, a table, a chart, or
/// hand-placed text, shape or path.
struct Area {
    rect: Rect,
    owner: Handle,
    root: Handle,
    /// The object whose transform places it, when the step may still move it.
    batch: Option<(Batch, Handle)>,
    /// How far this step's animations take it from its resting place, at most.
    reach: f32,
}

/// The step's explicit motion, by target and property.
pub(super) type StepMotions = BTreeMap<(WireId, &'static str), Motion>;

fn shifted(rect: Rect, by: Vec2) -> Rect {
    Rect {
        origin: rect.origin + by,
        ..rect
    }
}

fn areas(state: &LayoutState, motions: &StepMotions) -> Result<Vec<Area>, PrepareError> {
    let mut reaches = BTreeMap::new();
    for ((id, property), motion) in motions {
        if matches!(*property, "x" | "y" | "pos") {
            let far = motion.min.iter().chain(&motion.max);
            *reaches.entry(id).or_insert(0.0) += far.fold(0.0_f32, |far, at| far.max(at.abs()));
        }
    }
    let reach = |object: &Placed| {
        let id = &state.handles[&object.item.handle];
        reaches.get(id).copied().unwrap_or(0.0)
    };
    let fresh = |handle: Handle| handle.revision() > state.revision;
    let mut areas = Vec::new();
    for object in state.objects.values() {
        let covers = match &*object.source {
            Op::Node(_)
            | Op::Table(_)
            | Op::Chart(_)
            | Op::Text(_)
            | Op::Shape(_)
            | Op::Path(_) => true,
            Op::Row(_) | Op::Series(_) => object.item.parent.is_none(),
            _ => object.title.is_some(),
        };
        if !covers {
            continue;
        }
        let (mut root, mut member) = (object, object);
        let mut far = reach(object);
        for _ in 0..MAX_OBJECT_DEPTH {
            let Some(parent) = root.item.parent.and_then(|parent| get(state, parent)) else {
                break;
            };
            member = root;
            root = parent;
            far += reach(root);
        }
        let (top, member) = (root.item.handle, member.item.handle);
        let batch = match &*root.source {
            Op::Node(_) if fresh(top) => Some((Batch::Loose, top)),
            Op::Diagram(diagram) if diagram.bounds.is_none() => {
                if !fresh(top) {
                    let ranked = get(state, member).is_some_and(|member| member.rank.is_some());
                    (fresh(member) && ranked).then_some((Batch::Added(top), member))
                } else if is_cluster(state, root) {
                    Some((Batch::Loose, top))
                } else {
                    Some((Batch::Alone(top), top))
                }
            }
            Op::Chart(chart) if fresh(top) && chart.bounds.is_none() => {
                Some((Batch::Alone(top), top))
            }
            Op::Table(table) if fresh(top) && table.bounds.is_none() => {
                Some((Batch::Alone(top), top))
            }
            _ => None,
        };
        areas.push(Area {
            rect: state
                .resting_transform(object.item.handle)?
                .bounds(object.item.bounds),
            owner: object.item.handle,
            root: top,
            batch,
            reach: far,
        });
    }
    Ok(areas)
}

/// Whether a drawn diagram can glide `by` without covering something it doesn't cover now.
pub(super) fn can_glide(state: &LayoutState, root: Handle, by: Vec2) -> Result<bool, PrepareError> {
    let areas = areas(state, &StepMotions::new())?;
    let hits = |rect: Rect, by: Vec2| {
        areas
            .iter()
            .any(|area| area.root == root && shifted(area.rect, by).intersects(rect))
    };
    Ok(!areas
        .iter()
        .filter(|area| {
            area.root != root && !matches!(area.batch, Some((Batch::Alone(_) | Batch::Loose, _)))
        })
        .any(|area| hits(area.rect, by) && !hits(area.rect, Vec2::default())))
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
    Below,
}

/// The nearest move of `batch` toward `side` that leaves `gap` to every obstacle in its way.
fn slide(batch: Rect, obstacles: &[Rect], side: Side, gap: f32) -> Vec2 {
    let (from, to) = (batch.origin, batch.max());
    let span = |rect: Rect| {
        let (start, end) = (rect.origin, rect.max());
        match side {
            Side::Left => (-end.x, -start.x),
            Side::Right => (start.x, end.x),
            Side::Below => (start.y, end.y),
        }
    };
    let mut in_the_way: Vec<_> = obstacles
        .iter()
        .filter(|rect| match side {
            Side::Left | Side::Right => rect.origin.y < to.y && from.y < rect.max().y,
            Side::Below => rect.origin.x < to.x && from.x < rect.max().x,
        })
        .map(|rect| span(*rect))
        .collect();
    in_the_way.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (start, end) = span(batch);
    let mut at = start;
    for (near, far) in in_the_way {
        if near >= at + (end - start) + gap {
            break;
        }
        at = at.max(far + gap);
    }
    match side {
        Side::Left => Vec2::new(start - at, 0.0),
        Side::Right => Vec2::new(at - start, 0.0),
        Side::Below => Vec2::new(0.0, at - start),
    }
}

/// The move that takes a batch's `rects` off every obstacle: none when they cover nothing, or when
/// none of the `sides`, tried in order with their gaps, is free. `reach` is how far an animation
/// takes the batch. For boxes added to an earlier titled group, `frame` is the one it had and the
/// one a move gives it, and an obstacle is marked when it is one of its own boxes.
fn free_move(
    rects: &[Rect],
    whole: Rect,
    reach: f32,
    frame: Option<(Rect, &dyn Fn(Vec2) -> Rect)>,
    obstacles: &[(bool, Rect)],
    canvas: Rect,
    sides: &[(Side, f32)],
) -> Vec2 {
    let clear = |by: Vec2| {
        let grown = frame.map(|(_, after)| after(by));
        obstacles.iter().all(|&(own, rect)| {
            !rects.iter().any(|&area| shifted(area, by).intersects(rect))
                && (own
                    || !grown.is_some_and(|grown| grown.intersects(rect))
                    || frame.is_some_and(|(before, _)| before.intersects(rect)))
        })
    };
    if clear(Vec2::default()) {
        return Vec2::default();
    }
    let in_the_way: Vec<_> = obstacles.iter().map(|&(_, rect)| rect).collect();
    let fits = |side, by: Vec2| {
        let at = shifted(whole, by);
        // Half the coordinate limit leaves the step's arrows, marks and entrances the rest.
        let (from, to) = (at.origin, at.max());
        [from.x, from.y, to.x, to.y]
            .iter()
            .all(|at| at.abs() + reach <= crate::limits::MAX_COORD * 0.5)
            && match side {
                Side::Left => at.origin.x >= canvas.origin.x,
                Side::Right => at.max().x <= canvas.max().x,
                Side::Below => true,
            }
    };
    // New boxes past a corner of their group's frame would stretch it over a neighbor, so they can
    // also line up with the group's earlier boxes.
    let line_up = obstacles
        .iter()
        .filter(|&&(own, _)| own)
        .map(|&(_, rect)| rect)
        .reduce(Rect::union)
        .map(|earlier| earlier.origin - whole.origin);
    std::iter::once(None)
        .chain(line_up.map(Some))
        .flat_map(|line_up| sides.iter().map(move |&side| (side, line_up)))
        .map(|((side, gap), line_up)| {
            let start = match (side, line_up.unwrap_or_default()) {
                (Side::Below, line_up) => Vec2::new(line_up.x, 0.0),
                (_, line_up) => Vec2::new(0.0, line_up.y),
            };
            let by = start + slide(shifted(whole, start), &in_the_way, side, gap);
            (side, by)
        })
        .find(|&(side, by)| fits(side, by) && clear(by))
        .map_or_else(Vec2::default, |(_, by)| by)
}

/// Whether `object` is inside something that `moved`, or drawn from it.
pub(super) fn follows(state: &LayoutState, object: &Placed, moved: &BTreeSet<Handle>) -> bool {
    object::reference_ids(&object.source)
        .iter()
        .filter_map(|id| state.objects.get(id))
        .any(|target| moved.contains(&target.item.handle) || follows(state, target, moved))
}

/// The frame a titled `group` gets when its new boxes, now at `whole`, move by an offset.
fn growth(
    state: &LayoutState,
    group: Handle,
    whole: Rect,
    own: &[&Area],
) -> Result<Box<dyn Fn(Vec2) -> Rect>, PrepareError> {
    let transform = state.resting_transform(group)?;
    let inverse = transform
        .inverse()
        .ok_or_else(|| layout_error(ErrorCode::TransformOverflow))?;
    let title = get(state, group)
        .and_then(|group| group.title)
        .unwrap_or_default();
    let new: BTreeSet<_> = own
        .iter()
        .filter_map(|area| area.batch.map(|(_, member)| member))
        .collect();
    let earlier = contents(state.objects.values().filter(|object| {
        object.item.parent == Some(group)
            && !new.contains(&object.item.handle)
            && !follows(state, object, &new)
    }));
    Ok(Box::new(move |by| {
        let moved = inverse.bounds(shifted(whole, by));
        let all = earlier.map_or(moved, |earlier| earlier.union(moved));
        transform.bounds(banded(all, title).0)
    }))
}

/// Moves each batch of new things that has no position off everything else at rest, before
/// arrows and labels take their anchors, and returns what moved. Nothing drawn earlier, and
/// nothing the model placed, moves; a batch with no free place stays where it is.
pub(super) fn place_unplaced(
    state: &mut LayoutState,
    before: &LayoutState,
    surface: SurfaceGeometry,
    motions: &StepMotions,
) -> Result<BTreeSet<Handle>, PrepareError> {
    let mut moved = BTreeSet::new();
    let areas = areas(state, motions)?;
    let mut batches: Vec<_> = areas.iter().filter_map(|area| area.batch).collect();
    batches.sort_unstable_by_key(|&(batch, member)| (member, batch));
    let mut seen = BTreeSet::new();
    batches.retain(|&(batch, _)| seen.insert(batch));
    let mut settled: Vec<(Handle, Handle, Rect)> = areas
        .iter()
        .filter(|area| area.batch.is_none())
        .map(|area| (area.owner, area.root, area.rect))
        .collect();
    let overlay = matches!(surface, SurfaceGeometry::Overlay { .. });
    let across = if overlay {
        diagram::RANK_GAP
    } else {
        2.0 * PAD
    };
    let sides = [
        (Side::Left, across),
        (Side::Right, across),
        (Side::Below, diagram::RANK_GAP),
    ];
    for (batch, _) in batches {
        let own: Vec<_> = areas
            .iter()
            .filter(|area| area.batch.is_some_and(|(own, _)| own == batch))
            .collect();
        let rects: Vec<_> = own.iter().map(|area| area.rect).collect();
        let Some(whole) = rects.iter().copied().reduce(Rect::union) else {
            continue;
        };
        let group = match batch {
            Batch::Added(group) => Some(group),
            Batch::Alone(_) | Batch::Loose => None,
        };
        // A titled group's frame grows around its new boxes, so it must clear its neighbors too.
        let frame = group
            .filter(|&group| areas.iter().any(|area| area.owner == group))
            .and_then(|group| get(before, group))
            .map(|old| before.world_bounds(old))
            .transpose()?;
        let grown = group
            .filter(|_| frame.is_some())
            .map(|group| growth(state, group, whole, &own))
            .transpose()?;
        // The group's own frame is around its boxes, not in their way.
        let obstacles: Vec<_> = settled
            .iter()
            .filter(|&&(owner, ..)| Some(owner) != group)
            .map(|&(_, root, rect)| (Some(root) == group, rect))
            .collect();
        let sides = match (group, overlay) {
            (Some(_), _) => &sides[..],
            (None, true) => &sides[1..],
            (None, false) => &sides[2..],
        };
        let reach = own.iter().map(|area| area.reach).fold(0.0, f32::max);
        let frame = frame.zip(grown.as_deref());
        let by = free_move(&rects, whole, reach, frame, &obstacles, state.canvas, sides);
        settled.extend(
            own.iter()
                .map(|area| (area.owner, area.root, shifted(area.rect, by))),
        );
        if by == Vec2::default() {
            continue;
        }
        // Later batches must clear the frame this one leaves, not the one it was measured with.
        if let Some((_, grown)) = frame {
            for (owner, _, rect) in &mut settled {
                if Some(*owner) == group {
                    *rect = grown(by);
                }
            }
        }
        let offset = match group {
            Some(group) => match state.resting_transform(group)?.inverse() {
                Some(inverse) => inverse.point(by) - inverse.point(Vec2::default()),
                None => continue,
            },
            None => by,
        };
        for (_, member) in own.iter().filter_map(|area| area.batch) {
            if moved.insert(member) {
                let object = state
                    .objects
                    .get_mut(&state.handles[&member])
                    .expect("placed member");
                object.item.transform =
                    Affine::pose(1.0, 0.0, offset).compose(object.item.transform);
                if group.is_none() && matches!(&*object.source, Op::Diagram(_)) {
                    state.fits.entry(member).or_default().shift = offset;
                }
            }
        }
    }
    Ok(moved)
}

/// A titled cluster's rectangle around its children's `contents`, and its title's ink: a band
/// as tall as the title plus the padding sits above the contents, and the rectangle widens to fit
/// a wider title. It is computed from the contents alone, so recomputing never adds a second band.
pub(super) fn banded(contents: Rect, title: Vec2) -> (Rect, Rect) {
    let band = title.y + PAD;
    let width = contents.size.x.max(title.x);
    let bounds = Rect {
        origin: Vec2::new(
            contents.center().x - width * 0.5 - FRAME_PAD,
            contents.origin.y - band - FRAME_PAD,
        ),
        size: Vec2::new(
            width + 2.0 * FRAME_PAD,
            contents.size.y + band + 2.0 * FRAME_PAD,
        ),
    };
    (
        bounds,
        Rect {
            origin: Vec2::new(
                bounds.center().x - title.x * 0.5,
                bounds.origin.y + FRAME_PAD,
            ),
            size: title,
        },
    )
}

/// A group's frame and plated title moved to its final padded bounds and title origin.
pub(super) fn retitle(primitives: &[Prim], bounds: Rect, title: Rect) -> Arc<[Prim]> {
    primitives
        .iter()
        .map(|primitive| match primitive {
            Prim::Rect {
                radius,
                fill,
                border,
                ..
            } => Prim::Rect {
                rect: if border.is_some() {
                    bounds
                } else {
                    plate_bounds(title)
                },
                radius: *radius,
                fill: *fill,
                border: *border,
            },
            Prim::Text {
                text,
                style,
                color,
                max_width,
                align,
                ..
            } => Prim::Text {
                origin: text_origin(title, *max_width, *align),
                text: text.clone(),
                style: *style,
                color: *color,
                max_width: *max_width,
                align: *align,
            },
            other => other.clone(),
        })
        .collect()
}

/// Union of a diagram's children in its own space, as the final bounds pass computes it when
/// they come in id order.
pub(super) fn contents<'a>(children: impl IntoIterator<Item = &'a Placed>) -> Option<Rect> {
    children
        .into_iter()
        .map(|object| {
            object
                .item
                .transform
                .compose(object.rest.transform())
                .bounds(object.item.bounds)
        })
        .reduce(Rect::union)
}
