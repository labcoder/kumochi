//! Round lines, painted as the brain paints a hold's pointer path: a capsule per pair.

use super::{allocation, sampled};
use crate::{
    BuildInput, Color, Cursor, Failure, GeometryId, Mesh, Shape, fixture,
    limits::{ROUND_INDICES, ROUND_POINTS, ROUND_VERTICES, ROUND_WIDTH, TESSELLATOR_BYTES},
};

const PINK: Color = Color {
    rgb: 0x00FF_1493,
    opacity: 1.0,
};

/// One round line, open, built alone into a fresh mesh.
fn round(points: &[[f32; 2]], width: f32) -> Result<Mesh, Failure> {
    let (mut input, mut mesh) = (BuildInput::new(), Mesh::new());
    let id = GeometryId(1);
    input.begin(id, Cursor::START, None)?;
    input.object()?;
    let points = input.push_points(points.iter().copied())?;
    input.shape(Shape::Line {
        points,
        closed: false,
        color: PINK,
        width,
        dashed: false,
        round: true,
        halo: false,
    })?;
    input.end(None)?;
    mesh.begin(id);
    mesh.extend(&input)?;
    mesh.finish()?;
    Ok(mesh)
}

/// 2,048 points a pixel apart, turning a quarter left, then right, at every point.
fn staircase() -> Vec<[f32; 2]> {
    (0..ROUND_POINTS)
        .scan([0.0_f32, 0.0], |at, n| {
            let here = *at;
            at[n % 2] += 1.0;
            Some(here)
        })
        .collect()
}

fn covered(mesh: &Mesh, at: [f32; 2]) -> bool {
    !sampled(mesh, 0, at).is_empty()
}

/// How far the farthest vertex lies from the polyline `points`.
fn reach(mesh: &Mesh, points: &[[f32; 2]]) -> f64 {
    let distance = |p: [f32; 2], [a, b]: [[f32; 2]; 2]| {
        let [p, a, b] = [p, a, b].map(|v| v.map(f64::from));
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
        let square = dx * dx + dy * dy;
        let t = if square > 0.0 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / square).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
    };
    mesh.vertices()
        .iter()
        .map(|vertex| {
            points
                .windows(2)
                .map(|pair| distance(vertex.at, [pair[0], pair[1]]))
                .fold(f64::INFINITY, f64::min)
        })
        .fold(0.0, f64::max)
}

/// The shell keeps 2,048 points; at an 8K display's width a path turning back at every point
/// stays within the bound the mesh reserves, and one point more, or a wider line, is refused.
/// Mutation: an off-by-one in the point check.
#[test]
fn the_longest_widest_round_line_fits_its_bound_and_one_point_more_is_refused() {
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "small whole numbers"
    )]
    let zigzag: Vec<[f32; 2]> = (0..=ROUND_POINTS)
        .map(|at| [(at % 2) as f32 * 100.0, at as f32 * 0.5])
        .collect();
    let mesh = round(&zigzag[..ROUND_POINTS], ROUND_WIDTH).expect("2,048 points at 8K width");
    assert!(mesh.vertices().len() <= ROUND_VERTICES, "{mesh:?}");
    assert!(mesh.indices().len() <= ROUND_INDICES, "{mesh:?}");
    assert_eq!(round(&zigzag, ROUND_WIDTH).err(), Some(Failure::Build));
    for width in [ROUND_WIDTH.next_up(), f32::NAN, -1.0] {
        assert_eq!(
            round(&zigzag[..2], width).err(),
            Some(Failure::Build),
            "width {width}"
        );
    }
}

/// lyon also rounds a join's inner side when the turn is at most a quarter and its edges are
/// shorter than the half width allows: a 1-pixel staircase at 8K width, and a path turning
/// exactly back at every point, stay within the bound. Mutation: [`ROUND_INDICES`] below what
/// the staircase needs.
#[test]
fn a_staircase_and_a_turn_back_at_8k_width_stay_within_the_bound() {
    let back = (0..ROUND_POINTS)
        .map(|n| [if n % 2 == 0 { 0.0 } else { 100.0 }, 0.0])
        .collect();
    for (name, points) in [("staircase", staircase()), ("turn-back", back)] {
        let mesh = round(&points, ROUND_WIDTH).expect(name);
        assert!(mesh.vertices().len() <= ROUND_VERTICES, "{name}: {mesh:?}");
        assert!(mesh.indices().len() <= ROUND_INDICES, "{name}: {mesh:?}");
    }
}

/// A hold's line, its edge and core, builds in one mesh of its own, and what lyon keeps after
/// its builds stays within its allowance.
#[test]
fn a_hold_s_line_builds_its_edge_and_core_within_lyons_allowance() {
    let points = staircase();
    let (mut input, mut mesh) = (BuildInput::new(), Mesh::new());
    let ((), _, [allocated, freed]) = allocation::usage(|| {
        for _ in 0..4 {
            input.wipe();
            let id = fixture::round_line(&mut input, &points, ROUND_WIDTH).expect("it copies");
            mesh.begin(id);
            mesh.extend(&input).expect("it builds");
            mesh.finish().expect("in one batch");
        }
    });
    assert_eq!(mesh.pieces().len(), 2, "the edge, then the core");
    let kept = allocated - freed;
    assert!(
        kept <= TESSELLATOR_BYTES,
        "lyon kept {kept} bytes past its allowance of {TESSELLATOR_BYTES}"
    );
}

/// A corner's mesh is the capsules' union within lyon's tolerance: round past each end and
/// round around the corner's outside, never past the stroke's half width. Mutation: butt caps.
#[test]
fn a_round_corner_covers_its_capsules_and_nothing_past_them() {
    let points = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0]];
    let mesh = round(&points, 20.0).expect("a corner");
    // Inside the capsules by twice the tolerance, which a flattened arc's chords may cut.
    let inside = 10.0 - 0.2;
    let diagonal = inside * std::f32::consts::FRAC_1_SQRT_2;
    for at in [
        [-inside, 0.0],
        [100.0, 100.0 + inside],
        [100.0 + diagonal, -diagonal],
        [-diagonal, diagonal],
    ] {
        assert!(covered(&mesh, at), "{at:?} is inside a capsule");
    }
    for at in [[-10.5, 0.0], [100.0, 110.5], [100.0 + 7.5, -7.5]] {
        assert!(!covered(&mesh, at), "{at:?} is outside every capsule");
    }
    assert!(reach(&mesh, &points) <= 10.0 + 1e-3);
}

/// The brain paints pairs: two points at one place paint a disc, and a single point nothing.
#[test]
fn a_repeated_point_paints_a_disc_and_a_single_point_nothing() {
    let single = round(&[[50.0, 50.0]], 20.0).expect("a single point");
    assert_eq!(
        (
            single.vertices().len(),
            single.indices().len(),
            single.pieces().len()
        ),
        (0, 0, 0)
    );
    let points = [[50.0, 50.0], [50.0, 50.0]];
    let disc = round(&points, 20.0).expect("a repeated point");
    assert_eq!(disc.pieces().len(), 1);
    for at in [[50.0, 50.0], [59.8, 50.0], [50.0, 40.2], [43.5, 56.5]] {
        assert!(covered(&disc, at), "{at:?} is on the disc");
    }
    for at in [[60.5, 50.0], [50.0, 39.5], [57.5, 57.5]] {
        assert!(!covered(&disc, at), "{at:?} is off the disc");
    }
    assert!(reach(&disc, &points) <= 10.0 + 1e-3);
}
