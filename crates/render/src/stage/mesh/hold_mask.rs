//! Analytic hold-mask geometry in the stage's reserved mesh buffers.

use super::{HOLD_LINE, Layer, Mesh, Piece, Vertex};
use crate::{
    limits::{LINE_INDICES, LINE_PIECES, LINE_VERTICES, ROUND_POINTS, ROUND_WIDTH},
    stage::{Color, Failure, GeometryId, index},
};

const VERTICES_PER_PAIR: usize = 16;
const INDICES_PER_PAIR: usize = 36;
const _: () = assert!(
    VERTICES_PER_PAIR * (ROUND_POINTS - 1) <= LINE_VERTICES
        && INDICES_PER_PAIR * (ROUND_POINTS - 1) <= LINE_INDICES
        && HOLD_LINE.len() == LINE_PIECES,
    "the analytic core and edge fit the existing hold slot"
);

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "not submitted by the stage yet")
)]
impl Mesh {
    /// Replaces the mesh with a core-first hold mask, without finishing picture geometry.
    /// Each pair contributes a strip and two cap quads per layer. Their vertices carry the
    /// longitudinal and lateral offsets and the corresponding point's birth in milliseconds.
    ///
    /// # Errors
    /// [`Failure::Build`] for nonfinite geometry, mismatched births, or input that doesn't fit
    /// the width, point, or mesh limits. The mask is empty after refusal.
    pub(crate) fn hold_mask(
        &mut self,
        points: &[[f32; 2]],
        born: &[u32],
        width: f32,
    ) -> Result<(), Failure> {
        self.begin(GeometryId(u64::MAX));
        self.cancel();
        if points.len() != born.len()
            || points.len() > ROUND_POINTS
            || !(0.0..=ROUND_WIDTH).contains(&width)
            || !points.iter().flatten().all(|at| at.is_finite())
        {
            return Err(Failure::Build);
        }
        let pairs = points.len().saturating_sub(1);
        if pairs == 0 || width == 0.0 {
            return Ok(());
        }
        if VERTICES_PER_PAIR * pairs > self.caps.vertices.min(self.vertices.capacity())
            || INDICES_PER_PAIR * pairs > self.caps.indices.min(self.indices.capacity())
            || HOLD_LINE.len() > self.caps.pieces.min(self.pieces.capacity())
        {
            return Err(Failure::Build);
        }
        let result = self.write_hold_mask(points, born, width);
        if result.is_err() {
            self.vertices.clear();
            self.indices.clear();
            self.pieces.clear();
        }
        result
    }

    fn write_hold_mask(
        &mut self,
        points: &[[f32; 2]],
        born: &[u32],
        width: f32,
    ) -> Result<(), Failure> {
        for (rgb, scale) in HOLD_LINE.into_iter().rev() {
            let radius = width * scale * 0.5;
            let piece = self.piece(Piece {
                color: Color { rgb, opacity: 1.0 },
                length: radius,
                dashed: false,
                revealed: false,
                retrace: false,
                layer: Layer::Ink,
            })?;
            for (&[a, b], &[start, end]) in points.array_windows().zip(born.array_windows()) {
                let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
                let length = dx.hypot(dy);
                let (x, y, end) = if length == 0.0 {
                    (1.0, 0.0, start)
                } else if length.is_finite() {
                    (dx / length, dy / length, end)
                } else {
                    return Err(Failure::Build);
                };
                let base = index(self.vertices.len())?;
                for ([px, py], along, birth) in [
                    (a, -radius, start),
                    (a, 0.0, start),
                    (b, 0.0, end),
                    (b, radius, end),
                ] {
                    for skip in [-radius, radius] {
                        self.vertices.push(Vertex {
                            at: [px + x * along - y * skip, py + y * along + x * skip],
                            along,
                            skip,
                            reveal: millis(birth),
                            weight: 1.0,
                            piece,
                        });
                    }
                }
                for first in [base, base + 2, base + 4] {
                    self.indices.extend([0, 1, 2, 2, 1, 3].map(|i| first + i));
                }
            }
        }
        Ok(())
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "mask vertices carry the hold clock in the shader's f32 format"
)]
fn millis(at: u32) -> f32 {
    at as f32
}
