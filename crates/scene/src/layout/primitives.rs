use super::{
    PrepareError, screen,
    state::{LayoutState, Placed},
};
use crate::{
    ErrorCode, Handle, Op, StepError, Text,
    display::{Item, Paint, Prim, TextMeasure, TextStyle},
    geom::{Affine, Rect, Vec2},
    limits::MAX_LABEL_WIDTH,
    path,
    record::{Align, Anchor, Color, Head, Shape, ShapeKind, Target, Token},
    state::object,
    theme::Theme,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

mod connectors;

pub(super) fn layout_error(code: ErrorCode) -> PrepareError {
    PrepareError::Layout(StepError::new(code))
}
/// An internal invariant failure: the layout prefix lacks, or holds another kind of, what
/// admission guarantees. It fails the step, where `Stale` would invite a retry.
pub(super) fn invariant() -> PrepareError {
    layout_error(ErrorCode::UnknownRef)
}

pub(super) fn text_origin(ink: Rect, max_width: Option<f32>, align: Align) -> Vec2 {
    let spare = max_width.map_or(0.0, |width| width - ink.size.x);
    let offset = match align {
        Align::Left => 0.0,
        Align::Center => spare * 0.5,
        Align::Right => spare,
    };
    ink.origin - Vec2::new(offset, 0.0)
}

pub(super) fn plate_bounds(ink: Rect) -> Rect {
    Rect {
        origin: ink.origin - Vec2::new(4.0, 2.0),
        size: ink.size + Vec2::new(8.0, 4.0),
    }
}

pub(super) fn label_plate(rect: Rect, fill: Paint) -> Prim {
    Prim::Rect {
        rect,
        radius: 4.0,
        fill: Some(fill),
        border: None,
    }
}

pub(super) struct Build<'a> {
    pub viewport: Rect,
    pub theme: &'a Theme,
    pub measure: &'a mut dyn TextMeasure,
    pub cancel: &'a AtomicBool,
    pub scales: &'a BTreeMap<Handle, f32>,
    /// On the screen surface: the unit that sizes its chrome and the step's marked boxes.
    pub screen: Option<screen::Screen>,
}
pub(super) struct Geometry {
    pub bounds: Rect,
    pub anchors: [Vec2; 2],
    pub primitives: Vec<Prim>,
    /// As [`Item::grounded`].
    pub grounded: bool,
}

fn shape_radius(shape: &Shape, size: Vec2) -> f32 {
    shape
        .radius
        .map_or(0.0, crate::Finite::get)
        .min(size.x.min(size.y) * 0.5)
}

fn shape_rect(shape: &Shape, at: Vec2) -> Rect {
    let rect = shape.bounds.map_or_else(
        || {
            let size = shape.size.map_or_else(
                || {
                    let radius = shape.r.map_or(40.0, crate::Finite::get);
                    Vec2::new(radius * 2.0, radius * 2.0)
                },
                |size| Vec2::new(size[0].get(), size[1].get()),
            );
            Rect::centered(at, size)
        },
        rect,
    );
    if shape.kind == ShapeKind::Circle {
        let diameter = rect.size.x.min(rect.size.y);
        Rect::centered(rect.center(), Vec2::new(diameter, diameter))
    } else {
        rect
    }
}

fn shape_contour(shape: &Shape, rect: Rect) -> Arc<[Vec2]> {
    match shape.kind {
        ShapeKind::Rect => rounded_rect(rect, shape_radius(shape, rect.size)),
        ShapeKind::Circle | ShapeKind::Ellipse => ellipse(rect, path::ELLIPSE_SEGMENTS),
        ShapeKind::Polygon => shape
            .points
            .iter()
            .map(|point| Vec2::new(point[0].get(), point[1].get()))
            .collect(),
    }
}

/// Whether `label` lies whole inside `contour`: no edge enters it, and its center has a winding,
/// which then is all of the label's. A wrapped label may reach the outline exactly, so a 64th of a
/// pixel on each side absorbs rounding.
pub(super) fn covers(contour: &[Vec2], label: Rect) -> bool {
    let center = label.center();
    let half = label.size * 0.5 - Vec2::new(0.015_625, 0.015_625);
    let mut winding = 0;
    for (a, b) in contour.iter().zip(contour.iter().cycle().skip(1)) {
        let (a, b) = (*a - center, *b - center);
        let side = a.x * b.y - a.y * b.x;
        let apart = side.abs() >= half.x * (b.y - a.y).abs() + half.y * (b.x - a.x).abs()
            || a.x.min(b.x).max(-a.x.max(b.x)) >= half.x
            || a.y.min(b.y).max(-a.y.max(b.y)) >= half.y;
        if !apart {
            return false;
        }
        if (a.y > 0.0) != (b.y > 0.0) && (side > 0.0) == (b.y > 0.0) {
            winding += if side > 0.0 { 1 } else { -1 };
        }
    }
    winding != 0
}

fn label_backing(shape: &Shape, size: Vec2, label: Vec2, width: f32) -> Option<Color> {
    let fill = shape.fill?;
    if shape.opacity.is_some_and(|opacity| opacity.get() < 1.0) || matches!(fill, Color::Hex(_)) {
        return None;
    }
    let gap = (size - label) * 0.5;
    if gap.x.min(gap.y) < 0.0 {
        return None;
    }
    match shape.kind {
        ShapeKind::Rect => {
            if gap.x.max(gap.y) < shape_radius(shape, size) {
                return None;
            }
            if !shape.dash && width >= size.x.min(size.y) * 0.5 {
                return Some(shape.color.unwrap_or(Color::Token(Token::Accent)));
            }
            (gap.x.min(gap.y) >= width).then_some(fill)
        }
        ShapeKind::Circle | ShapeKind::Ellipse => {
            let inside_diamond = (label.x + width) / size.x + (label.y + width) / size.y <= 1.0;
            inside_diamond.then_some(fill)
        }
        ShapeKind::Polygon => None,
    }
}

impl Build<'_> {
    pub(super) fn check_cancel(&self) -> Result<(), PrepareError> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(PrepareError::Cancelled)
        } else {
            Ok(())
        }
    }
    pub(super) fn measure(
        &mut self,
        text: &Text,
        style: TextStyle,
        width: Option<f32>,
    ) -> Result<Vec2, PrepareError> {
        self.check_cancel()?;
        if !style.size.is_finite()
            || style.size <= 0.0
            || style.size > crate::limits::MAX_COORD
            || width.is_some_and(|width| {
                !width.is_finite() || width <= 0.0 || width > crate::limits::MAX_COORD
            })
        {
            return Err(layout_error(ErrorCode::OutOfRange));
        }
        let [x, y] = self
            .measure
            .measure(text.as_str(), style, width)
            .map_err(|_| PrepareError::TextMeasure)?;
        let size = Vec2::new(x, y);
        if !size.within_canvas() || x < 0.0 || y < 0.0 {
            return Err(layout_error(ErrorCode::OutOfRange));
        }
        Ok(size)
    }
    pub(super) fn color(&self, color: Option<&Color>) -> crate::display::Paint {
        color
            .map_or(self.theme.accent, |color| self.theme.resolve(color))
            .into()
    }
    pub(super) fn primitive(
        &mut self,
        source: &Arc<Op>,
        handle: Handle,
        parent: Option<Handle>,
        state: &LayoutState,
        cached: Option<&Placed>,
    ) -> Result<Placed, PrepareError> {
        self.check_cancel()?;
        let visual = object::visual(source).ok_or_else(|| layout_error(ErrorCode::Unsupported))?;
        let geometry = match &**source {
            Op::Text(value) => self.text(value, state, parent, cached)?,
            Op::Path(value) => self.path(value, handle, state, parent, cached)?,
            Op::Line(value) => connectors::line(self, value, Head::None, state, parent, cached)?,
            Op::Arrow(value) => connectors::line(self, value, Head::End, state, parent, cached)?,
            Op::Shape(value) => self.shape(value, state, parent, cached)?,
            Op::Highlight(value) => self.highlight(value, handle, state, parent, cached)?,
            Op::Callout(value) => {
                if let Some(unit) = self.screen.as_ref().map(|screen| screen.unit) {
                    return screen::callout(self, source, value, handle, state, cached, unit);
                }
                return super::callout::build(self, source, value, handle, parent, state, cached);
            }
            _ => return Err(layout_error(ErrorCode::Unsupported)),
        };
        if !geometry.bounds.within_canvas() {
            return Err(layout_error(ErrorCode::OutOfRange));
        }
        let mut placed = Placed::new(
            Item {
                handle,
                parent,
                primitives: geometry.primitives.into(),
                bounds: geometry.bounds,
                transform: Affine::default(),
                opacity: visual.opacity.map_or(1.0, crate::Finite::get),
                halo: visual.kind.haloed() && self.screen.is_none(),
                grounded: geometry.grounded,
            },
            Arc::clone(source),
            cached,
        );
        placed.anchors = geometry.anchors;
        Ok(placed)
    }

    fn text(
        &mut self,
        text: &crate::record::TextOp,
        state: &LayoutState,
        parent: Option<Handle>,
        cached: Option<&Placed>,
    ) -> Result<Geometry, PrepareError> {
        let mut anchors = [Vec2::default(); 2];
        let mut output = Vec::new();
        let bounds = {
            let at = if let Some(previous) = cached {
                previous.anchors[0]
            } else {
                anchor(state, &text.at, parent)?.0
            };
            anchors[0] = at;
            let style = TextStyle {
                size: text.size.map_or(self.theme.font_size, crate::Finite::get),
                bold: text.bold,
            };
            let width = text.max_width.map(crate::Finite::get);
            let size = self.measure(&text.text, style, width)?;
            let x = match text.align {
                Align::Left => at.x,
                Align::Center => at.x - size.x * 0.5,
                Align::Right => at.x - size.x,
            };
            let origin = Vec2::new(x, at.y - size.y * 0.5);
            output.push(Prim::Text {
                origin: text_origin(Rect { origin, size }, width, text.align),
                text: text.text.clone(),
                style,
                color: text
                    .color
                    .as_ref()
                    .map_or(self.theme.fg, |color| self.theme.resolve(color))
                    .into(),
                max_width: width,
                align: text.align,
            });
            Rect { origin, size }
        };
        Ok(Geometry {
            bounds,
            anchors,
            primitives: output,
            grounded: false,
        })
    }

    fn path(
        &mut self,
        path_op: &crate::record::PathOp,
        handle: Handle,
        state: &LayoutState,
        parent: Option<Handle>,
        cached: Option<&Placed>,
    ) -> Result<Geometry, PrepareError> {
        let mut anchors = [Vec2::default(); 2];
        let mut output = Vec::new();
        let bounds = {
            let at = if let Some(previous) = cached {
                previous.anchors[0]
            } else {
                path_op
                    .at
                    .as_ref()
                    .map(|at| anchor(state, at, parent).map(|v| v.0))
                    .transpose()?
                    .unwrap_or_default()
            };
            anchors[0] = at;
            if let Some(&scale) = self.scales.get(&handle) {
                let local_scale = path_op.scale.map_or(1.0, crate::Finite::get);
                let paths = super::path::flatten(path_op.d.as_str(), scale)?;
                let mut all = Vec::new();
                for path in paths {
                    let points: Arc<[Vec2]> = path
                        .points
                        .iter()
                        .map(|point| *point * local_scale + at)
                        .collect();
                    all.extend(points.iter().copied());
                    if let Some(fill) = &path_op.fill {
                        output.push(Prim::Fill {
                            points: Arc::clone(&points),
                            color: self.theme.resolve(fill).into(),
                        });
                    }
                    output.push(Prim::Line {
                        points,
                        closed: path.closed,
                        color: self.color(path_op.color.as_ref()),
                        width: path_op.width.map_or(2.0, crate::Finite::get),
                        dashed: path_op.dash,
                    });
                }
                point_bounds(&all)?
            } else {
                let previous = cached.ok_or_else(invariant)?;
                output.extend(
                    previous
                        .item
                        .primitives
                        .iter()
                        .cloned()
                        .map(|mut primitive| {
                            match &mut primitive {
                                Prim::Line { color, .. } => {
                                    *color = self.color(path_op.color.as_ref());
                                }
                                Prim::Fill { color, .. } => {
                                    if let Some(fill) = &path_op.fill {
                                        *color = self.theme.resolve(fill).into();
                                    }
                                }
                                _ => {}
                            }
                            primitive
                        }),
                );
                previous.item.bounds
            }
        };
        Ok(Geometry {
            bounds,
            anchors,
            primitives: output,
            grounded: false,
        })
    }

    fn shape(
        &mut self,
        shape: &Shape,
        state: &LayoutState,
        parent: Option<Handle>,
        cached: Option<&Placed>,
    ) -> Result<Geometry, PrepareError> {
        let mut anchors = [Vec2::default(); 2];
        let mut output;
        let mut grounded = false;
        let bounds = {
            if shape.bounds.is_none() {
                anchors[0] = if let Some(previous) = cached {
                    previous.anchors[0]
                } else {
                    shape
                        .at
                        .as_ref()
                        .map(|at| anchor(state, at, parent).map(|v| v.0))
                        .transpose()?
                        .unwrap_or_default()
                };
            }
            let rect = shape_rect(shape, anchors[0]);
            let width = shape.width.map_or(2.0, crate::Finite::get);
            let (mut bounds, outline) = self.shape_outline(shape, rect, width)?;
            output = outline;
            if let Some(label) = &shape.label {
                let style = TextStyle {
                    size: self.theme.font_size,
                    bold: false,
                };
                let measured = self.measure(label, style, Some(bounds.size.x))?;
                let mut reach = measured;
                if bounds.size.x > MAX_LABEL_WIDTH && reach.x.ceil() >= MAX_LABEL_WIDTH {
                    reach.x = bounds.size.x;
                }
                let backing = label_backing(shape, bounds.size, reach, width);
                let ink = Rect::centered(bounds.center(), measured);
                grounded = shape.fill.is_some()
                    && covers(
                        &shape_contour(shape, rect),
                        Rect::centered(ink.center(), reach),
                    );
                output.push(Prim::Text {
                    origin: text_origin(ink, Some(bounds.size.x), Align::Center),
                    text: label.clone(),
                    style,
                    color: self.theme.shape_label(backing).into(),
                    max_width: Some(bounds.size.x),
                    align: Align::Center,
                });
                bounds = bounds.union(ink);
            }
            bounds
        };
        Ok(Geometry {
            bounds,
            anchors,
            primitives: output,
            grounded,
        })
    }

    fn highlight(
        &mut self,
        highlight: &crate::record::Highlight,
        handle: Handle,
        state: &LayoutState,
        parent: Option<Handle>,
        cached: Option<&Placed>,
    ) -> Result<Geometry, PrepareError> {
        if let Some(surface) = &self.screen {
            return screen::highlight(self, highlight, handle, state, parent, cached, surface);
        }
        let anchors;
        let mut output = Vec::new();
        let bounds = {
            let (_, mut target) = if let Some(old) = cached {
                (
                    old.anchors[0],
                    Rect {
                        origin: old.anchors[0],
                        size: old.anchors[1],
                    },
                )
            } else {
                target(state, &highlight.target, parent)?
            };
            if target.size.x < 2.0 || target.size.y < 2.0 {
                target = Rect::centered(target.center(), Vec2::new(24.0, 24.0));
            }
            anchors = [target.origin, target.size];
            let pad = highlight.pad.map_or(6.0, crate::Finite::get);
            let bounds = Rect {
                origin: target.origin - Vec2::new(pad, pad),
                size: target.size + Vec2::new(pad * 2.0, pad * 2.0),
            };
            let color = highlight.color.as_ref().map_or_else(
                || {
                    self.theme
                        .resolve(&Color::Token(crate::record::Token::Amber))
                        .into()
                },
                |color| self.theme.resolve(color).into(),
            );
            let mut extent = bounds;
            match highlight.style {
                crate::record::HighlightStyle::Underline => output.push(Prim::Line {
                    points: Arc::from([Vec2::new(bounds.origin.x, bounds.max().y), bounds.max()]),
                    closed: false,
                    color,
                    width: 3.0,
                    dashed: false,
                }),
                crate::record::HighlightStyle::Marker => output.push(Prim::Rect {
                    rect: bounds,
                    radius: 0.0,
                    fill: Some(color.faded(0.25)),
                    border: None,
                }),
                crate::record::HighlightStyle::Box => output.push(Prim::Rect {
                    rect: bounds,
                    radius: 6.0,
                    fill: Some(color.faded(0.16)),
                    border: Some((color, 2.0)),
                }),
                crate::record::HighlightStyle::Spotlight => {
                    output = self.spotlight(
                        bounds,
                        crate::display::Paint::from(self.theme.scrim).faded(0.5),
                    );
                    output.push(Prim::Rect {
                        rect: bounds,
                        radius: 8.0,
                        fill: None,
                        border: Some((color, 3.0)),
                    });
                }
                crate::record::HighlightStyle::Ring => output.push(Prim::Rect {
                    rect: bounds,
                    radius: 6.0,
                    fill: None,
                    border: Some((color, 2.0)),
                }),
                crate::record::HighlightStyle::Arrow => {
                    let length = crate::screen::ARROW_LENGTH;
                    let [tail, tip] = aim(bounds, 0.0, length, 8.0, self.viewport, &[])
                        .ok_or_else(|| screen::no_room(self, handle, "highlight"))?;
                    let head = arrow_head(tail, tip);
                    extent = point_bounds(&head)?.union(point_bounds(&[tail, tip])?);
                    output.push(Prim::Fill {
                        points: head.into(),
                        color,
                    });
                    output.push(Prim::Line {
                        points: Arc::from([tail, tip]),
                        closed: false,
                        color,
                        width: 2.0,
                        dashed: false,
                    });
                }
            }
            extent
        };
        Ok(Geometry {
            bounds,
            anchors,
            primitives: output,
            grounded: false,
        })
    }

    fn shape_outline(
        &mut self,
        shape: &Shape,
        rect: Rect,
        width: f32,
    ) -> Result<(Rect, Vec<Prim>), PrepareError> {
        let mut output = Vec::new();
        let color = self.color(shape.color.as_ref());
        let fill = shape
            .fill
            .as_ref()
            .map(|fill| self.theme.resolve(fill).into());
        let outlined = width > 0.0;
        let mut bounds = rect;
        match shape.kind {
            ShapeKind::Rect => {
                let radius = shape_radius(shape, rect.size);
                output.push(Prim::Rect {
                    rect,
                    radius,
                    fill,
                    border: (outlined && !shape.dash).then_some((color, width)),
                });
                if outlined && shape.dash {
                    output.push(Prim::Line {
                        points: shape_contour(shape, rect),
                        closed: true,
                        color,
                        width,
                        dashed: true,
                    });
                }
            }
            ShapeKind::Circle | ShapeKind::Ellipse | ShapeKind::Polygon => {
                let points = shape_contour(shape, rect);
                if shape.kind == ShapeKind::Polygon {
                    if points.len() < 3 {
                        return Err(layout_error(ErrorCode::OutOfRange));
                    }
                    bounds = point_bounds(&points)?;
                }
                if let Some(color) = fill {
                    output.push(Prim::Fill {
                        points: Arc::clone(&points),
                        color,
                    });
                }
                if outlined {
                    output.push(Prim::Line {
                        points,
                        closed: true,
                        color,
                        width,
                        dashed: shape.dash,
                    });
                }
            }
        }

        Ok((bounds, output))
    }

    pub(super) fn spotlight(&self, bounds: Rect, dim: crate::display::Paint) -> Vec<Prim> {
        let mut output = Vec::new();
        let min = Vec2::new(
            bounds
                .origin
                .x
                .clamp(self.viewport.origin.x, self.viewport.max().x),
            bounds
                .origin
                .y
                .clamp(self.viewport.origin.y, self.viewport.max().y),
        );
        let max = Vec2::new(
            bounds.max().x.clamp(min.x, self.viewport.max().x),
            bounds.max().y.clamp(min.y, self.viewport.max().y),
        );
        let viewport = self.viewport;
        for (origin, size) in [
            (
                viewport.origin,
                Vec2::new(viewport.size.x, min.y - viewport.origin.y),
            ),
            (
                Vec2::new(viewport.origin.x, max.y),
                Vec2::new(viewport.size.x, viewport.max().y - max.y),
            ),
            (
                Vec2::new(viewport.origin.x, min.y),
                Vec2::new(min.x - viewport.origin.x, max.y - min.y),
            ),
            (
                Vec2::new(max.x, min.y),
                Vec2::new(viewport.max().x - max.x, max.y - min.y),
            ),
        ] {
            if size.x > 0.0 && size.y > 0.0 {
                output.push(Prim::Rect {
                    rect: Rect { origin, size },
                    radius: 0.0,
                    fill: Some(dim),
                    border: None,
                });
            }
        }

        output
    }
}

pub(super) fn anchor(
    state: &LayoutState,
    anchor: &Anchor,
    parent: Option<Handle>,
) -> Result<(Vec2, Rect), PrepareError> {
    match anchor {
        Anchor::At(point) => {
            let point = Vec2::new(point[0].get(), point[1].get());
            Ok((
                point,
                Rect {
                    origin: point,
                    size: Vec2::default(),
                },
            ))
        }
        Anchor::Ref(id) => {
            let bounds = reference(state, id, parent)?;
            Ok((bounds.center(), bounds))
        }
    }
}
pub(super) fn target(
    state: &LayoutState,
    target: &Target,
    parent: Option<Handle>,
) -> Result<(Vec2, Rect), PrepareError> {
    match target {
        Target::Anchor(value) => anchor(state, value, parent),
        Target::Box(bounds) => {
            let bounds = rect(*bounds);
            Ok((bounds.center(), bounds))
        }
    }
}
pub(super) fn reference(
    state: &LayoutState,
    id: &crate::WireId,
    parent: Option<Handle>,
) -> Result<Rect, PrepareError> {
    // shortcut: references resolve at preparation; add following only with motion ownership.
    let object = state
        .objects
        .get(id)
        .ok_or_else(|| layout_error(ErrorCode::UnknownRef))?;
    reference_bounds(state, object, parent)
}
fn reference_bounds(
    state: &LayoutState,
    object: &Placed,
    parent: Option<Handle>,
) -> Result<Rect, PrepareError> {
    let bounds = if parent == object.item.parent {
        object
            .item
            .transform
            .compose(object.rest.transform())
            .bounds(object.item.bounds)
    } else {
        let world = state.world_bounds(object)?;
        if let Some(parent) = parent {
            state
                .resting_transform(parent)?
                .inverse()
                .ok_or_else(|| layout_error(ErrorCode::TransformOverflow))?
                .bounds(world)
        } else {
            world
        }
    };
    if !bounds.within_canvas() {
        return Err(layout_error(ErrorCode::OutOfRange));
    }
    Ok(bounds)
}
pub(super) fn rect(bounds: [crate::Finite; 4]) -> Rect {
    Rect {
        origin: Vec2::new(bounds[0].get(), bounds[1].get()),
        size: Vec2::new(bounds[2].get(), bounds[3].get()),
    }
}
pub(super) fn point_bounds(points: &[Vec2]) -> Result<Rect, PrepareError> {
    if points.iter().any(|point| !point.within_canvas()) {
        return Err(layout_error(ErrorCode::OutOfRange));
    }
    let Some(first) = points.first().copied() else {
        return Ok(Rect::default());
    };
    let (mut min, mut max) = (first, first);
    for point in points {
        min = Vec2::new(min.x.min(point.x), min.y.min(point.y));
        max = Vec2::new(max.x.max(point.x), max.y.max(point.y));
    }
    Ok(Rect {
        origin: min,
        size: max - min,
    })
}
pub(super) fn ellipse(rect: Rect, pieces: usize) -> Arc<[Vec2]> {
    (0..pieces)
        .map(|index| {
            let angle = f32::from(u16::try_from(index).expect("procedural segment count fits u16"))
                / f32::from(u16::try_from(pieces).expect("procedural segment count fits u16"))
                * std::f32::consts::TAU;
            let (sin, cos) = angle.sin_cos();
            rect.center() + Vec2::new(cos * rect.size.x * 0.5, sin * rect.size.y * 0.5)
        })
        .collect()
}
pub(super) fn rect_corners(rect: Rect) -> [Vec2; 4] {
    let origin = rect.origin;
    let max = rect.max();
    [
        origin,
        Vec2::new(max.x, origin.y),
        max,
        Vec2::new(origin.x, max.y),
    ]
}
fn rounded_rect(rect: Rect, radius: f32) -> Arc<[Vec2]> {
    if radius <= f32::EPSILON {
        return Arc::from(rect_corners(rect));
    }
    let origin = rect.origin;
    let max = rect.max();
    let mut points = Vec::with_capacity(28);
    for (center, start) in [
        (
            Vec2::new(origin.x + radius, origin.y + radius),
            std::f32::consts::PI,
        ),
        (
            Vec2::new(max.x - radius, origin.y + radius),
            std::f32::consts::PI * 1.5,
        ),
        (Vec2::new(max.x - radius, max.y - radius), 0.0),
        (
            Vec2::new(origin.x + radius, max.y - radius),
            std::f32::consts::FRAC_PI_2,
        ),
    ] {
        for index in 0..=6_u16 {
            let angle = start + f32::from(index) / 6.0 * std::f32::consts::FRAC_PI_2;
            let (sin, cos) = angle.sin_cos();
            points.push(center + Vec2::new(cos, sin) * radius);
        }
    }
    points.into()
}
pub(super) fn arrow_head(from: Vec2, to: Vec2) -> [Vec2; 3] {
    arrow_head_sized(from, to, 9.0, 4.0)
}

/// The head at `to` of a stroke from `from`: `length` long, reaching `side` each side.
pub(super) fn arrow_head_sized(from: Vec2, to: Vec2, length: f32, side: f32) -> [Vec2; 3] {
    let delta = to - from;
    let distance = delta.x.hypot(delta.y);
    let direction = if distance > f32::EPSILON {
        delta * (1.0 / distance)
    } else {
        Vec2::new(1.0, 0.0)
    };
    let base = to - direction * length;
    let side = Vec2::new(-direction.y, direction.x) * side;
    [to, base + side, base - side]
}

/// A straight arrow aimed at `padded`: its tail's start and its tip, `gap` outside `padded` and
/// `length` apart, from the side with the most of `room` (left, top, right, then bottom on a
/// tie) where a stroke `width` across stays in `room` and off every rect of `taken`.
pub(super) fn aim(
    padded: Rect,
    gap: f32,
    length: f32,
    width: f32,
    room: Rect,
    taken: &[Rect],
) -> Option<[Vec2; 2]> {
    let (near, far, middle) = (padded.origin, padded.max(), padded.center());
    let mut sides = [
        (
            near.x - room.origin.x,
            Vec2::new(-1.0, 0.0),
            Vec2::new(near.x - gap, middle.y),
        ),
        (
            near.y - room.origin.y,
            Vec2::new(0.0, -1.0),
            Vec2::new(middle.x, near.y - gap),
        ),
        (
            room.max().x - far.x,
            Vec2::new(1.0, 0.0),
            Vec2::new(far.x + gap, middle.y),
        ),
        (
            room.max().y - far.y,
            Vec2::new(0.0, 1.0),
            Vec2::new(middle.x, far.y + gap),
        ),
    ];
    sides.sort_by(|a, b| b.0.total_cmp(&a.0));
    sides.into_iter().find_map(|(_, out, tip)| {
        let tail = tip + out * length;
        let across = Vec2::new(out.y.abs(), out.x.abs()) * (width * 0.5);
        let origin = Vec2::new(tail.x.min(tip.x), tail.y.min(tip.y)) - across;
        let stroke = Rect {
            origin,
            size: Vec2::new((tail.x - tip.x).abs(), (tail.y - tip.y).abs()) + across * 2.0,
        };
        let inside = stroke.origin.x >= room.origin.x
            && stroke.origin.y >= room.origin.y
            && stroke.max().x <= room.max().x
            && stroke.max().y <= room.max().y;
        (inside && taken.iter().all(|other| !stroke.intersects(*other))).then_some([tail, tip])
    })
}
