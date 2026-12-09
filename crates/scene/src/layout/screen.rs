//! Dressing on the screen surface: marks drawn around a thing's box, never over it, and labels
//! beside them, with every chrome size in logical pixels.
use super::{
    PrepareError,
    primitives::{Build, Geometry, aim, arrow_head_sized, point_bounds, rect, target},
    state::{LayoutState, Placed},
};
use crate::{
    ErrorCode, FieldPath, Handle, Op, StepError, WireId,
    display::{Item, Paint, Prim, TextStyle},
    geom::{Affine, Rect, Vec2},
    limits::{MAX_MARKER_OPACITY, MAX_SPOTLIGHT_DIM},
    record::{Align, Callout, Highlight, HighlightStyle, Rgb, Side, Target},
    screen::{
        ARROW_HEAD, ARROW_LENGTH, LABEL_GAP, LABEL_PAD, MARK_EDGE, MARK_EDGE_RGB, MARK_PAD,
        MARK_RADIUS, MARK_RGB, MARK_STROKE, MARKER_PAD, MARKER_RADIUS, RING_LOOP_MAX, RING_RADIUS,
        SPOTLIGHT_PAD, SPOTLIGHT_RADIUS, SPOTLIGHT_RGB, UNDERLINE_GAP,
    },
};
use std::{f32::consts::FRAC_1_SQRT_2, sync::Arc};

fn paint(rgb: u32) -> Paint {
    Paint::from(Rgb::try_from(rgb).expect("screen mark colours are RGB"))
}

/// The screen surface's part of a step's build.
pub(super) struct Screen {
    /// The step being laid out, which a label's refusal names.
    pub step: WireId,
    /// Canvas units per logical pixel, which sizes the chrome.
    pub unit: f32,
    /// The boxes the step's marks point at, so a label laid out before a later mark of the same
    /// step still keeps off its target.
    pub marked: Vec<Rect>,
}

/// The box a screen mark points at, when it names one rather than a mark.
pub(super) fn marked(op: &Op) -> Option<Rect> {
    match op {
        Op::Highlight(Highlight {
            target: Target::Box(bounds),
            ..
        })
        | Op::Callout(Callout {
            target: Target::Box(bounds),
            ..
        }) => Some(rect(*bounds)),
        _ => None,
    }
}

fn grow(rect: Rect, by: f32) -> Rect {
    Rect {
        origin: rect.origin - Vec2::new(by, by),
        size: rect.size + Vec2::new(by * 2.0, by * 2.0),
    }
}

/// Lays out a highlight on the screen surface, where `unit` is canvas units per logical pixel.
/// Its box, ring, spotlight, underline and arrow lie wholly outside the target's padded box: a
/// rounded outline's inner edge is grown by `r(1 - 1/√2)` so its corner arc of radius `r` clears
/// the padded corner. A marker's wash is the one mark over its thing.
pub(super) fn highlight(
    build: &Build<'_>,
    highlight: &Highlight,
    handle: Handle,
    state: &LayoutState,
    parent: Option<Handle>,
    cached: Option<&Placed>,
    unit: f32,
) -> Result<Geometry, PrepareError> {
    let target = match cached {
        Some(old) => Rect {
            origin: old.anchors[0],
            size: old.anchors[1],
        },
        None => target(state, &highlight.target, parent)?.1,
    };
    if cached.is_none() {
        off_arrows(
            build,
            state,
            handle,
            matches!(highlight.target, Target::Box(_)).then_some(target),
            "highlight",
        )?;
    }
    let pad = match highlight.style {
        HighlightStyle::Underline => UNDERLINE_GAP,
        HighlightStyle::Marker => MARKER_PAD,
        HighlightStyle::Spotlight => SPOTLIGHT_PAD,
        _ => MARK_PAD,
    };
    let pad = highlight.pad.map_or(pad * unit, crate::Finite::get);
    let (stroke, edge) = (MARK_STROKE * unit, MARK_EDGE * unit);
    let outline = stroke + edge * 2.0;
    let color = paint(MARK_RGB);
    let padded = grow(target, pad);
    let (long, short) = (
        padded.size.x.max(padded.size.y),
        padded.size.x.min(padded.size.y),
    );
    let looped = short * 0.5 / FRAC_1_SQRT_2;
    let radius = match highlight.style {
        HighlightStyle::Ring if long <= RING_LOOP_MAX * unit => looped,
        HighlightStyle::Ring => RING_RADIUS * unit,
        HighlightStyle::Spotlight => SPOTLIGHT_RADIUS * unit,
        _ if long >= short * 3.0 => looped,
        _ => MARK_RADIUS * unit,
    };
    let outer = grow(grow(padded, radius * (1.0 - FRAC_1_SQRT_2)), outline);
    let mut primitives = Vec::with_capacity(6);
    let bounds = match highlight.style {
        HighlightStyle::Underline => {
            let bar = Rect {
                origin: Vec2::new(target.origin.x, target.max().y + pad),
                size: Vec2::new(target.size.x, outline),
            };
            primitives.push(Prim::Rect {
                rect: bar,
                radius: outline * 0.5,
                fill: Some(paint(MARK_EDGE_RGB)),
                border: None,
            });
            primitives.push(Prim::Rect {
                rect: Rect {
                    origin: bar.origin + Vec2::new(edge, edge),
                    size: Vec2::new((bar.size.x - edge * 2.0).max(0.0), stroke),
                },
                radius: stroke * 0.5,
                fill: Some(color),
                border: None,
            });
            bar
        }
        HighlightStyle::Marker => {
            primitives.push(Prim::Rect {
                rect: padded,
                radius: MARKER_RADIUS * unit,
                fill: Some(color.faded(MAX_MARKER_OPACITY)),
                border: None,
            });
            padded
        }
        HighlightStyle::Arrow => {
            let bounds;
            (bounds, primitives) = arrow(build, handle, state, padded, unit)?;
            bounds
        }
        HighlightStyle::Spotlight | HighlightStyle::Box | HighlightStyle::Ring => {
            if highlight.style == HighlightStyle::Spotlight {
                primitives = build.spotlight(outer, paint(SPOTLIGHT_RGB).faded(MAX_SPOTLIGHT_DIM));
            }
            primitives.push(Prim::Rect {
                rect: outer,
                radius: radius + outline,
                fill: None,
                border: Some((paint(MARK_EDGE_RGB), outline)),
            });
            primitives.push(Prim::Rect {
                rect: grow(outer, -edge),
                radius: radius + stroke + edge,
                fill: None,
                border: Some((color, stroke)),
            });
            outer
        }
    };
    Ok(Geometry {
        bounds,
        anchors: [target.origin, target.size],
        primitives,
    })
}

/// A screen arrow aimed at `padded` from outside it, its tip a pad short, keeping off every
/// other box the scene's marks point at: the core's tail and head over the edge's, which is the
/// core grown by the edge on every side. One laid out before keeps its place when no side is left.
/// # Errors
/// `NoRoom` at the highlight's path when no side fits for an arrow of this step.
fn arrow(
    build: &Build<'_>,
    handle: Handle,
    state: &LayoutState,
    padded: Rect,
    unit: f32,
) -> Result<(Rect, Vec<Prim>), PrepareError> {
    let (stroke, edge, length) = (MARK_STROKE * unit, MARK_EDGE * unit, ARROW_LENGTH * unit);
    let [head, side] = ARROW_HEAD.map(|number| number * unit);
    // The edge's head leads the core's by `lead`, so each of its sides lies `edge` outside.
    let lead = edge * head.hypot(side) / side;
    let (edge_head, edge_side) = (lead + head + edge, (lead + head + edge) * side / head);
    let mut taken = build
        .screen
        .as_ref()
        .map_or_else(Vec::new, |screen| screen.marked.clone());
    taken.extend(
        state
            .objects
            .values()
            .filter(|object| object.item.handle != handle)
            .filter_map(|object| marked(&object.source)),
    );
    let aimed = aim(
        padded,
        MARK_PAD * unit,
        length,
        edge_side * 2.0,
        build.viewport,
        &taken,
    );
    let Some([tail, tip]) = aimed else {
        return Err(no_room(build, handle, "highlight"));
    };
    let toward = (tip - tail) * (1.0 / length);
    let base = tip - toward * (lead + head);
    // `aim` points along an axis, so the tail is a round-ended bar like the underline's.
    let shaft = |width: f32| {
        let across = Vec2::new(toward.y.abs(), toward.x.abs()) * (width * 0.5);
        let low = Vec2::new(tail.x.min(base.x), tail.y.min(base.y));
        let high = Vec2::new(tail.x.max(base.x), tail.y.max(base.y));
        Rect {
            origin: low - across,
            size: high - low + across * 2.0,
        }
    };
    let bar = |width: f32, rgb| Prim::Rect {
        rect: shaft(width),
        radius: width * 0.5,
        fill: Some(paint(rgb)),
        border: None,
    };
    let outer = arrow_head_sized(tail, tip, edge_head, edge_side);
    let bounds = point_bounds(&outer)?.union(shaft(stroke + edge * 2.0));
    Ok((
        bounds,
        vec![
            bar(stroke + edge * 2.0, MARK_EDGE_RGB),
            Prim::Fill {
                points: outer.into(),
                color: paint(MARK_EDGE_RGB),
            },
            bar(stroke, MARK_RGB),
            Prim::Fill {
                points: arrow_head_sized(tail, tip - toward * lead, head, side).into(),
                color: paint(MARK_RGB),
            },
        ],
    ))
}

/// A new mark whose box meets an arrow of an earlier step, which keeps its place, has no room.
/// # Errors
/// `NoRoom` at the mark's path when `thing` meets such an arrow.
fn off_arrows(
    build: &Build<'_>,
    state: &LayoutState,
    handle: Handle,
    thing: Option<Rect>,
    name: &'static str,
) -> Result<(), PrepareError> {
    let under = thing.is_some_and(|thing| {
        state.objects.values().any(|object| {
            object.item.handle != handle
                && matches!(&*object.source, Op::Highlight(mark) if mark.style == HighlightStyle::Arrow)
                && object.item.bounds.intersects(thing)
        })
    });
    if under {
        return Err(no_room(build, handle, name));
    }
    Ok(())
}

/// A mark with no side left: `NoRoom` at its path, in the step the build lays out on the screen.
pub(super) fn no_room(build: &Build<'_>, handle: Handle, name: &'static str) -> PrepareError {
    let path = FieldPath::default()
        .field("put")
        .index(handle.slot())
        .field(name);
    PrepareError::Layout(match build.screen.as_ref() {
        Some(screen) => StepError::in_step(&screen.step, path, ErrorCode::NoRoom),
        None => StepError::at(path, ErrorCode::NoRoom),
    })
}

/// Lays out a label on the screen surface: one line, off every other object and every box a mark
/// points at, on the side named first and then the others. It keeps clear of its target's marked
/// box and of any object around that target. A laid-out label stays where it is until something
/// new lands on it, and then moves; with no side left, it sits out until one frees.
/// # Errors
/// `NoRoom` at the label's path in its step when no side fits on the canvas for a label of this
/// step.
pub(super) fn callout(
    build: &mut Build<'_>,
    op: &Arc<Op>,
    callout: &Callout,
    handle: Handle,
    state: &LayoutState,
    cached: Option<&Placed>,
    unit: f32,
) -> Result<Placed, PrepareError> {
    let style = TextStyle {
        size: build.theme.font_size * unit,
        bold: false,
    };
    let pad = Vec2::new(LABEL_PAD[0] * unit, LABEL_PAD[1] * unit);
    let size = build.measure(&callout.text, style, None)? + pad * 2.0;
    let own = target(state, &callout.target, None)?.1;
    if cached.is_none() {
        off_arrows(build, state, handle, marked(op), "callout")?;
    }
    let reach = MARK_PAD + MARK_STROKE + MARK_EDGE * 2.0 + LABEL_GAP;
    let mut keep_out = grow(own, reach * unit);
    let mut taken = build
        .screen
        .as_ref()
        .map_or_else(Vec::new, |screen| screen.marked.clone());
    for object in state
        .objects
        .values()
        .filter(|object| object.item.handle != handle)
    {
        taken.extend(marked(&object.source));
        if object.item.primitives.is_empty() {
            continue;
        }
        let bounds = state.world_bounds(object)?;
        if bounds.origin.x <= own.origin.x
            && bounds.origin.y <= own.origin.y
            && bounds.max().x >= own.max().x
            && bounds.max().y >= own.max().y
        {
            keep_out = keep_out.union(grow(bounds, LABEL_GAP * unit));
        }
        taken.push(bounds);
    }
    let viewport = build.viewport;
    let fits = |rect: &Rect| {
        rect.origin.x >= viewport.origin.x
            && rect.origin.y >= viewport.origin.y
            && rect.max().x <= viewport.max().x
            && rect.max().y <= viewport.max().y
            && !rect.intersects(keep_out)
            && taken.iter().all(|other| !rect.intersects(*other))
    };
    let named = callout.side.filter(|side| *side != Side::Center);
    let shown = cached
        .map(|old| Rect::centered(old.anchors[1], size))
        .filter(fits)
        .or_else(|| {
            named
                .into_iter()
                .chain(SIDES.into_iter().filter(|side| Some(*side) != named))
                .map(|side| beside(keep_out, size, side))
                .find(fits)
        });
    // An earlier label with no side left sits out this step and is tried again on the next.
    let (center, rect) = match (shown, cached) {
        (Some(rect), _) => (rect.center(), rect),
        (None, Some(old)) => (
            old.anchors[1],
            Rect::centered(old.anchors[1], Vec2::default()),
        ),
        (None, None) => return Err(no_room(build, handle, "callout")),
    };
    let color = paint(MARK_RGB);
    let primitives: Arc<[Prim]> = if shown.is_none() {
        Arc::from([])
    } else {
        Arc::new([
            Prim::Rect {
                rect,
                radius: MARK_RADIUS * unit,
                fill: Some(Paint::from(build.theme.surface_raised).faded(0.96)),
                border: Some((color, MARK_STROKE * unit * 0.75)),
            },
            Prim::Text {
                origin: rect.origin + pad,
                text: callout.text.clone(),
                style,
                color: build.theme.fg.into(),
                max_width: None,
                align: Align::Left,
            },
        ])
    };
    let mut placed = Placed::new(
        Item {
            handle,
            parent: None,
            primitives,
            bounds: rect,
            transform: Affine::default(),
            opacity: callout.opacity.map_or(1.0, crate::Finite::get),
            halo: false,
        },
        Arc::clone(op),
        cached,
    );
    placed.anchors = [center, center];
    Ok(placed)
}

const SIDES: [Side; 8] = [
    Side::Top,
    Side::Bottom,
    Side::Right,
    Side::Left,
    Side::TopRight,
    Side::BottomRight,
    Side::TopLeft,
    Side::BottomLeft,
];

fn beside(keep_out: Rect, label: Vec2, side: Side) -> Rect {
    let (near, far, middle) = (keep_out.origin, keep_out.max(), keep_out.center());
    let origin = match side {
        Side::Top | Side::Center => Vec2::new(middle.x - label.x * 0.5, near.y - label.y),
        Side::Bottom => Vec2::new(middle.x - label.x * 0.5, far.y),
        Side::Right => Vec2::new(far.x, middle.y - label.y * 0.5),
        Side::Left => Vec2::new(near.x - label.x, middle.y - label.y * 0.5),
        Side::TopRight => Vec2::new(far.x, near.y - label.y),
        Side::BottomRight => far,
        Side::TopLeft => near - label,
        Side::BottomLeft => Vec2::new(near.x - label.x, far.y),
    };
    Rect {
        origin,
        size: label,
    }
}
