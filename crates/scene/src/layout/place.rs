//! Canvas extents and presentation transforms, computed only at lifecycle transitions.
use super::{LayoutState, PrepareError};
use crate::{
    display::{Item, Prim},
    geom::{Affine, Rect, Vec2},
    motion::entrance_travels,
    state::work,
};

const CONTENT_PADDING: f32 = 24.0;

/// Logical pixels between a placed drawing's extent and its card's edge.
pub const CARD_PAD: f32 = 20.0;

/// The panel behind a drawing, in stage logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardRect(pub Rect);

/// A placement region retaining the actual endpoints of each cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardBand {
    min: [f64; 2],
    max: [f64; 2],
}

impl From<Rect> for CardBand {
    fn from(rect: Rect) -> Self {
        let min = [f64::from(rect.origin.x), f64::from(rect.origin.y)];
        Self {
            min,
            max: [
                min[0] + f64::from(rect.size.x),
                min[1] + f64::from(rect.size.y),
            ],
        }
    }
}

impl CardBand {
    /// Whether both axes have room.
    pub fn has_area(self) -> bool {
        self.min[0] < self.max[0] && self.min[1] < self.max[1]
    }

    /// Whether the interiors overlap, without rounding either endpoint.
    pub fn intersects(self, other: Self) -> bool {
        self.min[0] < other.max[0]
            && other.min[0] < self.max[0]
            && self.min[1] < other.max[1]
            && other.min[1] < self.max[1]
    }

    /// The four free regions, below, above, left, then right.
    pub fn around(self, occupied: Self) -> [Self; 4] {
        let [x, y] = self.min;
        let [right, bottom] = self.max;
        let [left, top] = [
            occupied.min[0].max(x).min(right),
            occupied.min[1].max(y).min(bottom),
        ];
        let occupied_right = occupied.max[0].max(x).min(right);
        let occupied_bottom = occupied.max[1].max(y).min(bottom);
        [
            Self {
                min: [x, occupied_bottom],
                max: self.max,
            },
            Self {
                min: self.min,
                max: [right, top],
            },
            Self {
                min: self.min,
                max: [left, bottom],
            },
            Self {
                min: [occupied_right, y],
                max: self.max,
            },
        ]
    }
}

/// Where a staged drawing's ink goes, and the card that holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// Maps the fit extent into the stage, inset by the pad.
    pub transform: Affine,
    /// The placed extent plus the pad; it lies inside the stage.
    pub card: CardRect,
}

/// Fits a scene extent, with its card's pad, into a host-selected box without changing its
/// layout.
pub fn place(extent: Rect, stage: Rect, max_scale: f32) -> Placed {
    let stage = stage.into();
    project_card(extent, stage, max_scale, stage).0
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "project the fitted scale and shared edges once into stage coordinates"
)]
fn project(value: f64) -> f32 {
    value as f32
}

struct Axis {
    min: f64,
    max: f64,
    size: f32,
    fits: bool,
}

fn centered_axis(min: f64, max: f64, length: f64) -> Axis {
    let origin = project(min);
    let end = project(max);
    let from_start = project(min + length);
    let from_end = project(max - length);
    if from_start >= end || from_end <= origin {
        return Axis {
            min,
            max,
            size: inside_span(origin, end),
            fits: from_start <= end || from_end >= origin,
        };
    }
    let inset = (max - min - length) * 0.5;
    let min = min + inset;
    let max = max - inset;
    let low = project(min);
    let high = project(max);
    let size = project(length);
    Axis {
        min,
        max,
        size: if (low + size).to_bits() == high.to_bits() {
            size
        } else {
            inside_span(low, high)
        },
        fits: true,
    }
}

fn inside_span(low: f32, high: f32) -> f32 {
    let span = high - low;
    if low + span > high {
        span.next_down()
    } else {
        span
    }
}

fn project_card(
    extent: Rect,
    stage: CardBand,
    max_scale: f32,
    band: CardBand,
) -> (Placed, CardBand, bool) {
    let max_scale = f64::from(max_scale);
    let pad = 2.0 * f64::from(CARD_PAD);
    let fit = |available: f64, length: f32| {
        if length <= 0.0 {
            return max_scale;
        }
        // Even the small-display fallback leaves one pixel for ink before spending any on padding.
        (available - pad).max(available.min(1.0)) / f64::from(length)
    };
    let [width, height] = [stage.max[0] - stage.min[0], stage.max[1] - stage.min[1]];
    let scale = fit(width, extent.size.x)
        .min(fit(height, extent.size.y))
        .min(max_scale);
    let padded = |length: f32, limit: f64| (f64::from(length) * scale + pad).min(limit);
    let x = centered_axis(band.min[0], band.max[0], padded(extent.size.x, width));
    let y = centered_axis(band.min[1], band.max[1], padded(extent.size.y, height));
    let center = Vec2::new(
        project(f64::midpoint(band.min[0], band.max[0])),
        project(f64::midpoint(band.min[1], band.max[1])),
    );
    let scale = project(scale);
    let placed = Placed {
        transform: Affine::pose(scale, 0.0, center - extent.center() * scale),
        card: CardRect(Rect {
            origin: Vec2::new(project(x.min), project(y.min)),
            size: Vec2::new(x.size, y.size),
        }),
    };
    (
        placed,
        CardBand {
            min: [x.min, y.min],
            max: [x.max, y.max],
        },
        x.fits && y.fits,
    )
}

impl LayoutState {
    /// Centers the full-stage fit in a band if both padded axes fit at that scale.
    pub fn place_in_band(&self, stage: Rect, band: CardBand) -> Option<Placed> {
        let (placed, _, fits) = self.project_in_band(stage.into(), band);
        fits.then_some(placed)
    }

    pub(crate) fn project_in_band(
        &self,
        stage: CardBand,
        band: CardBand,
    ) -> (Placed, CardBand, bool) {
        project_card(self.fit_extent(), stage, self.presentation_scale(), band)
    }

    /// Maximum presentation scale the prepared geometry and paint envelope can support.
    pub fn presentation_scale(&self) -> f32 {
        self.presentation_scale
    }

    /// Canvas or growing world-space content bounds used for presentation.
    pub fn fit_extent(&self) -> Rect {
        let Some(content) = self.content else {
            return self.canvas;
        };
        if self.declared_canvas {
            self.canvas.union(content)
        } else if content.size.x <= 0.0 || content.size.y <= 0.0 {
            self.canvas
        } else {
            Rect {
                origin: content.origin - Vec2::new(CONTENT_PADDING, CONTENT_PADDING),
                size: content.size + Vec2::new(2.0 * CONTENT_PADDING, 2.0 * CONTENT_PADDING),
            }
        }
    }

    /// The part of `card`, the card of the whole fit extent at `scale`, that holds all the drawing
    /// can show: a declared canvas sizes the fit, but its empty edges get no card. A stroke wider
    /// than the pad keeps its whole width inside, and ink that travels keeps the whole card.
    pub(crate) fn drawn_card(&self, card: CardRect, scale: f32) -> CardRect {
        let Some(content) = self.content.filter(|_| self.declared_canvas) else {
            return card;
        };
        let (extent, to) = (self.fit_extent(), card.0.max());
        let spill = (self.spill * scale - CARD_PAD).max(0.0);
        let before = (content.origin - extent.origin) * scale;
        let after = (extent.max() - content.max()) * scale;
        let axis = |from: f32, size: f32, to: f32, before: f32, after: f32| {
            let [before, after] = [before, after].map(|empty| (empty - spill).max(0.0));
            if before <= 0.0 && after <= 0.0 {
                return (from, size);
            }
            let from = from + before;
            (from, inside_span(from, to - after))
        };
        let Rect { origin, size } = card.0;
        let (x, width) = axis(origin.x, size.x, to.x, before.x, after.x);
        let (y, height) = axis(origin.y, size.y, to.y, before.y, after.y);
        CardRect(Rect {
            origin: Vec2::new(x, y),
            size: Vec2::new(width, height),
        })
    }

    pub(super) fn grow_content(&mut self) -> Result<(), PrepareError> {
        for object in self.objects.values() {
            let travels = work::entrance(&object.source).is_some_and(entrance_travels)
                || object
                    .motion
                    .iter()
                    .flat_map(|motion| motion.keys())
                    .any(|property| !matches!(*property, "opacity" | "draw" | "color"));
            if travels {
                self.spill = f32::INFINITY;
            }
            if object.item.primitives.is_empty() {
                continue;
            }
            let resting = self.resting_transform(object.item.handle)?;
            let scale = resting.0[0].hypot(resting.0[1]);
            for primitive in &*object.item.primitives {
                self.spill = self.spill.max(primitive.stroke_reach() * scale);
            }
            let bounds = resting.bounds(local_bounds(&object.item)?);
            self.content = Some(self.content.map_or(bounds, |content| content.union(bounds)));
        }
        Ok(())
    }
}

pub(super) fn local_bounds(item: &Item) -> Result<Rect, PrepareError> {
    let mut bounds = item.bounds;
    for primitive in &*item.primitives {
        match primitive {
            Prim::Rect { rect, .. } => bounds = bounds.union(*rect),
            Prim::Line { points, .. } | Prim::Fill { points, .. } => {
                bounds = bounds.union(super::primitives::point_bounds(points)?);
            }
            Prim::Text { .. } => {}
        }
    }
    Ok(bounds)
}
