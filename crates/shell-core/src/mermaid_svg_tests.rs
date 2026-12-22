use roxmltree::{Document, Node};

use super::*;
use crate::svg_check::check;

/// The checked SVG of `chart`.
fn drawn(chart: &str) -> String {
    let svg = to_svg(chart, &Theme::light()).expect("a flowchart");
    check(&svg).expect("it passes the check a model's SVG does");
    svg
}

fn named<'a, 'i>(svg: &'a Document<'i>, element: &str) -> Vec<Node<'a, 'i>> {
    let nodes = svg.descendants();
    nodes.filter(|node| node.has_tag_name(element)).collect()
}

fn number(node: Node<'_, '_>, name: &str) -> f32 {
    let value = node.attribute(name).and_then(|value| value.parse().ok());
    value.expect("a number")
}

fn words(svg: &Document<'_>) -> Vec<String> {
    let texts = named(svg, "text");
    texts
        .iter()
        .map(|node| node.text().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn a_chart_keeps_its_boxes_labels_and_arrows() {
    let svg = drawn("flowchart LR\nA[Start] -->|once| B[Done]");
    let svg = Document::parse(&svg).unwrap();
    assert_eq!(words(&svg), ["Start", "Done", "once"]);
    assert_eq!(
        named(&svg, "rect").len(),
        3,
        "two boxes and the link's label"
    );
    assert_eq!(named(&svg, "polyline").len(), 1, "the link");
    assert_eq!(named(&svg, "polygon").len(), 1, "its head");
    let [_, _, width, height] = view_box(&svg);
    assert!(width > height, "it runs left to right: {width} by {height}");
}

fn view_box(svg: &Document<'_>) -> [f32; 4] {
    let sides = svg.root_element().attribute("viewBox").expect("a size");
    let sides: Vec<f32> = sides.split(' ').map(|side| side.parse().unwrap()).collect();
    sides.try_into().expect("four sides")
}

#[test]
fn a_long_label_breaks_into_lines_inside_its_box() {
    let label = "Check that every word of a rather long label still shows in the box";
    let svg = drawn(&format!("flowchart TB\nA[{label}]"));
    let svg = Document::parse(&svg).unwrap();
    let lines = words(&svg);
    assert!(lines.len() > 2, "{lines:?}");
    assert_eq!(lines.join(" "), label);
    let boxed = named(&svg, "rect")[0];
    let (top, height) = (number(boxed, "y"), number(boxed, "height"));
    let (left, width) = (number(boxed, "x"), number(boxed, "width"));
    let mut last = top;
    for text in named(&svg, "text") {
        assert_eq!(text.attribute("text-anchor"), Some("middle"));
        let center = left + width * 0.5;
        assert!((number(text, "x") - center).abs() < 0.01, "centered");
        let baseline = number(text, "y");
        assert!(baseline > last && baseline < top + height, "below the last");
        last = baseline;
    }
}

#[test]
fn every_shape_link_and_group_passes_the_check() {
    let svg = drawn(
        "flowchart TD\n\
         subgraph one [First group]\n\
         A[box] --> B(round)\n\
         B -.-> C([pill])\n\
         end\n\
         C ==> D{choice}\n\
         D <--> E((circle))\n\
         E --- F[(store)]",
    );
    let svg = Document::parse(&svg).unwrap();
    let mut said = words(&svg);
    said.sort_unstable();
    let shown = [
        "First group",
        "box",
        "choice",
        "circle",
        "pill",
        "round",
        "store",
    ];
    assert_eq!(said, shown);
    let dashed = svg
        .descendants()
        .filter(|n| n.has_attribute("stroke-dasharray"));
    assert_eq!(dashed.count(), 1);
}

#[test]
fn markup_in_a_label_stays_words() {
    let svg = drawn("flowchart LR\nA[\"a < b & c > d\"]");
    let svg = Document::parse(&svg).unwrap();
    assert_eq!(words(&svg), ["a < b & c > d"]);
}

#[test]
fn each_theme_colors_the_chart() {
    let inks = [Theme::light(), Theme::default()].map(|theme| {
        let svg = to_svg("flowchart LR\nA[Start]", &theme).unwrap();
        let ink = format!("fill=\"#{:06x}\"", theme.fg.get());
        assert!(svg.contains(&ink), "the label is in the theme's ink");
        ink
    });
    assert_ne!(inks[0], inks[1]);
}

#[test]
fn what_is_no_flowchart_or_draws_nothing_stays_code() {
    for source in [
        "",
        "flowchart LR",
        "sequenceDiagram\nA->>B: hello",
        "flowchart LR\nA[Start] --> B[Done]\nstyle A fill:red",
        "flowchart LR\nA[Start",
    ] {
        assert_eq!(to_svg(source, &Theme::light()), None, "{source}");
    }
    let nodes = |n: usize| {
        let names = (0..n).map(|n| format!("n{n}[Step {n}]\n"));
        format!("flowchart LR\n{}", names.collect::<String>())
    };
    drawn(&nodes(48));
    assert_eq!(to_svg(&nodes(49), &Theme::light()), None);
}

#[test]
fn a_label_xml_cannot_hold_is_refused_by_the_check() {
    let svg = to_svg("flowchart LR\nA[\"a\u{1}b\"]", &Theme::light());
    assert!(svg.is_none_or(|svg| check(&svg).is_err()));
}
