//! The style rules: `style` attributes and `<style>` sheets pass the same property list, and a
//! reference may only name an element in the block.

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

/// A `style` attribute: `name: value` pairs split by `;`.
pub(super) fn declarations(text: &str) -> Result<(), SvgRefusal> {
    for declaration in text.split(';').filter(|part| !part.trim().is_empty()) {
        let (name, value) = declaration.split_once(':').ok_or(SvgRefusal::UnsafeStyle)?;
        if !is_property(&name.trim().to_ascii_lowercase()) || !plain_value(value) {
            return Err(SvgRefusal::UnsafeStyle);
        }
    }
    Ok(())
}

/// A `<style>` element: plain rules with no at-rule and no `url(`, because a selector can apply one
/// reference to every element, past the per-element count.
pub(super) fn sheet(node: Node<'_, '_>) -> Result<(), SvgRefusal> {
    let mut text = String::new();
    for child in node.children() {
        let part = if child.is_text() { child.text() } else { None };
        text.push_str(part.ok_or(SvgRefusal::UnsafeStyle)?);
    }
    if text.to_ascii_lowercase().contains("url(") {
        return Err(SvgRefusal::UnsafeStyle);
    }
    let mut rest = text.as_str();
    while let Some((selector, after)) = rest.split_once('{') {
        let (block, after) = after.split_once('}').ok_or(SvgRefusal::UnsafeStyle)?;
        let selector_chars =
            |c: char| c.is_alphanumeric() || c.is_whitespace() || "#.,>*:-_".contains(c);
        if selector.trim().is_empty() || !selector.chars().all(selector_chars) {
            return Err(SvgRefusal::UnsafeStyle);
        }
        declarations(block)?;
        rest = after;
    }
    if rest.trim().is_empty() {
        Ok(())
    } else {
        Err(SvgRefusal::UnsafeStyle)
    }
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
