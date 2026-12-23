//! Checks an SVG block from a model's answer before anything draws it. An element, attribute or
//! style property not on the allowlist is refused. This check is the first of two layers; the
//! renderer's own bounds are the second (`docs/development/svg-check.md`).

use std::collections::HashMap;
use std::fmt;

use roxmltree::{Document, Node, NodeId, NodeType};

mod geometry;
mod reference;
mod style;

pub use geometry::MAX_COORDINATE;
use reference::Use;

/// The largest block the check reads, in bytes of source.
pub const MAX_BYTES: usize = kumochi_svg_draw::SOURCE_CAP;
/// The deepest element nesting, the root counting as one, with each reference's content one level
/// below the element that refers to it.
pub const MAX_DEPTH: usize = 32;
/// The most elements, with each reference counting its whole target again.
pub const MAX_ELEMENTS: u64 = 5000;
/// The most points across expanded paths and primitive shapes.
pub const MAX_POINTS: u64 = 50_000;
/// The largest width, height or `viewBox` side.
pub const MAX_SIDE: f64 = 4096.0;
/// The most diagrams one answer may show, SVG and Mermaid together; a later one stays code unread,
/// whatever became of these.
pub const MAX_BLOCKS_PER_ANSWER: usize = 2;
/// The longest title [`CheckedSvg::title`] gives.
pub const TITLE_CHARS: usize = 200;

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

const ELEMENTS: [&str; 21] = [
    "circle",
    "clipPath",
    "defs",
    "desc",
    "ellipse",
    "g",
    "line",
    "linearGradient",
    "mask",
    "path",
    "pattern",
    "polygon",
    "polyline",
    "radialGradient",
    "rect",
    "stop",
    "svg",
    "text",
    "title",
    "tspan",
    "use",
];

/// Attributes that are not style properties. `href` and `style` have their own rules. The renderer
/// ignores `pathLength` and `fr` without a word, so neither is here.
const ATTRIBUTES: [&str; 39] = [
    "class",
    "clipPathUnits",
    "cx",
    "cy",
    "d",
    "dx",
    "dy",
    "fx",
    "fy",
    "gradientTransform",
    "gradientUnits",
    "height",
    "id",
    "lengthAdjust",
    "maskContentUnits",
    "maskUnits",
    "offset",
    "patternContentUnits",
    "patternTransform",
    "patternUnits",
    "points",
    "preserveAspectRatio",
    "r",
    "rotate",
    "rx",
    "ry",
    "spreadMethod",
    "textLength",
    "transform",
    "type",
    "version",
    "viewBox",
    "width",
    "x",
    "x1",
    "x2",
    "y",
    "y1",
    "y2",
];

/// Why a block stays code. Kinds only: the source is the model's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SvgRefusal {
    #[error("the block is over the size limit")]
    TooLarge,
    #[error("the block is not well-formed XML")]
    Malformed,
    #[error("the block has a document type declaration")]
    Doctype,
    #[error("the block has a processing instruction")]
    ProcessingInstruction,
    #[error("the root element is not svg")]
    RootNotSvg,
    #[error("an element is not on the list")]
    UnlistedElement,
    #[error("an attribute is not on the list")]
    UnlistedAttribute,
    #[error("a reference points outside the block")]
    ExternalReference,
    #[error("a style declaration is not allowed")]
    UnsafeStyle,
    #[error("a clip path, mask, pattern or flat shape's paint is sized by its object")]
    BoundingBoxUnits,
    #[error("a size is missing, not finite, zero or over the limit")]
    BadSize,
    #[error("a reference is circular, its id is not unique, or nothing it can use has that id")]
    Reference,
    #[error("an element is where the renderer skips it")]
    Misplaced,
    #[error("text has a property the renderer doesn't apply to it")]
    Ignored,
    #[error("a shape's data, a length or a transform is malformed or out of range")]
    BadGeometry,
    #[error("the elements nest too deep")]
    TooDeep,
    #[error("the block has too many elements")]
    TooManyElements,
    #[error("the block's shapes have too many points")]
    TooManyPoints,
}

/// A block that passed the check. Only this type hands its source to a renderer.
#[derive(Clone, Copy, PartialEq)]
pub struct CheckedSvg<'a> {
    source: &'a str,
    size: [f32; 2],
}

impl<'a> CheckedSvg<'a> {
    pub fn source(&self) -> &'a str {
        self.source
    }

    /// The width and height it draws at, in its own units.
    pub fn size(&self) -> [f32; 2] {
        self.size
    }

    /// The title the SVG gives itself, on one line of at most [`TITLE_CHARS`], for a reader who
    /// can't see the picture. None without one.
    pub fn title(&self) -> Option<String> {
        let document = Document::parse(self.source).ok()?;
        let title = document
            .root_element()
            .children()
            .find(|node| node.is_element() && node.tag_name().name() == "title")?;
        let text: String = title
            .descendants()
            .filter_map(|n| n.is_text().then(|| n.text())?)
            .collect();
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!line.is_empty()).then(|| line.chars().take(TITLE_CHARS).collect())
    }
}

impl fmt::Debug for CheckedSvg<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheckedSvg")
            .field("bytes", &self.source.len())
            .finish()
    }
}

/// Checks one SVG block's source.
///
/// # Errors
/// The first rule the block breaks.
pub fn check(source: &str) -> Result<CheckedSvg<'_>, SvgRefusal> {
    if source.len() > MAX_BYTES {
        return Err(SvgRefusal::TooLarge);
    }
    // Distinguish a DTD from other XML errors before roxmltree rejects it.
    if contains_ignoring_case(source, "<!doctype") {
        return Err(SvgRefusal::Doctype);
    }
    let document = Document::parse(source).map_err(|_| SvgRefusal::Malformed)?;
    let root = document.root_element();
    if root.tag_name().name() != "svg" || !in_svg(root) {
        return Err(SvgRefusal::RootNotSvg);
    }
    let size = natural(root)?;
    let mut expansion = Expansion::default();
    for node in document.descendants() {
        match node.node_type() {
            NodeType::PI => return Err(SvgRefusal::ProcessingInstruction),
            NodeType::Element => expansion.admit(node)?,
            NodeType::Root | NodeType::Comment | NodeType::Text => {}
        }
    }
    expansion.cost(root, 1)?;
    Ok(CheckedSvg { source, size })
}

fn in_svg(node: Node<'_, '_>) -> bool {
    node.tag_name().namespace().is_none_or(|ns| ns == SVG_NS)
}

fn contains_ignoring_case(text: &str, lower: &str) -> bool {
    text.as_bytes()
        .windows(lower.len())
        .any(|window| window.eq_ignore_ascii_case(lower.as_bytes()))
}

fn element_rules(node: Node<'_, '_>) -> Result<(), SvgRefusal> {
    let name = node.tag_name().name();
    if !in_svg(node) || !ELEMENTS.contains(&name) {
        return Err(SvgRefusal::UnlistedElement);
    }
    if !reference::placed(node) {
        return Err(SvgRefusal::Misplaced);
    }
    match name {
        "svg" | "use" => size(node),
        "clipPath" => user_space(node, "clipPathUnits"),
        "mask" => {
            user_space(node, "maskUnits")?;
            user_space(node, "maskContentUnits")?;
            size(node)
        }
        "pattern" => {
            user_space(node, "patternUnits")?;
            size(node)
        }
        _ => Ok(()),
    }
}

// usvg copies object-sized clip and mask content into every element that uses it.
fn user_space(node: Node<'_, '_>, units: &str) -> Result<(), SvgRefusal> {
    match (units, node.attribute(units)) {
        (_, Some("userSpaceOnUse")) | ("clipPathUnits" | "maskContentUnits", None) => Ok(()),
        _ => Err(SvgRefusal::BoundingBoxUnits),
    }
}

fn size(node: Node<'_, '_>) -> Result<(), SvgRefusal> {
    // One inferred side can exceed the bound; omitted mask sides default to 120% of the viewport.
    match (node.attribute("width"), node.attribute("height")) {
        (Some(width), Some(height)) => {
            side(width)?;
            side(height)?;
        }
        (None, None) if node.tag_name().name() != "mask" => {}
        _ => return Err(SvgRefusal::BadSize),
    }
    node.attribute("viewBox")
        .map_or(Ok(()), |text| view_box(text).map(drop))
}

/// The size the renderer gives the root: its own sides, or its `viewBox`'s without them.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a side is at most 4,096, and the renderer keeps it as an f32"
)]
fn natural(root: Node<'_, '_>) -> Result<[f32; 2], SvgRefusal> {
    let [across, down] = match (root.attribute("width"), root.attribute("height")) {
        (Some(width), Some(height)) => [side(width)?, side(height)?],
        _ => view_box(root.attribute("viewBox").ok_or(SvgRefusal::BadSize)?)?,
    };
    Ok([across as f32, down as f32])
}

/// A width or height, in pixels.
fn side(text: &str) -> Result<f64, SvgRefusal> {
    let value = text.trim();
    number(value.strip_suffix("px").unwrap_or(value)).and_then(within_side)
}

/// The width and height of a `viewBox`.
fn view_box(text: &str) -> Result<[f64; 2], SvgRefusal> {
    let mut values = text
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .map(number);
    let (Some(left), Some(top), Some(width), Some(height), None) = (
        values.next().transpose()?,
        values.next().transpose()?,
        values.next().transpose()?,
        values.next().transpose()?,
        values.next(),
    ) else {
        return Err(SvgRefusal::BadSize);
    };
    if !geometry::in_range(left) || !geometry::in_range(top) {
        return Err(SvgRefusal::BadSize);
    }
    Ok([within_side(width)?, within_side(height)?])
}

fn number(text: &str) -> Result<f64, SvgRefusal> {
    text.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or(SvgRefusal::BadSize)
}

fn within_side(value: f64) -> Result<f64, SvgRefusal> {
    if value > 0.0 && value <= MAX_SIDE {
        Ok(value)
    } else {
        Err(SvgRefusal::BadSize)
    }
}

fn points(node: Node<'_, '_>) -> u64 {
    let data = match node.tag_name().name() {
        "path" => node.attribute("d"),
        "polygon" | "polyline" => node.attribute("points"),
        "line" => return 2,
        "rect" | "circle" | "ellipse" => return 8,
        _ => None,
    };
    let mut count = 0;
    let mut in_digits = false;
    for byte in data.unwrap_or_default().bytes() {
        let digit = byte.is_ascii_digit();
        if (digit && !in_digits) || byte.eq_ignore_ascii_case(&b'z') {
            count += 1;
        }
        in_digits = digit;
    }
    count
}

#[derive(Clone, Copy)]
struct Cost {
    elements: u64,
    points: u64,
    height: usize,
}

enum Visit {
    Open,
    Done(Cost),
}

/// The tree as a renderer expands it: every `href` and `url(#id)` brings its target's content in
/// again, so a `use` chain or a shared pattern can't multiply past the limits.
#[derive(Default)]
struct Expansion<'a, 'input> {
    ids: HashMap<&'a str, Node<'a, 'input>>,
    references: HashMap<NodeId, Vec<(Use, &'a str)>>,
    visits: HashMap<NodeId, Visit>,
}

impl<'a, 'input> Expansion<'a, 'input> {
    fn admit(&mut self, node: Node<'a, 'input>) -> Result<(), SvgRefusal> {
        element_rules(node)?;
        let site = style::PaintSite::of(node);
        let read = |name: &str| {
            let ignored = style::is_ignored(node.tag_name().name(), name);
            (!ignored).then_some(()).ok_or(SvgRefusal::Ignored)
        };
        let mut targets = Vec::new();
        for attribute in node.attributes() {
            let (name, value) = (attribute.name(), attribute.value());
            let urls = style::url_targets(value)?;
            read(name)?;
            match (attribute.namespace(), name) {
                (None | Some(XLINK_NS), "href") => {
                    targets.push((Use::linked_by(node), style::fragment(value)?));
                }
                (None, "style") => {
                    for (name, value) in style::declarations(site, value)? {
                        read(name)?;
                        let urls = style::url_targets(value)?;
                        targets.extend(urls.into_iter().map(|id| (Use::named(name), id)));
                    }
                }
                (None, _) if ATTRIBUTES.contains(&name) => geometry::attribute(name, value)?,
                (None, _) if style::is_property(name) => {
                    style::property(site, name, value)?;
                    targets.extend(urls.into_iter().map(|id| (Use::named(name), id)));
                }
                (Some(XML_NS), "space" | "lang") => {}
                _ => return Err(SvgRefusal::UnlistedAttribute),
            }
        }
        if let Some(id) = node.attribute("id")
            && self.ids.insert(id, node).is_some()
        {
            return Err(SvgRefusal::Reference);
        }
        if !targets.is_empty() {
            self.references.insert(node.id(), targets);
        }
        Ok(())
    }

    fn cost(&mut self, node: Node<'a, 'input>, depth: usize) -> Result<Cost, SvgRefusal> {
        if depth > MAX_DEPTH {
            return Err(SvgRefusal::TooDeep);
        }
        match self.visits.get(&node.id()) {
            Some(Visit::Open) => return Err(SvgRefusal::Reference),
            Some(Visit::Done(cost)) if depth + cost.height - 1 > MAX_DEPTH => {
                return Err(SvgRefusal::TooDeep);
            }
            Some(Visit::Done(cost)) => return Ok(*cost),
            None => {}
        }
        self.visits.insert(node.id(), Visit::Open);
        let mut total = Cost {
            elements: 1,
            points: points(node),
            height: 1,
        };
        let referenced = (self.references.get(&node.id()).into_iter().flatten())
            .map(|(by, id)| {
                let target = *self.ids.get(id).ok_or(SvgRefusal::Reference)?;
                by.check(node, target).map(|()| target)
            })
            .collect::<Result<Vec<_>, _>>()?;
        for part in node.children().filter(Node::is_element).chain(referenced) {
            let cost = self.cost(part, depth + 1)?;
            total.elements = total.elements.saturating_add(cost.elements);
            total.points = total.points.saturating_add(cost.points);
            total.height = total.height.max(cost.height + 1);
            if total.elements > MAX_ELEMENTS {
                return Err(SvgRefusal::TooManyElements);
            }
            if total.points > MAX_POINTS {
                return Err(SvgRefusal::TooManyPoints);
            }
        }
        if total.points > MAX_POINTS {
            return Err(SvgRefusal::TooManyPoints);
        }
        self.visits.insert(node.id(), Visit::Done(total));
        Ok(total)
    }
}

#[cfg(test)]
mod tests;
