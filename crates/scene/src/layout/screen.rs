//! Dressing on the screen surface: marks drawn around a thing's box, never over it, and labels
//! beside them, with every chrome size in logical pixels.
use super::{
    PrepareError,
    primitives::{
        Build, Geometry, aim, arrow_head_sized, layout_error, point_bounds, rect, target,
    },
    state::{LayoutState, Placed},
};
use crate::{
    ErrorCode, FieldPath, Handle, Op, StepError, WireId,
    display::{Item, Paint, Prim, TextStyle},
    geom::{Affine, Rect, Vec2},
    limits::{MAX_MARKER_OPACITY, MAX_SCREEN_SCALE, MAX_SPOTLIGHT_DIM},
    record::{Align, Anchor, Callout, Highlight, HighlightStyle, Rgb, Side, Target},
    screen::{
        ARROW_HEAD, ARROW_LENGTH, LABEL_GAP, LABEL_PAD, LEADER_STROKE, MARK_EDGE, MARK_EDGE_RGB,
        MARK_PAD, MARK_RADIUS, MARK_RGB, MARK_STROKE, MARKER_PAD, MARKER_RADIUS, RING_LOOP_MAX,
        RING_RADIUS, SPOTLIGHT_PAD, SPOTLIGHT_RADIUS, SPOTLIGHT_RGB, UNDERLINE_GAP,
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
    /// Canvas units per physical pixel on the less magnified axis.
    pub pixel: f32,
    /// Physical pixels per canvas unit at rest, before rounding to the display grid.
    pub physical: Vec2,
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

pub(super) fn grow(rect: Rect, by: f32) -> Rect {
    Rect {
        origin: rect.origin - Vec2::new(by, by),
        size: rect.size + Vec2::new(by * 2.0, by * 2.0),
    }
}

/// Lays out a highlight on the screen surface.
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
    screen: &Screen,
) -> Result<Geometry, PrepareError> {
    let unit = screen.unit;
    let target = match cached {
        Some(old) => Rect {
            origin: old.anchors[0],
            size: old.anchors[1],
        },
        None => target(state, &highlight.target, parent)?.1,
    };
    let boxed = cached.is_none() && matches!(highlight.target, Target::Box(_));
    off_arrows(build, state, handle, boxed.then_some(target), "highlight")?;
    let pad = match highlight.style {
        HighlightStyle::Underline => UNDERLINE_GAP,
        HighlightStyle::Marker => MARKER_PAD,
        HighlightStyle::Spotlight => SPOTLIGHT_PAD,
        _ => MARK_PAD,
    };
    let pad = highlight.pad.map_or(pad * unit, crate::Finite::get);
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
    let (pad, radius, edge) =
        capped_chrome(screen, state, handle, target, highlight.style, pad, radius);
    let stroke = MARK_STROKE * unit;
    let outline = stroke + edge * 2.0;
    let padded = grow(target, pad);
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
            primitives = outlined(
                build,
                highlight.style,
                outer,
                radius,
                [stroke, edge, outline],
                color,
            );
            outer
        }
    };
    Ok(Geometry {
        bounds,
        anchors: [target.origin, target.size],
        primitives,
        grounded: false,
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
    let (keep_out, taken, leaders) = label_room(build, state, handle, own, unit)?;
    let viewport = build.viewport;
    let fits = |rect: &Rect| {
        rect.origin.x >= viewport.origin.x
            && rect.origin.y >= viewport.origin.y
            && rect.max().x <= viewport.max().x
            && rect.max().y <= viewport.max().y
            && !rect.intersects(keep_out)
            && taken.iter().all(|other| !rect.intersects(*other))
    };
    let end = leader_end(state, &callout.target, own, unit)?;
    let screen = build.screen.as_ref().expect("screen callout");
    let route = |rect: Rect, previous: Option<&Placed>| {
        let (line, stopped) = leader_for(rect, &end, unit);
        if stopped || covers(&leaders, rect, unit) {
            return (line, false);
        }
        let clear = taken
            .iter()
            .all(|other| surrounds(*other, own) || !meets(line.0, line.1, *other));
        let prior = if clear {
            None
        } else if let Some(old) = previous.and_then(drawn_leader) {
            Some(old)
        } else {
            return (line, false);
        };
        let aligned = physical_leader(rect, &end, screen, line, own, &taken, prior);
        (aligned.unwrap_or(line), clear || aligned.is_some())
    };
    let named = callout.side.filter(|side| *side != Side::Center);
    let order = named
        .into_iter()
        .chain(SIDES.into_iter().filter(|side| Some(*side) != named));
    let shown = label_rect(cached, order, keep_out, size, &fits, &route);
    // An earlier label with no side left sits out this step and is tried again on the next.
    let (center, rect) = match (shown, cached) {
        (Some((rect, _)), _) => (rect.center(), rect),
        (None, Some(old)) => (
            old.anchors[1],
            Rect::centered(old.anchors[1], Vec2::default()),
        ),
        (None, None) => return Err(no_room(build, handle, "callout")),
    };
    let color = paint(MARK_RGB);
    let primitives: Arc<[Prim]> = if let Some((_, (from, to))) = shown {
        let mut primitives = Vec::with_capacity(3);
        if from != to {
            primitives.push(Prim::Line {
                points: Arc::from([from, to]),
                closed: false,
                color,
                width: LEADER_STROKE * unit,
                dashed: false,
            });
        }
        primitives.push(Prim::Rect {
            rect,
            radius: MARK_RADIUS * unit,
            fill: Some(Paint::from(build.theme.surface_raised).faded(0.96)),
            border: Some((color, MARK_STROKE * unit * 0.75)),
        });
        primitives.push(Prim::Text {
            origin: rect.origin + pad,
            text: callout.text.clone(),
            style,
            color: build.theme.fg.into(),
            max_width: None,
            align: Align::Left,
        });
        Arc::from(primitives)
    } else {
        Arc::from([])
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
            grounded: true,
        },
        Arc::clone(op),
        cached,
    );
    placed.anchors = [center, center];
    Ok(placed)
}

/// The two-tone outline around `outer` in `chrome`, the stroke, edge and their outline width,
/// with a spotlight's scrim outside it.
fn outlined(
    build: &Build<'_>,
    style: HighlightStyle,
    outer: Rect,
    radius: f32,
    chrome: [f32; 3],
    color: Paint,
) -> Vec<Prim> {
    let [stroke, edge, outline] = chrome;
    let mut primitives = Vec::with_capacity(3);
    if style == HighlightStyle::Spotlight {
        primitives.extend(build.spotlight(outer, paint(SPOTLIGHT_RGB).faded(MAX_SPOTLIGHT_DIM)));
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
    primitives
}

/// What a label keeps out of: its target grown by the leader's reach and any object around it,
/// every mark or object it may not sit on, and the leaders already drawn.
type Room = (Rect, Vec<Rect>, Vec<Leader>);
pub(super) type Leader = (Vec2, Vec2);

fn drawn_leader(object: &Placed) -> Option<Leader> {
    object
        .item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Line { points, .. } if points.len() == 2 => Some((points[0], points[1])),
            _ => None,
        })
}

/// The room around a label's target, and the marks and leaders in it.
fn label_room(
    build: &Build<'_>,
    state: &LayoutState,
    handle: Handle,
    own: Rect,
    unit: f32,
) -> Result<Room, PrepareError> {
    let reach = MARK_PAD + MARK_STROKE + MARK_EDGE * 2.0 + LABEL_GAP;
    let mut keep_out = grow(own, reach * unit);
    let mut taken = build
        .screen
        .as_ref()
        .map_or_else(Vec::new, |screen| screen.marked.clone());
    let mut leaders = Vec::new();
    for object in state
        .objects
        .values()
        .filter(|object| object.item.handle != handle)
    {
        taken.extend(marked(&object.source));
        if matches!(&*object.source, Op::Callout(_)) {
            leaders.extend(drawn_leader(object));
        }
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
    Ok((keep_out, taken, leaders))
}

/// The visible border a leader stops at, or the padding around a bare field.
struct Border {
    rect: Rect,
    radius: f32,
    kind: BorderKind,
}

enum BorderKind {
    Painted,
    Hanging(Rect),
    Padded,
}

/// The border a leader stops at: the bounds of a mark enclosing the target, or of a referenced
/// object, and the target's padded box only when nothing encloses it. An underline or arrow
/// hangs off one side, so its field is what lies between the two.
fn leader_end(
    state: &LayoutState,
    target: &Target,
    own: Rect,
    unit: f32,
) -> Result<Border, PrepareError> {
    if let Target::Anchor(Anchor::Ref(id)) = target {
        let object = state
            .objects
            .get(id)
            .ok_or_else(|| layout_error(ErrorCode::UnknownRef))?;
        let radius = border_radius(object);
        if let Op::Highlight(highlight) = &*object.source {
            match highlight.style {
                HighlightStyle::Underline => {
                    let (_, field) = super::primitives::target(state, &highlight.target, None)?;
                    return Ok(Border {
                        rect: own,
                        radius,
                        kind: BorderKind::Hanging(field),
                    });
                }
                HighlightStyle::Arrow => {
                    let (_, field) = super::primitives::target(state, &highlight.target, None)?;
                    let (rect, radius) = painted_shaft(object).unwrap_or((own, radius));
                    return Ok(Border {
                        rect,
                        radius,
                        kind: BorderKind::Hanging(field),
                    });
                }
                _ => {}
            }
        }
        return Ok(Border {
            rect: own,
            radius,
            kind: BorderKind::Painted,
        });
    }
    let mut end: Option<(Rect, f32)> = None;
    for object in state.objects.values() {
        if !matches!(&*object.source, Op::Highlight(_)) || marked(&object.source) != Some(own) {
            continue;
        }
        let bounds = state.world_bounds(object)?;
        if !surrounds(bounds, own) {
            continue;
        }
        let radius = border_radius(object);
        end = Some(match end {
            Some((outer, outer_radius)) if outer_radius >= radius => {
                (outer.union(bounds), outer_radius)
            }
            _ => (bounds, radius),
        });
    }
    Ok(match end {
        Some((rect, radius)) => Border {
            rect,
            radius,
            kind: BorderKind::Painted,
        },
        None => Border {
            rect: grow(own, MARK_PAD * unit),
            radius: 0.0,
            kind: BorderKind::Padded,
        },
    })
}

/// The corner radius of an item's painted border, or of its outermost fill when it has none.
fn border_radius(object: &Placed) -> f32 {
    let mut filled = None;
    for primitive in object.item.primitives.iter() {
        if let Prim::Rect { radius, border, .. } = primitive {
            if border.is_some() {
                return *radius;
            }
            filled = filled.or(Some(*radius));
        }
    }
    filled.unwrap_or(0.0)
}

/// The white shaft bar of a placed arrow, painted along its whole rounded rect.
fn painted_shaft(object: &Placed) -> Option<(Rect, f32)> {
    object
        .item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Rect {
                rect,
                radius,
                fill: Some(_),
                border: None,
            } => Some((*rect, *radius)),
            _ => None,
        })
}

fn endpoints(rect: Rect, end: &Border, unit: f32) -> (Vec2, Vec2) {
    let (_, to) = nearest(rect, end.rect);
    let from = rounded(rect, MARK_RADIUS * unit, to);
    let to = rounded(end.rect, end.radius, from);
    (from, to)
}

/// The side choice and its fallback, before improving coverage on a clear side.
fn leader_for(rect: Rect, end: &Border, unit: f32) -> ((Vec2, Vec2), bool) {
    let (from, to) = endpoints(rect, end, unit);
    let line = centred_on_a_logical_pixel(from, to, rect, end, unit);
    if let BorderKind::Hanging(field) = end.kind {
        if meets(from, to, field) {
            return ((from, nearest_point(field, from)), true);
        }
        if line != (from, to) && ink_meets(line, unit, field) {
            return ((from, to), false);
        }
    }
    (line, false)
}

/// A butt-ended axis-aligned stroke extends half its width across, not past, its endpoints.
#[expect(clippy::float_cmp, reason = "a vertical segment shares its x exactly")]
fn ink_meets((from, to): (Vec2, Vec2), unit: f32, rect: Rect) -> bool {
    let half = LEADER_STROKE * unit * 0.5;
    let (x, y) = if from.x == to.x {
        (half, 0.0)
    } else {
        (0.0, half)
    };
    from.x.min(to.x) - x < rect.max().x
        && from.x.max(to.x) + x > rect.origin.x
        && from.y.min(to.y) - y < rect.max().y
        && from.y.max(to.y) + y > rect.origin.y
}

/// The straight part of a rect's horizontal edges, between its corner arcs.
fn straight_x(rect: Rect, radius: f32) -> (f32, f32) {
    let radius = radius.max(0.0).min(rect.size.x.min(rect.size.y) * 0.5);
    (rect.origin.x + radius, rect.max().x - radius)
}

/// The straight part of a rect's vertical edges, between its corner arcs.
fn straight_y(rect: Rect, radius: f32) -> (f32, f32) {
    let radius = radius.max(0.0).min(rect.size.x.min(rect.size.y) * 0.5);
    (rect.origin.y + radius, rect.max().y - radius)
}

struct StraightRun {
    vertical: bool,
    at: f32,
    low: f32,
    high: f32,
}

impl StraightRun {
    fn across(&self, point: Vec2) -> f32 {
        if self.vertical { point.x } else { point.y }
    }

    fn moved(&self, (from, to): (Vec2, Vec2), at: f32) -> (Vec2, Vec2) {
        if self.vertical {
            (Vec2::new(at, from.y), Vec2::new(at, to.y))
        } else {
            (Vec2::new(from.x, at), Vec2::new(to.x, at))
        }
    }

    /// A full row must contain its centre. Obstacles alongside that centre limit
    /// how far the stroke can extend on either side without moving its butt ends.
    fn clear_slot(
        &self,
        (from, to): (Vec2, Vec2),
        center: f32,
        half: f32,
        obstacles: impl Iterator<Item = Rect>,
    ) -> Option<f32> {
        let along = |p: Vec2| if self.vertical { p.y } else { p.x };
        let (a, b) = (along(from), along(to));
        let mut low = self.low;
        let mut high = self.high;
        for rect in obstacles {
            if along(rect.origin) >= a.max(b) || along(rect.max()) <= a.min(b) {
                continue;
            }
            let (near, far) = (self.across(rect.origin), self.across(rect.max()));
            if far <= center {
                low = low.max(far + half);
            } else if near >= center {
                high = high.min(near - half);
            } else {
                return None;
            }
        }
        (low <= high).then(|| center.clamp(low, high))
    }
}

/// Only the straight spans common to both borders can accept a shifted endpoint.
#[expect(
    clippy::float_cmp,
    reason = "a square leader shares its coordinate exactly"
)]
fn straight_run(from: Vec2, to: Vec2, rect: Rect, end: &Border, unit: f32) -> Option<StraightRun> {
    if from == to || !(unit > 0.0 && unit.is_finite()) {
        return None;
    }
    let vertical = from.x == to.x;
    let (at, label, target) = if vertical {
        (
            from.x,
            straight_x(rect, MARK_RADIUS * unit),
            straight_x(end.rect, end.radius),
        )
    } else if from.y == to.y {
        (
            from.y,
            straight_y(rect, MARK_RADIUS * unit),
            straight_y(end.rect, end.radius),
        )
    } else {
        return None;
    };
    let (low, high) = (label.0.max(target.0), label.1.min(target.1));
    (low..=high).contains(&at).then_some(StraightRun {
        vertical,
        at,
        low,
        high,
    })
}

fn centred_on_a_logical_pixel(
    from: Vec2,
    to: Vec2,
    rect: Rect,
    end: &Border,
    unit: f32,
) -> (Vec2, Vec2) {
    let Some(run) = straight_run(from, to, rect, end, unit) else {
        return (from, to);
    };
    let at = ((run.at / unit - 0.5).round() + 0.5) * unit;
    run.moved((from, to), at.clamp(run.low, run.high))
}

/// Validate just the prior line if the cached side's logical route is blocked. Otherwise
/// refine the first clear side within half a logical pixel of the unsnapped run.
fn physical_leader(
    rect: Rect,
    end: &Border,
    screen: &Screen,
    line: Leader,
    own: Rect,
    taken: &[Rect],
    prior: Option<Leader>,
) -> Option<Leader> {
    let unit = screen.unit;
    let (from, to) = endpoints(rect, end, unit);
    let mut run = straight_run(from, to, rect, end, unit)?;
    let axis = run.across(screen.physical);
    let old = run.across(line.0);
    let width = LEADER_STROKE * unit;
    let half = width * 0.5;
    let full = |at: f32| ((at - half) * axis).ceil() + 1.0 <= (at + half) * axis;
    if !(1.0..2.0).contains(&(width * axis)) || full(old) {
        return None;
    }
    run.low = run.low.max(run.at - unit * 0.5);
    run.high = run.high.min(run.at + unit * 0.5);
    let hanging = match end.kind {
        BorderKind::Hanging(field) => Some(field),
        _ => None,
    };
    let obstacles = taken
        .iter()
        .copied()
        .filter(|other| !surrounds(*other, own))
        .chain(hanging);
    let safe = |candidate: Leader| {
        let at = run.across(candidate.0);
        if (at - run.at).abs() > unit * 0.5 {
            return false;
        }
        let gap = if matches!(end.kind, BorderKind::Padded) {
            if at <= run.across(own.origin) || at >= run.across(own.max()) {
                return false;
            }
            Some(nearest_point(own, candidate.1))
        } else {
            None
        };
        !obstacles.clone().any(|other| {
            ink_meets(candidate, unit, other)
                || gap.is_some_and(|face| meets(candidate.1, face, other))
        })
    };
    if let Some(previous) = prior {
        let at = run.across(previous.0);
        return ((run.low..=run.high).contains(&at)
            && run.moved(line, at) == previous
            && full(at)
            && safe(previous))
        .then_some(previous);
    }
    let origin = run.at * axis;
    let cell = origin.floor();
    let mut best = None;
    for row in [cell, cell - 1.0, cell + 1.0] {
        if (run.low - half) * axis > row || (run.high + half) * axis < row + 1.0 {
            continue;
        }
        let center = (row + 0.5) / axis;
        let Some(at) = run.clear_slot(line, center, half, obstacles.clone()) else {
            continue;
        };
        if (at - half) * axis > row || (at + half) * axis < row + 1.0 {
            continue;
        }
        let candidate = run.moved(line, at);
        if !safe(candidate) {
            continue;
        }
        let key = ((row + 0.5 - origin).abs(), (at - old).abs());
        if best.is_none_or(|(distance, _)| key < distance) {
            best = Some((key, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// The point of `rect` nearest `point`.
fn nearest_point(rect: Rect, point: Vec2) -> Vec2 {
    Vec2::new(
        point.x.clamp(rect.origin.x, rect.max().x),
        point.y.clamp(rect.origin.y, rect.max().y),
    )
}

/// Straight leaders reserve the same butt-ended ink for a later chip as for an earlier one.
fn covers(segments: &[(Vec2, Vec2)], rect: Rect, unit: f32) -> bool {
    segments.iter().any(|&(from, to)| {
        let delta = to - from;
        if delta.x == 0.0 || delta.y == 0.0 {
            ink_meets((from, to), unit, rect)
        } else {
            meets(from, to, rect)
        }
    })
}

/// Whether `outer` holds every point of `inner`.
pub(super) fn surrounds(outer: Rect, inner: Rect) -> bool {
    outer.origin.x <= inner.origin.x
        && outer.origin.y <= inner.origin.y
        && outer.max().x >= inner.max().x
        && outer.max().y >= inner.max().y
}

/// The nearest point on `rect`'s rounded border to `toward`: the straight edge except past a
/// corner's centre, where the corner's arc is nearest. The core is the centre plus a nonnegative
/// half-extent, so a collapsed axis clamps to one coordinate instead of inverting its bounds.
#[expect(
    clippy::float_cmp,
    reason = "a clamp either keeps a coordinate exactly or moves it to a bound"
)]
fn rounded(rect: Rect, radius: f32, toward: Vec2) -> Vec2 {
    let radius = radius.max(0.0).min(rect.size.x.min(rect.size.y) * 0.5);
    let center = rect.center();
    let room = Vec2::new(
        (rect.size.x * 0.5 - radius).max(0.0),
        (rect.size.y * 0.5 - radius).max(0.0),
    );
    let point = nearest_point(rect, toward);
    let offset = point - center;
    let core = center
        + Vec2::new(
            offset.x.clamp(-room.x, room.x),
            offset.y.clamp(-room.y, room.y),
        );
    if core.x == point.x || core.y == point.y {
        return point;
    }
    let toward = toward - core;
    let length = toward.x.hypot(toward.y);
    if length <= f32::EPSILON {
        return core;
    }
    core + toward * (radius / length)
}

/// Leave a physical pixel of page each side of the midpoint. As space runs out, keep up to half
/// a pixel of corner growth beyond a 1× outline, so tight corners shrink smoothly. The coloured
/// stroke and one physical pixel of each white edge take priority over the gap. Allow a third
/// of the inner radius for the corner: even a three-piece arc's middle chord clears the field.
fn capped_chrome(
    screen: &Screen,
    state: &LayoutState,
    handle: Handle,
    target: Rect,
    style: HighlightStyle,
    pad: f32,
    radius: f32,
) -> (f32, f32, f32) {
    let edge = MARK_EDGE * screen.unit;
    if !matches!(
        style,
        HighlightStyle::Box | HighlightStyle::Ring | HighlightStyle::Spotlight
    ) {
        return (pad, radius, edge);
    }
    let others = screen.marked.iter().copied().chain(
        state
            .objects
            .values()
            .filter(|object| object.item.handle != handle)
            .filter_map(|object| marked(&object.source)),
    );
    let nearest = others
        .filter(|other| !other.intersects(target))
        .fold(f32::INFINITY, |nearest, other| {
            nearest.min(separation(target, other))
        });
    let half = nearest * 0.5;
    let pixel = screen.pixel;
    let compact = (MARK_STROKE + 2.0 * MARK_EDGE + 0.5) * pixel;
    let reach = (half - pixel).max(compact.min(half));
    let stroke = MARK_STROKE * screen.unit;
    let edge = edge.min(((reach - stroke) * 0.5).max(pixel));
    let budget = (reach - (stroke + edge * 2.0)).max(0.0);
    let radius = radius.min(3.0 * budget);
    let growth = radius * (1.0 - FRAC_1_SQRT_2);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the quarter-pixel flattening tolerance is exact in f32"
    )]
    let flatness = crate::path::TOLERANCE as f32 / MAX_SCREEN_SCALE;
    let pad = pad.max(flatness).min((budget - growth).max(0.0));
    (pad, radius, edge)
}

/// Keep the checked leader with its label. Try the cached place first, then each side in
/// turn, preferring a clear route; keep the first fit when none is clear.
fn label_rect(
    cached: Option<&Placed>,
    order: impl Iterator<Item = Side>,
    keep_out: Rect,
    size: Vec2,
    fits: &impl Fn(&Rect) -> bool,
    route: &impl Fn(Rect, Option<&Placed>) -> (Leader, bool),
) -> Option<(Rect, Leader)> {
    let previous = cached.map(|old| (Rect::centered(old.anchors[1], size), Some(old)));
    let sides = order.map(|side| (beside(keep_out, size, side), None));
    first_clear(previous.into_iter().chain(sides), fits, route)
}

/// The first candidate that fits with a clear leader, else the first that fits.
pub(super) fn first_clear<T, L>(
    candidates: impl Iterator<Item = (Rect, T)>,
    fits: &impl Fn(&Rect) -> bool,
    route: &impl Fn(Rect, T) -> (L, bool),
) -> Option<(Rect, L)> {
    let mut first = None;
    for (rect, hint) in candidates {
        if fits(&rect) {
            let (line, clear) = route(rect, hint);
            if clear {
                return Some((rect, line));
            }
            first.get_or_insert((rect, line));
        }
    }
    first
}

/// The distance between two rects: zero when they meet. An outline grows on both axes, so the
/// larger axis gap is the one it has to stay within half of; the diagonal is not one distance.
fn separation(a: Rect, b: Rect) -> f32 {
    let axis = |origin: f32, size: f32, other: Rect, along: fn(Rect) -> (f32, f32)| {
        let (low, high) = along(other);
        (origin - high).max(low - (origin + size)).max(0.0)
    };
    let x = |rect: Rect| (rect.origin.x, rect.max().x);
    let y = |rect: Rect| (rect.origin.y, rect.max().y);
    axis(a.origin.x, a.size.x, b, x).max(axis(a.origin.y, a.size.y, b, y))
}

/// The nearest pair of points of two rects, the first on `a`: the segment between them. Rects
/// that face each other across an axis share one coordinate on it, so the segment stays square.
fn nearest(a: Rect, b: Rect) -> (Vec2, Vec2) {
    let axis = |low: f32, high: f32, other: (f32, f32), center: f32| {
        let (other_low, other_high) = other;
        if high < other_low {
            (high, other_low)
        } else if other_high < low {
            (low, other_high)
        } else {
            let at = center.clamp(other_low, other_high);
            (at, at)
        }
    };
    let (ax, bx) = axis(a.origin.x, a.max().x, (b.origin.x, b.max().x), a.center().x);
    let (ay, by) = axis(a.origin.y, a.max().y, (b.origin.y, b.max().y), a.center().y);
    (Vec2::new(ax, ay), Vec2::new(bx, by))
}

/// Whether the segment `from`..`to` passes through `rect`'s interior; touching an edge does not.
pub(super) fn meets(from: Vec2, to: Vec2, rect: Rect) -> bool {
    share_inside(from, to, rect) > 0.0
}

/// How much of the segment `from`..`to` lies in `rect`'s interior, from none to all of it.
pub(super) fn share_inside(from: Vec2, to: Vec2, rect: Rect) -> f32 {
    let delta = to - from;
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for (origin, direction, min, max) in [
        (from.x, delta.x, rect.origin.x, rect.max().x),
        (from.y, delta.y, rect.origin.y, rect.max().y),
    ] {
        if direction.abs() < f32::EPSILON {
            if origin <= min || origin >= max {
                return 0.0;
            }
        } else {
            let (a, b) = ((min - origin) / direction, (max - origin) / direction);
            low = low.max(a.min(b));
            high = high.min(a.max(b));
            if low >= high {
                return 0.0;
            }
        }
    }
    high - low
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

#[cfg(test)]
mod tests {
    use super::{
        Border, BorderKind, centred_on_a_logical_pixel, covers, meets, nearest, separation,
    };
    use crate::geom::{Rect, Vec2};

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            origin: Vec2::new(x, y),
            size: Vec2::new(width, height),
        }
    }

    #[test]
    fn nearest_gives_the_segment_between_two_rects() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        assert_eq!(
            nearest(a, rect(20.0, 0.0, 10.0, 10.0)),
            (Vec2::new(10.0, 5.0), Vec2::new(20.0, 5.0))
        );
        assert_eq!(
            nearest(a, rect(0.0, 20.0, 10.0, 10.0)),
            (Vec2::new(5.0, 10.0), Vec2::new(5.0, 20.0))
        );
        assert_eq!(
            nearest(a, rect(20.0, 20.0, 10.0, 10.0)),
            (Vec2::new(10.0, 10.0), Vec2::new(20.0, 20.0))
        );
    }

    #[test]
    fn a_horizontal_leader_centres_on_a_logical_pixel() {
        let label = rect(0.0, 0.0, 20.0, 10.0);
        let end = Border {
            rect: rect(30.0, -5.0, 10.0, 30.0),
            radius: 0.0,
            kind: BorderKind::Painted,
        };
        let (from, to) = centred_on_a_logical_pixel(
            Vec2::new(20.0, 5.0),
            Vec2::new(30.0, 5.0),
            label,
            &end,
            0.5,
        );
        assert_eq!((from.x, to.x), (20.0, 30.0), "the ends stay put");
        assert_eq!(from.y * 2.0, 10.5, "centred on a target pixel");
        assert_eq!(to.y * 2.0, 10.5, "centred on a target pixel");
    }

    #[test]
    fn a_leader_centres_within_a_narrow_straight_edge() {
        let label = rect(0.0, 0.0, 20.0, 10.0);
        let end = Border {
            rect: rect(10.1, 20.0, 0.1, 10.0),
            radius: 0.0,
            kind: BorderKind::Painted,
        };
        let (from, to) = centred_on_a_logical_pixel(
            Vec2::new(10.15, 10.0),
            Vec2::new(10.15, 20.0),
            label,
            &end,
            0.5,
        );
        let clamped = end.rect.max().x;
        assert!(clamped < 10.25, "the pixel centre is past the narrow edge");
        assert_eq!((from.x, to.x), (clamped, clamped), "clamped to the edge");
        assert_eq!((from.y, to.y), (10.0, 20.0), "the ends stay put");
    }

    #[test]
    fn snapping_does_not_move_a_leader_into_its_hanging_field() {
        let label = rect(0.0, 304.0, 12.0, 10.0);
        let end = Border {
            rect: rect(20.0, 300.0, 12.0, 18.0),
            radius: 0.0,
            kind: BorderKind::Hanging(rect(14.0, 309.34375, 2.0, 2.0)),
        };
        let ((from, to), stopped) = super::leader_for(label, &end, 0.625);
        assert!(!stopped);
        assert_eq!(from, Vec2::new(12.0, 309.0));
        assert_eq!(to, Vec2::new(20.0, 309.0));
    }

    #[test]
    fn an_edge_clamp_must_still_leave_a_full_row_or_keep_the_original_line() {
        let screen = super::Screen {
            step: "s".to_owned().try_into().expect("step"),
            unit: 0.625,
            pixel: 0.5,
            physical: Vec2::new(2.0, 2.0),
            marked: Vec::new(),
        };
        let label = rect(0.0, 304.0, 12.0, 10.0);
        for (low, expected) in [(308.75, 308.75), (308.875, 309.0625)] {
            let end = Border {
                rect: rect(20.0, low, 12.0, 309.125 - low),
                radius: 0.0,
                kind: BorderKind::Painted,
            };
            let (line, stopped) = super::leader_for(label, &end, screen.unit);
            assert!(!stopped);
            let (from, to) =
                super::physical_leader(label, &end, &screen, line, end.rect, &[], None)
                    .unwrap_or(line);
            assert_eq!(from, Vec2::new(12.0, expected));
            assert_eq!(to, Vec2::new(20.0, expected));
        }
    }

    #[test]
    fn a_later_chip_may_not_cover_an_earlier_leader() {
        // A leader from a chip's corner into its target, and the chip that would hide its end.
        let earlier = [(Vec2::new(167.0, 93.0), Vec2::new(162.0, 98.0))];
        assert!(covers(&earlier, rect(161.0, 93.5, 16.0, 15.0), 1.0));
        // Beside it, on a free side, the chip keeps the leader whole.
        assert!(!covers(&earlier, rect(184.0, 93.5, 16.0, 15.0), 1.0));
    }

    #[test]
    fn a_chip_flush_with_a_leader_covers_no_ink() {
        let leader = [(Vec2::new(100.0, 100.0), Vec2::new(100.0, 50.0))];
        // Flush with the leader's end: it hides nothing beyond the cap.
        assert!(!covers(&leader, rect(80.0, 100.0, 40.0, 20.0), 1.0));
        let beside = rect(100.0, 60.0, 40.0, 20.0);
        assert!(!covers(&leader, beside, 0.0));
        assert!(covers(&leader, beside, 1.0));
        assert!(!covers(&leader, rect(100.5, 60.0, 40.0, 20.0), 1.0));
        // Across it: the leader runs into the chip's interior.
        assert!(covers(&leader, rect(80.0, 70.0, 40.0, 40.0), 1.0));
    }

    #[test]
    fn a_clear_candidate_wins_over_an_earlier_fitting_one() {
        use super::{Side, beside, label_rect};
        let keep_out = rect(0.0, 0.0, 100.0, 100.0);
        let size = Vec2::new(10.0, 10.0);
        let fits = |_: &Rect| true;
        let order = [Side::Top, Side::Bottom];
        let line = (Vec2::default(), Vec2::default());
        assert_eq!(
            label_rect(
                None,
                order.into_iter(),
                keep_out,
                size,
                &fits,
                &|rect, _| { (line, rect.origin.y >= keep_out.max().y) }
            ),
            Some((beside(keep_out, size, Side::Bottom), line))
        );
        // With no clear side, the first that fits is kept.
        assert_eq!(
            label_rect(None, order.into_iter(), keep_out, size, &fits, &|_, _| (
                line, false
            )),
            Some((beside(keep_out, size, Side::Top), line))
        );
    }

    #[test]
    fn separation_counts_the_larger_axis_gap() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        // Touching at a corner: both axes see the same 4, never the diagonal's 5.657.
        assert_eq!(separation(a, rect(14.0, 14.0, 10.0, 10.0)), 4.0);
        // One axis far: the near axis is what an outline could still reach across.
        assert_eq!(separation(a, rect(14.0, 100.0, 10.0, 10.0)), 90.0);
        assert_eq!(separation(a, rect(20.0, 100.0, 10.0, 10.0)), 90.0);
    }

    #[test]
    fn nearest_stays_square_when_the_rects_overlap_on_an_axis() {
        // A label under an off-centre panel: both x projections overlap, so the segment is
        // vertical at the nearest shared x, never a diagonal between the two edges.
        let label = rect(240.0, 77.0, 40.0, 13.0);
        let panel = rect(271.0, 118.0, 60.0, 20.0);
        assert_eq!(
            nearest(label, panel),
            (Vec2::new(271.0, 90.0), Vec2::new(271.0, 118.0))
        );
    }

    #[test]
    fn meets_counts_the_interior_and_not_a_touched_edge() {
        let r = rect(10.0, 10.0, 10.0, 10.0);
        assert!(
            meets(Vec2::new(0.0, 15.0), Vec2::new(30.0, 15.0), r),
            "straight through"
        );
        assert!(
            meets(Vec2::new(0.0, 0.0), Vec2::new(15.0, 15.0), r),
            "diagonal in"
        );
        assert!(
            !meets(Vec2::new(0.0, 10.0), Vec2::new(30.0, 10.0), r),
            "along the top edge"
        );
        assert!(
            !meets(Vec2::new(0.0, 5.0), Vec2::new(30.0, 5.0), r),
            "above"
        );
        assert!(
            !meets(Vec2::new(5.0, 5.0), Vec2::new(10.0, 10.0), r),
            "ends at the corner"
        );
    }
}
