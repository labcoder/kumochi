//! Canvas extents and presentation transforms, computed only at lifecycle transitions.
use super::{LayoutState, PrepareError};
use crate::{
    display::{Item, Prim},
    geom::{Affine, Rect, Vec2},
};

const CONTENT_PADDING: f32 = 24.0;

/// Logical pixels between a placed drawing's extent and its card's edge.
pub const CARD_PAD: f32 = 20.0;

/// The panel behind a staged drawing: its placed extent plus [`CARD_PAD`] on each side, in the
/// stage's logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardRect(pub Rect);

impl CardRect {
    /// The card around a placed extent.
    pub fn around(placed: Rect) -> Self {
        let pad = Vec2::new(CARD_PAD, CARD_PAD);
        Self(Rect {
            origin: placed.origin - pad,
            size: placed.size + pad * 2.0,
        })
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
    let transform = if extent.size.x <= 0.0 || extent.size.y <= 0.0 {
        Affine::default()
    } else {
        let inner = |axis: f32| (axis - 2.0 * CARD_PAD).max(0.0);
        let scale = (inner(stage.size.x) / extent.size.x)
            .min(inner(stage.size.y) / extent.size.y)
            .min(max_scale);
        Affine::pose(scale, 0.0, stage.center() - extent.center() * scale)
    };
    Placed {
        transform,
        card: CardRect::around(transform.bounds(extent)),
    }
}

impl LayoutState {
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

    pub(super) fn grow_content(&mut self) -> Result<(), PrepareError> {
        for object in self
            .objects
            .values()
            .filter(|object| !object.item.primitives.is_empty())
        {
            let bounds = self
                .resting_transform(object.item.handle)?
                .bounds(local_bounds(&object.item)?);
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
