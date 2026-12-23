//! A Mermaid flowchart as an SVG, for the check and the worker that draw a model's own SVG. The
//! scene crate reads and lays out the chart, as it does for a drawing; this only writes the
//! shapes down. Pure: no UI framework, no I/O. A chart it can't read stays code.

use std::fmt::{self, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kumochi_scene::display::{Paint, Prim, TextStyle, WIDE_LINE, WideMeasure};
use kumochi_scene::geom::{Affine, Rect, Vec2};
use kumochi_scene::layout::{LayoutState, PrepareInput, SurfaceGeometry, prepare};
use kumochi_scene::limits::{MAX_DIAGRAM_EDGES, MAX_DIAGRAM_NODES};
use kumochi_scene::record::{Align, Diagram, Mermaid, Start, Surface, Version};
use kumochi_scene::text::Bounded;
use kumochi_scene::theme::Theme;
use kumochi_scene::{
    Admission, Begin, GlobalBudget, Op, Others, SceneState, Source, Step, Text, WireId,
};

use crate::worker::Cancel;

/// The width the layout may use before it shrinks a chart, about the widest the check passes.
const WIDTH: f32 = 4000.0;
/// Room past the layout's bounds for the outer half of a stroke.
const MARGIN: f32 = 2.0;
/// A line's baseline below its top, in ems: Segoe UI's ascent of 1.08 with its 1.33 centered in
/// [`WIDE_LINE`].
const BASELINE: f32 = 1.165;

/// The flowchart in `source` as an SVG in `theme`'s colors, on nothing. None for any other
/// diagram, one over a limit, one that draws nothing, and once `cancel` is cancelled.
pub fn to_svg(source: &str, theme: &Theme, cancel: &Cancel) -> Option<String> {
    let source = Source::try_from(source.to_owned()).ok()?;
    let layout = laid_out(source, theme, cancel)?;
    let items = layout.resting().ok()?;
    let (mut body, mut titles, mut bounds) = (String::new(), String::new(), None::<Rect>);
    for (place, item) in items.iter().filter(|(_, i)| !i.primitives.is_empty()) {
        let at = place.bounds(item.bounds);
        bounds = Some(bounds.map_or(at, |bounds| bounds.union(at)));
        if let Some(start) = layout.group_title_start(item.handle) {
            let (frame, title) = item.primitives.split_at(start);
            paint(&mut body, *place, item.opacity, frame).ok()?;
            paint(&mut titles, *place, item.opacity, title).ok()?;
        } else {
            paint(&mut body, *place, item.opacity, &item.primitives).ok()?;
        }
    }
    let Rect { origin, size } = bounds?;
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{} {} {} {}" font-family="sans-serif">{body}{titles}</svg>"#,
        origin.x - MARGIN,
        origin.y - MARGIN,
        size.x + 2.0 * MARGIN,
        size.y + 2.0 * MARGIN,
    ))
}

fn paint(
    out: &mut String,
    Affine(matrix): Affine,
    opacity: f32,
    primitives: &[Prim],
) -> fmt::Result {
    let matrix = matrix.map(|part| part.to_string()).join(" ");
    write!(
        out,
        r#"<g transform="matrix({matrix})" opacity="{opacity}">"#
    )?;
    for primitive in primitives {
        shape(out, primitive)?;
    }
    out.write_str("</g>")
}

/// The chart alone in a scene of its own. It asks for no paint cap, which is the GPU painter's: the
/// source's size, the limits below, the check and the worker bound this.
fn laid_out(src: Source, theme: &Theme, cancel: &Cancel) -> Option<LayoutState> {
    let id = |name: &str| WireId::try_from(name.to_owned()).ok();
    // The chart's own names share the scene with the diagram around it. No source is long enough to
    // hold one of these for each of its bytes.
    let around = (0..=src.as_str().len())
        .map(|n| format!("chart{n}"))
        .find(|name| !src.as_str().contains(name))?;
    let mut scene = SceneState::begin(Begin {
        v: Version::V1,
        scene: id("mermaid")?,
        surface: Surface::Inline,
        size: None,
        title: None,
        alt: Text::try_from(String::new()).ok()?,
        others: Others::Keep,
        display: None,
    })
    .ok()?;
    let diagram = Diagram {
        id: id(&around)?,
        parent: None,
        delay: None,
        at_word: None,
        enter: None,
        dur: None,
        color: None,
        opacity: None,
        bounds: None,
        dir: None,
        title: None,
    };
    let chart = Mermaid {
        parent: id(&around)?,
        src,
    };
    let step = Step {
        id: id("chart")?,
        say: None,
        put: Bounded::new(vec![Op::Diagram(diagram), Op::Mermaid(chart)]).ok()?,
        set: Bounded::default(),
        remove: Bounded::default(),
        start: Start::default(),
    };
    let mut budget = GlobalBudget::default();
    let Admission::New(candidate) = scene.admit(&step, &budget).ok()? else {
        return None;
    };
    let before = LayoutState::new(&scene);
    let committed = scene.commit(candidate, &mut budget).ok()?;
    // The scene's own limits are per group, and the layout runs in the shell, with no deadline.
    let count = |kind| scene.objects().filter(|(.., name)| *name == kind).count();
    if count("node") > MAX_DIAGRAM_NODES || count("edge") > MAX_DIAGRAM_EDGES {
        return None;
    }
    let input = PrepareInput::new(
        committed.preparation,
        before,
        SurfaceGeometry::Inline { width: WIDTH },
        Arc::new(theme.clone()),
    )
    .ok()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancelled);
    let _waking = cancel.waking(move || flag.store(true, Ordering::Relaxed));
    let prepared = prepare(input, &mut WideMeasure, &cancelled).ok()?;
    Some(prepared.after)
}

fn shape(out: &mut String, prim: &Prim) -> fmt::Result {
    match prim {
        Prim::Rect {
            rect,
            radius,
            fill,
            border,
        } => {
            let Rect { origin, size } = rect;
            write!(
                out,
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{radius}""#,
                origin.x, origin.y, size.x, size.y
            )?;
            filled(out, *fill)?;
            if let Some((paint, width)) = border {
                stroked(out, *paint, *width)?;
            }
            out.write_str("/>")
        }
        Prim::Fill { points, color } => {
            corners(out, "polygon", points)?;
            filled(out, Some(*color))?;
            out.write_str("/>")
        }
        Prim::Line {
            points,
            closed,
            color,
            width,
            dashed,
        } => {
            corners(out, if *closed { "polygon" } else { "polyline" }, points)?;
            filled(out, None)?;
            stroked(out, *color, *width)?;
            if *dashed {
                let [dash, gap] = kumochi_scene::display::DASH;
                write!(out, r#" stroke-dasharray="{dash} {gap}""#)?;
            }
            out.write_str(r#" stroke-linejoin="round"/>"#)
        }
        Prim::Text {
            origin,
            text,
            style,
            color,
            max_width,
            align,
        } => {
            // Without a wrapping width the origin is the ink's, whatever the alignment.
            let (anchor, across) = match (align, max_width) {
                (Align::Center, Some(width)) => ("middle", width * 0.5),
                (Align::Right, Some(width)) => ("end", *width),
                _ => ("start", 0.0),
            };
            let mut baseline = origin.y + BASELINE * style.size;
            for line in WideMeasure::lines(text.as_str(), *style, *max_width) {
                if !line.is_empty() {
                    let at = Vec2::new(origin.x + across, baseline);
                    words(out, line, at, anchor, *style, *color)?;
                }
                baseline += WIDE_LINE * style.size;
            }
            Ok(())
        }
    }
}

fn words(
    out: &mut String,
    line: &str,
    at: Vec2,
    anchor: &str,
    style: TextStyle,
    color: Paint,
) -> fmt::Result {
    let weight = if style.bold { "bold" } else { "normal" };
    write!(
        out,
        r#"<text x="{}" y="{}" text-anchor="{anchor}" font-size="{}" font-weight="{weight}""#,
        at.x, at.y, style.size
    )?;
    filled(out, Some(color))?;
    out.write_char('>')?;
    for ch in line.chars() {
        match ch {
            '&' => out.write_str("&amp;")?,
            '<' => out.write_str("&lt;")?,
            '>' => out.write_str("&gt;")?,
            _ => out.write_char(ch)?,
        }
    }
    out.write_str("</text>")
}

fn corners(out: &mut String, element: &str, points: &[Vec2]) -> fmt::Result {
    write!(out, r#"<{element} points=""#)?;
    for point in points {
        write!(out, "{} {} ", point.x, point.y)?;
    }
    out.write_char('"')
}

fn filled(out: &mut String, paint: Option<Paint>) -> fmt::Result {
    let Some(Paint { rgb, opacity }) = paint else {
        return out.write_str(r#" fill="none""#);
    };
    write!(
        out,
        r##" fill="#{:06x}" fill-opacity="{opacity}""##,
        rgb.get()
    )
}

fn stroked(out: &mut String, Paint { rgb, opacity }: Paint, width: f32) -> fmt::Result {
    write!(
        out,
        r##" stroke="#{:06x}" stroke-opacity="{opacity}" stroke-width="{width}""##,
        rgb.get()
    )
}

#[cfg(test)]
#[path = "mermaid_svg_tests.rs"]
mod tests;
