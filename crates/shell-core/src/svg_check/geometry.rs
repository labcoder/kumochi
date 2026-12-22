//! Values the renderer reads only as far as their first mistake, and says nothing: path data,
//! points, lists of lengths, transforms and font sizes. They're read here whole, with the parser
//! the renderer uses, so a cut shape stays code instead of drawing short.

use roxmltree::Node;
use svgtypes::{Length, LengthListParser, NumberListParser, PathParser, PathSegment, Transform};

use super::SvgRefusal;

/// The furthest a coordinate, a length or a transform's term may lie from zero. The renderer
/// silently drops a shape whose numbers outgrow an `f32`.
pub const MAX_COORDINATE: f64 = 1_000_000.0;

/// Checks the value of the attribute `name`, when it's one the renderer may cut short.
pub(super) fn attribute(name: &str, value: &str) -> Result<(), SvgRefusal> {
    match name {
        "d" => path(value).map(drop),
        "points" => points(value).map(drop),
        "gradientTransform" | "patternTransform" | "transform" => transform(value),
        "cx" | "cy" | "dx" | "dy" | "fx" | "fy" | "height" | "r" | "rx" | "ry" | "width" | "x"
        | "x1" | "x2" | "y" | "y1" | "y2" => lengths(value).map(drop),
        _ => Ok(()),
    }
}

/// The same for the style property `name`.
pub(super) fn property(name: &str, value: &str) -> Result<(), SvgRefusal> {
    let value = value.trim();
    let sound = match name {
        // One negative dash, `-0` included, and the renderer draws a solid line.
        "stroke-dasharray" if !matches!(value, "none" | "inherit") => lengths(value)?
            .iter()
            .all(|dash| dash.number.is_sign_positive()),
        // Text with no size is skipped.
        "font-size" => value
            .parse::<Length>()
            .map_or(true, |size| size.number > 0.0 && in_range(size.number)),
        "stroke-width" => value
            .parse::<Length>()
            .map_or(true, |width| width.number >= 0.0 && in_range(width.number)),
        _ => true,
    };
    sound.then_some(()).ok_or(SvgRefusal::BadGeometry)
}

/// Whether a shape has no width or no height, so a paint sized by its box paints nothing.
pub(super) fn is_flat(shape: Node<'_, '_>) -> bool {
    let of = |name| shape.attribute(name).unwrap_or_default();
    match shape.tag_name().name() {
        "line" => {
            let side = |name| of(name).parse::<Length>().unwrap_or_default();
            side("x1") == side("x2") || side("y1") == side("y2")
        }
        "path" => path(of("d")).is_ok_and(|points| flat(&points)),
        "polygon" | "polyline" => points(of("points")).is_ok_and(|points| flat(&points)),
        _ => false,
    }
}

/// Whether the points span less than an `f32` tells apart at [`MAX_COORDINATE`], either way.
fn flat(points: &[[f64; 2]]) -> bool {
    [0, 1].into_iter().any(|axis| {
        let side = points.iter().map(|point| point[axis]);
        let (least, most) = side.fold((f64::MAX, f64::MIN), |(least, most), at| {
            (least.min(at), most.max(at))
        });
        most - least < 0.1
    })
}

pub(super) fn in_range(number: f64) -> bool {
    number.abs() <= MAX_COORDINATE
}

/// The end and control points path data gives, absolute, and one on the way along each arc. A
/// curve's implied control point is left out. It reads each command once and expands nothing: the
/// renderer turns one arc into as many curves as its radii ask for, so that waits for the worker.
fn path(data: &str) -> Result<Vec<[f64; 2]>, SvgRefusal> {
    let mut points = Vec::new();
    let (mut at, mut start) = ([0.0; 2], [0.0; 2]);
    for segment in PathParser::from(ascii(data)?) {
        let segment = segment.map_err(|_| SvgRefusal::BadGeometry)?;
        let [left, top] = if segment.is_abs() { [0.0; 2] } else { at };
        let to = |x: f64, y: f64| [left + x, top + y];
        at = match segment {
            PathSegment::MoveTo { x, y, .. } => {
                start = to(x, y);
                start
            }
            PathSegment::LineTo { x, y, .. } | PathSegment::SmoothQuadratic { x, y, .. } => {
                to(x, y)
            }
            PathSegment::HorizontalLineTo { x, .. } => [left + x, at[1]],
            PathSegment::VerticalLineTo { y, .. } => [at[0], top + y],
            PathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
                ..
            } => {
                points.extend([to(x1, y1), to(x2, y2)]);
                to(x, y)
            }
            PathSegment::SmoothCurveTo { x2, y2, x, y, .. } => {
                points.push(to(x2, y2));
                to(x, y)
            }
            PathSegment::Quadratic { x1, y1, x, y, .. } => {
                points.push(to(x1, y1));
                to(x, y)
            }
            PathSegment::EllipticalArc {
                rx,
                ry,
                x_axis_rotation,
                x,
                y,
                ..
            } => {
                if ![rx, ry, x_axis_rotation].into_iter().all(in_range) {
                    return Err(SvgRefusal::BadGeometry);
                }
                points.push(bulge(at, to(x, y), [rx.abs(), ry.abs()]));
                to(x, y)
            }
            PathSegment::ClosePath { .. } => start,
        };
        points.push(at);
    }
    within(points)
}

/// A point as far off the middle of an arc's chord as the arc is sure to reach, whatever its
/// rotation: the ellipse, grown when it's too small for the chord, never bends less than at its
/// flattest. It may be on the wrong side, which doesn't change how flat the arc is.
fn bulge(from: [f64; 2], to: [f64; 2], [rx, ry]: [f64; 2]) -> [f64; 2] {
    let [across, down] = [to[0] - from[0], to[1] - from[1]];
    let (chord, least, most) = (across.hypot(down), rx.min(ry), rx.max(ry));
    if chord == 0.0 || least == 0.0 {
        return to;
    }
    let grown = (chord / (2.0 * least)).max(1.0);
    let off = chord * least / (8.0 * most * most * grown);
    [
        f64::midpoint(from[0], to[0]) - down * off,
        f64::midpoint(from[1], to[1]) + across * off,
    ]
}

/// The points of a `points` list, which must come in pairs.
fn points(list: &str) -> Result<Vec<[f64; 2]>, SvgRefusal> {
    let numbers = NumberListParser::from(ascii(list)?)
        .collect::<Result<Vec<f64>, _>>()
        .map_err(|_| SvgRefusal::BadGeometry)?;
    let (pairs, odd) = numbers.as_chunks::<2>();
    if odd.is_empty() {
        within(pairs.to_vec())
    } else {
        Err(SvgRefusal::BadGeometry)
    }
}

fn within(points: Vec<[f64; 2]>) -> Result<Vec<[f64; 2]>, SvgRefusal> {
    if points.iter().flatten().all(|number| in_range(*number)) {
        Ok(points)
    } else {
        Err(SvgRefusal::BadGeometry)
    }
}

fn lengths(list: &str) -> Result<Vec<Length>, SvgRefusal> {
    LengthListParser::from(ascii(list)?)
        .map(|length| length.ok().filter(|length| in_range(length.number)))
        .collect::<Option<_>>()
        .ok_or(SvgRefusal::BadGeometry)
}

/// A transform the renderer can't invert hides a shape and is skipped on a gradient or pattern.
fn transform(list: &str) -> Result<(), SvgRefusal> {
    let Transform { a, b, c, d, e, f } =
        ascii(list)?.parse().map_err(|_| SvgRefusal::BadGeometry)?;
    let least = f64::from(f32::EPSILON);
    let solid = a.hypot(c) > least
        && b.hypot(d) > least
        && (a * d - b * c).abs() > least * a.hypot(b) * c.hypot(d);
    if solid && [a, b, c, d, e, f].into_iter().all(in_range) {
        Ok(())
    } else {
        Err(SvgRefusal::BadGeometry)
    }
}

/// None of these values holds anything else, and the parser steps through bytes.
fn ascii(value: &str) -> Result<&str, SvgRefusal> {
    value
        .is_ascii()
        .then_some(value)
        .ok_or(SvgRefusal::BadGeometry)
}
