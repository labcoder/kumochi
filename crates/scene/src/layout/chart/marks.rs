//! The labelled points of a chart's series: a dot on each, and its words in the nearest clear spot.
use super::{Basis, Drawing, color};
use crate::{
    display::{Prim, TextStyle},
    geom::{Rect, Vec2},
    layout::{
        PrepareError,
        primitives::Build,
        screen::{grow, meets, surrounds},
    },
    record::{Align, ChartKind, Series},
};
use std::sync::Arc;

/// A labelled point's own size: a sample's dot is smaller.
const RADIUS: f32 = 5.0;
/// Room between words and any other ink, half a line's width included.
const CLEAR: f32 = 3.0;
/// How far words' plate reaches past them, short of a line that only just clears them.
const PLATE: f32 = 2.0;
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
/// words with no clear spot leave only their dot. Words on an area chart have a plate, since several
/// fills can lie under them.
// shortcut: a detached series places its words without its siblings', until detached charts refit.
pub(super) fn draw(
    parts: &[(&Series, &Basis)],
    drawings: &mut [Drawing],
    build: &mut Build<'_>,
) -> Result<(), PrepareError> {
    let Some((_, basis)) = parts.first() else {
        return Ok(());
    };
    let plot = &basis.plot;
    if plot.collapsed() {
        return Ok(());
    }
    let filled = plot.kind == ChartKind::Area;
    let mut points = Vec::new();
    for (index, (series, basis)) in parts.iter().enumerate() {
        for (x, y, words) in series.marks.iter() {
            let (x, y) = (x.get(), y.get());
            if plot.x.holds(x) && plot.y.holds(y) {
                let at = plot.at(x, y);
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
    let level = |tick| plot.at(0.0, plot.y.value(tick)).y;
    let mut ink = Ink {
        frame: plot.frame,
        grid: plot.y.ticks().into_iter().map(level).collect(),
        taken: Vec::new(),
        lines: Vec::new(),
    };
    for prim in drawings.iter().flat_map(|drawing| &drawing.output) {
        match prim {
            Prim::Rect { rect, .. } => ink.taken.push(*rect),
            Prim::Line { points, .. } => ink.lines.push(Arc::clone(points)),
            Prim::Fill { .. } | Prim::Text { .. } => {}
        }
    }
    let style = TextStyle {
        size: build.theme.font_size * 0.8,
        bold: false,
    };
    let width = (plot.frame.size.x * 0.5).max(1.0);
    for (index, at, words) in points {
        build.check_cancel()?;
        let size = build.measure(words, style, Some(width))?;
        let Some(spot) = ink.spot(at, size) else {
            continue;
        };
        ink.taken.push(spot);
        let drawing = &mut drawings[index];
        if filled {
            drawing.rect(grow(spot, PLATE), 4.0, build.theme.surface.into());
        }
        drawing.output.push(Prim::Text {
            origin: spot.origin,
            text: words.clone(),
            style,
            color: build.theme.fg.into(),
            max_width: Some(width),
            align: Align::Left,
        });
    }
    Ok(())
}

/// Whether `prim` is a labelled point's dot.
pub(super) fn is_dot(prim: &Prim) -> bool {
    matches!(prim, Prim::Rect { radius, .. } if radius.to_bits() == RADIUS.to_bits())
}

/// What words keep clear of.
struct Ink {
    frame: Rect,
    /// Where each grid line is.
    grid: Vec<f32>,
    /// Every dot, and the words placed so far.
    taken: Vec<Rect>,
    lines: Vec<Arc<[Vec2]>>,
}
impl Ink {
    /// Where words of `size` go around the dot at `at`: inside the plot and clear of every line,
    /// dot and other words. Of those spots, one with no line between the words and their dot comes
    /// first, then one off the grid lines, then the nearest.
    fn spot(&self, at: Vec2, size: Vec2) -> Option<Rect> {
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
        let clear = |(words, _): &(Rect, Rect)| {
            let room = grow(*words, CLEAR);
            surrounds(self.frame, *words)
                && !self.taken.iter().any(|other| other.intersects(room))
                && !self.struck(room)
        };
        let flaws = |(words, between): &(Rect, Rect)| {
            let rows = words.origin.y..words.max().y;
            (
                self.struck(*between),
                self.grid.iter().any(|y| rows.contains(y)),
            )
        };
        let (words, _) = spots.filter(clear).min_by_key(flaws)?;
        Some(words)
    }
    /// Whether a line passes through `room`.
    fn struck(&self, room: Rect) -> bool {
        self.lines
            .iter()
            .any(|line| line.windows(2).any(|ends| meets(ends[0], ends[1], room)))
    }
}
