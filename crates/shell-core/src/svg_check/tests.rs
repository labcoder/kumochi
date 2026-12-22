use std::fmt::Write as _;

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
        write!(body, r#"<g id="g{level}">{uses}</g>"#).expect("writing to a string");
    }
    body.push_str(r##"</defs><use href="#g4"/>"##);
    svg(&body)
}

/// The marker case usvg expands per vertex: an 80,000-point path whose every vertex draws a
/// 4,000-element marker.
fn marker_worst_case() -> String {
    svg(&format!(
        r#"<defs><marker id="m">{}</marker></defs><path d="M0 0{}" marker-mid="url(#m)"/>"#,
        "<rect/>".repeat(4000),
        "h1".repeat(80_000),
    ))
}

fn element_and_attribute_refusals() -> Vec<(&'static str, String, SvgRefusal)> {
    use SvgRefusal::*;
    vec![
        ("marker worst case", marker_worst_case(), UnlistedElement),
        ("script", svg("<script>alert(1)</script>"), UnlistedElement),
        (
            "empty foreignObject",
            svg("<foreignObject/>"),
            UnlistedElement,
        ),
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
    ]
}

fn resource_and_style_refusals() -> Vec<(&'static str, String, SvgRefusal)> {
    use SvgRefusal::*;
    vec![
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
            svg(r#"<rect fill="url(#a"/>"#),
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
            UnlistedElement,
        ),
        (
            "sheet url",
            svg("<style>rect { fill: url(#g) }</style>"),
            UnlistedElement,
        ),
        (
            "sheet filter",
            svg("<style>rect { filter: none }</style>"),
            UnlistedElement,
        ),
    ]
}

fn document_refusals() -> Vec<(&'static str, String, SvgRefusal)> {
    use SvgRefusal::*;
    vec![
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
        ("empty", String::new(), Malformed),
        ("truncated", svg("<rect").replace("</svg>", ""), Malformed),
        ("unknown entity", svg("<text>&bomb;</text>"), Malformed),
        ("not xml", "an svg of a cat".to_owned(), Malformed),
    ]
}

fn size_and_expansion_refusals() -> Vec<(&'static str, String, SvgRefusal)> {
    use SvgRefusal::*;
    vec![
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
            "pattern tile defaulting to object bounds",
            svg(r#"<pattern width="100" height="100"/>"#),
            BoundingBoxUnits,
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
            svg(r#"<rect id="r" fill="url(#r)"/>"#),
            Reference,
        ),
        (
            "duplicate id",
            svg(r#"<rect id="r"/><rect id="r"/>"#),
            Reference,
        ),
        ("use bomb", use_bomb(), TooManyElements),
    ]
}

#[test]
fn each_rule_refuses_its_fixture() {
    for (name, source, expected) in element_and_attribute_refusals()
        .into_iter()
        .chain(resource_and_style_refusals())
        .chain(document_refusals())
        .chain(size_and_expansion_refusals())
    {
        assert_eq!(check(&source).err(), Some(expected), "{name}");
    }
}

#[test]
fn inherited_paints_cannot_multiply_a_tile_across_shapes() {
    let tile = r#"<rect width="1" height="1"/>"#.repeat(80);
    let defs = format!(
        r#"<defs><pattern id="p" patternUnits="userSpaceOnUse" width="8" height="8">{tile}</pattern><g id="many">{tile}</g></defs>"#
    );
    for body in [
        format!(r#"<g fill="url(#p)">{tile}</g>"#),
        format!(r#"<g style="stroke: url(#p)">{tile}</g>"#),
        r##"<use href="#many" fill="url(#p)"/>"##.to_owned(),
        r##"<use href="#many" style="FILL: url(#p)"/>"##.to_owned(),
        r#"<text fill="url(#p)">a<tspan>b</tspan></text>"#.to_owned(),
    ] {
        assert_eq!(
            check(&svg(&format!("{defs}{body}"))).err(),
            Some(SvgRefusal::UnsafeStyle)
        );
    }
    let direct = svg(&format!(
        r#"{defs}<g fill="red"><rect width="4" height="4" style="fill:url(#p)"/></g>"#
    ));
    assert_eq!(
        check(&direct).map(|block| block.source()),
        Ok(direct.as_str())
    );
}

#[test]
fn repeated_resource_paints_require_a_leaf_shape_in_both_forms() {
    let drawing = |paints: &str, child: &str| {
        svg(&format!(
            r#"<defs><pattern id="p" patternUnits="userSpaceOnUse" width="1" height="1"><rect/></pattern></defs><rect {paints}><!-- note -->{child}</rect>"#
        ))
    };
    for paints in [
        r#"fill="url(#p)" stroke="url(#p)""#,
        r#"style="stroke:url(#p);fill:url(#p)""#,
    ] {
        let leaf = drawing(paints, "");
        assert_eq!(check(&leaf).map(|block| block.source()), Ok(leaf.as_str()));
        assert_eq!(
            check(&drawing(paints, "<title>label</title>")).err(),
            Some(SvgRefusal::UnsafeStyle)
        );
    }
}

#[test]
fn inline_and_presentation_properties_reject_the_same_unsafe_values() {
    for (name, value) in [
        ("fill", r"u\72l(https://example.invalid/a.svg#g)"),
        ("fill", r"r\65 d"),
        ("stroke", "var(--paint)"),
        ("fill", "inherit"),
        ("stroke", "INHERIT"),
        ("clip-path", " inherit "),
        ("mask", "inherit"),
    ] {
        for attribute in [
            format!(r#"{name}="{value}""#),
            format!(r#"style="{name}: {value}""#),
        ] {
            let source = svg(&format!("<rect {attribute}/>"));
            assert_eq!(
                check(&source).err(),
                Some(SvgRefusal::UnsafeStyle),
                "{attribute}"
            );
        }
    }
}

#[test]
fn sheets_stay_code_even_when_their_declarations_would_pass_inline() {
    let sheet = svg("<style>rect { fill: red }</style><rect/>");
    assert_eq!(check(&sheet).err(), Some(SvgRefusal::UnlistedElement));
    let inline = svg(r#"<rect style="fill: red; stroke: rgb(10, 20, 30)"/>"#);
    assert_eq!(
        check(&inline).map(|block| block.source()),
        Ok(inline.as_str())
    );
}

#[test]
fn one_sided_viewports_and_oversized_resources_stay_code() {
    for source in [
        r#"<svg width="4096" viewBox="0 0 1 2"/>"#.to_owned(),
        r#"<svg height="4096" viewBox="0 0 2 1"/>"#.to_owned(),
        svg(r#"<pattern patternUnits="userSpaceOnUse" width="4097" height="1"/>"#),
        svg(r#"<pattern patternUnits="userSpaceOnUse" width="100%" height="1"/>"#),
        svg(
            r#"<pattern patternUnits="userSpaceOnUse" width="1" height="1" viewBox="0 0 1 4097"/>"#,
        ),
        svg(r#"<mask maskUnits="userSpaceOnUse" height="4097"/>"#),
        svg(r##"<use href="#p" width="4097"/>"##),
        svg(r##"<use href="#p" width="4097" height="1"/>"##),
    ] {
        assert_eq!(check(&source).err(), Some(SvgRefusal::BadSize), "{source}");
    }
    let bounded = svg(
        r##"<pattern patternUnits="userSpaceOnUse" width="4096" height="1" viewBox="0 0 1 4096"/><rect id="r"/><use href="#r" width="4096" height="1"/><mask maskUnits="userSpaceOnUse" width="1" height="4096"/>"##,
    );
    assert_eq!(
        check(&bounded).map(|block| block.source()),
        Ok(bounded.as_str())
    );
}

#[test]
fn masks_require_both_explicit_sides_within_the_limit() {
    let masked = |sides: &str| {
        format!(
            r#"<svg xmlns="{SVG}" viewBox="0 0 4096 4096"><defs><mask id="m" maskUnits="userSpaceOnUse" {sides}><rect width="1" height="1"/></mask></defs><rect width="1" height="1" mask="url(#m)"/></svg>"#
        )
    };
    let omitted = ["", r#"width="4096""#, r#"height="4096""#];
    assert_eq!(
        omitted.map(|sides| check(&masked(sides)).err()),
        [Some(SvgRefusal::BadSize); 3]
    );
    let limit = masked(r#"width="4096" height="4096px""#);
    assert_eq!(
        check(&limit).map(|block| block.source()),
        Ok(limit.as_str())
    );
    for sides in [r#"width="4097" height="1""#, r#"width="1" height="4097px""#] {
        assert_eq!(
            check(&masked(sides)).err(),
            Some(SvgRefusal::BadSize),
            "{sides}"
        );
    }
}

#[test]
fn mixed_shapes_share_the_path_point_limit() {
    let mixed = |steps| {
        svg(&format!(
            r#"<path d="M0 0{}"/><line x2="1"/><rect width="1" height="1"/><circle r="1"/><ellipse rx="1" ry="1"/>"#,
            "h1".repeat(steps)
        ))
    };
    let limit = mixed(49_972);
    assert_eq!(
        check(&limit).map(|block| block.source()),
        Ok(limit.as_str())
    );
    assert_eq!(check(&mixed(49_973)).err(), Some(SvgRefusal::TooManyPoints));
}

#[test]
fn cached_targets_still_charge_their_points_and_depth_per_use() {
    let repeated = |extra: &str| {
        svg(&format!(
            r##"<defs><path id="p" d="M0 0{}"/></defs><use href="#p"/><use href="#p"/><path d="M0 0{extra}"/>"##,
            "h1".repeat(16_664)
        ))
    };
    let limit = repeated("");
    assert_eq!(
        check(&limit).map(|block| block.source()),
        Ok(limit.as_str())
    );
    assert_eq!(
        check(&repeated("h1")).err(),
        Some(SvgRefusal::TooManyPoints)
    );

    let nested_use = |depth| {
        svg(&format!(
            r##"<defs><g id="g"><rect/></g></defs>{}<use href="#g"/>{}"##,
            "<g>".repeat(depth),
            "</g>".repeat(depth)
        ))
    };
    let limit = nested_use(28);
    assert_eq!(
        check(&limit).map(|block| block.source()),
        Ok(limit.as_str())
    );
    assert_eq!(check(&nested_use(29)).err(), Some(SvgRefusal::TooDeep));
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
  <defs>
    <linearGradient id="fade" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0" stop-color="#fff"/>
      <stop offset="1" style="stop-color: #000; stop-opacity: 0.4"/>
    </linearGradient>
    <radialGradient id="glow" xlink:href="#fade" cx="0.5" cy="0.5" r="0.5"/>
    <clipPath id="clip"><rect width="100" height="100"/></clipPath>
    <mask id="hole" maskUnits="userSpaceOnUse" width="100" height="100"><rect width="100" height="100" fill="white"/></mask>
    <path id="tick" d="M0 0 L 10 10 Z"/>
  </defs>
  <g clip-path="url(#clip)" mask="url(#hole)" transform="translate(5 5)">
    <rect class="bar" width="40" height="20" style="fill: url(#fade); stroke: rgb(10, 20, 30); stroke-width: 1"/>
    <circle cx="50" cy="50" r="10" fill="url(#glow)"/>
    <use href="#tick" x="20"/><use xlink:href="#tick" x="40"/>
    <text x="0" y="90" xml:space="preserve" style="font-size: 14px">a <tspan dy="2">b</tspan></text>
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
            SvgRefusal::UnlistedElement,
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
    let mut refused = AnswerBudget::default();
    let inherited = svg(r#"<rect style="mask: inherit"/>"#);
    assert_eq!(
        refused.check(&inherited).err(),
        Some(SvgRefusal::UnsafeStyle)
    );
    assert_eq!(
        refused.check(&inherited).err(),
        Some(SvgRefusal::UnsafeStyle)
    );
    assert_eq!(refused.check(&good).err(), Some(SvgRefusal::TooManyBlocks));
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

/// Each value the renderer would cut short or ignore without a word, beside a sound twin.
#[test]
fn a_value_the_renderer_would_quietly_cut_short_stays_code() {
    let path = |d: &str| svg(&format!(r#"<path d="{d}"/>"#));
    let points = |list: &str| svg(&format!(r#"<polyline points="{list}"/>"#));
    let line = |attributes: &str| svg(&format!(r#"<path d="M0 5h9" {attributes}/>"#));
    let text = |size: &str| svg(&format!(r#"<text font-size="{size}">a</text>"#));
    for (name, bad, sound) in [
        ("a bad command", path("M0 0L5 5X9 9"), path("M0 0L5 5L9 9")),
        ("a missing number", path("M0 0L5 5L9"), path("M0 0L5 5L9 9")),
        ("no first move", path("L5 5"), path("M5 5h1")),
        ("a far point", path("M0 0H1000001"), path("M0 0H1000000")),
        ("an odd point", points("0 0 5 5 9"), points("0 0 5 5 9 9")),
        (
            "a word among points",
            points("0 0 5 5 x 9"),
            points("0 0 5 5"),
        ),
        (
            "a word among dashes",
            line(r#"stroke-dasharray="4 x""#),
            line(r#"stroke-dasharray="4 2""#),
        ),
        (
            "a negative dash",
            line(r#"style="stroke-dasharray: 4, -2""#),
            line(r#"style="stroke-dasharray: 4, 2""#),
        ),
        (
            "an unclosed transform",
            line(r#"transform="translate(1) rotate(45""#),
            line(r#"transform="translate(1) rotate(45)""#),
        ),
        (
            "a flat transform",
            line(r#"transform="scale(0)""#),
            line(r#"transform="scale(0.001)""#),
        ),
        (
            "a transform onto one line",
            line(r#"transform="matrix(1 2 2 4 0 0)""#),
            line(r#"transform="matrix(1 2 2 5 0 0)""#),
        ),
        (
            "an arc cut short",
            path("M0 0A5 5 0 0 1 9"),
            path("M0 0A5 5 0 0 1 9 9"),
        ),
        (
            "an arc with a bad flag",
            path("M0 0A5 5 0 2 1 9 9"),
            path("M0 0a5 5 0 1 1 9 9zm1 1h1"),
        ),
        (
            "steps that add up too far",
            path("M600000 0h400001"),
            path("M600000 0h400000zh400000"),
        ),
        ("a bad length", line(r#"dx="1 q""#), line(r#"dx="1 2em""#)),
        ("text of no size", text("0"), text("1")),
        (
            "a negative width",
            line(r#"stroke-width="-1""#),
            line(r#"stroke-width="1""#),
        ),
    ] {
        assert_eq!(check(&bad).err(), Some(SvgRefusal::BadGeometry), "{name}");
        assert_eq!(check(&sound).err(), None, "{name}'s twin");
    }
}

/// The renderer turns an arc into more curves the larger its radii, here more than memory holds.
/// Reading it that way in the shell would never return, so this one is a hang without the fix.
#[test]
fn an_arc_is_never_expanded_in_the_shell() {
    let arc = |radius: &str| svg(&format!(r#"<path d="M0 0A{radius} 5 0 1 1 9 9"/>"#));
    assert_eq!(check(&arc("1e300")).err(), Some(SvgRefusal::BadGeometry));
    assert_eq!(check(&arc("1000001")).err(), Some(SvgRefusal::BadGeometry));
    assert_eq!(check(&arc("1000000")).err(), None);
}

/// Each would leave a label reading otherwise than its source says, such as 100 for a 10 whose
/// last zero is hidden. The same property is drawn on the other kind.
#[test]
fn text_with_a_property_the_renderer_ignores_there_stays_code() {
    let resources = r#"<clipPath id="c"><rect width="1" height="1"/></clipPath>
        <mask id="m" maskUnits="userSpaceOnUse" width="1" height="1"/>"#;
    let spans = |text: &str, span: &str| {
        svg(&format!(
            "{resources}<text {text}>10<tspan {span}>0</tspan></text>"
        ))
    };
    for (name, value) in [
        ("clip-path", "url(#c)"),
        ("mask", "url(#m)"),
        ("opacity", "0"),
        ("text-rendering", "optimizeSpeed"),
        ("transform", "scale(2)"),
        ("writing-mode", "tb"),
        ("baseline-shift", "super"),
    ] {
        let attribute = format!(r#"{name}="{value}""#);
        let style = format!(r#"style="{name}: {value}""#);
        let forms = if name == "transform" {
            vec![attribute]
        } else {
            vec![attribute, style]
        };
        for form in forms {
            let (on_text, on_span) = (
                check(&spans(&form, "")).err(),
                check(&spans("", &form)).err(),
            );
            let (drawn, ignored) = if name == "baseline-shift" {
                (on_span, on_text)
            } else {
                (on_text, on_span)
            };
            assert_eq!(drawn, None, "{form}");
            assert_eq!(ignored, Some(SvgRefusal::Ignored), "{form}");
        }
    }
}

#[test]
fn a_name_the_renderer_ignores_stays_code() {
    for (attribute, refusal) in [
        (r#"pathLength="100""#, SvgRefusal::UnlistedAttribute),
        (r#"fr="1""#, SvgRefusal::UnlistedAttribute),
        (r#"white-space="pre""#, SvgRefusal::UnlistedAttribute),
        (r#"style="white-space: pre""#, SvgRefusal::UnsafeStyle),
        (
            r#"font-variant="small-caps""#,
            SvgRefusal::UnlistedAttribute,
        ),
        (r#"style="Fill: red""#, SvgRefusal::UnsafeStyle),
    ] {
        let source = svg(&format!(r#"<circle r="4" {attribute}/>"#));
        assert_eq!(check(&source).err(), Some(refusal), "{attribute}");
    }
}

#[test]
fn a_style_the_renderer_reads_otherwise_stays_code() {
    let styled = |style: &str| svg(&format!(r#"<circle r="4" style="{style}"/>"#));
    let cut = styled("fill:; stroke: red");
    assert_eq!(check(&cut).err(), Some(SvgRefusal::UnsafeStyle));
    assert_eq!(check(&styled(" fill : blue ;; stroke: red;")).err(), None);
}

#[test]
fn an_element_or_reference_the_renderer_skips_stays_code() {
    use SvgRefusal::{Misplaced, Reference};
    let clip = r#"<clipPath id="c"><rect width="1" height="1"/></clipPath>"#;
    let gradient = r#"<linearGradient id="g"><stop offset="0"/></linearGradient>"#;
    let filled = |id: &str| {
        svg(&format!(
            r#"{clip}{gradient}<circle r="4" fill="url(#{id})"/>"#
        ))
    };
    let clipped = |id: &str| svg(&format!(r#"{clip}{gradient}<g clip-path="url(#{id})"/>"#));
    for (name, source, refusal) in [
        ("a gradient fill", filled("g"), None),
        ("a clip as a fill", filled("c"), Some(Reference)),
        ("a fill from nothing", filled("no"), Some(Reference)),
        ("a clip", clipped("c"), None),
        ("a gradient as a clip", clipped("g"), Some(Reference)),
        ("a clip from nothing", clipped("no"), Some(Reference)),
        (
            "a use of nothing",
            svg(r##"<use href="#no"/>"##),
            Some(Reference),
        ),
        (
            "a stray stop",
            svg(r#"<stop offset="0"/>"#),
            Some(Misplaced),
        ),
        ("a stray tspan", svg("<tspan>a</tspan>"), Some(Misplaced)),
        (
            "a shape in text",
            svg("<text><rect/></text>"),
            Some(Misplaced),
        ),
        (
            "a shape in a shape",
            svg("<rect><rect/></rect>"),
            Some(Misplaced),
        ),
        (
            "a group in a clip",
            svg(r#"<clipPath id="c"><g/></clipPath>"#),
            Some(Misplaced),
        ),
    ] {
        assert_eq!(check(&source).err(), refusal, "{name}");
    }
}

#[test]
fn a_flat_shape_takes_no_gradient_sized_by_its_box() {
    let stroked = |shape: &str, units: &str| {
        svg(&format!(
            r#"<linearGradient id="g" gradientUnits="{units}"><stop offset="0"/></linearGradient>
            <{shape} stroke="url(#g)"/>"#
        ))
    };
    for (shape, flat) in [
        (r#"line x2="9""#, true),
        (r#"line x2="9" y2="9""#, false),
        (r#"path d="M1 1V9""#, true),
        (r#"path d="M1 1L9 9""#, false),
        (r#"polyline points="1 1 9 1""#, true),
        (r#"path d="M1 5A4 4 0 0 1 9 5""#, false),
        (r#"path d="M1 5A1 1 0 0 1 9 5""#, false),
        (r#"path d="M1 5A0 4 0 0 1 9 5""#, true),
        (r#"path d="M1 5A900000 900000 0 0 1 9 5""#, true),
        (r#"path d="M1 5q4 0 8 0t8 0""#, true),
        (r#"path d="M1 5s4 4 8 0""#, false),
    ] {
        let refused = flat.then_some(SvgRefusal::BoundingBoxUnits);
        let boxed = check(&stroked(shape, "objectBoundingBox")).err();
        assert_eq!(boxed, refused, "{shape}");
        assert_eq!(
            check(&stroked(shape, "userSpaceOnUse")).err(),
            None,
            "{shape}"
        );
    }
}
