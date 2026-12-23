//! Slips in a new draw call that read as what they mean, and those that stay refused.
use kumochi_scene::{ErrorCode, parse_draw_input, parse_draw_record, parse_record};
use serde_json::{Value, json};

fn step(field: &str, entry: &Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"step":{"id":"s",field:[entry]}})).expect("step JSON")
}

/// A new call reads `slip` exactly as `meant`, and the stored record reader still refuses it.
fn reads(field: &str, slip: &Value, meant: &Value) {
    let input = step(field, slip);
    let read = parse_draw_record(&input).unwrap_or_else(|error| panic!("{slip}: {error}"));
    let meant = parse_record(&step(field, meant)).expect("the written-out meaning is valid");
    assert_eq!(
        serde_json::to_value(read).expect("read record"),
        serde_json::to_value(meant).expect("meant record"),
        "{slip}"
    );
    assert!(parse_record(&input).is_err(), "a saved record: {slip}");
}

/// `{kind: base + extra}`.
fn with(kind: &str, extra: &Value) -> Value {
    let mut object = match kind {
        "line" | "arrow" => json!({"id":"a","from":[0,0],"to":[9,9]}),
        "path" => json!({"id":"a","d":"M0 0L9 9"}),
        "shape" => json!({"id":"a","kind":"rect","box":[0,0,80,40]}),
        "text" => json!({"id":"a","at":[0,0],"text":"T"}),
        "callout" => json!({"id":"a","target":{"ref":"b"},"text":"T"}),
        "highlight" => json!({"id":"a","target":{"ref":"b"}}),
        "node" => json!({"id":"a","label":"A"}),
        "edge" => json!({"id":"a","from":"b","to":"c"}),
        "table" => json!({"id":"a","cols":["One","Two"]}),
        "row" => json!({"id":"a","in":"t","cells":["One",2]}),
        "series" => json!({"id":"a","in":"c","data":[1,2]}),
        "anim" => json!({"target":"b","track":"x","keys":[[0,0],[400,9]]}),
        "mermaid" => json!({"in":"d","src":"flowchart LR\na-->b"}),
        _ => json!({"id":"a"}),
    };
    let fields = object.as_object_mut().expect("object");
    for (name, value) in extra.as_object().expect("fields") {
        fields.insert(name.clone(), value.clone());
    }
    json!({ kind: object })
}

fn all_read(cases: &[(&str, Value, Value)]) {
    for (kind, slip, meant) in cases {
        reads("put", &with(kind, slip), &with(kind, meant));
    }
}

#[test]
fn an_unknown_style_word_uses_its_default() {
    all_read(&[
        ("shape", json!({"fill":"lightblue"}), json!({})),
        ("shape", json!({"fill":"none"}), json!({})),
        ("node", json!({"color":"#fA0"}), json!({"color":"#ffaa00"})),
        ("node", json!({"color":"Blue"}), json!({"color":"blue"})),
        ("node", json!({"enter":"zoom"}), json!({})),
        ("node", json!({"shape":"Pill"}), json!({"shape":"pill"})),
        ("anim", json!({"ease":"bounce"}), json!({})),
        ("callout", json!({"side":"above"}), json!({"side":"top"})),
        ("callout", json!({"side":"below"}), json!({"side":"bottom"})),
        ("callout", json!({"side":"beside"}), json!({})),
        ("diagram", json!({"dir":"LR"}), json!({"dir":"right"})),
        ("diagram", json!({"dir":"TB"}), json!({"dir":"down"})),
        ("diagram", json!({"dir":"radial"}), json!({})),
        ("text", json!({"align":"middle"}), json!({"align":"center"})),
        (
            "table",
            json!({"align":["Left","middle","justify"]}),
            json!({"align":["left","center","center"]}),
        ),
        ("arrow", json!({"head":"triangle"}), json!({})),
        ("highlight", json!({"style":"glow"}), json!({})),
    ]);
}

#[test]
fn a_kind_reads_only_a_clear_synonym() {
    all_read(&[
        ("shape", json!({"kind":"rectangle"}), json!({"kind":"rect"})),
        ("shape", json!({"kind":"square"}), json!({"kind":"rect"})),
        ("chart", json!({"kind":"column"}), json!({"kind":"bar"})),
        ("chart", json!({"kind":"donut"}), json!({"kind":"pie"})),
    ]);
}

#[test]
fn numbers_flags_and_words_read_across_json_types() {
    all_read(&[
        ("node", json!({"dur":400.0}), json!({"dur":400})),
        ("node", json!({"dur":"300ms"}), json!({"dur":300})),
        ("node", json!({"delay":-5}), json!({})),
        ("node", json!({"delay":"soon"}), json!({})),
        ("edge", json!({"flow":"1200"}), json!({"flow":1200})),
        ("arrow", json!({"width":"2.5"}), json!({"width":2.5})),
        ("arrow", json!({"width":"0"}), json!({})),
        ("shape", json!({"opacity":"1.2"}), json!({"opacity":1})),
        ("shape", json!({"opacity":"80"}), json!({"opacity":80})),
        ("shape", json!({"box":["0",0,"80",40]}), json!({})),
        ("arrow", json!({"dash":"true"}), json!({"dash":true})),
        ("text", json!({"bold":"False"}), json!({"bold":false})),
        ("node", json!({"label":2024}), json!({"label":"2024"})),
        ("chart", json!({"title":2024}), json!({"title":"2024"})),
        ("series", json!({"name":1.5}), json!({"name":"1.5"})),
        (
            "chart",
            json!({"categories":[2023,"2024"]}),
            json!({"categories":["2023","2024"]}),
        ),
        (
            "table",
            json!({"cols":["Year",2024]}),
            json!({"cols":["Year","2024"]}),
        ),
        (
            "chart",
            json!({"x":{"min":"0","max":"9","label":7,"scale":null}}),
            json!({"x":{"min":0,"max":9,"label":"7"}}),
        ),
        (
            "anim",
            json!({"track":"color","keys":[[0.0,"#FFF"],["400","Blue"]]}),
            json!({"track":"color","keys":[[0,"#ffffff"],[400,"blue"]]}),
        ),
    ]);
    reads(
        "set",
        &json!({"target":"a","color":"#abc","label":7}),
        &json!({"target":"a","color":"#aabbcc","label":"7"}),
    );
    let start = |ms: Value| {
        serde_json::to_vec(&json!({"step":{"id":"s","start":{"after":"r","ms":ms}}}))
            .expect("step JSON")
    };
    assert_eq!(
        parse_draw_record(&start(json!("200"))),
        parse_record(&start(json!(200)))
    );
}

#[test]
fn null_is_missing_and_misplaced_style_is_left_out() {
    all_read(&[
        ("edge", json!({"dash":null}), json!({})),
        ("text", json!({"bold":null,"align":null}), json!({})),
        (
            "chart",
            json!({"categories":null,"stacked":null}),
            json!({}),
        ),
        ("anim", json!({"ease":null,"repeat":null}), json!({})),
        ("node", json!({"at":[10,20],"x":4,"size":[9,9]}), json!({})),
        ("edge", json!({"x":4}), json!({})),
        ("shape", json!({"align":"center"}), json!({})),
        ("mermaid", json!({"color":"blue"}), json!({})),
    ]);
}

#[test]
fn a_point_or_reference_reads_in_either_spelling() {
    all_read(&[
        (
            "arrow",
            json!({"from":"home","to":{"x":1,"y":2}}),
            json!({"from":{"ref":"home"},"to":[1,2]}),
        ),
        (
            "callout",
            json!({"target":"home"}),
            json!({"target":{"ref":"home"}}),
        ),
        (
            "series",
            json!({"data":[{"x":0,"y":1},{"x":2,"y":3}]}),
            json!({"data":[[0,1],[2,3]]}),
        ),
        (
            "arrow",
            json!({"via":[{"x":1,"y":2}]}),
            json!({"via":[[1,2]]}),
        ),
        (
            "anim",
            json!({"track":"pos","keys":[[0,{"x":1,"y":2}],[400,[3,4]]]}),
            json!({"track":"pos","keys":[[0,[1,2]],[400,[3,4]]]}),
        ),
    ]);
    let data = |data: Value| step("set", &json!({"target":"a","data":data}));
    assert_eq!(
        parse_draw_record(&data(json!([{"x":10,"y":20}]))),
        parse_record(&data(json!([[10, 20]])))
    );
    parse_draw_record(&data(json!({"x":10,"y":20}))).expect_err("one point is not a list");
}

#[test]
fn an_unnamed_row_series_or_shape_gets_the_calls_own_id() {
    let input = br#"{"step":{"id":"s","put":[{"table":{"id":"t","cols":["A"]}},{"row":{"in":"t","cells":[1]}},{"row":{"in":"t","cells":[1]}},{"series":{"in":"c","data":[1]}},{"shape":{"kind":"rect","box":[0,0,9,9]}}]}}"#;
    let read = parse_draw_input(input, 1).expect("a drawable step");
    assert_eq!(read.omitted_ids(), [1, 2, 3, 4]);
    let ids = |call: &str| -> Vec<String> {
        let record = serde_json::to_value(read.clone().for_call(1, call)).expect("record");
        record["step"]["put"].as_array().expect("put")[1..]
            .iter()
            .flat_map(|op| op.as_object().expect("op").values())
            .map(|object| object["id"].as_str().expect("id").to_owned())
            .collect()
    };
    let mut both = [ids("first"), ids("second")].concat();
    both.sort_unstable();
    both.dedup();
    assert_eq!(both.len(), 8, "distinct in a call and across calls");
}

#[test]
fn a_title_describes_a_drawing_without_a_description() {
    let read = parse_draw_record(br#"{"begin":{"scene":"s","title":"Tides","others":null}}"#);
    let meant =
        br#"{"begin":{"v":1,"scene":"s","surface":"overlay","title":"Tides","alt":"Tides"}}"#;
    assert_eq!(read, parse_record(meant));
}

#[test]
fn a_slip_that_changes_the_meaning_or_carries_content_stays_refused() {
    for (kind, slip, code) in [
        ("shape", json!({"kind":"star"}), ErrorCode::OutOfRange),
        ("chart", json!({"kind":"histogram"}), ErrorCode::OutOfRange),
        ("shape", json!({"text":"Hi"}), ErrorCode::UnknownField),
        ("node", json!({"typo":1}), ErrorCode::UnknownField),
        ("series", json!({"x":[1,2]}), ErrorCode::UnknownField),
        ("series", json!({"x":10,"y":20}), ErrorCode::UnknownField),
        ("path", json!({"x":10,"y":20}), ErrorCode::UnknownField),
        // Read as a list, one point would be two values and a key's place its time.
        (
            "series",
            json!({"data":{"x":10,"y":20}}),
            ErrorCode::Malformed,
        ),
        (
            "anim",
            json!({"keys":[{"x":0,"y":10},{"x":400,"y":20}]}),
            ErrorCode::Malformed,
        ),
        ("arrow", json!({"via":{"x":1,"y":2}}), ErrorCode::Malformed),
        ("chart", json!({"scale":"log"}), ErrorCode::UnknownField),
        ("edge", json!({"head":"start"}), ErrorCode::UnknownField),
        ("node", json!({"id":7}), ErrorCode::Malformed),
        ("node", json!({"id":"my box"}), ErrorCode::OutOfRange),
        ("node", json!({"id":"café"}), ErrorCode::OutOfRange),
        ("node", json!({"dur":60_001}), ErrorCode::OutOfRange),
        ("text", json!({"at":[20_001,0]}), ErrorCode::OutOfRange),
        ("node", json!({"label":"x".repeat(401)}), ErrorCode::TooLong),
        (
            "shape",
            json!({"points":vec![[0, 0]; 513]}),
            ErrorCode::TooLong,
        ),
    ] {
        let mut op = with(kind, &slip);
        // A forgivable slip beside it changes nothing.
        op[kind]["color"] = json!("Blue");
        let error = parse_draw_record(&step("put", &op)).expect_err(kind);
        assert_eq!(error.code, code, "{kind}: {error}");
    }
    let error = parse_draw_record(&step("set", &json!({"target":"a","color":"lightblue"})));
    assert_eq!(
        error.expect_err("no new colour").code,
        ErrorCode::OutOfRange
    );
    let error = parse_draw_record(&step("put", &json!({"node":{"label":"A"}})));
    assert_eq!(
        error.expect_err("a node is named").code,
        ErrorCode::MissingField
    );
}

#[test]
fn a_deeply_nested_value_is_refused_without_reading_it_all() {
    let nested = format!("{}{}", "[".repeat(7_000), "]".repeat(7_000));
    let input = format!(
        r#"{{"step":{{"id":"s","put":[{{"shape":{{"id":"a","kind":"rect","box":{nested}}}}}]}}}}"#
    );
    let error = parse_draw_record(input.as_bytes()).expect_err("not a box");
    assert_eq!(error.code, ErrorCode::Malformed);
}
