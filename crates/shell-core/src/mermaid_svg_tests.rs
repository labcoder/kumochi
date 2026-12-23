use roxmltree::{Document, Node};

use super::*;
use crate::svg_check::check;

/// The checked SVG of `chart`.
fn drawn(chart: &str) -> String {
    let svg = to_svg(chart, &Theme::light(), &Cancel::new()).expect("a flowchart");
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

#[test]
fn the_group_title_and_its_plate_follow_the_entering_arrow_in_svg() {
    let svg = drawn("flowchart TB\nsubgraph g [While Kumo answers]\nB[Draw]\nend\nA[Write] --> B");
    let svg = Document::parse(&svg).unwrap();
    let title = named(&svg, "text")
        .into_iter()
        .find(|node| node.text() == Some("While Kumo answers"))
        .expect("group title");
    let plate = title.prev_sibling_element().expect("title plate");
    assert!(plate.has_tag_name("rect"));
    assert_eq!(
        plate.attribute("fill"),
        Some(format!("#{:06x}", Theme::light().surface.get()).as_str())
    );
    assert_eq!(plate.attribute("fill-opacity"), Some("1"));
    assert_eq!(plate.attribute("stroke"), None);
    let outline = named(&svg, "rect")
        .into_iter()
        .find(|node| node.attribute("fill") == Some("none"))
        .expect("group frame");
    let arrow = named(&svg, "polyline")[0];
    let paint_order: Vec<_> = svg
        .descendants()
        .filter(|node| [outline, arrow, plate, title].contains(node))
        .collect();
    assert_eq!(paint_order, [outline, arrow, plate, title]);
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
        let svg = to_svg("flowchart LR\nA[Start]", &theme, &Cancel::new()).unwrap();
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
        assert_eq!(
            to_svg(source, &Theme::light(), &Cancel::new()),
            None,
            "{source}"
        );
    }
}

#[test]
fn the_limits_are_the_whole_charts_however_it_is_grouped() {
    let refused = |chart: &str| to_svg(chart, &Theme::light(), &Cancel::new()).is_none();
    let nodes = |from: usize, to: usize| {
        let lines: Vec<_> = (from..to).map(|n| format!("n{n}\n")).collect();
        lines.concat()
    };
    let grouped = |n: usize| {
        let (inner, outer) = (nodes(0, 25), nodes(25, n));
        format!("flowchart LR\nsubgraph a\n{inner}subgraph b\n{outer}end\nend")
    };
    drawn(&format!("flowchart LR\n{}", nodes(0, 48)));
    assert!(refused(&format!("flowchart LR\n{}", nodes(0, 49))));
    drawn(&grouped(48));
    assert!(refused(&grouped(49)), "49 nodes, 25 and 24 to a group");

    let links = |n: usize| {
        let (one, two) = ("a1 --> a2\n".repeat(48), "b1 --> b2\n".repeat(n - 48));
        format!("flowchart LR\nsubgraph a\n{one}end\nsubgraph b\n{two}end")
    };
    drawn(&links(96));
    assert!(refused(&links(97)), "97 links, 48 and 49 to a group");
}

#[test]
fn a_chart_may_use_any_name_of_its_own() {
    for chart in [
        "flowchart LR\na --> b --> c --> d",
        "flowchart LR\nsubgraph d [Title]\na\nend",
        "flowchart LR\nchart --> chart0 --> chart1",
        "flowchart LR\nsubgraph chart0 [Title]\nmermaid\nend",
    ] {
        drawn(chart);
    }
}

#[test]
fn a_cancelled_chart_is_not_laid_out() {
    let cancel = Cancel::new();
    cancel.cancel();
    let chart = "flowchart LR\nA --> B";
    assert_eq!(to_svg(chart, &Theme::light(), &cancel), None);
}

#[test]
fn a_label_xml_cannot_hold_is_refused_by_the_check() {
    let svg = to_svg(
        "flowchart LR\nA[\"a\u{1}b\"]",
        &Theme::light(),
        &Cancel::new(),
    );
    assert!(svg.is_none_or(|svg| check(&svg).is_err()));
}
