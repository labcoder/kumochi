use super::*;

const SVG: &str = "http://www.w3.org/2000/svg";

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="{SVG}" width="10" height="10">{body}</svg>"#)
}

/// A passing block of exactly `len` bytes.
fn padded(len: usize) -> String {
    let pad = len - svg("<desc></desc>").len();
    svg(&format!("<desc>{}</desc>", "a".repeat(pad)))
}

fn nested(depth: usize) -> String {
    svg(&format!(
        "{}{}",
        "<g>".repeat(depth - 1),
        "</g>".repeat(depth - 1)
    ))
}

fn elements(count: usize) -> String {
    svg(&"<rect/>".repeat(count - 1))
}

/// A path whose `d` holds exactly `count` points: two in the moveto, one per `h1`.
fn path_points(count: usize) -> String {
    svg(&format!(r#"<path d="M0 0{}"/>"#, "h1".repeat(count - 2)))
}

fn sized(width: &str, height: &str) -> String {
    format!(r#"<svg xmlns="{SVG}" width="{width}" height="{height}"/>"#)
}

fn view_box(value: &str) -> String {
    format!(r#"<svg xmlns="{SVG}" viewBox="{value}"/>"#)
}

/// Each `g` uses the one before it ten times, so the expanded tree outgrows its source.
fn use_bomb() -> String {
    let mut body = String::from(r#"<defs><path id="g0" d="M0 0h1"/>"#);
    for level in 1..=4 {
        let uses = format!(r##"<use href="#g{}"/>"##, level - 1).repeat(10);
        body.push_str(&format!(r#"<g id="g{level}">{uses}</g>"#));
    }
    body.push_str(r##"</defs><use href="#g4"/>"##);
    svg(&body)
}

/// The marker case usvg expands per vertex: an 80,000-point path whose every vertex draws a
/// 4,000-element marker.
fn marker_worst_case() -> String {
    svg(&format!(
        r##"<defs><marker id="m">{}</marker></defs><path d="M0 0{}" marker-mid="url(#m)"/>"##,
        "<rect/>".repeat(4000),
        "h1".repeat(80_000),
    ))
}

fn refusals() -> Vec<(&'static str, String, SvgRefusal)> {
    use SvgRefusal::*;
    vec![
        ("marker worst case", marker_worst_case(), UnlistedElement),
        ("script", svg("<script>alert(1)</script>"), UnlistedElement),
        (
            "foreignObject",
            svg("<foreignObject><p>x</p></foreignObject>"),
            UnlistedElement,
        ),
        (
            "animate",
            svg(r#"<rect><animate attributeName="x"/></rect>"#),
            UnlistedElement,
        ),
        (
            "animateTransform",
            svg("<animateTransform/>"),
            UnlistedElement,
        ),
        ("set", svg(r#"<set attributeName="x"/>"#), UnlistedElement),
        (
            "marker element",
            svg(r#"<marker id="m"/>"#),
            UnlistedElement,
        ),
        (
            "filter element",
            svg(r#"<filter id="f"/>"#),
            UnlistedElement,
        ),
        ("image", svg(r##"<image href="#a"/>"##), UnlistedElement),
        ("link", svg(r##"<a href="#a"/>"##), UnlistedElement),
        ("mixed-case script", svg("<Script/>"), UnlistedElement),
        (
            "prefixed script",
            svg(&format!(r#"<s:script xmlns:s="{SVG}"/>"#)),
            UnlistedElement,
        ),
        (
            "foreign namespace",
            svg(r#"<x:rect xmlns:x="urn:example"/>"#),
            UnlistedElement,
        ),
        (
            "onload",
            format!(r#"<svg xmlns="{SVG}" width="1" height="1" onload="alert(1)"/>"#),
            UnlistedAttribute,
        ),
        (
            "onclick",
            svg(r#"<rect onclick="alert(1)"/>"#),
            UnlistedAttribute,
        ),
        (
            "foreign attribute",
            svg(r#"<rect x:onload="1" xmlns:x="urn:example"/>"#),
            UnlistedAttribute,
        ),
        (
            "xml:base",
            svg(r##"<g xml:base="https://example.invalid/"><use href="#a"/></g>"##),
            UnlistedAttribute,
        ),
        (
            "marker-mid",
            svg(r#"<path d="M0 0" marker-mid="none"/>"#),
            UnlistedAttribute,
        ),
        (
            "filter attribute",
            svg(r#"<rect filter="none"/>"#),
            UnlistedAttribute,
        ),
        (
            "external href",
            svg(r#"<use href="https://example.invalid/a.svg#x"/>"#),
            ExternalReference,
        ),
        (
            "external xlink:href",
            svg(r#"<use xlink:href="a.svg#x" xmlns:xlink="http://www.w3.org/1999/xlink"/>"#),
            ExternalReference,
        ),
        (
            "data href",
            svg(r#"<use href="data:image/svg+xml;base64,PHN2Zy8+"/>"#),
            ExternalReference,
        ),
        (
            "empty fragment",
            svg(r##"<use href="#"/>"##),
            ExternalReference,
        ),
        (
            "external url",
            svg(r#"<rect fill="url(https://example.invalid/p.svg#a)"/>"#),
            ExternalReference,
        ),
        (
            "data url",
            svg(r#"<rect fill="url(data:image/png;base64,AAAA)"/>"#),
            ExternalReference,
        ),
        (
            "unclosed url",
            svg(r##"<rect fill="url(#a"/>"##),
            ExternalReference,
        ),
        (
            "style filter",
            svg(r#"<rect style="filter: none"/>"#),
            UnsafeStyle,
        ),
        (
            "style marker shorthand",
            svg(r#"<path d="M0 0" style="marker: none"/>"#),
            UnsafeStyle,
        ),
        (
            "style escape",
            svg(r#"<rect style="fill: r\65 d"/>"#),
            UnsafeStyle,
        ),
        (
            "style unlisted function",
            svg(r#"<rect style="fill: var(--x)"/>"#),
            UnsafeStyle,
        ),
        (
            "sheet @import",
            svg(r#"<style>@import "x.css";</style>"#),
            UnsafeStyle,
        ),
        (
            "sheet url",
            svg(r##"<style>rect { fill: url(#g) }</style>"##),
            UnsafeStyle,
        ),
        (
            "sheet filter",
            svg("<style>rect { filter: none }</style>"),
            UnsafeStyle,
        ),
        (
            "entity bomb",
            format!(
                r#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;"><!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">]><svg xmlns="{SVG}" width="1" height="1"><text>&c;</text></svg>"#
            ),
            Doctype,
        ),
        (
            "empty doctype",
            format!(r#"<!DOCTYPE svg><svg xmlns="{SVG}" width="1" height="1"/>"#),
            Doctype,
        ),
        (
            "xml-stylesheet",
            format!(r#"<?xml-stylesheet href="x.css"?><svg xmlns="{SVG}" width="1" height="1"/>"#),
            ProcessingInstruction,
        ),
        (
            "clipPath by bounding box",
            svg(r#"<clipPath id="c" clipPathUnits="objectBoundingBox"><rect/></clipPath>"#),
            BoundingBoxUnits,
        ),
        (
            "mask by default units",
            svg(r#"<mask id="m"><rect/></mask>"#),
            BoundingBoxUnits,
        ),
        (
            "mask content by bounding box",
            svg(
                r#"<mask id="m" maskUnits="userSpaceOnUse" maskContentUnits="objectBoundingBox"/>"#,
            ),
            BoundingBoxUnits,
        ),
        (
            "html root",
            r#"<html xmlns="http://www.w3.org/1999/xhtml"/>"#.to_owned(),
            RootNotSvg,
        ),
        ("g root", format!(r#"<g xmlns="{SVG}"/>"#), RootNotSvg),
        (
            "upper-case root",
            format!(r#"<SVG xmlns="{SVG}" width="1" height="1"/>"#),
            RootNotSvg,
        ),
        (
            "svg root in another namespace",
            r#"<svg xmlns="urn:example" width="1" height="1"/>"#.to_owned(),
            RootNotSvg,
        ),
        ("no size", format!(r#"<svg xmlns="{SVG}"/>"#), BadSize),
        (
            "width only",
            format!(r#"<svg xmlns="{SVG}" width="10"/>"#),
            BadSize,
        ),
        ("zero width", sized("0", "10"), BadSize),
        ("negative height", sized("10", "-1"), BadSize),
        ("NaN width", sized("NaN", "10"), BadSize),
        ("infinite height", sized("10", "inf"), BadSize),
        ("percent width", sized("100%", "10"), BadSize),
        ("zero view box", view_box("0 0 0 10"), BadSize),
        ("three-number view box", view_box("0 0 10"), BadSize),
        ("NaN view box", view_box("0 0 NaN 10"), BadSize),
        ("NaN view box origin", view_box("NaN 0 10 10"), BadSize),
        (
            "nested svg over size",
            svg(r#"<svg width="5000" height="1"/>"#),
            BadSize,
        ),
        (
            "use cycle",
            svg(r##"<g id="a"><use href="#a"/></g>"##),
            Reference,
        ),
        (
            "self reference",
            svg(r##"<rect id="r" fill="url(#r)"/>"##),
            Reference,
        ),
        (
            "duplicate id",
            svg(r#"<rect id="r"/><rect id="r"/>"#),
            Reference,
        ),
        ("use bomb", use_bomb(), TooManyElements),
        ("empty", String::new(), Malformed),
        ("truncated", svg("<rect").replace("</svg>", ""), Malformed),
        ("unknown entity", svg("<text>&bomb;</text>"), Malformed),
        ("not xml", "an svg of a cat".to_owned(), Malformed),
    ]
}

#[test]
fn each_rule_refuses_its_fixture() {
    for (name, source, expected) in refusals() {
        assert_eq!(check(&source).err(), Some(expected), "{name}");
    }
}

#[test]
fn plain_and_gradient_drawings_pass() {
    let plain = svg(concat!(
        r##"<rect x="1" y="1" width="8" height="6" fill="#3366ff" stroke="black" stroke-width="2"/>"##,
        r#"<circle cx="5" cy="4" r="2" opacity="0.5"/><polyline points="0,0 1,1 2,0" fill="none"/>"#,
        r#"<text x="1" y="9" font-family="'Segoe UI', sans-serif" font-size="2">Hi &amp; bye</text>"#,
    ));
    let gradient = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<!-- a chart -->
<svg xmlns="{SVG}" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 4096 4096">
  <style>.bar {{ fill: rgb(10, 20, 30); stroke-width: 1 }} text, tspan {{ font-size: 14px }}</style>
  <defs>
    <linearGradient id="fade" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0" stop-color="#fff"/>
      <stop offset="1" style="stop-color: #000; stop-opacity: 0.4"/>
    </linearGradient>
    <radialGradient id="glow" xlink:href="#fade" cx="0.5" cy="0.5" r="0.5"/>
    <clipPath id="clip"><rect width="100" height="100"/></clipPath>
    <mask id="hole" maskUnits="userSpaceOnUse"><rect width="100" height="100" fill="white"/></mask>
    <path id="tick" d="M0 0 L 10 10 Z"/>
  </defs>
  <g clip-path="url(#clip)" mask="url(#hole)" transform="translate(5 5)">
    <rect class="bar" width="40" height="20" style="fill: url(#fade)"/>
    <circle cx="50" cy="50" r="10" fill="url(#glow)"/>
    <use href="#tick" x="20"/><use xlink:href="#tick" x="40"/>
    <text x="0" y="90" xml:space="preserve">a <tspan dy="2">b</tspan></text>
  </g>
</svg>"##
    );
    let unnamespaced =
        r#"<svg width="10" height="10"><rect width="5" height="5"/></svg>"#.to_owned();
    let prefixed = format!(
        r#"<v:svg xmlns:v="{SVG}" width="10" height="10"><v:rect width="5" height="5"/></v:svg>"#
    );
    for (name, source) in [
        ("plain", plain),
        ("gradient", gradient),
        ("no namespace", unnamespaced),
        ("prefixed", prefixed),
    ] {
        assert_eq!(
            check(&source).map(|svg| svg.source()),
            Ok(source.as_str()),
            "{name}"
        );
    }
}

#[test]
fn unknown_names_are_refused() {
    for (source, expected) in [
        (svg("<blink/>"), SvgRefusal::UnlistedElement),
        (
            svg(r#"<rect frobnicate="1"/>"#),
            SvgRefusal::UnlistedAttribute,
        ),
        (
            svg(r#"<rect style="frobnicate: 1"/>"#),
            SvgRefusal::UnsafeStyle,
        ),
        (
            svg("<style>rect { frobnicate: 1 }</style>"),
            SvgRefusal::UnsafeStyle,
        ),
    ] {
        assert_eq!(check(&source).err(), Some(expected), "{source}");
    }
}

#[test]
fn every_bound_holds_at_its_limit_and_refuses_one_over() {
    let at_limit = padded(MAX_BYTES);
    assert_eq!(at_limit.len(), 262_144, "the fixture is exactly 256 KiB");
    let rows = [
        (
            "bytes",
            at_limit,
            padded(MAX_BYTES + 1),
            SvgRefusal::TooLarge,
        ),
        ("depth", nested(32), nested(33), SvgRefusal::TooDeep),
        (
            "elements",
            elements(5000),
            elements(5001),
            SvgRefusal::TooManyElements,
        ),
        (
            "points",
            path_points(50_000),
            path_points(50_001),
            SvgRefusal::TooManyPoints,
        ),
        (
            "width",
            sized("4096", "1"),
            sized("4097", "1"),
            SvgRefusal::BadSize,
        ),
        (
            "height in px",
            sized("1", "4096px"),
            sized("1", "4097px"),
            SvgRefusal::BadSize,
        ),
        (
            "view box",
            view_box("0 0 4096 4096"),
            view_box("0,0,4096,4097"),
            SvgRefusal::BadSize,
        ),
    ];
    for (name, limit, over, refusal) in rows {
        assert_eq!(
            check(&limit).map(|svg| svg.source()),
            Ok(limit.as_str()),
            "{name} at the limit"
        );
        assert_eq!(check(&over).err(), Some(refusal), "{name} one over");
    }
}

#[test]
fn an_answer_checks_two_blocks_and_counts_refused_ones() {
    let good = svg("<rect/>");
    let mut budget = AnswerBudget::default();
    let verdicts = [
        budget.check(&good).err(),
        budget.check(&good).err(),
        budget.check(&good).err(),
    ];
    assert_eq!(
        verdicts,
        [None, None, Some(SvgRefusal::TooManyBlocks)],
        "two blocks, then none"
    );

    let mut budget = AnswerBudget::default();
    let verdicts = [
        budget.check("<svg").err(),
        budget.check(&good).err(),
        budget.check(&good).err(),
    ];
    assert_eq!(
        verdicts,
        [
            Some(SvgRefusal::Malformed),
            None,
            Some(SvgRefusal::TooManyBlocks)
        ],
        "a refused block still counts"
    );
}

#[test]
fn a_checked_block_never_prints_its_source() {
    let marker = "SENTINEL-7f3a9c";
    let source = svg(&format!("<text>{marker}</text>"));
    let mut budget = AnswerBudget::default();
    let bytes = format!("{:?}", marker.as_bytes());
    let bytes = bytes.trim_start_matches('[').trim_end_matches(']');
    for debug in [
        format!("{:?}", check(&source)),
        format!("{:?}", budget.check(&source)),
    ] {
        assert!(
            debug.starts_with("Ok(CheckedSvg"),
            "the block passed: {debug}"
        );
        assert!(!debug.contains(marker), "source leaked: {debug}");
        assert!(!debug.contains(bytes), "source bytes leaked: {debug}");
    }
}
