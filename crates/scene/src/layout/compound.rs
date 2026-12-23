//! Nested diagram clusters: membership, endpoint ancestry and inherited direction.
//!
//! A diagram without a `box` inside another diagram is one member of its parent's ranking,
//! placed by its own transform. Boxed diagrams keep their explicit placement.

use super::{
    PrepareError, SurfaceGeometry, diagram,
    primitives::{plate_bounds, text_origin},
    state::{LayoutState, Placed},
};
use crate::{
    Handle, Op, WireId,
    display::Prim,
    geom::{Affine, Rect, Vec2},
    limits::MAX_OBJECT_DEPTH,
    mermaid::Extra,
    record::Direction,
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

fn plain_root(state: &LayoutState, mut parent: Handle) -> Option<Handle> {
    for _ in 0..MAX_OBJECT_DEPTH {
        let group = get(state, parent)?;
        let Op::Diagram(diagram) = &*group.source else {
            return None;
        };
        if diagram.bounds.is_some() {
            return None;
        }
        let Some(next) = group.item.parent else {
            return (diagram.title.is_none() && diagram.parent.is_none()).then_some(parent);
        };
        parent = next;
    }
    None
}

fn clear_offset(
    batch: Rect,
    fixed: Rect,
    parent: Option<Handle>,
    surface: SurfaceGeometry,
    canvas: Rect,
) -> Vec2 {
    let overlay = matches!(surface, SurfaceGeometry::Overlay { .. });
    let gap = if overlay {
        diagram::RANK_GAP
    } else {
        2.0 * PAD
    };
    let left = fixed.origin.x - gap - batch.size.x;
    let right = fixed.max().x + gap;
    if parent.is_some() && left >= canvas.origin.x {
        Vec2::new(left - batch.origin.x, 0.0)
    } else if overlay && right + batch.size.x <= canvas.max().x {
        Vec2::new(right - batch.origin.x, 0.0)
    } else {
        Vec2::new(0.0, fixed.max().y + diagram::RANK_GAP - batch.origin.y)
    }
}

/// Independent root layouts can share empty space, but not a node or a titled frame.
/// Keep a new batch together and clear of the earlier picture before edges take their anchors.
pub(super) fn separate_roots(
    state: &mut LayoutState,
    surface: SurfaceGeometry,
) -> Result<bool, PrepareError> {
    if !state
        .objects
        .values()
        .any(|object| object.item.parent.is_none() && matches!(&*object.source, Op::Node(_)))
    {
        return Ok(false);
    }
    let mut loose = Vec::new();
    let mut grouped = Vec::new();
    let mut occupied = Vec::new();
    for object in state.objects.values() {
        let item = &object.item;
        let node = matches!(&*object.source, Op::Node(_));
        if !node && object.title.is_none() {
            continue;
        }
        let rect = state.resting_transform(item.handle)?.bounds(item.bounds);
        let mut member = item.handle;
        let root = item.parent.and_then(|parent| plain_root(state, parent));
        let fresh = if let Some(root) = root {
            let mut owner = item.parent;
            while let Some(parent) = owner.filter(|&parent| parent != root) {
                member = parent;
                owner = get(state, parent).and_then(|group| group.item.parent);
            }
            let fresh = member.revision() > state.revision;
            grouped.push((root, fresh, rect));
            fresh
        } else if node && item.parent.is_none() {
            let fresh = item.handle.revision() > state.revision;
            loose.push((fresh, rect));
            fresh
        } else {
            false
        };
        occupied.push((member, root, fresh, rect));
    }
    let mut batches = BTreeSet::new();
    for (root, new_member, rect) in grouped {
        for &(fresh, bounds) in &loose {
            if !rect.intersects(bounds) {
                continue;
            }
            if fresh {
                batches.insert(None);
            } else if new_member {
                batches.insert(Some(root));
            }
        }
    }
    let mut moved = BTreeSet::new();
    for parent in batches {
        let bounds = |moving| {
            occupied
                .iter()
                .filter(|&&(_, owner, fresh, _)| (fresh && owner == parent) == moving)
                .map(|&(_, _, _, rect)| rect)
                .reduce(Rect::union)
        };
        let (Some(batch), Some(fixed)) = (bounds(true), bounds(false)) else {
            continue;
        };
        let delta = clear_offset(batch, fixed, parent, surface, state.canvas);
        if !(batch.origin + delta).within_canvas() || !(batch.max() + delta).within_canvas() {
            continue;
        }
        let offset = if let Some(root) = parent {
            let Some(inverse) = state.resting_transform(root)?.inverse() else {
                continue;
            };
            inverse.point(delta) - inverse.point(Vec2::default())
        } else {
            delta
        };
        for (handle, owner, fresh, rect) in &mut occupied {
            if *fresh && *owner == parent {
                rect.origin = rect.origin + delta;
                if !moved.insert(*handle) {
                    continue;
                }
                let object = state
                    .objects
                    .get_mut(&state.handles[handle])
                    .expect("placed member");
                object.item.transform =
                    Affine::pose(1.0, 0.0, offset).compose(object.item.transform);
            }
        }
    }
    Ok(!moved.is_empty())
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
