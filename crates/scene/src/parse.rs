//! Strict JSON decoding without propagating parser diagnostic text.

use crate::{
    ErrorCode, FieldPath, Finite, Op, Record, StepError, WireId,
    limits::MAX_RECORD_BYTES,
    record::{Anchor, Surface, Target, Version},
};

mod ids;
mod shapes;
pub use ids::DrawRecord;

/// An opacity from here up could be a percentage, so it stays refused; between 1 and this it is
/// fully opaque.
const OPACITY_PERCENT: f32 = 2.0;

/// Parses the closed 2D draw-tool surface, excluding even null solid-only fields.
/// # Errors
/// Returns the first typed decoding failure or an unsupported surface or 3D field.
pub fn parse_draw_record(bytes: &[u8]) -> Result<Record, StepError> {
    parse_input(bytes, None, 0).map(|input| input.record)
}

/// [`parse_draw_record`] with the screen surface and box targets admitted, as `draw` will parse
/// once the screen surface is offered. A screen scene's steps are checked at admission.
/// # Errors
/// As [`parse_draw_record`]; a model-written display is `Unsupported`.
pub fn parse_screen_draw_record(bytes: &[u8]) -> Result<Record, StepError> {
    parse_screen_draw_record_at(bytes, 0)
}

/// Parses a record in a draw call, using its zero-based position when generating omitted ids.
/// # Errors
/// As [`parse_screen_draw_record`].
pub fn parse_screen_draw_record_at(bytes: &[u8], index: u32) -> Result<Record, StepError> {
    parse_draw_input(bytes, index).map(|input| input.record)
}

/// Parses a draw record and retains which ids were omitted until the draw call is known.
/// # Errors
/// As [`parse_screen_draw_record`].
pub fn parse_draw_input(bytes: &[u8], index: u32) -> Result<DrawRecord, StepError> {
    parse_input(bytes, Some(Surface::Screen), index)
}

fn parse_input(bytes: &[u8], extra: Option<Surface>, index: u32) -> Result<DrawRecord, StepError> {
    let mut omitted = ids::Omitted::default();
    match parse_draw(bytes, extra, index, &mut omitted) {
        Ok(record) => Ok(omitted.parsed(record, index)),
        Err(error) => Err(name_draw_error(
            error,
            bytes,
            omitted.step_position(index),
            index,
        )),
    }
}

fn name_draw_error(
    mut error: StepError,
    bytes: &[u8],
    position: Option<u32>,
    index: u32,
) -> StepError {
    #[derive(serde::Deserialize)]
    struct Envelope {
        step: Name,
    }
    #[derive(serde::Deserialize)]
    struct Name {
        id: Option<WireId>,
    }
    if position.is_some() {
        return error.for_draw_step(position);
    }
    if error.step.is_none()
        && bytes.len() <= MAX_RECORD_BYTES
        && let Ok(envelope) = serde_json::from_slice::<Envelope>(bytes)
    {
        if envelope.step.id.is_none() {
            return error.for_draw_step(Some(index.max(1)));
        }
        error.step = envelope.step.id;
    }
    error
}

fn parse_draw(
    bytes: &[u8],
    extra: Option<Surface>,
    index: u32,
    omitted: &mut ids::Omitted,
) -> Result<Record, StepError> {
    let mut record = match parse_shaped(bytes) {
        Err(error)
            if error.code == ErrorCode::MissingField
                && matches!(error.path.as_str(), "v" | "surface") =>
        {
            parse_record(&draw_defaults(bytes)?)?
        }
        Err(error)
            if error.code == ErrorCode::MissingField
                && error.path.as_str().rsplit('.').next() == Some("id") =>
        {
            parse_shaped(&ids::defaults(bytes, index, omitted)?.ok_or(error)?)?
        }
        record => record?,
    };
    if let Record::Begin(begin) = &record
        && begin.display.is_some()
    {
        return Err(StepError::at(
            FieldPath::default().field("display"),
            ErrorCode::Unsupported,
        ));
    }
    if let Record::Step(step) = &mut record {
        crate::refuse_three_dimensional(step)?;
        normalize(step);
    }
    check_draw_surface(&record, extra)?;
    if let Record::Step(step) = &record
        && !step.set.is_empty()
    {
        let raw: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| StepError::new(ErrorCode::Malformed))?;
        if let Some(index) = raw["step"]["set"]
            .as_array()
            .and_then(|set| set.iter().position(|change| change.get("info").is_some()))
        {
            return Err(StepError::in_step(
                &step.id,
                FieldPath::default().field("set").index(index).field("info"),
                ErrorCode::Unsupported,
            ));
        }
    }
    Ok(record)
}

/// [`parse_record`], with a node whose shape name the format doesn't have read as a plain box.
fn parse_shaped(bytes: &[u8]) -> Result<Record, StepError> {
    match parse_record(bytes) {
        Err(error)
            if error.code == ErrorCode::OutOfRange
                && error.path.as_str().ends_with(".node.shape") =>
        {
            parse_record(&shapes::known(bytes)?)
        }
        record => record,
    }
}

/// Reads values admission would refuse though their meaning is plain: a connector's bend in
/// pixels, an opacity just past 1, and a stroke width or padding of 0, which use the default.
fn normalize(step: &mut crate::Step) {
    let zero = |value: &mut Option<Finite>| {
        value.take_if(|value| value.get() == 0.0);
    };
    for index in 0..step.put.len() {
        let Some(op) = step.put.get_mut(index) else {
            continue;
        };
        let opacity = match op {
            Op::Line(r) | Op::Arrow(r) => {
                zero(&mut r.width);
                normalize_bend(r);
                &mut r.opacity
            }
            Op::Path(r) => {
                zero(&mut r.width);
                &mut r.opacity
            }
            Op::Highlight(r) => {
                zero(&mut r.pad);
                &mut r.opacity
            }
            Op::Shape(r) => &mut r.opacity,
            Op::Text(r) => &mut r.opacity,
            Op::Callout(r) => &mut r.opacity,
            Op::Diagram(r) => &mut r.opacity,
            Op::Node(r) => &mut r.opacity,
            Op::Edge(r) => &mut r.opacity,
            Op::Table(r) => &mut r.opacity,
            Op::Row(r) => &mut r.opacity,
            Op::Chart(r) => &mut r.opacity,
            Op::Series(r) => &mut r.opacity,
            Op::Anim(_) | Op::Mermaid(_) | Op::View3d(_) | Op::Solid(_) => continue,
        };
        if opacity.is_some_and(|value| (1.0..OPACITY_PERCENT).contains(&value.get())) {
            *opacity = Some(1.0.try_into().expect("bounded opacity"));
        }
    }
}

fn normalize_bend(line: &mut crate::record::Line) {
    let Some(bend) = &mut line.bend else {
        return;
    };
    let mut value = bend.get();
    if value.abs() > 2.0
        && let (Anchor::At(a), Anchor::At(b)) = (&line.from, &line.to)
    {
        let length = (b[0].get() - a[0].get()).hypot(b[1].get() - a[1].get());
        if length > 0.0 {
            value = 4.0 * value / length;
        }
    }
    *bend = value.clamp(-1.0, 1.0).try_into().expect("bounded bend");
}

/// Applies the overlay-only restriction to a draw record already checked by
/// [`parse_screen_draw_record`].
///
/// # Errors
/// Returns `Unsupported` for a non-overlay surface or the first box target.
pub fn check_overlay_draw_record(record: &Record) -> Result<(), StepError> {
    check_draw_surface(record, None)
}

fn check_draw_surface(record: &Record, extra: Option<Surface>) -> Result<(), StepError> {
    match record {
        Record::Begin(begin)
            if begin.surface != Surface::Overlay && extra != Some(begin.surface) =>
        {
            return Err(StepError::at(
                FieldPath::default().field("surface"),
                ErrorCode::Unsupported,
            ));
        }
        Record::Step(step) if extra.is_none() => {
            let boxed = |op: &Op| match op {
                Op::Highlight(mark) => matches!(mark.target, Target::Box(_)),
                Op::Callout(label) => matches!(label.target, Target::Box(_)),
                _ => false,
            };
            if let Some(index) = step.put.iter().position(boxed) {
                return Err(StepError::in_step(
                    &step.id,
                    FieldPath::default()
                        .field("put")
                        .index(index)
                        .field("target"),
                    ErrorCode::Unsupported,
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

/// The draw tool supplies its only version and surface when a model's begin omits them.
fn draw_defaults(bytes: &[u8]) -> Result<Vec<u8>, StepError> {
    let mut record: DrawBeginEnvelope = decode(bytes)?;
    let begin = record
        .begin
        .as_object_mut()
        .ok_or_else(|| StepError::new(ErrorCode::Malformed))?;
    begin
        .entry("v")
        .or_insert_with(|| u32::from(Version::V1).into());
    begin.entry("surface").or_insert_with(|| "overlay".into());
    serde_json::to_vec(&record).map_err(|_| StepError::new(ErrorCode::Malformed))
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct DrawBeginEnvelope {
    begin: serde_json::Value,
}

/// Parses one closed record, never echoing drawing content in diagnostics.
/// # Errors
/// Returns a bounded path and code for invalid syntax, fields or values.
pub fn parse_record(bytes: &[u8]) -> Result<Record, StepError> {
    decode(bytes)
}

fn decode<'de, T: serde::Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, StepError> {
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(StepError::new(ErrorCode::TooLong));
    }
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let record = serde_path_to_error::deserialize(&mut decoder).map_err(|error| {
        let mut path = FieldPath::from_decode(error.path());
        let code = ErrorCode::from_decode(&error.inner().to_string(), &mut path);
        StepError::at(path, code)
    })?;
    decoder
        .end()
        .map_err(|_| StepError::new(ErrorCode::Malformed))?;
    Ok(record)
}
