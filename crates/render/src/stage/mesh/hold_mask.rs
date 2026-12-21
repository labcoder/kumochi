//! Analytic hold-mask geometry, streamed independently of the picture build.

use super::{Color, Failure, HOLD_LINE, Layer, Piece, Vertex};
use crate::limits::{LINE_INDICES, LINE_PIECES, LINE_VERTICES, ROUND_POINTS, ROUND_WIDTH};

const VERTICES_PER_LAYER_PAIR: usize = 8;
const TRIANGLES: [u32; 18] = [0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5, 4, 5, 6, 6, 5, 7];
const _: () = assert!(
    HOLD_LINE.len() * VERTICES_PER_LAYER_PAIR * (ROUND_POINTS - 1) <= LINE_VERTICES
        && HOLD_LINE.len() * TRIANGLES.len() * (ROUND_POINTS - 1) <= LINE_INDICES
        && HOLD_LINE.len() == LINE_PIECES,
    "the analytic core and edge fit the reserved hold slot"
);

pub(crate) struct HoldMesh<'a> {
    points: &'a [[f32; 2]],
    born: &'a [u32],
    width: f32,
    pairs: usize,
}

impl<'a> HoldMesh<'a> {
    pub(crate) fn new(
        points: &'a [[f32; 2]],
        born: &'a [u32],
        width: f32,
    ) -> Result<Self, Failure> {
        if points.len() != born.len()
            || points.len() > ROUND_POINTS
            || !(0.0..=ROUND_WIDTH).contains(&width)
            || !points.iter().flatten().all(|at| at.is_finite())
            || points.array_windows().any(|[a, b]| {
                let max_delta = f32::MAX / 2.0;
                (b[0] - a[0]).abs() > max_delta || (b[1] - a[1]).abs() > max_delta
            })
        {
            return Err(Failure::Build);
        }
        let pairs = if width > 0.0 {
            points.len().saturating_sub(1)
        } else {
            0
        };
        Ok(Self {
            points,
            born,
            width,
            pairs,
        })
    }

    pub(crate) fn counts(&self) -> [usize; 3] {
        let pairs = self.pairs * HOLD_LINE.len();
        [
            pairs * VERTICES_PER_LAYER_PAIR,
            pairs * TRIANGLES.len(),
            HOLD_LINE.len(),
        ]
    }

    pub(crate) fn vertices(&self) -> impl Iterator<Item = Vertex> + '_ {
        let pairs = self
            .points
            .array_windows()
            .zip(self.born.array_windows())
            .take(self.pairs);
        self.pieces().enumerate().flat_map(move |(piece, layer)| {
            let piece = u32::try_from(piece).expect("two hold layers");
            pairs.clone().flat_map(move |(&[a, b], &[start, end])| {
                segment(a, b, start, end, layer.length, piece)
            })
        })
    }

    pub(crate) fn indices(&self) -> impl Iterator<Item = u32> {
        (0..self.pairs * HOLD_LINE.len()).flat_map(|pair| {
            let base = u32::try_from(pair * VERTICES_PER_LAYER_PAIR).expect("bounded hold mesh");
            TRIANGLES.map(|index| base + index)
        })
    }

    pub(crate) fn pieces(&self) -> impl Iterator<Item = Piece> {
        let width = self.width;
        HOLD_LINE.into_iter().rev().map(move |(rgb, scale)| Piece {
            color: Color { rgb, opacity: 1.0 },
            length: width * scale * 0.5,
            dashed: false,
            revealed: false,
            retrace: false,
            layer: Layer::Ink,
        })
    }
}

fn segment(a: [f32; 2], b: [f32; 2], start: u32, end: u32, radius: f32, piece: u32) -> [Vertex; 8] {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    let length = dx.hypot(dy);
    let (x, y, end) = if length == 0.0 {
        (1.0, 0.0, start)
    } else {
        (dx / length, dy / length, end)
    };
    let endpoints = [
        (a, -radius, start),
        (a, 0.0, start),
        (b, 0.0, end),
        (b, radius, end),
    ];
    std::array::from_fn(|i| {
        let ([px, py], along, birth) = endpoints[i / 2];
        let skip = [-radius, radius][i % 2];
        Vertex {
            at: [px + x * along - y * skip, py + y * along + x * skip],
            along,
            skip,
            reveal: millis(birth),
            weight: 1.0,
            piece,
        }
    })
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "mask vertices carry the hold clock in the shader's f32 format"
)]
fn millis(at: u32) -> f32 {
    at as f32
}

#[cfg(test)]
impl super::Mesh {
    pub(crate) fn hold_mask(
        &mut self,
        points: &[[f32; 2]],
        born: &[u32],
        width: f32,
    ) -> Result<(), Failure> {
        self.begin(super::GeometryId(u64::MAX));
        self.cancel();
        let mesh = HoldMesh::new(points, born, width)?;
        let [vertices, indices, pieces] = mesh.counts();
        if indices == 0 {
            return Ok(());
        }
        if vertices > self.caps.vertices.min(self.vertices.capacity())
            || indices > self.caps.indices.min(self.indices.capacity())
            || pieces > self.caps.pieces.min(self.pieces.capacity())
        {
            return Err(Failure::Build);
        }
        self.vertices.extend(mesh.vertices());
        self.indices.extend(mesh.indices());
        self.pieces.extend(mesh.pieces());
        Ok(())
    }
}
