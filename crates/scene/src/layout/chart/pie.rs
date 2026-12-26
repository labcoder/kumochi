//! One pie's slices and labels, laid out together across its series so no label meets another.
use super::{Basis, count, point};
use crate::{
    Text,
    display::{Paint, Prim, TextStyle},
    geom::{Rect, Vec2},
    layout::{
        PrepareError,
        primitives::{Build, covers, text_origin},
    },
    path::PIE_ARC_SEGMENTS,
    record::{Align, Series},
};
use std::sync::Arc;

/// The least share of a pie that gets a label.
const LABELLED: f64 = 0.045;
/// Room between a pie and a label beside it.
const GAP: f32 = 8.0;

/// What one pie paints.
pub(super) struct Pie {
    pub(super) radius: f32,
    /// Each series' slices, then the labels inside them and the lines to those beside the pie.
    pub(super) series: Vec<Vec<Prim>>,
    /// The labels beside the pie.
    pub(super) beside: Vec<Prim>,
    labels: usize,
}

struct Slice {
    start: f64,
    end: f64,
    color: Paint,
    /// How opaque its series and chart leave it.
    opacity: f32,
    label: Option<Label>,
}

struct Label {
    text: Text,
    /// Its size on one line.
    size: Vec2,
    /// The width of its widest word.
    word: f32,
}
impl Label {
    fn new(text: Text, build: &mut Build<'_>) -> Result<Self, PrepareError> {
        let style = style(build);
        let size = build.measure(&text, style, None)?;
        let mut word = 0.0_f32;
        for part in text.as_str().split_whitespace() {
            let part = part.to_owned().try_into()?;
            word = word.max(build.measure(&part, style, None)?.x);
        }
        Ok(Self { text, size, word })
    }
}
impl Slice {
    fn middle(&self) -> Vec2 {
        direction(self.start.midpoint(self.end))
    }
    fn contour(&self, center: Vec2, radius: f32) -> Arc<[Vec2]> {
        let angle = self.end - self.start;
        let pieces = pie_pieces(angle);
        let arc = (0..=pieces).map(|s| {
            let at = self.start + angle * f64::from(count(s)) / f64::from(count(pieces));
            center + direction(at) * radius
        });
        std::iter::once(center).chain(arc).collect()
    }
}

pub(super) fn pie_label(category: Option<&Text>, share: f64) -> Result<Text, PrepareError> {
    let percent = format!("{:.0}%", share * 100.0);
    let Some(category) = category else {
        return Ok(percent.try_into()?);
    };
    let label = format!("{} {percent}", category.as_str());
    if label.chars().count() > crate::limits::MAX_TEXT_CHARS {
        return Ok(category.clone());
    }
    Ok(label.try_into()?)
}
/// The arc pieces of a slice, its share of a full circle's.
fn pie_pieces(angle: f64) -> usize {
    let piece = std::f64::consts::TAU / f64::from(count(PIE_ARC_SEGMENTS));
    (1..PIE_ARC_SEGMENTS)
        .find(|pieces| piece * f64::from(count(*pieces)) >= angle)
        .unwrap_or(PIE_ARC_SEGMENTS)
}

pub(super) fn pie_total(series: &Series, scale: f64) -> f64 {
    if scale <= 0.0 {
        return 0.0;
    }
    series
        .data
        .iter()
        .enumerate()
        .map(|(i, p)| point(p, i).1 / scale)
        .sum()
}
#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "trigonometric unit vectors are bounded canvas floats"
)]
fn direction(angle: f64) -> Vec2 {
    Vec2::new(angle.cos() as f32, angle.sin() as f32)
}

fn style(build: &Build<'_>) -> TextStyle {
    TextStyle {
        size: build.theme.font_size * 0.8,
        bold: false,
    }
}

fn slices(
    series: &Series,
    basis: &Basis,
    build: &mut Build<'_>,
) -> Result<Vec<Slice>, PrepareError> {
    let values = series.data.iter().enumerate().map(|(i, p)| point(p, i).1);
    let scale = values.clone().fold(0.0, f64::max);
    let total = pie_total(series, scale);
    let mut slices = Vec::new();
    if total <= 0.0 {
        return Ok(slices);
    }
    // shortcut: a newly positive detached pie fills the circle, until allocation changes.
    let [mut start, span] = basis
        .pie
        .unwrap_or([-std::f64::consts::FRAC_PI_2, std::f64::consts::TAU]);
    for (i, value) in values.enumerate() {
        build.check_cancel()?;
        let angle = span * ((value / scale) / total);
        let end = start + angle;
        if end > start {
            let share = angle / std::f64::consts::TAU;
            let label = if share >= LABELLED {
                let text = pie_label(basis.plot.categories.get(i), share)?;
                Some(Label::new(text, build)?)
            } else {
                None
            };
            slices.push(Slice {
                start,
                end,
                color: if i == 0 {
                    super::color(series, basis.palette, build)
                } else {
                    build.theme.series(basis.palette + i).into()
                },
                opacity: basis.opacity * series.opacity.map_or(1.0, crate::Finite::get),
                label,
            });
        }
        start = end;
    }
    Ok(slices)
}

/// Draws the series of one pie at the size that gives the most labels room, the largest such down to
/// three fifths. A series cut from its chart keeps the radius it had.
// shortcut: a detached series places its labels without its siblings', until detached charts refit.
pub(super) fn draw(
    parts: &[(&Series, &Basis)],
    build: &mut Build<'_>,
) -> Result<Option<Pie>, PrepareError> {
    let Some((_, basis)) = parts.first() else {
        return Ok(None);
    };
    let frame = basis.plot.frame;
    if frame.size.x < 1.0 || frame.size.y < 1.0 {
        return Ok(None);
    }
    let slices = parts
        .iter()
        .map(|(series, basis)| slices(series, basis, build))
        .collect::<Result<Vec<_>, _>>()?;
    let wanted = slices.iter().flatten().filter(|s| s.label.is_some());
    let wanted = wanted.count();
    let full = frame.size.x.min(frame.size.y) * 0.46;
    let mut best = place(&slices, frame, basis.radius.unwrap_or(full), build)?;
    if basis.radius.is_none() {
        for part in [0.9, 0.8, 0.7, 0.6] {
            if best.labels == wanted {
                break;
            }
            let pie = place(&slices, frame, full * part, build)?;
            if pie.labels > best.labels {
                best = pie;
            }
        }
    }
    Ok(Some(best))
}

/// `label` where its whole box lies in the slice `contour`; none where it can't.
fn inside(
    label: &Label,
    slice: &Slice,
    contour: &[Vec2],
    radius: f32,
    build: &mut Build<'_>,
) -> Result<Option<Prim>, PrepareError> {
    let style = style(build);
    let share = super::fraction((slice.end - slice.start) / std::f64::consts::TAU);
    let area = share * std::f32::consts::PI * radius * radius;
    // The narrow wrap suits a slice of a fifth, the wide one a slice of half the pie or more.
    for width in [0.9, 0.6, 1.5].map(|part| (radius * part).max(1.0)) {
        if label.word > width || label.size.x * label.size.y > area {
            continue;
        }
        let size = build.measure(&label.text, style, Some(width))?;
        let ink = [0.64, 0.56, 0.48, 0.72, 0.8]
            .map(|out| Rect::centered(contour[0] + slice.middle() * (radius * out), size))
            .into_iter()
            .find(|ink| covers(contour, *ink));
        if let Some(ink) = ink {
            return Ok(Some(Prim::Text {
                origin: text_origin(ink, Some(width), Align::Center),
                text: label.text.clone(),
                style,
                color: build
                    .theme
                    .ink_on(slice.color.faded(slice.opacity), build.theme.fg)
                    .into(),
                max_width: Some(width),
                align: Align::Center,
            }));
        }
    }
    Ok(None)
}

/// Puts each label inside its slice where its whole box fits there, else beside the pie. One with
/// room in neither is cut to its percentage where the slice holds that, else left out.
fn place(
    slices: &[Vec<Slice>],
    frame: Rect,
    radius: f32,
    build: &mut Build<'_>,
) -> Result<Pie, PrepareError> {
    let center = frame.center();
    let style = style(build);
    let mut pie = Pie {
        radius,
        series: Vec::new(),
        beside: Vec::new(),
        labels: 0,
    };
    let mut outside = Vec::new();
    for slices in slices {
        let mut output = Vec::new();
        let mut labels = Vec::new();
        for slice in slices {
            let contour = slice.contour(center, radius);
            if let Some(label) = &slice.label {
                if let Some(label) = inside(label, slice, &contour, radius, build)? {
                    labels.push(label);
                } else {
                    outside.push((slice, label, pie.series.len()));
                }
            }
            output.push(Prim::Fill {
                points: contour,
                color: slice.color,
            });
        }
        pie.labels += labels.len();
        output.append(&mut labels);
        pie.series.push(output);
    }
    // Each quarter of the frame fills from the pole toward the middle, where slices lie further
    // apart in height. Distances are from the center.
    outside.sort_by(|a, b| b.0.middle().y.abs().total_cmp(&a.0.middle().y.abs()));
    let half = frame.size * 0.5;
    let reach = radius + GAP;
    let mut room = [[half.y; 2]; 2];
    for (slice, label, series) in outside {
        let middle = slice.middle();
        let placed = pie.labels;
        let [left, above] = [middle.x < 0.0, middle.y < 0.0];
        let room = &mut room[usize::from(left)][usize::from(above)];
        let column = half.x - reach;
        for width in [None, Some(column)] {
            if width.is_some_and(|width| width < label.word.max(1.0)) {
                continue;
            }
            let size = match width {
                None => label.size,
                width => build.measure(&label.text, style, width)?,
            };
            let y = (middle.y.abs() * reach)
                .min(*room - size.y * 0.5)
                .max(size.y * 0.5);
            let low = y - size.y * 0.5;
            let x = (reach * reach - low * low).max(0.0).sqrt().max(GAP * 0.5);
            if size.y > *room || x + size.x > half.x {
                continue;
            }
            *room = low;
            let outward = |x: f32| if left { -x } else { x };
            let at = center + Vec2::new(outward(x), if above { -y } else { y });
            // The chart's item would give the line its frame's color under a color track.
            pie.series[series].push(Prim::Line {
                points: Arc::from([center + middle * radius, at - Vec2::new(outward(2.0), 0.0)]),
                closed: false,
                color: build.theme.line.into(),
                width: 1.0,
                dashed: false,
            });
            let ink = Rect {
                origin: at - Vec2::new(if left { size.x } else { 0.0 }, size.y * 0.5),
                size,
            };
            let align = if left { Align::Right } else { Align::Left };
            pie.beside.push(Prim::Text {
                origin: text_origin(ink, width, align),
                text: label.text.clone(),
                style,
                color: build.theme.fg.into(),
                max_width: width,
                align,
            });
            pie.labels += 1;
            break;
        }
        if pie.labels == placed {
            let share = (slice.end - slice.start) / std::f64::consts::TAU;
            let contour = slice.contour(center, radius);
            let percent = Label::new(pie_label(None, share)?, build)?;
            pie.series[series].extend(inside(&percent, slice, &contour, radius, build)?);
        }
    }
    Ok(pie)
}
