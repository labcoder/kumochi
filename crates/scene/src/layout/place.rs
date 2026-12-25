//! Canvas extents and presentation transforms, computed only at lifecycle transitions.
use super::{LayoutState, PrepareError, state::Placed as Object};
use crate::{
    display::{Item, Prim},
    geom::{Affine, Rect, Vec2},
    motion::entrance_envelope,
    record::Enter,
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
    /// The most a drawing may be scaled here: infinite for its usual size.
    pub most: f32,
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
            most: f32::INFINITY,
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

    /// The strip along the bottom edge that is just as high as `card`.
    #[must_use]
    pub fn bottom(self, card: Self) -> Self {
        let top = self.max[1] - (card.max[1] - card.min[1]);
        Self {
            min: [self.min[0], top],
            ..self
        }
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
                ..self
            },
            Self {
                max: [right, top],
                ..self
            },
            Self {
                max: [left, bottom],
                ..self
            },
            Self {
                min: [occupied_right, y],
                ..self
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
    let max_scale = f64::from(max_scale.min(band.most));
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
            ..band
        },
        x.fits && y.fits,
    )
}

/// What a drawing's fit holds, and the largest scale that can draw it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Room {
    content: Rect,
    scale: f32,
}

impl Room {
    pub(crate) fn joined(self, other: Self) -> Self {
        Self {
            content: self.content.union(other.content),
            scale: self.scale.min(other.scale),
        }
    }

    /// This room grown evenly about its center until it holds `other`, so its place stays.
    pub(crate) fn spread(self, other: Self) -> Self {
        let all = self.joined(other);
        let mirrored = Rect {
            origin: self.content.center() * 2.0 - all.content.max(),
            ..all.content
        };
        Self {
            content: all.content.union(mirrored),
            ..all
        }
    }
}

impl LayoutState {
    /// What this layout's fit holds: none for a declared canvas or with nothing drawn.
    pub(crate) fn fit_room(&self) -> Option<Room> {
        let content = self.content.filter(|_| !self.declared_canvas)?;
        let scale = self.presentation_scale;
        Some(self.room.unwrap_or(Room { content, scale }))
    }

    /// Centers the full-stage fit in a band if both padded axes fit at that scale.
    pub fn place_in_band(&self, stage: Rect, band: CardBand) -> Option<Placed> {
        let (placed, _, fits) = self.project_in_band(self.room, stage.into(), band);
        fits.then_some(placed)
    }

    /// `band` limited to the largest scale at which the whole drawing fits it with its pad, if it
    /// does at any.
    pub fn fitted(&self, stage: Rect, mut band: CardBand) -> Option<CardBand> {
        band.most = self.project_in_band(self.room, band, band).0.transform.0[0];
        if self.place_in_band(stage, band).is_none() {
            band.most = band.most.next_down();
        }
        self.place_in_band(stage, band).map(|_| band)
    }

    /// The smallest size the words drawn ever have once they are in, before the presentation
    /// scale: infinite for none.
    pub fn smallest_words(&self) -> f32 {
        let sizes = self.objects.values().map(|object| {
            let words = object
                .item
                .primitives
                .iter()
                .map(|primitive| match primitive {
                    Prim::Text { style, .. } => style.size,
                    _ => f32::INFINITY,
                });
            let mut size = words.fold(f32::INFINITY, f32::min);
            let mut next = size.is_finite().then_some(object);
            while let Some(object) = next {
                let [a, b, ..] = object.item.transform.0;
                let motion = object.motion.as_ref().and_then(|all| all.get("scale"));
                let rest = object.rest.scale;
                size *= a.hypot(b) * motion.map_or(rest, |scale| scale.min[0].min(rest));
                let parent = object.item.parent.and_then(|id| self.handles.get(&id));
                next = parent.and_then(|id| self.objects.get(id));
            }
            size
        });
        sizes.fold(f32::INFINITY, f32::min)
    }

    /// The card round what is drawn once [`Self::place_in_band`] puts it in a band.
    pub fn card_in_band(&self, stage: Rect, band: CardBand) -> Option<CardRect> {
        let placed = self.place_in_band(stage, band)?;
        Some(self.drawn_card(self.room, placed.card, placed.transform.0[0]))
    }

    pub(crate) fn project_in_band(
        &self,
        room: Option<Room>,
        stage: CardBand,
        band: CardBand,
    ) -> (Placed, CardBand, bool) {
        let scale = room.map_or(self.presentation_scale, |room| room.scale);
        project_card(self.extent(room), stage, scale, band)
    }

    /// Maximum presentation scale the prepared geometry and paint envelope can support.
    pub fn presentation_scale(&self) -> f32 {
        self.presentation_scale
    }

    /// Canvas or growing world-space content bounds used for presentation.
    pub fn fit_extent(&self) -> Rect {
        self.extent(self.room)
    }

    fn extent(&self, room: Option<Room>) -> Rect {
        let Some(content) = room.map(|room| room.content).or(self.content) else {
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

    /// The part of `card`, the card of the whole fit extent at `scale`, that holds what is drawn
    /// with its pad, and everywhere its ink can reach: a declared canvas or the room for steps not
    /// shown yet sizes the fit, but its empty edges get no card.
    pub(crate) fn drawn_card(&self, room: Option<Room>, card: CardRect, scale: f32) -> CardRect {
        let content = match self.content.zip(self.reach) {
            Some((content, reach)) if self.declared_canvas => {
                content.union(grown(reach, -CARD_PAD / scale))
            }
            Some(_) if room.is_some() => self.extent(None),
            _ => return card,
        };
        let (extent, to) = (self.extent(room), card.0.max());
        let before = (content.origin - extent.origin) * scale;
        let after = (extent.max() - content.max()) * scale;
        let axis = |from: f32, size: f32, to: f32, before: f32, after: f32| {
            if before <= 0.0 && after <= 0.0 {
                return (from, size);
            }
            let from = from + before.max(0.0);
            (from, inside_span(from, to - after.max(0.0)))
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
        for object in self
            .objects
            .values()
            .filter(|object| !object.item.primitives.is_empty())
        {
            let (handle, local) = (object.item.handle, local_bounds(&object.item)?);
            let bounds = self.resting_transform(handle)?.bounds(local);
            let ink = object.item.primitives.iter().map(Prim::reach);
            let ink = grown(local, ink.fold(0.0, f32::max));
            let ink = self.lineage(handle)?.into_iter().fold(ink, swept);
            self.content = Some(self.content.map_or(bounds, |content| content.union(bounds)));
            self.reach = Some(self.reach.map_or(ink, |reach| reach.union(ink)));
        }
        Ok(())
    }
}

fn grown(rect: Rect, by: f32) -> Rect {
    Rect {
        origin: rect.origin - Vec2::new(by, by),
        size: rect.size + Vec2::new(by, by) * 2.0,
    }
}

/// Everywhere `ink`, in `object`'s own space, can paint in its parent's: at each size and place
/// its entrance gives it, then at each pose its tracks and glides do.
fn swept(ink: Rect, object: &Object) -> Rect {
    let enter = work::entrance(&object.source).unwrap_or(Enter::None);
    let (least, most, offset) = entrance_envelope(enter);
    let pivot = object.item.bounds.center();
    let ink = [(least, 0.0), (most, 0.0), (most, offset)]
        .map(|(scale, y)| Affine::pose(scale, 0.0, pivot - pivot * scale + Vec2::new(0.0, y)))
        .map(|entering| entering.bounds(ink));
    let ink = ink[0].union(ink[1]).union(ink[2]);
    let span = |property, axis: usize, rest: f32| {
        let motion = object.motion.as_ref().and_then(|all| all.get(property));
        motion.map_or([rest; 2], |all| {
            [all.min[axis].min(rest), all.max[axis].max(rest)]
        })
    };
    let rest = object.rest;
    let scales = span("scale", 0, rest.scale);
    let [from, to] = span("rotate", 0, rest.rotate);
    // Sampled at least every 15 degrees, with a bulge that keeps each arc inside its samples.
    let turn = (to - from).min(360.0) / 24.0;
    let bulge = (turn * 0.5).to_radians().cos().recip();
    let samples = if turn > 0.0 { 24_u8 } else { 0 };
    let posed = (0..=samples).fold(None, |posed: Option<Rect>, sample| {
        let angle = (from + turn * f32::from(sample)).to_radians();
        let [least, most] = [scales[0], scales[1] * bulge]
            .map(|scale| Affine::pose(scale, angle, Vec2::default()).bounds(ink));
        let both = least.union(most);
        Some(posed.map_or(both, |posed| posed.union(both)))
    });
    let posed = posed.unwrap_or(ink);
    let (x, y) = (span("x", 0, rest.x), span("y", 0, rest.y));
    let (across, down) = (span("pos", 0, rest.pos.x), span("pos", 1, rest.pos.y));
    let [low, high] = [0, 1].map(|end| Vec2::new(across[end] + x[end], down[end] + y[end]));
    object.item.transform.bounds(Rect {
        origin: posed.origin + low,
        size: posed.size + (high - low),
    })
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
