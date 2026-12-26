//! What may refer to what, and what may sit where. The renderer skips an element out of place, and
//! a reference to nothing or to the wrong kind can take the shape that makes it along, without a
//! word.

use roxmltree::Node;

use super::{SvgRefusal, geometry};

/// What a reference takes its target for.
#[derive(Clone, Copy)]
pub(super) enum Use {
    /// A `use` draws it.
    Draw,
    /// A gradient takes its stops and sides.
    Gradient,
    /// A pattern takes its tile.
    Pattern,
    Clip,
    Mask,
    Fill,
    Stroke,
    /// Nothing the renderer follows.
    Nothing,
}

impl Use {
    /// The use an `href` on `node` makes.
    pub(super) fn linked_by(node: Node<'_, '_>) -> Self {
        match node.tag_name().name() {
            "use" => Self::Draw,
            "linearGradient" | "radialGradient" => Self::Gradient,
            "pattern" => Self::Pattern,
            _ => Self::Nothing,
        }
    }

    /// The use a `url` in the style property `name` makes.
    pub(super) fn named(name: &str) -> Self {
        match name {
            "clip-path" => Self::Clip,
            "mask" => Self::Mask,
            "fill" => Self::Fill,
            "stroke" => Self::Stroke,
            _ => Self::Nothing,
        }
    }

    /// Checks that `from` can use `target` so.
    pub(super) fn check(self, from: Node<'_, '_>, target: Node<'_, '_>) -> Result<(), SvgRefusal> {
        let kind = target.tag_name().name();
        let gradient = matches!(kind, "linearGradient" | "radialGradient");
        let usable = match self {
            Self::Draw => is_shape(kind) || matches!(kind, "g" | "svg" | "text" | "use"),
            Self::Gradient => gradient,
            Self::Pattern => kind == "pattern",
            Self::Clip => kind == "clipPath",
            Self::Mask => kind == "mask",
            Self::Fill | Self::Stroke => gradient || kind == "pattern",
            Self::Nothing => false,
        };
        if !usable {
            return Err(SvgRefusal::Reference);
        }
        // shortcut: units a gradient takes through its `href` count as missing, so a flat shape
        // painted by one stays code; follow the `href` if real drawings need it.
        if matches!(self, Self::Stroke)
            && gradient
            && target.attribute("gradientUnits") != Some("userSpaceOnUse")
            && geometry::is_flat(from)
        {
            return Err(SvgRefusal::BoundingBoxUnits);
        }
        Ok(())
    }
}

/// Whether the renderer draws `node` where it sits.
pub(super) fn placed(node: Node<'_, '_>) -> bool {
    let Some(parent) = node.parent_element() else {
        return true;
    };
    match (parent.tag_name().name(), node.tag_name().name()) {
        (_, "title" | "desc") => true,
        ("text" | "tspan", kind) => kind == "tspan",
        (_, "tspan") => false,
        ("linearGradient" | "radialGradient", kind) => kind == "stop",
        (_, "stop") => false,
        ("clipPath", kind) => is_shape(kind) || matches!(kind, "text" | "use"),
        (parent, _) => !is_shape(parent) && parent != "use",
    }
}

fn is_shape(kind: &str) -> bool {
    matches!(
        kind,
        "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline" | "rect"
    )
}
