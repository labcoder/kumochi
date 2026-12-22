//! Inline declarations and presentation attributes share the same rules. A resource paint must
//! be charged where it is drawn, not inherited from a container.

use roxmltree::Node;

use super::{SvgRefusal, geometry};

/// Style properties, as attributes or declarations. No `filter`, `marker` or `marker-*`,
/// and no `white-space` or `font-variant`: the renderer ignores the first without a word, and
/// draws the second only in a face with small capitals of its own.
const PROPERTIES: [&str; 37] = [
    "alignment-baseline",
    "baseline-shift",
    "clip-path",
    "clip-rule",
    "color",
    "display",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "font-family",
    "font-size",
    "font-stretch",
    "font-style",
    "font-weight",
    "letter-spacing",
    "mask",
    "opacity",
    "overflow",
    "paint-order",
    "shape-rendering",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-anchor",
    "text-decoration",
    "text-rendering",
    "visibility",
    "word-spacing",
    "writing-mode",
];

/// The functions a declaration may call; `url` only as `url(#id)`.
const FUNCTIONS: [&str; 5] = ["hsl", "hsla", "rgb", "rgba", "url"];

pub(super) fn is_property(name: &str) -> bool {
    PROPERTIES.contains(&name)
}

/// Whether the renderer draws the element `kind` as if `name` weren't on it, without a word. A
/// `tspan` is a run of its text's letters, never a group that could be faded, cut or moved.
pub(super) fn is_ignored(kind: &str, name: &str) -> bool {
    match kind {
        "text" => name == "baseline-shift",
        "tspan" => matches!(
            name,
            "clip-path" | "mask" | "opacity" | "text-rendering" | "transform" | "writing-mode"
        ),
        _ => false,
    }
}

/// `#id` and nothing else: no other document, no `data:`.
pub(super) fn fragment(reference: &str) -> Result<&str, SvgRefusal> {
    reference
        .strip_prefix('#')
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)))
        .ok_or(SvgRefusal::ExternalReference)
}

/// Every `url(#id)` target in an attribute value; any other `url(` is refused.
pub(super) fn url_targets(value: &str) -> Result<Vec<&str>, SvgRefusal> {
    let lower = value.to_ascii_lowercase();
    lower
        .match_indices("url(")
        .map(|(at, _)| {
            let rest = &value[at + "url(".len()..];
            let inner = rest.split_once(')').ok_or(SvgRefusal::ExternalReference)?.0;
            fragment(inner.trim())
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) enum PaintSite {
    LeafShape,
    Other,
}

impl PaintSite {
    pub(super) fn of(node: Node<'_, '_>) -> Self {
        if matches!(
            node.tag_name().name(),
            "path" | "line" | "rect" | "circle" | "ellipse" | "polygon" | "polyline"
        ) && !node.children().any(|child| child.is_element())
        {
            Self::LeafShape
        } else {
            Self::Other
        }
    }
}

/// A `style` attribute: its `name: value` pairs, split by `;`. The renderer matches names as they
/// are written, and drops everything after what its own reader can't follow, so both must read the
/// same pairs.
pub(super) fn declarations(site: PaintSite, text: &str) -> Result<Vec<(&str, &str)>, SvgRefusal> {
    let mut pairs = Vec::new();
    for declaration in text.split(';').filter(|part| !part.trim().is_empty()) {
        let (name, value) = declaration.split_once(':').ok_or(SvgRefusal::UnsafeStyle)?;
        let name = name.trim();
        if !is_property(name) {
            return Err(SvgRefusal::UnsafeStyle);
        }
        property(site, name, value)?;
        pairs.push((name, value.trim()));
    }
    let read = simplecss::DeclarationTokenizer::from(text).map(|pair| (pair.name, pair.value));
    if read.eq(pairs.iter().copied()) {
        Ok(pairs)
    } else {
        Err(SvgRefusal::UnsafeStyle)
    }
}

pub(super) fn property(site: PaintSite, name: &str, value: &str) -> Result<(), SvgRefusal> {
    if !plain_value(value) {
        return Err(SvgRefusal::UnsafeStyle);
    }
    if matches!(name, "fill" | "stroke" | "clip-path" | "mask")
        && value.trim().eq_ignore_ascii_case("inherit")
    {
        return Err(SvgRefusal::UnsafeStyle);
    }
    if matches!(name, "fill" | "stroke")
        && super::contains_ignoring_case(value, "url(")
        && !matches!(site, PaintSite::LeafShape)
    {
        return Err(SvgRefusal::UnsafeStyle);
    }
    geometry::property(name, value)
}

/// A value with no CSS syntax beyond words, numbers, colors, balanced quotes and listed functions:
/// no escape, comment, at-rule, `!important` or nested block can hide in it.
fn plain_value(value: &str) -> bool {
    let chars_ok = value
        .chars()
        .all(|c| c.is_alphanumeric() || c.is_whitespace() || "#%.,()+-_'\"".contains(c));
    let quotes_ok = value.matches('\'').count().is_multiple_of(2)
        && value.matches('"').count().is_multiple_of(2);
    let functions_ok = value.match_indices('(').all(|(at, _)| {
        let name = value[..at]
            .rsplit(|c: char| !(c.is_ascii_alphabetic() || c == '-'))
            .next()
            .unwrap_or_default();
        FUNCTIONS.contains(&name.to_ascii_lowercase().as_str())
    });
    chars_ok && quotes_ok && functions_ok
}
