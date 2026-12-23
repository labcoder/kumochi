//! The finished drawings on one page, for a person to look at in a browser.

use std::fmt::Write as _;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kumochi_scene::Begin;
use kumochi_scene::display::{Paint, Prim};
use kumochi_scene::geom::Vec2;
use kumochi_scene::layout::DEFAULT_CANVAS;
use kumochi_scene::record::{Align, Rgb};

use super::seen::Painted;

/// The page's start. Each figure is appended after it, so a run that stops keeps what it drew.
pub(super) const HEAD: &str = "<!doctype html><meta charset=\"utf-8\"><title>Drawing comparison</title>\
<style>body{display:grid;grid-template-columns:1fr 1fr;gap:16px;background:#0d0c12;color:#f3f1f8;\
font:14px 'Segoe UI',sans-serif}figure{margin:0}svg{width:100%;background:#1d1b26}\
foreignObject{overflow:visible}</style>\n";

/// One answer's figure: its caption, its drawings over the picture it was asked about, and the
/// arguments of a call that was refused.
pub(super) fn figure(
    caption: &str,
    drawn: &[(&Begin, &Painted)],
    under: Option<&[u8]>,
    refused: Option<&str>,
) -> String {
    let mut out = format!("<figure><figcaption>{}</figcaption>", escaped(caption));
    for (header, painted) in drawn {
        let [width, height] = header
            .size
            .map_or(DEFAULT_CANVAS, |size| size.map(kumochi_scene::Finite::get));
        let shown = painted.bounds([width, height]);
        let _ = write!(
            out,
            "<svg viewBox=\"{} {} {} {}\">",
            shown.origin.x - 24.0,
            shown.origin.y - 24.0,
            shown.size.x + 48.0,
            shown.size.y + 48.0
        );
        if let Some(jpeg) = under {
            let _ = write!(
                out,
                "<image width=\"{width}\" height=\"{height}\" href=\"data:image/jpeg;base64,{}\"/>",
                STANDARD.encode(jpeg)
            );
        }
        for (item, _, prims) in painted.frame.paint_items() {
            let matrix = item.transform.0.map(|part| part.to_string()).join(" ");
            let _ = write!(
                out,
                "<g transform=\"matrix({matrix})\" opacity=\"{}\">",
                item.opacity
            );
            for prim in prims {
                draw(&mut out, prim, item.color);
            }
            out.push_str("</g>");
        }
        out.push_str("</svg>");
    }
    if let Some(args) = refused {
        let _ = write!(out, "<pre>{}</pre>", escaped(args));
    }
    out.push_str("</figure>\n");
    out
}

fn draw(out: &mut String, prim: &Prim, over: Option<Paint>) {
    let ink = |name: &str, paint: Option<Paint>| {
        paint.map_or_else(
            || format!("{name}=\"none\""),
            |paint| {
                let paint = over.unwrap_or(paint);
                format!(
                    "{name}=\"{}\" {name}-opacity=\"{}\"",
                    hex(paint.rgb),
                    paint.opacity
                )
            },
        )
    };
    let _ = match prim {
        Prim::Rect {
            rect,
            radius,
            fill,
            border,
        } => write!(
            out,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{radius}\" {} {} stroke-width=\"{}\"/>",
            rect.origin.x,
            rect.origin.y,
            rect.size.x,
            rect.size.y,
            ink("fill", *fill),
            ink("stroke", border.map(|(paint, _)| paint)),
            border.map_or(0.0, |(_, width)| width),
        ),
        Prim::Fill { points, color } => write!(
            out,
            "<polygon points=\"{}\" {}/>",
            path(points),
            ink("fill", Some(*color))
        ),
        Prim::Line {
            points,
            closed,
            color,
            width,
            dashed,
        } => write!(
            out,
            "<{} points=\"{}\" fill=\"none\" {} stroke-width=\"{width}\"{}/>",
            if *closed { "polygon" } else { "polyline" },
            path(points),
            ink("stroke", Some(*color)),
            if *dashed {
                " stroke-dasharray=\"6 4\""
            } else {
                ""
            },
        ),
        Prim::Text {
            origin,
            text,
            style,
            color,
            max_width,
            align,
        } => write!(
            out,
            "<foreignObject x=\"{}\" y=\"{}\" width=\"{}\" height=\"1\"><div style=\"color:{};\
             font-size:{}px;font-weight:{};line-height:1.33;text-align:{};white-space:{}\">{}</div>\
             </foreignObject>",
            origin.x,
            origin.y,
            max_width.unwrap_or(1.0),
            hex(over.unwrap_or(*color).rgb),
            style.size,
            if style.bold { 700 } else { 400 },
            match align {
                Align::Left => "left",
                Align::Center => "center",
                Align::Right => "right",
            },
            if max_width.is_some() {
                "pre-wrap"
            } else {
                "pre"
            },
            escaped(text.as_str()),
        ),
    };
}

fn hex(rgb: Rgb) -> String {
    format!("#{:06x}", rgb.get())
}

fn path(points: &[Vec2]) -> String {
    points
        .iter()
        .map(|point| format!("{},{}", point.x, point.y))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text as page content: nothing a model wrote can become markup.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
