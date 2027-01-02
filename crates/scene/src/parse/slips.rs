//! Small slips a model makes in a new draw call, read as what they plainly mean.
//!
//! Runs only on a record the strict reader refused, and its result goes back through that reader.
//! A slip that changes the meaning or carries content is left as written, so it stays refused.

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{
    from_str,
    value::{RawValue, to_raw_value},
};

use super::ids::{DrawBegin, DrawStep, Fields};
use crate::{
    ErrorCode, StepError,
    record::{
        Align, Color, Direction, Ease, Enter, Head, HighlightStyle, NodeShape, Side, Version,
    },
};

/// List levels read inside one field; a colour key's `[[ms,[x,y]]]` is the deepest valid one.
const MAX_LIST_DEPTH: usize = 3;

/// How a field's slips read. A field that only affects style falls back to its default.
enum Rule {
    Colour,
    /// One of a fixed set of words, after these synonyms.
    Word(fn(&str) -> bool, Synonyms),
    /// A table's list of alignments.
    Aligns,
    /// As `Word`, but an unknown word changes what is drawn and stays refused.
    Kind(Synonyms),
    Time,
    Number,
    /// Numbers with points at this list level, the only place `{"x":1,"y":2}` is one.
    Points(usize),
    Flag,
    Label,
    Point,
    Axis,
    /// As `Colour`, but an unknown colour stays refused.
    NewColour,
}
type Synonyms = &'static [(&'static str, &'static str)];

/// Every kind with an object of its own; `anim` and `mermaid` are the other two.
const OBJECTS: &str =
    "line arrow path shape text callout highlight diagram node edge table row chart series";
const ALIGN: Rule = Rule::Word(known::<Align>, &[("middle", "center")]);
const SIDES: Synonyms = &[("above", "top"), ("below", "bottom"), ("middle", "center")];
const KINDS: Synonyms = &[
    ("rectangle", "rect"),
    ("square", "rect"),
    ("column", "bar"),
    ("donut", "pie"),
];

/// Fields that only place or style an object: `(field, the kinds that have it, rule)`. On another
/// kind they are left out.
const STYLE: &[(&str, &str, Rule)] = &[
    ("color", OBJECTS, Rule::Colour),
    ("fill", "path shape", Rule::Colour),
    ("opacity", OBJECTS, Rule::Number),
    ("enter", OBJECTS, Rule::Word(known::<Enter>, &[])),
    ("dur", OBJECTS, Rule::Time),
    ("delay", OBJECTS, Rule::Time),
    ("delay", "anim", Rule::Time),
    ("at_word", OBJECTS, Rule::Time),
    ("at_word", "anim", Rule::Time),
    ("flow", "edge", Rule::Time),
    ("ease", "anim", Rule::Word(known::<Ease>, &[])),
    ("side", "callout", Rule::Word(known::<Side>, SIDES)),
    (
        "dir",
        "diagram",
        Rule::Word(known::<Direction>, &[("lr", "right"), ("tb", "down")]),
    ),
    ("align", "text", ALIGN),
    ("align", "table", Rule::Aligns),
    (
        "style",
        "highlight",
        Rule::Word(known::<HighlightStyle>, &[]),
    ),
    ("shape", "node", Rule::Word(known::<NodeShape>, &[])),
    ("bend", "line arrow", Rule::Number),
    ("width", "line arrow path shape", Rule::Number),
    ("dash", "line arrow path shape edge", Rule::Flag),
    ("bold", "text", Rule::Flag),
    ("pad", "highlight", Rule::Number),
    ("radius", "shape", Rule::Number),
    ("scale", "path", Rule::Number),
    ("max_width", "text callout", Rule::Number),
    ("size", "shape text", Rule::Number),
    ("box", "shape diagram table chart", Rule::Number),
    ("at", "path shape text callout", Rule::Point),
    ("x", "chart", Rule::Axis),
    ("y", "chart", Rule::Axis),
];

/// Fields that carry content or identity; on another kind they stay refused.
const CONTENT: &[(&str, &str, Rule)] = &[
    ("kind", "shape chart", Rule::Kind(KINDS)),
    // On an edge, a head could reverse the link.
    ("head", "line arrow", Rule::Word(known::<Head>, &[])),
    ("label", "shape node edge axis set", Rule::Label),
    ("title", "begin diagram table chart set", Rule::Label),
    ("name", "series", Rule::Label),
    ("cols", "table", Rule::Label),
    ("categories", "chart", Rule::Label),
    ("from", "line arrow", Rule::Point),
    ("to", "line arrow", Rule::Point),
    ("target", "highlight callout", Rule::Point),
    ("via", "line arrow", Rule::Points(1)),
    ("points", "shape", Rule::Points(1)),
    ("r", "shape", Rule::Number),
    ("data", "series set", Rule::Points(1)),
    ("keys", "anim", Rule::Points(2)),
    ("repeat", "anim", Rule::Number),
    ("yoyo", "anim", Rule::Flag),
    ("emphasis", "row set", Rule::Flag),
    ("stacked", "chart", Rule::Flag),
    ("min", "axis", Rule::Number),
    ("max", "axis", Rule::Number),
    ("ms", "start", Rule::Number),
    ("size", "begin", Rule::Number),
    // A change is nothing but its new value, so an unknown colour there has no default.
    ("color", "set", Rule::NewColour),
];

/// Fields whose `null` stays refused: the ones intake supplies only when they are left out.
const WRITTEN: &[&str] = &["id", "v", "surface"];

/// A refused step with its slips read.
///
/// # Errors
/// When it isn't one well-formed step.
pub(super) fn step(
    bytes: &[u8],
    hints: &mut Vec<(usize, crate::Text)>,
) -> Result<Vec<u8>, StepError> {
    let mut envelope = super::decode::<DrawStep>(bytes)?;
    let step = &mut envelope.step;
    fix(step, "step");
    each(step, "put", |index, op| {
        let mut op = from_str::<Fields>(op).ok().filter(|op| op.0.len() == 1)?;
        let (kind, fields) = op.0.first_entry()?.remove_entry();
        if !puts(&kind) {
            return None;
        }
        let mut fields = from_str::<Fields>(fields.get()).ok()?;
        if matches!(kind.as_str(), "highlight" | "callout")
            && let Some(target) = fields.0.get_mut("target")
            && let Ok(mut boxed) = from_str::<Fields>(target.get())
            && boxed.0.contains_key("box")
            && let Some(text) = boxed.0.remove("text")
        {
            if let Ok(text) = from_str(text.get()) {
                hints.push((index, text));
            }
            *target = raw(&boxed);
        }
        fix(&mut fields, &kind);
        op.0.insert(kind, raw(&fields));
        Some(raw(&op))
    });
    each(step, "set", |_, change| fixed(change, "set"));
    if let Some(start) = step.0.get_mut("start")
        && let Some(read) = fixed(start.get(), "start")
    {
        *start = read;
    }
    serde_json::to_vec(&envelope).map_err(|_| StepError::new(ErrorCode::Malformed))
}

/// A refused begin with its slips read, its only version and surface supplied, and its title
/// standing in for a missing description.
///
/// # Errors
/// When it isn't one well-formed begin.
pub(super) fn begin(bytes: &[u8]) -> Result<Vec<u8>, StepError> {
    let mut envelope = super::decode::<DrawBegin>(bytes)?;
    fix(&mut envelope.begin, "begin");
    let begin = &mut envelope.begin.0;
    begin
        .entry("v".to_owned())
        .or_insert_with(|| raw(&u32::from(Version::V1)));
    begin
        .entry("surface".to_owned())
        .or_insert_with(|| raw(&"overlay"));
    if !begin.contains_key("alt")
        && let Some(title) = begin.get("title").cloned()
    {
        begin.insert("alt".to_owned(), title);
    }
    serde_json::to_vec(&envelope).map_err(|_| StepError::new(ErrorCode::Malformed))
}

/// Rewrites each entry of the list `field`, leaving one that `read` doesn't recognise.
fn each(
    step: &mut Fields,
    field: &str,
    mut read: impl FnMut(usize, &str) -> Option<Box<RawValue>>,
) {
    if let Some(list) = step.0.get_mut(field)
        && let Ok(mut items) = from_str::<Vec<Box<RawValue>>>(list.get())
    {
        for (index, item) in items.iter_mut().enumerate() {
            if let Some(read) = read(index, item.get()) {
                *item = read;
            }
        }
        *list = raw(&items);
    }
}

fn fixed(json: &str, kind: &str) -> Option<Box<RawValue>> {
    let mut fields = from_str::<Fields>(json).ok()?;
    fix(&mut fields, kind);
    Some(raw(&fields))
}

fn fix(fields: &mut Fields, kind: &str) {
    fields.0 = std::mem::take(&mut fields.0)
        .into_iter()
        .filter_map(|(name, value)| {
            if value.get() == "null" && !WRITTEN.contains(&name.as_str()) {
                return None;
            }
            let rule = STYLE
                .iter()
                .chain(CONTENT)
                .find(|(field, kinds, _)| *field == name && has(kinds, kind));
            let value = match rule {
                Some((_, _, rule)) => read(rule, value)?,
                None if misplaced_style(&name, &value, kind) => return None,
                None => value,
            };
            Some((name, value))
        })
        .collect();
}

/// An `x` and `y` are only a place where the layout picks one anyway: on a series they are its data,
/// and a path or shape would be drawn somewhere else. A chart's `"scale":"log"` is its reading.
fn misplaced_style(name: &str, value: &RawValue, kind: &str) -> bool {
    puts(kind)
        && STYLE.iter().any(|(field, ..)| *field == name)
        && match name {
            "x" | "y" => {
                has("node edge diagram table", kind) && from_str::<f64>(value.get()).is_ok()
            }
            "scale" => from_str::<f64>(value.get()).is_ok(),
            _ => true,
        }
}

fn puts(kind: &str) -> bool {
    has(OBJECTS, kind) || matches!(kind, "anim" | "mermaid")
}

fn has(kinds: &str, kind: &str) -> bool {
    kinds.split(' ').any(|one| one == kind)
}

/// The value as the strict reader wants it, unchanged when no rule reads it, or `None` for the
/// field's default.
fn read(rule: &Rule, value: Box<RawValue>) -> Option<Box<RawValue>> {
    let text = from_str::<String>(value.get()).ok();
    match (rule, text) {
        (Rule::Colour, Some(text)) => colour(&text),
        (Rule::Word(known, synonyms), Some(text)) => {
            Some(raw(&word(&text, synonyms))).filter(|word| known(word.get()))
        }
        (Rule::Kind(synonyms), Some(text)) => Some(raw(&word(&text, synonyms))),
        (Rule::Aligns, None) => {
            let Ok(aligns) = from_str::<Vec<Box<RawValue>>>(value.get()) else {
                return Some(value);
            };
            let align = |align| read(&ALIGN, align).unwrap_or_else(|| raw(&Align::default()));
            Some(raw(&aligns.into_iter().map(align).collect::<Vec<_>>()))
        }
        (Rule::Time, text) => {
            let time = match text.as_deref().and_then(|text| text.strip_suffix("ms")) {
                Some(time) => number(&raw(&time.trim_end()), 0, None),
                None => number(&value, 0, None),
            };
            from_str::<u64>(time.get()).is_ok().then_some(time)
        }
        (Rule::Number, _) => Some(number(&value, 0, None)),
        (Rule::Points(level), _) => Some(number(&value, 0, Some(*level))),
        (Rule::Point, None) => Some(number(&value, 0, Some(0))),
        (Rule::Point, Some(id)) => Some(raw(&serde_json::json!({ "ref": id }))),
        (Rule::Flag, Some(text)) => match text.to_ascii_lowercase().parse::<bool>() {
            Ok(flag) => Some(raw(&flag)),
            Err(_) => Some(value),
        },
        (Rule::Label, None) => Some(match from_str::<Vec<Box<RawValue>>>(value.get()) {
            Ok(labels) => raw(&labels.iter().map(|value| label(value)).collect::<Vec<_>>()),
            Err(_) => label(&value),
        }),
        (Rule::Axis, None) => Some(fixed(value.get(), "axis").unwrap_or(value)),
        (Rule::NewColour, Some(text)) => Some(colour(&text).unwrap_or(value)),
        _ => Some(value),
    }
}

/// A number written as text or a whole number written as a fraction, in a value or a list of them,
/// and at list level `points` a point written as `{"x":1,"y":2}`. A colour key's colour is read too.
fn number(value: &RawValue, depth: usize, points: Option<usize>) -> Box<RawValue> {
    let json = value.get();
    if depth < MAX_LIST_DEPTH {
        if let Ok(items) = from_str::<Vec<Box<RawValue>>>(json) {
            let items: Vec<_> = items
                .iter()
                .map(|item| number(item, depth + 1, points))
                .collect();
            return raw(&items);
        }
        if points == Some(depth)
            && let Ok(point) = from_str::<Fields>(json)
            && point.0.len() == 2
            && let (Some(x), Some(y)) = (point.0.get("x"), point.0.get("y"))
        {
            return raw(&[x, y].map(|value| number(value, MAX_LIST_DEPTH, None)));
        }
    }
    let text = from_str::<String>(json).ok();
    match from_str::<f64>(text.as_deref().unwrap_or(json)) {
        Ok(whole) if whole.fract() == 0.0 && whole.abs() < 1e15 => {
            RawValue::from_string(format!("{:.0}", whole + 0.0)).expect("a whole number is JSON")
        }
        Ok(fraction) if text.is_some() => raw(&fraction),
        _ => text
            .and_then(|text| colour(&text))
            .unwrap_or_else(|| value.to_owned()),
    }
}

fn label(value: &RawValue) -> Box<RawValue> {
    match from_str::<f64>(value.get()) {
        Ok(_) => raw(&value.get()),
        Err(_) => value.to_owned(),
    }
}

/// The palette colour or `#rrggbb` this text names, ignoring case and with `#rgb` expanded.
fn colour(text: &str) -> Option<Box<RawValue>> {
    let mut name = text.trim().to_ascii_lowercase();
    if let Some(short) = name.strip_prefix('#').filter(|short| short.len() == 3) {
        name = std::iter::once('#')
            .chain(short.chars().flat_map(|digit| [digit, digit]))
            .collect();
    }
    Some(raw(&name)).filter(|name| known::<Color>(name.get()))
}

fn word(text: &str, synonyms: Synonyms) -> String {
    let word = text.trim().to_ascii_lowercase();
    synonyms
        .iter()
        .find(|(from, _)| *from == word)
        .map_or(word, |(_, to)| (*to).to_owned())
}

fn known<T: DeserializeOwned>(json: &str) -> bool {
    from_str::<T>(json).is_ok()
}

fn raw<T: Serialize + ?Sized>(value: &T) -> Box<RawValue> {
    to_raw_value(value).expect("text, numbers and parsed JSON serialize")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field added to a kind, but not here, would be dropped from a call with another slip.
    #[test]
    fn the_style_table_names_every_kind_that_has_the_field() {
        let defs = crate::draw_schema()["$defs"].take();
        for (field, ..) in STYLE {
            let mut missing = Vec::new();
            for op in defs["Op"]["oneOf"].as_array().expect("operations") {
                let (kind, value) = op["properties"]
                    .as_object()
                    .and_then(|properties| properties.iter().next())
                    .expect("one tagged operation");
                let name = value["$ref"].as_str().expect("a named body");
                let body = &defs[name.trim_start_matches("#/$defs/")];
                let listed = STYLE
                    .iter()
                    .any(|(name, kinds, _)| name == field && has(kinds, kind));
                if body["properties"].get(*field).is_some() != listed {
                    missing.push(kind);
                }
            }
            assert!(missing.is_empty(), "{field}: {missing:?}");
        }
    }
}
