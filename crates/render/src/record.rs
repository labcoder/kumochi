//! Writing one frame into a frame buffer on the owner thread: arithmetic into reserved
//! buffers and a binary search per item, so it never allocates, waits or locks.

use std::time::Instant;

use kumochi_protocol::message::SceneId;
use kumochi_scene::{
    Frame,
    display::{Paint, corner_segments},
    layout::CardRect,
    theme::{PLATE_LINE_OPACITY, PLATE_OPACITY},
};
use kumochi_shell_core::presenter::{Backing, SceneCache};

use crate::{
    cache::RenderCache,
    input::color,
    stage::{Card, Carded, Failure, FrameBuf, Record, index},
};

/// Lists `frame` in `buf` as a picture of `scene` under `hold`, a frozen picture's deadline,
/// with `backing` under it and its card `card`, backed or not: one record per paint item, in
/// [`Frame::paint_items`] order, so every object's geometry before any edge label. Returns
/// whether it listed a picture; a frame with nothing to paint is left out.
///
/// # Errors
/// [`Failure::Stale`] for a cache that isn't this renderer's, was staged from another view, or
/// lacks an item's object; [`Failure::Build`] past the reserved pictures or records. `buf` is
/// then as it was.
pub fn record(
    buf: &mut FrameBuf,
    scene: SceneId,
    hold: Option<Instant>,
    backing: Option<Backing>,
    card: Option<CardRect>,
    frame: &Frame,
    cache: &mut dyn SceneCache,
) -> Result<bool, Failure> {
    let Some(generation) = frame.generation() else {
        return Ok(false);
    };
    let cache = RenderCache::bound(cache, generation)?;
    let sources = cache.sources();
    let backing = backing.and_then(|backing| plate(backing, frame));
    let card = card.map(|card| Carded {
        card: [
            card.0.origin.x,
            card.0.origin.y,
            card.0.size.x,
            card.0.size.y,
        ],
        backing,
    });
    buf.picture(
        scene,
        cache.id(),
        hold,
        card,
        frame.screen_scale(),
        |records| {
            for (item, first, prims) in frame.paint_items() {
                let object = sources
                    .binary_search_by_key(&item.handle, |source| source.0)
                    .map_err(|_| Failure::Stale)?;
                records.push(Record {
                    object: index(object)?,
                    first: index(first)?,
                    count: index(prims.len())?,
                    transform: item.transform.0,
                    opacity: item.opacity,
                    draw: item.draw,
                    color: item.color.map(color),
                    flow: item.flow,
                    paint_scale: item.paint_scale,
                })?;
            }
            Ok(())
        },
    )
}

/// The card `backing` draws under `frame`, faded with the most visible ink its diagram has: none
/// while every diagram item is still invisible, then the backing's own opacity as they come in.
/// Unrelated art listed beside the diagram neither earns nor holds the card.
fn plate(backing: Backing, frame: &Frame) -> Option<Card> {
    let peak = frame
        .paint_items()
        .filter(|(item, ..)| item.diagram)
        .map(|(item, ..)| (item.opacity * item.draw.clamp(0.0, 1.0)).clamp(0.0, 1.0))
        .fold(0.0, f32::max);
    if peak <= 0.0 {
        return None;
    }
    let [color, line] = [
        (backing.surface, PLATE_OPACITY),
        (backing.line, PLATE_LINE_OPACITY),
    ]
    .map(|(rgb, opacity)| color(Paint::from(rgb).faded(opacity * peak)));
    Some(Card {
        rect: [
            backing.card.0.origin.x,
            backing.card.0.origin.y,
            backing.card.0.size.x,
            backing.card.0.size.y,
        ],
        radius: backing.radius,
        segments: u32::try_from(corner_segments(f64::from(backing.radius))).unwrap_or(u32::MAX),
        color,
        line,
    })
}
