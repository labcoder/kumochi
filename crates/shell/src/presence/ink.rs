//! A screen hold's pointer line: where the pointer goes while the keys are down, read on every
//! frame and stroked in the drawing overlay as the picture will show it. The brain paints the
//! same path on the hold's image (`crates/brain/src/screen/ink.rs`) as one capsule per segment,
//! pink inside a white edge. The colours and widths here are that painter's, the widths mapped
//! back from image pixels to the display, and a test on each side pins the same numbers.
// shortcut: the line shows on the primary display only, so a hold released on another display sends that display with no line, and a line started while no overlay window is open is sized with the dock's display scale; upgrade with the overlay's per-display windows
use gpui_kit::{Path, Pixels, Rgba, rgb};
use kumochi_scene::geom::{Affine, Vec2};
use kumochi_shell_core::voice::line::{CORE, EDGE, PINK, WHITE, shrink};
pub(super) use kumochi_shell_core::voice::line::{Held, Sampler, drawn};

use super::paint_paths::BuildError;
use super::paint_stroke::Scratch;

/// One of the line's two paths and the colour it is painted in.
type Stroke = (Path<Pixels>, Rgba);

/// The line over `points` as two paths in the overlay's logical pixels, the white edge first
/// and the pink core to paint over it; none while there is no segment to draw. `points` are
/// physical pixels from the display's origin, `display` is its physical size and `scale` its
/// physical pixels per logical pixel. Each path is one allocation, handed to GPUI when painted.
///
/// # Errors
/// [`BuildError::Stroke`] when the line needs more vertices than the stroke scratch holds.
pub(super) fn strokes(
    scratch: &mut Scratch,
    points: &[Vec2],
    display: [u32; 2],
    scale: f32,
) -> Result<Option<[Stroke; 2]>, BuildError> {
    if scale.is_nan() || scale <= 0.0 {
        return Ok(None);
    }
    let shrink = shrink(display);
    let transform = Affine::pose(scale.recip(), 0.0, Vec2::default());
    let mut stroke = |half: f32, [red, green, blue]: [u8; 3]| {
        let path = scratch.capsules(points, 2.0 * half * shrink, transform)?;
        Ok(path.map(|path| (path, rgb(u32::from_be_bytes([0, red, green, blue])))))
    };
    let (Some(edge), Some(core)) = (stroke(EDGE, WHITE)?, stroke(CORE, PINK)?) else {
        return Ok(None);
    };
    Ok(Some([edge, core]))
}

#[cfg(test)]
#[path = "ink_tests.rs"]
mod tests;
