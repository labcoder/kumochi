//! Values the renderer reads only as far as their first mistake, and says nothing: path data,
//! points, lists of lengths, transforms and font sizes. They're read here whole, with the parser
//! the renderer uses, so a cut shape stays code instead of drawing short.

use roxmltree::Node;
use svgtypes::{
    Length, LengthListParser, NumberListParser, SimplePathSegment, SimplifyingPathParser, Transform,
};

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

fn in_range(number: f64) -> bool {
    number.abs() <= MAX_COORDINATE
}

/// Every end and control point of path data, absolute.
fn path(data: &str) -> Result<Vec<[f64; 2]>, SvgRefusal> {
    let mut points = Vec::new();
    for segment in SimplifyingPathParser::from(ascii(data)?) {
        match segment.map_err(|_| SvgRefusal::BadGeometry)? {
            SimplePathSegment::MoveTo { x, y } | SimplePathSegment::LineTo { x, y } => {
                points.push([x, y]);
            }
            SimplePathSegment::Quadratic { x1, y1, x, y } => points.extend([[x1, y1], [x, y]]),
            SimplePathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => points.extend([[x1, y1], [x2, y2], [x, y]]),
            SimplePathSegment::ClosePath => {}
        }
    }
    within(points)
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
    if [a, b, c, d, e, f].into_iter().all(in_range) && a.hypot(c) > least && b.hypot(d) > least {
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
