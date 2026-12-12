//! Inline declarations and presentation attributes share the same rules. A resource paint must
//! be charged where it is drawn, not inherited from a container.

use roxmltree::Node;

use super::SvgRefusal;

/// Style properties, as attributes or declarations. No `filter`, `marker` or `marker-*`.
const PROPERTIES: [&str; 39] = [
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
    "font-variant",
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
    "white-space",
    "word-spacing",
    "writing-mode",
];

/// The functions a declaration may call; `url` only as `url(#id)`.
const FUNCTIONS: [&str; 5] = ["hsl", "hsla", "rgb", "rgba", "url"];

pub(super) fn is_property(name: &str) -> bool {
    PROPERTIES.contains(&name)
}

/// `#id` and nothing else: no other document, no `data:`.
pub(super) fn fragment(reference: &str) -> Result<&str, SvgRefusal> {
    reference
        .strip_prefix('#')
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)))
        .ok_or(SvgRefusal::ExternalReference)
}

/// Collects every `url(#id)` target in an attribute value and refuses any other `url(`.
pub(super) fn url_targets<'a>(
    value: &'a str,
    targets: &mut Vec<&'a str>,
) -> Result<(), SvgRefusal> {
    let lower = value.to_ascii_lowercase();
    for (at, _) in lower.match_indices("url(") {
        let rest = &value[at + "url(".len()..];
        let inner = rest.split_once(')').ok_or(SvgRefusal::ExternalReference)?.0;
        targets.push(fragment(inner.trim())?);
    }
    Ok(())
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

/// A `style` attribute: `name: value` pairs split by `;`.
pub(super) fn declarations(site: PaintSite, text: &str) -> Result<(), SvgRefusal> {
    for declaration in text.split(';').filter(|part| !part.trim().is_empty()) {
        let (name, value) = declaration.split_once(':').ok_or(SvgRefusal::UnsafeStyle)?;
        let name = name.trim().to_ascii_lowercase();
        if !is_property(&name) {
            return Err(SvgRefusal::UnsafeStyle);
        }
        property(site, &name, value)?;
    }
    Ok(())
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
    Ok(())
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
