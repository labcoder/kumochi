//! Complete 2D draw preflight before any scene record can reach admission.

use std::fmt;

use kumochi_protocol::message::{ConnectionKind, ModelChoice};
use kumochi_scene::{DrawRecord, StepError, TokenError, Tokenizer, parse_draw_input};
use sha2::{Digest as _, Sha256};

use super::{
    Caller, DrawAction, Ledger, LedgerKey, MAX_ARGS, Prepared, RunCtx, Step, Tool, ToolError,
    ToolOutput, permitted,
};
use crate::context::ToolSchema;
use crate::drawing::CallError;
use crate::engines::ToolName;

pub(super) fn stream(
    ledger: &mut super::Ledger,
    caller: super::Caller,
    action: super::DrawAction,
) -> super::Step {
    let key = caller.key();
    match &action {
        super::DrawAction::Start if !ledger.start_draw(&key, caller) => return super::Step::Join,
        super::DrawAction::Record { index, bytes } if record(bytes, *index).is_err() => {
            return super::Step::Answer(super::ToolOutput::Error(super::ToolError::Invalid));
        }
        super::DrawAction::Complete(_) | super::DrawAction::Small(_) => {
            return super::Step::Answer(super::ToolOutput::Error(super::ToolError::Invalid));
        }
        _ => {}
    }
    super::Step::Screen { key, draw: action }
}

pub(super) const DRAW: Tool = Tool {
    name: ToolName::Draw,
    wire: "draw",
    description: DESCRIPTION,
    kumo_only: false,
    mcp: true,
    parameters,
    prepare: |args| Ok(Prepared::Draw(validate(args))),
};

const DESCRIPTION: &str = sent(include_str!("../../prompts/draw.md"));
const SHORT: &str = sent(include_str!("../../prompts/draw-short.md"));
const SHORT_SCHEMA: &str = include_str!("../../prompts/draw-short.json");

/// A draw prompt without its first line, a note to whoever edits it.
pub(crate) const fn sent(prompt: &str) -> &str {
    let mut end = 0;
    while prompt.as_bytes()[end] != b'\n' {
        end += 1;
    }
    prompt.split_at(end + 1).1
}

/// Swaps in the smaller `draw` for the one model it was tested with. The match is exact, so a
/// later Sonnet keeps the full one until it is tested too.
pub(crate) fn fit_draw(
    mut tools: Vec<ToolSchema>,
    choice: Option<&ModelChoice>,
) -> Vec<ToolSchema> {
    let tested = choice.is_some_and(|choice| {
        choice.connection == ConnectionKind::AnthropicKey
            && choice.model.as_str() == "claude-sonnet-5-6"
    });
    if let Some(draw) = tools
        .iter_mut()
        .find(|tool| tested && tool.name == DRAW.wire)
    {
        draw.description = SHORT;
        draw.parameters = serde_json::from_str(SHORT_SCHEMA).expect("the schema file is JSON");
    }
    tools
}

pub(super) fn complete(
    ledger: &mut Ledger,
    key: LedgerKey,
    caller: Caller,
    draw: Result<DrawArgs, CallError>,
) -> Step {
    ledger.reserve(&key, caller);
    Step::Screen {
        key,
        draw: DrawAction::Complete(draw),
    }
}

pub(super) fn small(run: &mut RunCtx<'_>, caller: Caller, name: ToolName, args: &[u8]) -> Step {
    if name != ToolName::Draw || matches!(caller, Caller::Mcp { .. }) {
        return Step::Answer(ToolOutput::Error(ToolError::NotHere));
    }
    let key = caller.key();
    let hash = (args.len() <= MAX_ARGS).then(|| {
        let mut hash = Sha256::new();
        hash.update(b"small-draw\0");
        hash.update(args);
        hash.finalize().into()
    });
    if let Some(step) = run.ledger.retry(&key, caller.clone(), name, || hash) {
        return step;
    }
    let admitted = permitted(run, key.route, name)
        .and_then(|_| run.control.check().map_err(ToolError::from))
        .and_then(|()| hash.ok_or(ToolError::TooLarge));
    let hash = match admitted {
        Ok(hash) => hash,
        Err(error) => {
            run.ledger.refuse(&key, name, error);
            return Step::Answer(ToolOutput::Error(error));
        }
    };
    run.ledger.reserve(&key, caller);
    run.ledger.bind_draw(&key, hash);
    Step::Screen {
        key,
        draw: DrawAction::Small(args.to_vec()),
    }
}

fn parameters() -> serde_json::Value {
    let mut schema = kumochi_scene::screen_draw_schema();
    schema["$defs"]["Op"] = kumochi_scene::draw_schema()["$defs"]["Op"].take();
    schema["$defs"]["Surface"] = serde_json::json!({
        "type": "string",
        "enum": ["overlay", "screen"],
    });
    schema
}

pub(crate) struct DrawArgs {
    pub(crate) hash: [u8; 32],
    pub(crate) records: DrawRecords,
}

/// The typed records of a complete draw that passed preflight, before reducer admission.
#[derive(Clone, PartialEq)]
pub struct DrawRecords {
    records: Vec<DrawRecord>,
    after_records: bool,
}

impl DrawRecords {
    pub(crate) fn into_parts(self) -> (Vec<DrawRecord>, bool) {
        (self.records, self.after_records)
    }
}

impl fmt::Debug for DrawRecords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DrawRecords")
            .field("count", &self.records.len())
            .field("after_records", &self.after_records)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for DrawArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DrawArgs")
            .field("records", &self.records)
            .finish_non_exhaustive()
    }
}

/// Haiku sometimes sends `records` as a string holding the array and one stray closing brace.
/// Exactly that shape reads as the envelope it meant; anything else stays malformed.
pub(crate) fn string_records(args: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Quoted {
        records: String,
    }
    if !opens_string_records(args) {
        return None;
    }
    let quoted = serde_json::from_slice::<Quoted>(args).ok()?.records;
    let array = quoted.strip_suffix('}')?;
    serde_json::from_str::<Vec<serde::de::IgnoredAny>>(array).ok()?;
    Some(format!(r#"{{"records":{array}}}"#))
}

/// The arguments open `{"records":"` with only whitespace between those bytes: the one spelling
/// both the streamed and the complete path repair, so a `\u`-escaped key stays malformed on both.
pub(crate) fn opens_string_records(args: &[u8]) -> bool {
    let mut bytes = args.iter().filter(|byte| !byte.is_ascii_whitespace());
    br#"{"records":""#.iter().all(|byte| bytes.next() == Some(byte))
}

pub(crate) fn validate(args: &[u8]) -> Result<DrawArgs, CallError> {
    let (records, after_records) = match envelope(args) {
        Err(error @ CallError::Token(TokenError::Malformed { .. })) => {
            let repaired = string_records(args).ok_or(error)?;
            envelope(repaired.as_bytes())?
        }
        read => read?,
    };
    let canonical = if records
        .iter()
        .any(|input| input.step_position.is_some() || !input.omitted_ids().is_empty())
    {
        serde_json::to_vec(
            &records
                .iter()
                .map(|input| (&input.record, input.step_position, input.omitted_ids()))
                .collect::<Vec<_>>(),
        )
    } else {
        serde_json::to_vec(
            &records
                .iter()
                .map(|input| &input.record)
                .collect::<Vec<_>>(),
        )
    }
    .map_err(|_| CallError::Step(StepError::new(kumochi_scene::ErrorCode::Malformed)))?;
    let mut hash = Sha256::new();
    hash.update(b"draw\0");
    hash.update(&canonical);
    for (index, input) in records.iter().enumerate() {
        if !input.target_text.is_empty() {
            hash.update(
                serde_json::to_vec(&(index, &input.target_text)).map_err(|_| {
                    CallError::Step(StepError::new(kumochi_scene::ErrorCode::Malformed))
                })?,
            );
        }
    }
    Ok(DrawArgs {
        hash: hash.finalize().into(),
        records: DrawRecords {
            records,
            after_records,
        },
    })
}

fn envelope(args: &[u8]) -> Result<(Vec<DrawRecord>, bool), CallError> {
    let mut tokenizer = Tokenizer::new();
    let mut rest = args;
    let mut records = Vec::new();
    loop {
        match tokenizer.next(&mut rest) {
            Ok(Some(closed)) => records.push(record(closed.bytes, closed.index)?),
            Ok(None) => {
                tokenizer.finish().map_err(CallError::Token)?;
                return Ok((records, false));
            }
            Err(TokenError::AfterRecords) => return Ok((records, true)),
            Err(error) => return Err(CallError::Token(error)),
        }
    }
}

pub(crate) fn record(bytes: &[u8], index: u32) -> Result<DrawRecord, CallError> {
    parse_draw_input(bytes, index).map_err(CallError::Step)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumochi_scene::Record;
    use serde_json::json;

    #[test]
    fn an_unreadable_optional_hint_keeps_the_same_plain_box() {
        let plain = r#"{"records":[{"step":{"put":[{"highlight":{"id":"h","target":{"box":[1,2,3,4]}}}]}}]}"#;
        let expected = validate(plain.as_bytes()).unwrap();
        for value in [json!(null), json!(4172), json!("a".repeat(401))] {
            let hint = plain.replace("\"box\"", &format!("\"text\":{value},\"box\""));
            let actual = validate(hint.as_bytes()).expect("the box is still valid");
            assert_eq!(actual.hash, expected.hash);
            assert_eq!(actual.records.records, expected.records.records);
        }
    }

    #[test]
    fn a_named_box_distinguishes_retries_without_putting_the_words_in_a_scene() {
        let args = r#"{"records":[
            {"begin":{"surface":"screen","scene":"card","alt":"Number"}},
            {"step":{"put":[{"highlight":{"id":"h","target":{"box":[322,149,16,9],"text":"4172"}}}]}}
        ]}"#;
        let draw = validate(args.as_bytes()).expect("named screen mark");
        let other = validate(args.replace("4172", "4173").as_bytes()).unwrap();
        assert_ne!(draw.hash, other.hash);
        let mark = &draw.records.records[1];
        assert!(!format!("{mark:?}").contains("4172"));
        assert!(
            !serde_json::to_string(&mark.record)
                .unwrap()
                .contains("4172")
        );
        assert!(
            validate(
                args.replace("\"box\":[322,149,16,9]", "\"ref\":\"h\"")
                    .as_bytes()
            )
            .is_err()
        );
    }

    #[test]
    fn the_outer_screen_action_never_formats_argument_or_identifier_content() {
        let marker = "zqxdrawprivacysentinel";
        let args = serde_json::to_vec(&json!({"records":[
            {"begin":{"v":1,"scene":marker,"surface":"overlay","alt":marker,"title":marker}},
            {"step":{"id":marker,"say":marker}}, {"end":{}}
        ]}))
        .expect("fixture");
        let draw = validate(&args).expect("valid privacy fixture");
        let records = format!("{:?}", draw.records);
        let action = crate::dispatch::Step::Screen {
            key: crate::dispatch::LedgerKey {
                run: kumochi_protocol::message::RunId(1),
                route: crate::dispatch::Route::Model,
                call: marker.into(),
            },
            draw: super::super::DrawAction::Complete(Ok(draw)),
        };
        for shown in [records, format!("{action:?}")] {
            crate::test_support::assert_no_preview(&shown, marker);
            assert!(!shown.contains(format!("{:?}", marker.as_bytes()).trim_matches(['[', ']'])));
        }
    }

    #[test]
    fn complete_draw_retry_digest_matches_the_previous_format() {
        let args = br#"{"records":[
            {"begin":{"v":1,"scene":"sample","surface":"overlay","alt":"Dot"}},
            {"step":{"id":"s","say":"Dot"}},{"end":{}}]}"#;
        let digest = validate(args).expect("valid small draw").hash;
        assert_eq!(
            digest,
            [
                0x5e, 0x6c, 0x52, 0xf1, 0xe8, 0x38, 0x56, 0x1c, 0x96, 0x61, 0xb0, 0xd6, 0x80, 0xcd,
                0x71, 0xb0, 0x84, 0xa2, 0x54, 0xea, 0xc7, 0xae, 0xd3, 0x97, 0x16, 0xee, 0xb6, 0x8b,
                0xdf, 0x15, 0x4d, 0xf9,
            ]
        );
    }

    #[test]
    fn complete_and_stream_draw_assign_the_same_ids_by_record_position() {
        let body = r#"{"step":{"say":"One more thing."}}"#;
        let whole =
            format!(r#"{{"records":[{{"begin":{{"scene":"s","alt":""}}}},{body},{body}]}}"#);
        let complete = validate(whole.as_bytes()).expect("complete call").records;
        let (inputs, after) = complete.clone().into_parts();
        let records: Vec<_> = inputs
            .into_iter()
            .map(|input| input.for_call(7, "same"))
            .collect();
        assert!(!after, "the array closed without a tail");
        let [_, first @ Record::Step(a), second @ Record::Step(b)] = records.as_slice() else {
            panic!("begin and two steps");
        };
        assert_eq!(
            *first,
            record(body.as_bytes(), 1)
                .expect("first streamed step")
                .for_call(7, "same"),
            "the whole call and stream agree on the first id"
        );
        assert_eq!(
            *second,
            record(body.as_bytes(), 2)
                .expect("second streamed step")
                .for_call(7, "same"),
            "the whole call and stream agree on the second id"
        );
        assert_ne!(a.id, b.id, "two identical anonymous steps don't collapse");
        assert_ne!(
            *first,
            record(body.as_bytes(), 1)
                .expect("step in another call")
                .for_call(7, "different"),
        );
        assert_eq!(
            validate(whole.as_bytes()).expect("retried call").records,
            complete,
            "retries generate the same records"
        );
    }

    #[test]
    fn complete_draw_does_not_treat_an_authored_placeholder_as_an_omitted_id() {
        let omitted = validate(br#"{"records":[{"step":{"say":"Dot"}}]}"#).expect("anonymous step");
        let authored = serde_json::to_vec(&json!({"records":[omitted.records.records[0].record]}))
            .expect("authoring the same placeholder");
        let authored = validate(&authored).expect("authored step");
        assert_eq!(
            omitted.records.records[0].record,
            authored.records.records[0].record
        );
        assert_ne!(omitted.hash, authored.hash);
    }

    #[test]
    fn preflight_preserves_the_third_steps_first_typed_failure() {
        let args = serde_json::to_vec(&json!({"records":[
            {"step":{"id":"s1"}}, {"step":{"id":"s2"}},
            {"step":{"id":"s3","put":[{"shape":{"id":"n","kind":"rect","box":[0,0,10,10],"typo":"secret"}}]}}
        ]})).expect("fixture");
        let Err(CallError::Step(error)) = validate(&args) else {
            panic!("a typed refusal");
        };
        assert_eq!(
            error.step.as_ref().map(kumochi_scene::WireId::as_str),
            Some("s3")
        );
        assert_eq!(error.code, kumochi_scene::ErrorCode::UnknownField);
        assert_eq!(error.path.as_str(), "put[0].shape");
    }

    #[test]
    fn preflight_points_to_an_unnamed_malformed_step_by_its_place() {
        let args = br#"{"records":[
            {"begin":{"scene":"example","alt":""}},
            {"step":{"put":[{"edge":{"from":"a","to":"b","typo":true}}]}}
        ]}"#;
        let CallError::Step(error) = validate(args).expect_err("unexpected edge field") else {
            panic!("expected a typed error");
        };
        assert_eq!(
            error.tool_text(),
            "step 1 of this call: put[0].edge: scene.UnknownField"
        );
    }

    #[test]
    fn preflight_excludes_every_three_dimensional_form_even_null_info() {
        for step in [
            json!({"id":"s3","put":[{"view3d":{"id":"v"}}]}),
            json!({"id":"s3","put":[{"solid":{"in":"v","id":"n","shape":"sphere","r":1}}]}),
            json!({"id":"s3","put":[{"anim":{"target":"n","track":"pos3","keys":[]}}]}),
            json!({"id":"s3","put":[{"anim":{"target":"n","track":"rot3","keys":[]}}]}),
            json!({"id":"s3","put":[{"anim":{"target":"n","track":"pos","keys":[[0,[1,2,3]]]}}]}),
            json!({"id":"s3","set":[{"target":"n","info":"solid"}]}),
            json!({"id":"s3","set":[{"target":"n","info":null}]}),
        ] {
            let args = serde_json::to_vec(&json!({"records":[
                {"step":{"id":"s1"}}, {"step":{"id":"s2"}}, {"step":step}
            ]}))
            .expect("fixture");
            let Err(CallError::Step(error)) = validate(&args) else {
                panic!("unsupported 3D");
            };
            assert_eq!(error.code, kumochi_scene::ErrorCode::Unsupported);
            assert_eq!(
                error.step.as_ref().map(kumochi_scene::WireId::as_str),
                Some("s3")
            );
        }
    }

    #[test]
    fn mcp_offers_the_model_s_draw() {
        let draw = |schemas: Vec<crate::context::ToolSchema>| {
            let draw = schemas
                .into_iter()
                .find(|tool| tool.name == "draw")
                .expect("draw");
            (draw.description, draw.parameters)
        };
        let mcp = draw(super::super::mcp_schemas(crate::context::Origin::Kumo));
        assert_eq!(
            mcp,
            draw(super::super::model_schemas(crate::context::Origin::Kumo))
        );
        assert_eq!(mcp.0, sent(include_str!("../../prompts/draw.md")));
        assert_eq!(
            mcp.1["$defs"]["Surface"],
            json!({"type": "string", "enum": ["overlay", "screen"]})
        );
    }

    /// Every field in `schema` by its path, and every fixed choice as `path=choice`.
    fn fields(
        schema: &serde_json::Value,
        node: &serde_json::Value,
        path: &str,
        found: &mut std::collections::BTreeSet<String>,
    ) {
        if let Some(name) = node["$ref"].as_str() {
            let name = name.trim_start_matches("#/$defs/");
            fields(schema, &schema["$defs"][name], path, found);
        }
        for (name, field) in node["properties"].as_object().into_iter().flatten() {
            let path = format!("{path}/{name}");
            fields(schema, field, &path, found);
            found.insert(path);
        }
        let choices = node["enum"].as_array().into_iter().flatten();
        for choice in choices.chain(node.get("const")) {
            found.insert(format!("{path}={choice}"));
        }
        for forms in ["anyOf", "oneOf", "prefixItems"] {
            for form in node[forms].as_array().into_iter().flatten() {
                fields(schema, form, path, found);
            }
        }
        if node["items"].is_object() {
            fields(schema, &node["items"], path, found);
        }
    }

    #[test]
    fn the_smaller_draw_offers_every_field_and_choice_of_the_full_one() {
        let all = |schema: serde_json::Value| {
            let mut found = std::collections::BTreeSet::new();
            fields(&schema, &schema, "", &mut found);
            found
        };
        let full = all(parameters());
        let short = all(serde_json::from_str(SHORT_SCHEMA).expect("JSON"));
        assert!(full.contains("/records/step/put/node/shape=\"cylinder\""));
        assert_eq!(short.difference(&full).next(), None, "not in the full draw");
        let (_, palette) = SHORT.split_once("color and fill: ").expect("the palette");
        let (palette, _) = palette.split_once(" or #rrggbb").expect("its end");
        for missing in full.difference(&short) {
            let in_words = missing.split_once('=').is_some_and(|(field, color)| {
                let color = color.trim_matches('"');
                ["color", "fill", "keys"]
                    .iter()
                    .any(|name| field.ends_with(name))
                    && (color == "grey" || palette.split(' ').any(|name| name == color))
            });
            assert!(in_words, "the smaller draw lacks {missing}");
        }
    }

    #[test]
    fn the_smaller_draws_whole_examples_are_calls_the_parser_takes() {
        let calls = SHORT
            .lines()
            .filter(|line| line.starts_with(r#"{"records":"#));
        let records: Vec<_> = calls
            .map(|call| {
                let args = validate(call.as_bytes()).expect("a whole call");
                args.records.into_parts().0.len()
            })
            .collect();
        // The diagram in two steps, the mark in one, the evidence in two and the curves in two,
        // each after a begin.
        assert_eq!(records, [3, 2, 3, 3]);
    }

    #[test]
    fn offered_draw_schema_and_record_gate_admit_screen_but_not_inline() {
        let generic = kumochi_scene::draw_schema();
        let generic_surface = serde_json::to_string(&generic["$defs"]["Surface"]).expect("JSON");
        assert!(generic_surface.contains("\"overlay\""));
        assert!(generic_surface.contains("\"inline\""));
        for offered in [super::super::model_schemas(crate::context::Origin::Kumo)] {
            let draw = offered
                .iter()
                .find(|tool| tool.name == "draw")
                .expect("offered draw tool");
            assert_eq!(
                draw.parameters["$defs"]["Begin"]["properties"]["surface"]["$ref"],
                json!("#/$defs/Surface")
            );
            assert_eq!(
                draw.parameters["$defs"]["Surface"],
                json!({"type": "string", "enum": ["overlay", "screen"]})
            );
            assert!(
                !serde_json::to_string(&draw.parameters)
                    .expect("JSON")
                    .contains("\"inline\"")
            );
            let mut expected = kumochi_scene::screen_draw_schema();
            expected["$defs"]["Op"] = generic["$defs"]["Op"].clone();
            expected["$defs"]["Surface"] = json!({"type": "string", "enum": ["overlay", "screen"]});
            assert_eq!(draw.parameters, expected);
            for kind in ["line", "arrow"] {
                assert_eq!(
                    draw.parameters["$defs"]["Op"]["oneOf"]
                        .as_array()
                        .expect("operation forms")
                        .iter()
                        .filter(|op| op["properties"].get(kind).is_some())
                        .count(),
                    1,
                    "overlay {kind} stays offered"
                );
            }
        }
        let overlay = br#"{"begin":{"v":1,"scene":"s","surface":"overlay","alt":"a"}}"#.as_slice();
        assert!(record(overlay, 0).is_ok());
        assert!(
            validate(
                br#"{"records":[{"begin":{"v":1,"scene":"s","surface":"overlay","alt":"a"}},{"end":{}}]}"#
            )
            .is_ok()
        );
        for check in [
            record(br#"{"begin":{"v":1,"scene":"s","surface":"inline","alt":"a"}}"#, 0).err(),
            validate(
                br#"{"records":[{"begin":{"v":1,"scene":"s","surface":"inline","alt":"a"}},{"end":{}}]}"#,
            )
            .err(),
        ] {
            let Some(CallError::Step(error)) = check else {
                panic!("unsupported inline surface");
            };
            assert_eq!(error.step, None);
            assert_eq!(error.path.as_str(), "surface");
            assert_eq!(error.code, kumochi_scene::ErrorCode::Unsupported);
            assert_eq!(error.tool_text(), "surface: scene.Unsupported");
        }
        let screen = br#"{"records":[{"begin":{"scene":"screen-mark","surface":"screen","alt":"A marked control"}},{"step":{"id":"point","put":[{"highlight":{"id":"target","target":{"box":[20,30,40,50]},"style":"box"}}]}},{"end":{}}]}"#;
        assert!(matches!(
            validate(screen).expect("screen preflight").records.into_parts().0.as_slice(),
            [
                DrawRecord { record: Record::Begin(begin), .. },
                DrawRecord { record: Record::Step(_), .. },
                DrawRecord { record: Record::End(_), .. },
            ] if begin.surface == kumochi_scene::record::Surface::Screen
        ));
        let written_display = br#"{"begin":{"scene":"screen-mark","surface":"screen","alt":"a","display":{"origin":[0,0],"size":[2560,1440],"dpi":96}}}"#;
        let CallError::Step(error) = record(written_display, 0).expect_err("host-only display")
        else {
            panic!("typed display refusal");
        };
        assert_eq!(error.path.as_str(), "display");
        assert_eq!(error.code, kumochi_scene::ErrorCode::Unsupported);
    }

    #[test]
    fn closed_envelopes_refuse_empty_truncated_duplicate_and_mistyped_arguments() {
        for (args, expected) in [
            (b"".as_slice(), TokenError::Truncated),
            (b"[]", TokenError::Malformed { at: 0 }),
            (br#"{"records":["#, TokenError::Truncated),
            (br#"{"records":null}"#, TokenError::Malformed { at: 11 }),
        ] {
            let CallError::Token(error) = validate(args).expect_err("closed envelope required")
            else {
                panic!("expected a token error");
            };
            assert_eq!(error, expected);
        }
        let duplicate = br#"{"records":[{"step":{"id":"a","id":"b"}}]}"#;
        let CallError::Step(error) = validate(duplicate).expect_err("duplicate step field") else {
            panic!("expected a typed record error");
        };
        assert_eq!(error.code, kumochi_scene::ErrorCode::DuplicateKey);
    }

    #[test]
    fn the_recorded_string_records_with_one_stray_brace_read_as_the_array_and_nothing_looser() {
        let recorded = include_bytes!("../../fixtures/anthropic/draw-string-records.json");
        let draw = validate(recorded).expect("the recorded call reads as its array");
        let (records, _) = draw.records.clone().into_parts();
        assert!(matches!(
            records.as_slice(),
            [
                DrawRecord {
                    record: Record::Begin(_),
                    ..
                },
                ..,
                DrawRecord {
                    record: Record::End(_),
                    ..
                }
            ]
        ));
        let steps: Vec<_> = records
            .iter()
            .filter_map(|record| match &record.record {
                Record::Step(step) => Some(step.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(steps, ["main", "returns"]);
        let quoted: serde_json::Value = serde_json::from_slice(recorded).expect("fixture");
        let inner = quoted["records"].as_str().expect("string records");
        let array: serde_json::Value =
            serde_json::from_str(&inner[..inner.len() - 1]).expect("the array before the brace");
        let sent_as_array = serde_json::to_vec(&json!({ "records": array })).expect("fixture");
        assert_eq!(
            draw.hash,
            validate(&sent_as_array).expect("array form").hash
        );

        let array = r#"[{"begin":{"scene":"s","alt":"a"}},{"end":{}}]"#;
        for args in [
            json!({"records": format!("{array}}}]")}),
            json!({"records": array}),
            json!({"records": format!("{array}}}}}")}),
            json!({"records": format!("{array}}}"), "v": 1}),
        ] {
            let bytes = serde_json::to_vec(&args).expect("fixture");
            assert!(
                matches!(
                    validate(&bytes),
                    Err(CallError::Token(TokenError::Malformed { at: 11 }))
                ),
                "{args}"
            );
        }
    }
}
