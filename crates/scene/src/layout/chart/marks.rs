//! The labelled points of a chart's series: a dot on each, and its words in the nearest clear spot.
use super::{Basis, Drawing, color};
use crate::{
    display::{Prim, TextStyle},
    geom::{Rect, Vec2},
    layout::{
        PrepareError,
        primitives::Build,
        screen::{meets, surrounds},
    },
    record::{Align, Series},
};
use std::sync::Arc;

const RADIUS: f32 = 5.0;
/// Room between words and any other ink, half a line's width included.
const CLEAR: f32 = 3.0;
/// Room between a dot and its words, nearest first.
const GAPS: [f32; 3] = [4.0, 10.0, 18.0];
/// Above, below, right, left, then the corners.
const SIDES: [[f32; 2]; 8] = [
    [0.0, -1.0],
    [0.0, 1.0],
    [1.0, 0.0],
    [-1.0, 0.0],
    [1.0, -1.0],
    [-1.0, -1.0],
    [1.0, 1.0],
    [-1.0, 1.0],
];

/// Adds each series' labelled points to its drawing. A point outside the plot is left out, and
/// words with no spot inside it clear of every line, dot and other words leave only their dot.
/// Of the clear spots, words take one with no line between them and their dot, then one off the
/// grid lines, then the nearest.
// shortcut: a detached series places its words without its siblings', until detached charts refit.
pub(super) fn draw(
    parts: &[(&Series, &Basis)],
    drawings: &mut [Drawing],
    build: &mut Build<'_>,
) -> Result<(), PrepareError> {
    let mut points = Vec::new();
    for (index, (series, basis)) in parts.iter().enumerate() {
        for (x, y, words) in series.marks.iter() {
            let at = basis.plot.position(x.get(), y.get());
            if at.iter().all(|at| (0.0..=1.0).contains(at)) {
                let at = basis.plot.canvas(at);
                let dot = Rect::centered(at, Vec2::new(RADIUS * 2.0, RADIUS * 2.0));
                let paint = color(series, basis.palette, build);
                drawings[index].rect(dot, RADIUS, paint);
                points.push((index, at, words));
            }
        }
    }
    if points.is_empty() {
        return Ok(());
    }
    let mut taken = Vec::new();
    let mut lines = Vec::new();
    for prim in drawings.iter().flat_map(|drawing| &drawing.output) {
        match prim {
            Prim::Rect { rect, .. } => taken.push(*rect),
            Prim::Line { points, .. } => lines.push(Arc::clone(points)),
            Prim::Fill { .. } | Prim::Text { .. } => {}
        }
    }
    let plot = &parts[0].1.plot;
    let frame = plot.frame;
    let level = |tick| plot.at(0.0, plot.y.value(tick)).y;
    let grid: Vec<f32> = plot.y.ticks().into_iter().map(level).collect();
    let style = TextStyle {
        size: build.theme.font_size * 0.8,
        bold: false,
    };
    let width = (frame.size.x * 0.5).max(1.0);
    for (index, at, words) in points {
        build.check_cancel()?;
        let size = build.measure(words, style, Some(width))?;
        let spots = GAPS.iter().flat_map(|gap| {
            SIDES.map(|[x, y]| {
                let reach = size * 0.5 + Vec2::new(RADIUS + gap, RADIUS + gap);
                let between = Vec2::new((x.abs() * gap).max(1.0), (y.abs() * gap).max(1.0));
                (
                    Rect::centered(at + Vec2::new(x * reach.x, y * reach.y), size),
                    Rect::centered(at + Vec2::new(x, y) * (RADIUS + gap * 0.5), between),
                )
            })
        });
        let struck = |room: Rect| {
            lines
                .iter()
                .any(|line| line.windows(2).any(|ends| meets(ends[0], ends[1], room)))
        };
        let clear = |(ink, _): &(Rect, Rect)| {
            let room = Rect {
                origin: ink.origin - Vec2::new(CLEAR, CLEAR),
                size: ink.size + Vec2::new(CLEAR * 2.0, CLEAR * 2.0),
            };
            surrounds(frame, *ink)
                && !taken.iter().any(|other| other.intersects(room))
                && !struck(room)
        };
        let flaws = |(ink, between): &(Rect, Rect)| {
            let crossed = grid.iter().any(|y| (ink.origin.y..ink.max().y).contains(y));
            (struck(*between), crossed)
        };
        let Some((ink, _)) = spots.filter(clear).min_by_key(flaws) else {
            continue;
        };
        taken.push(ink);
        drawings[index].output.push(Prim::Text {
            origin: ink.origin,
            text: words.clone(),
            style,
            color: build.theme.fg.into(),
            max_width: Some(width),
            align: Align::Left,
        });
    }
    Ok(())
}
