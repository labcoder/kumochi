use lyon::{
    math::point,
    path::Polygon,
    tessellation::{
        BuffersBuilder, FillOptions, StrokeOptions, StrokeTessellator, StrokeVertex, VertexBuffers,
    },
};

use super::{DASH, Prim};
use crate::geom::Vec2;

impl Prim {
    /// Tests a fully drawn stroke using the painter's join, cap and miter defaults.
    /// `None` means the stroke could cover the point but its dash distance was not proved.
    pub fn stroke_at(&self, at: Vec2, phase: f32) -> Option<bool> {
        let Self::Line {
            points,
            closed,
            width,
            dashed,
            ..
        } = self
        else {
            return Some(false);
        };
        let reach = width * StrokeOptions::DEFAULT_MITER_LIMIT * 0.5;
        if points.len() < 2
            || [|p: Vec2| p.x, |p: Vec2| p.y].into_iter().any(|axis| {
                points.iter().all(|&p| axis(p) - reach > axis(at))
                    || points.iter().all(|&p| axis(p) + reach < axis(at))
            })
        {
            return Some(false);
        }
        let points: Vec<_> = points.iter().map(|p| point(p.x, p.y)).collect();
        let tolerance = FillOptions::DEFAULT_TOLERANCE;
        let options = StrokeOptions::default()
            .with_tolerance(tolerance)
            .with_line_width(*width);
        let mut mesh = VertexBuffers::<_, u16>::new();
        StrokeTessellator::new()
            .tessellate_polygon(
                Polygon {
                    points: &points,
                    closed: *closed,
                },
                &options,
                &mut BuffersBuilder::new(&mut mesh, |vertex: StrokeVertex<'_, '_>| {
                    let p = vertex.position();
                    (Vec2::new(p.x, p.y), vertex.advancement())
                }),
            )
            .ok()?;
        let merge = (tolerance * tolerance * 0.5)
            .min(width * width * 0.05)
            .max(1e-8);
        let merged = *dashed
            && points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .take(points.len() - usize::from(!closed))
                .any(|(a, b)| (*b - *a).square_length() < merge);
        let end = mesh
            .vertices
            .iter()
            .map(|(_, distance)| *distance)
            .fold(0.0, f32::max);
        let mut uncertain = false;
        for tri in mesh.indices.chunks_exact(3) {
            let vertex = |n| mesh.vertices[usize::from(n)];
            let [(a, la), (b, lb), (c, lc)] = [vertex(tri[0]), vertex(tri[1]), vertex(tri[2])];
            let ab = b - a;
            let ac = c - a;
            let ap = at - a;
            let cross = |p: Vec2, q: Vec2| p.x * q.y - p.y * q.x;
            let area = cross(ab, ac);
            if area.abs() <= f32::EPSILON {
                continue;
            }
            let u = cross(ap, ac) / area;
            let v = cross(ab, ap) / area;
            if u < 0.0 || v < 0.0 || u + v > 1.0 {
                continue;
            }
            if !dashed {
                return Some(true);
            }
            if merged || *closed && la.min(lb).min(lc) <= 0.0 && la.max(lb).max(lc) > end * 0.5 {
                uncertain = true;
                continue;
            }
            let distance = la + u * (lb - la) + v * (lc - la);
            if (distance + phase).rem_euclid(DASH[0] + DASH[1]) < DASH[0] {
                return Some(true);
            }
        }
        (!uncertain).then_some(false)
    }
}
