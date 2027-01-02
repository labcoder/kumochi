//! Screen scenes in the drawing system: each gate's fixed refusal, the stamp before a lookup or
//! a continuation, the stored forms without boxes, the layout refusal, and recovery's skip.

use serde_json::{Value, json};

use super::*;
use crate::context::{Geometry, NoCanvas};
use crate::drawing::stored_item;
use crate::engines::Opaque;
use kumochi_scene::record::{ScreenDisplay, Surface, Target};
use kumochi_scene::screen::PLACEHOLDER_BOX;
use kumochi_scene::{Finite, Op};

mod words;

const NOT_KEPT: &str = "; the marks' positions are not kept after this turn";

/// A screen scene's begin, with `extra` fields after its alt.
fn screen_begin(scene: &str, extra: &str) -> String {
    format!(r#"{{"begin":{{"scene":"{scene}","surface":"screen","alt":"marks"{extra}}}}}"#)
}

/// A step marking a box and labelling another, as the drafted example does.
fn marked(step: &str, label: &str) -> String {
    format!(
        r#"{{"id":"{step}","say":"Here.","put":[{{"highlight":{{"id":"{step}-mark","target":{{"box":[186,598,450,78]}},"style":"box"}}}},{{"callout":{{"id":"{step}-label","target":{{"box":[201,561,438,12]}},"text":"{label}","side":"top"}}}}]}}"#
    )
}

fn screen_call(run: u64, name: &str, begin: &str, steps: &[String]) -> Input {
    call(run, name, envelope(begin, steps))
}

/// A drawing told run 1 may draw on `canvas`.
fn told(canvas: Result<Geometry, NoCanvas>) -> Drawing {
    let mut drawing = Drawing::default();
    drawing.canvas(RunId(1), canvas, None);
    drawing
}

fn boxes(step: &Step) -> Vec<[f32; 4]> {
    step.put
        .iter()
        .filter_map(|op| match op {
            Op::Highlight(mark) => Some(&mark.target),
            Op::Callout(label) => Some(&label.target),
            _ => None,
        })
        .filter_map(|target| match target {
            Target::Box(bounds) => Some(bounds.map(Finite::get)),
            Target::Anchor(_) => None,
        })
        .collect()
}

fn labels(step: &Step) -> Vec<String> {
    step.put
        .iter()
        .filter_map(|op| match op {
            Op::Callout(label) => Some(label.text.as_str().to_owned()),
            _ => None,
        })
        .collect()
}

fn stored_step(store: &Store, scene: usize, index: usize) -> Step {
    match &store.scenes[scene].log[index] {
        SceneEvent::Step { step, .. } => Step::clone(step),
        SceneEvent::Stop(_) => panic!("a step, not a cut"),
    }
}

fn draw_item(args: &str) -> Opaque {
    let item =
        json!({"type":"function_call","id":"fc_1","call_id":"c1","name":"draw","arguments":args});
    Opaque::new(serde_json::to_vec(&item).expect("fixture")).expect("a small item")
}

fn arguments(item: &Opaque) -> Value {
    let item: Value = serde_json::from_slice(item.bytes()).expect("an item");
    serde_json::from_str(item["arguments"].as_str().expect("arguments")).expect("JSON arguments")
}

#[test]
fn a_screen_scene_is_stamped_with_the_picture_and_stored_without_its_boxes() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let out = store.run(
        &mut drawing,
        screen_call(
            1,
            "c",
            &screen_begin("marks", ""),
            &[marked("s1", "the question")],
        ),
    );
    assert_eq!(
        out.calls[0].tool_text(),
        format!(
            "drawn: [s1]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked{NOT_KEPT}"
        )
    );
    let header = &store.scenes[0].header.begin;
    assert_eq!(
        header.size.map(|size| size.map(Finite::get)),
        Some([1280.0, 720.0])
    );
    assert_eq!(
        header.display,
        Some(ScreenDisplay {
            origin: [0, 0],
            size: [2560, 1440],
            dpi: 96,
        })
    );
    let stored = stored_step(&store, 0, 0);
    assert_eq!(boxes(&stored), [PLACEHOLDER_BOX; 2]);
    assert_eq!(labels(&stored), ["the question"]);
    assert_eq!(
        stored.say.as_ref().map(kumochi_scene::Text::as_str),
        Some("Here.")
    );
    let real = [[186.0, 598.0, 450.0, 78.0], [201.0, 561.0, 438.0, 12.0]];
    let held = drawing.scenes[0].state.step(0).expect("the step");
    assert_eq!(boxes(held), real);
    let shown = out
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Data(DataToShell::SceneStepCommit { step, .. }) => Some(step),
            _ => None,
        })
        .expect("the step goes to the shell");
    assert_eq!(boxes(shown), real);
}

/// `marked`'s step with style written on both marks.
fn styled(step: &str, label: &str, pad: f32, opacity: f32) -> String {
    let mut step: Value = serde_json::from_str(&marked(step, label)).expect("step");
    step["put"][0]["highlight"]["pad"] = json!(pad);
    step["put"][0]["highlight"]["opacity"] = json!(opacity);
    step["put"][1]["callout"]["opacity"] = json!(opacity);
    step.to_string()
}

/// The second step `s2` as the shell gets it, as it is stored and as the call's item is kept, in a
/// complete call and streamed into the scene as `s3`.
fn drawn_twice(second: &str) -> ([(Step, Step); 2], Opaque) {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let begin = screen_begin("marks", "");
    let args = envelope(&begin, &[marked("s1", "Open"), second.to_owned()]);
    let records = crate::dispatch::validate_draw(&args)
        .expect("preflight")
        .records;
    let checked = Input::CheckedCall {
        thread: THREAD,
        run: RunId(1),
        call: CallId::new("a").expect("call id"),
        records,
    };
    let out = store.run(&mut drawing, checked);
    assert_eq!(out.calls[0].drawn, [wire("s1"), wire("s2")]);
    assert!(out.calls[0].complete());

    store.run(&mut drawing, record_of(1, "b", 0, &begin));
    let streamed = second.replace("s2", "s3");
    store.run(&mut drawing, record_of(1, "b", 1, &step(&streamed)));
    let steps = [(1, 1), (2, 2)].map(|(held, stored)| {
        let held = drawing.scenes[0].state.step(held).expect("the step");
        (held.clone(), stored_step(&store, 0, stored))
    });
    let item = stored_item(draw_item(std::str::from_utf8(&args).expect("JSON")));
    (steps, item)
}

#[test]
fn a_new_screen_mark_is_drawn_and_kept_without_its_written_pad_or_opacity() {
    let plain = drawn_twice(&marked("s2", "Other"));
    for (pad, opacity) in [(12.0, 0.5), (0.0, 0.0), (-1.0, 1.5)] {
        let written = drawn_twice(&styled("s2", "Other", pad, opacity));
        assert_eq!(written, plain, "pad {pad}, opacity {opacity}");
    }
}

/// A label's place is Kumochi's to choose, so one the model wrote is dropped before anything
/// checks it, whatever it says: outside the picture, or inside a thing that isn't there.
#[test]
fn a_new_screen_label_is_drawn_and_kept_without_its_written_place() {
    let plain = drawn_twice(&marked("s2", "Other"));
    for place in [
        json!({"at": [455, 256]}),
        json!({"in": "s1-mark"}),
        json!({"at": [-9000, 9000], "in": "nothing"}),
    ] {
        let mut step: Value = serde_json::from_str(&marked("s2", "Other")).expect("step");
        let label = step["put"][1]["callout"].as_object_mut().expect("a label");
        label.extend(place.as_object().expect("fields").clone());
        assert_eq!(drawn_twice(&step.to_string()), plain, "{place}");
    }
}

/// A live answer of 23 December 2026, as the model sent it: its label names a target and a place.
#[test]
fn a_recorded_mark_whose_label_names_its_place_is_drawn() {
    let recorded = r#"{"records":[{"begin":{"scene":"total-check","surface":"screen","alt":"The displayed total is incorrect; 400 plus 540 plus 340 equals 1,280"}},{"step":{"say":"The three line items total 1,280, so the shown 900 is short by 380.","put":[{"highlight":{"id":"shown-total","target":{"box":[298,246,113,25]},"style":"box"}},{"callout":{"id":"correct-total","target":{"box":[298,246,113,25]},"at":[455,256],"side":"right","text":"Should be 1,280"}}]}},{"end":{}}]}"#;
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let out = store.run(&mut drawing, call(1, "c", recorded.into()));
    assert!(out.calls[0].complete());
    assert_eq!(shown(&out), 2);
    let held = drawing.scenes[0].state.step(0).expect("the step");
    assert_eq!(boxes(held), [[298.0, 246.0, 113.0, 25.0]; 2]);
    assert_eq!(labels(held), ["Should be 1,280"]);

    let kept = &store.scenes[0];
    let reopened = SceneState::replay(kept.header.begin.clone(), &kept.log).expect("it reopens");
    assert_eq!(reopened.step(0), Some(&stored_step(&store, 0, 0)));
    let item = arguments(&stored_item(draw_item(recorded)));
    let label = &item["records"][1]["step"]["put"][1]["callout"];
    assert_eq!(label["text"], "Should be 1,280");
    assert!(!item.to_string().contains("455"), "a place on the screen");
}

#[test]
fn a_screen_label_without_a_box_or_mark_to_point_at_is_still_refused() {
    let begin = screen_begin("marks", "");
    for (target, code) in [
        (None, ErrorCode::MissingField),
        (Some(json!([455, 256])), ErrorCode::Unsupported),
    ] {
        let mut label = json!({"id": "l", "at": [455, 256], "text": "Open"});
        if let Some(target) = target {
            label["target"] = target;
        }
        let step = json!({"id": "s1", "put": [{"callout": label}]}).to_string();
        let mut drawing = told(Ok(Geometry::FIXTURE));
        let out = Store::default().run(&mut drawing, screen_call(1, "c", &begin, &[step]));
        let Some(CallError::Step(refusal)) = &out.calls[0].error else {
            panic!("expected a refusal");
        };
        assert_eq!((refusal.code, shown(&out)), (code, 0));
        assert!(refusal.path.as_str().ends_with("target"));
    }
}

#[test]
fn a_styled_screen_mark_is_still_refused_for_its_color() {
    let begin = screen_begin("marks", "");
    let mut colored: Value = serde_json::from_str(&styled("s1", "Open", 12.0, 0.5)).expect("step");
    colored["put"][0]["highlight"]["color"] = json!("red");
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let args = envelope(&begin, &[colored.to_string()]);
    let item = draw_item(std::str::from_utf8(&args).expect("JSON"));
    let out = store.run(&mut drawing, call(1, "c", args));
    let Some(CallError::Step(refusal)) = &out.calls[0].error else {
        panic!("expected a refusal");
    };
    assert_eq!(
        (refusal.code, refusal.path.as_str()),
        (ErrorCode::Unsupported, "put[0].color")
    );
    assert_eq!(shown(&out), 0);
    assert_eq!(arguments(&stored_item(item)), json!({"records": []}));
}

#[test]
fn null_screen_style_fields_keep_the_same_defaults_as_omission() {
    let begin = screen_begin("marks", "");
    let plain = marked("s1", "Open");
    let mut explicit: Value = serde_json::from_str(&plain).expect("step");
    explicit["put"][0]["highlight"]["pad"] = Value::Null;
    explicit["put"][0]["highlight"]["opacity"] = Value::Null;
    explicit["put"][1]["callout"]["opacity"] = Value::Null;
    let native = |step| {
        let args = envelope(&begin, &[step]);
        stored_item(draw_item(std::str::from_utf8(&args).expect("JSON")))
    };
    let explicit = explicit.to_string();
    assert_eq!(native(explicit.clone()).bytes(), native(plain).bytes());
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let out = store.run(&mut drawing, screen_call(1, "c", &begin, &[explicit]));
    assert_eq!(out.calls[0].drawn, [wire("s1")]);
    assert!(out.calls[0].complete());
    assert_eq!(shown(&out), 2);
    assert_eq!(boxes(&stored_step(&store, 0, 0)), [PLACEHOLDER_BOX; 2]);
}

#[test]
fn overlay_keeps_authored_pad_and_opacity_when_screen_is_available() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let body = json!({"id":"s1","put":[
        {"shape":{"id":"t","kind":"rect","box":[160,200,80,25]}},
        {"highlight":{"id":"h","target":{"ref":"t"},"pad":12,"opacity":0.5}},
        {"callout":{"id":"c","target":{"ref":"t"},"text":"Open","opacity":0.25}}
    ]});
    let args = args("card", &[body.to_string()]);
    let item = draw_item(std::str::from_utf8(&args).expect("JSON"));
    assert_eq!(stored_item(item.clone()).bytes(), item.bytes());
    let out = store.run(&mut drawing, call(1, "c", args));
    assert_eq!(out.calls[0].drawn, [wire("s1")]);
    assert!(out.calls[0].complete());
    let stored = stored_step(&store, 0, 0);
    let [_, Op::Highlight(mark), Op::Callout(label)] = &stored.put[..] else {
        panic!("expected a shape and both styled marks");
    };
    assert_eq!(
        (
            mark.pad.map(Finite::get),
            mark.opacity.map(Finite::get),
            label.opacity.map(Finite::get)
        ),
        (Some(12.0), Some(0.5), Some(0.25)),
    );
}

#[test]
fn legacy_screen_pad_and_opacity_survive_replay() {
    let geometry = Geometry::FIXTURE;
    let begin = screen_begin("marks", "");
    let Record::Begin(mut begin) =
        kumochi_scene::parse_screen_draw_record(begin.as_bytes()).expect("header")
    else {
        panic!("expected a screen header");
    };
    kumochi_scene::screen::stamp(&mut begin, geometry.picture, geometry.display).expect("stamp");
    let mut legacy: Value = serde_json::from_str(&marked("s1", "Open")).expect("step");
    legacy["put"][0]["highlight"]["pad"] = json!(0.1);
    legacy["put"][0]["highlight"]["opacity"] = json!(0);
    legacy["put"][1]["callout"]["opacity"] = json!(0);
    let recorded: Step = serde_json::from_value(legacy).expect("legacy step");
    let log = [SceneEvent::Step {
        revision: 1,
        step: Arc::new(recorded.clone()),
    }];
    let replayed = SceneState::replay(begin, &log).expect("legacy replay");
    assert_eq!(replayed.step(0), Some(&recorded));
}

#[test]
fn an_overlay_scene_beside_it_is_stored_as_written() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let card = envelope(
        &begin("card", ""),
        &[r#"{"id":"c1","put":[{"callout":{"id":"l","target":{"box":[10,20,30,40]},"text":"x"}}]}"#.to_owned()],
    );
    let item = draw_item(std::str::from_utf8(&card).expect("UTF-8"));
    assert_eq!(stored_item(item.clone()).bytes(), item.bytes());
    let out = store.run(&mut drawing, call(1, "c", card));
    assert_eq!(
        out.calls[0].tool_text(),
        "drawn: [c1]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked"
    );
    assert_eq!(
        boxes(&stored_step(&store, 0, 0)),
        [[10.0, 20.0, 30.0, 40.0]]
    );
    assert_eq!(store.scenes[0].header.begin.display, None);
}

#[test]
fn each_gate_refuses_a_screen_scene_with_its_fixed_reason() {
    for (canvas, reason) in [
        (
            NoCanvas::NoPicture,
            "surface: drawing.NoScreenPicture; no picture of the user's screen was sent in this turn, so the screen can't be marked; explain in words or draw a card",
        ),
        (
            NoCanvas::OtherDisplay,
            "surface: drawing.OtherDisplay; the picture shows a display that can't be marked; explain in words or draw a card",
        ),
        (
            NoCanvas::Off,
            "surface: drawing.ScreenOff; the user turned off sharing the screen; explain in words or draw a card",
        ),
    ] {
        let mut drawing = told(Err(canvas));
        let mut store = Store::default();
        let out = store.run(
            &mut drawing,
            screen_call(1, "c", &screen_begin("marks", ""), &[marked("s1", "x")]),
        );
        assert_eq!(
            out.calls[0].tool_text(),
            format!("drawn: []; stopped: {reason}")
        );
        assert_eq!(store.scenes.len(), 0);
        let card = store.run(&mut drawing, call(1, "d", args("card", &[text("a", "x")])));
        assert_eq!(
            card.calls[0].tool_text(),
            "drawn: [a]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked"
        );
    }
}

#[test]
fn with_the_screen_marks_off_a_screen_scene_is_refused_as_before() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let out = store.run(
        &mut drawing,
        screen_call(1, "c", &screen_begin("marks", ""), &[marked("s1", "x")]),
    );
    assert_eq!(
        out.calls[0].tool_text(),
        format!("drawn: []; stopped: surface: scene.Unsupported{RETRY}")
    );
    assert_eq!(store.scenes.len(), 0);
}

#[test]
fn a_written_size_must_be_the_picture_s_and_a_written_display_is_refused() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let other = store.run(
        &mut drawing,
        screen_call(
            1,
            "a",
            &screen_begin("marks", r#","size":[1920,1080]"#),
            &[marked("s1", "x")],
        ),
    );
    assert_eq!(
        other.calls[0].tool_text(),
        format!(
            "drawn: []; stopped: size: scene.SizeNotPicture: leave size out; a screen scene's size is the picture's, stated beside it; the picture is 1280 by 720 pixels{RETRY}{NOT_KEPT}"
        )
    );
    let display = r#","display":{"origin":[0,0],"size":[2560,1440],"dpi":96}"#;
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let written = store.run(
        &mut drawing,
        screen_call(
            1,
            "b",
            &screen_begin("marks", display),
            &[marked("s1", "x")],
        ),
    );
    assert_eq!(
        written.calls[0].tool_text(),
        format!("drawn: []; stopped: display: scene.Unsupported{RETRY}")
    );
    assert_eq!(store.scenes.len(), 0);
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let same = store.run(
        &mut drawing,
        screen_call(
            1,
            "c",
            &screen_begin("marks", r#","size":[1280,720]"#),
            &[marked("s1", "x")],
        ),
    );
    assert_eq!(
        same.calls[0].tool_text(),
        format!(
            "drawn: [s1]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked{NOT_KEPT}"
        )
    );
}

#[test]
fn a_later_call_continues_the_stamped_scene_and_a_different_size_is_refused() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let begin = screen_begin("marks", "");
    store.run(
        &mut drawing,
        screen_call(1, "a", &begin, &[marked("s1", "x")]),
    );
    let next = store.run(
        &mut drawing,
        screen_call(1, "b", &begin, &[marked("s2", "y")]),
    );
    assert_eq!(
        next.calls[0].tool_text(),
        format!(
            "drawn: [s2]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked{NOT_KEPT}"
        )
    );
    assert_eq!(store.scenes.len(), 1);
    assert_eq!(store.scenes[0].log.len(), 2);
    let resized = store.run(
        &mut drawing,
        screen_call(
            1,
            "c",
            &screen_begin("marks", r#","size":[640,360]"#),
            &[marked("s3", "z")],
        ),
    );
    assert_eq!(error(&resized.calls[0]), ErrorCode::SizeNotPicture);
    assert_eq!(store.scenes[0].log.len(), 2);
}

#[test]
fn recovery_leaves_out_a_screen_scene_and_restores_the_scene_beside_it() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    store.run(
        &mut drawing,
        screen_call(1, "a", &screen_begin("marks", ""), &[marked("s1", "x")]),
    );
    store.run(&mut drawing, call(1, "b", args("card", &[text("a", "x")])));
    let (recovered, skipped) = Drawing::recover(store.visible());
    assert_eq!(skipped, [SceneId(1)]);
    assert_eq!(
        recovered
            .snapshot()
            .scenes
            .iter()
            .map(|scene| scene.scene)
            .collect::<Vec<_>>(),
        [SceneId(2)]
    );
}

/// A full Chat Completions draw envelope is read the same way: a screen call's
/// records lose their boxes and the chat encoder still takes it back whole, while a card call
/// stays as it came. Mutation: read only the Responses shape.
#[test]
fn a_chat_screen_call_keeps_its_records_without_boxes() {
    let chat = |args: &str| {
        let item =
            json!({"id":"call_0","type":"function","function":{"name":"draw","arguments":args}});
        Opaque::new(serde_json::to_vec(&item).expect("fixture")).expect("a small item")
    };
    let args = String::from_utf8(envelope(
        &screen_begin("marks", ""),
        &[marked("s1", "the question")],
    ))
    .expect("JSON");
    let stored = stored_item(chat(&args));
    let call = crate::connections::chat::request::Call::stored(stored.bytes()).expect("a call");
    let call = call.call();
    assert_eq!((call.id, call.name), ("call_0", "draw"));
    let records: Value = serde_json::from_str(call.arguments).expect("JSON arguments");
    let put = &records["records"][1]["step"]["put"];
    let placeholder = json!({"box":[0.0, 0.0, 1.0, 1.0]});
    assert_eq!(put[0]["highlight"]["target"], placeholder);
    assert_eq!(put[1]["callout"]["target"], placeholder);
    assert_eq!(put[1]["callout"]["text"], "the question");
    let card = envelope(
        &begin("card", ""),
        &[r#"{"id":"c1","put":[{"callout":{"id":"l","target":{"box":[10,20,30,40]},"text":"x"}}]}"#.to_owned()],
    );
    let item = chat(std::str::from_utf8(&card).expect("UTF-8"));
    assert_eq!(stored_item(item.clone()).bytes(), item.bytes());
}

#[test]
fn a_pictured_local_round_keeps_compact_draw_arguments_but_cannot_store_screen_records() {
    let chat = |args: &str| {
        let item =
            json!({"id":"call_0","type":"function","function":{"name":"draw","arguments":args}});
        Opaque::new(serde_json::to_vec(&item).expect("fixture")).expect("a small item")
    };
    let compact = r#"{"alt":"Park","links":[{"from":"Park","to":"Zoo"}]}"#;
    let screen = String::from_utf8(envelope(&screen_begin("marks", ""), &[marked("s1", "x")]))
        .expect("JSON");
    for (args, expected) in [(compact, compact), (screen.as_str(), "{}")] {
        let stored = crate::drawing::stored_small_item(chat(args));
        let call = crate::connections::chat::request::Call::stored(stored.bytes()).expect("a call");
        let call = call.call();
        assert_eq!(
            (call.id, call.name, call.arguments),
            ("call_0", "draw", expected)
        );
    }
}

#[test]
fn a_screen_call_s_native_item_keeps_its_records_without_boxes() {
    let args = String::from_utf8(envelope(
        &screen_begin("marks", ""),
        &[marked("s1", "the question")],
    ))
    .expect("JSON");
    let stored = arguments(&stored_item(draw_item(&args)));
    let records = stored["records"].as_array().expect("records");
    assert_eq!(records.len(), 3);
    assert_eq!(records[0]["begin"]["surface"], "screen");
    assert_eq!(records[0]["begin"].get("display"), None);
    let put = &records[1]["step"]["put"];
    assert_eq!(
        put[0]["highlight"]["target"],
        json!({"box":[0.0, 0.0, 1.0, 1.0]})
    );
    assert_eq!(
        put[1]["callout"]["target"],
        json!({"box":[0.0, 0.0, 1.0, 1.0]})
    );
    assert_eq!(put[1]["callout"]["text"], "the question");
    assert_eq!(records[1]["step"]["say"], "Here.");
    let item: Value = serde_json::from_slice(stored_item(draw_item(&args)).bytes()).expect("item");
    assert_eq!(
        (&item["call_id"], &item["name"]),
        (&json!("c1"), &json!("draw"))
    );
}

#[test]
fn a_closed_screen_call_without_end_keeps_the_mark_and_redacts_its_box() {
    let args = format!(
        r#"{{"records":[{},{{"step":{{"put":[{{"callout":{{"id":"note","target":{{"box":[21,32,43,54]}},"text":"keep this"}}}}]}}}}]}}"#,
        screen_begin("marks", "")
    );
    let stored = arguments(&stored_item(draw_item(&args)));
    let records = stored["records"].as_array().expect("records");
    assert_eq!(records.len(), 2);
    assert!(records[1]["step"].get("id").is_none());
    let callout = &records[1]["step"]["put"][0]["callout"];
    assert_eq!(callout["target"], json!({"box":[0.0, 0.0, 1.0, 1.0]}));
    assert_eq!(callout["text"], "keep this");

    let args = format!(
        r#"{{"records":[{},{{"step":{{"id":"s1","put":[{{"highlight":{{"id":"m","target":{{"box":[917.375,300,50,40]}},"style":"box"}}}}]}}}}]}}"#,
        screen_begin("marks", "")
    );
    let stored = arguments(&stored_item(draw_item(&args)));
    assert_eq!(stored["records"][1]["step"]["id"], "s1");
    assert_eq!(
        stored["records"][1]["step"]["put"][0]["highlight"]["target"],
        json!({"box":[0.0, 0.0, 1.0, 1.0]})
    );
}

#[test]
fn other_items_and_overlay_calls_are_stored_as_they_came() {
    let overlay = String::from_utf8(args("card", &[text("a", "x")])).expect("JSON");
    let item = draw_item(&overlay);
    assert_eq!(stored_item(item.clone()), item);
    let lookup = json!({"type":"function_call","call_id":"c2","name":"lookup","arguments":"{\"box\":[1,2,3,4]}"});
    let item = Opaque::new(serde_json::to_vec(&lookup).expect("fixture")).expect("small");
    assert_eq!(stored_item(item.clone()), item);
    let said = Opaque::new(br#"{"type":"message","role":"assistant","content":"x"}"#.to_vec())
        .expect("small");
    assert_eq!(stored_item(said.clone()), said);
}

#[test]
fn a_screen_call_whose_records_can_t_be_read_keeps_none() {
    let begin = screen_begin("marks", "");
    for args in [
        format!(r#"{{"records":[{begin},{{"step":{{"id":"s1","put":[{{"highlight":{{"id":"d","target":{{"box":[186,598,4"#),
        r#"{"records":[{"begin":{"scene":"marks","surf"#.to_owned(),
        format!(r#"{{"records":[{begin},{{"step":{{"id":"s1","typo":[186,598,450,78]}}}},{{"end":{{}}}}]}}"#),
        r#"{"records":[{"step":{"id":"s1","put":[{"highlight":{"id":"d","target":{"box":[186,598,450,78]},"style":"box"}}]}}]}"#.to_owned(),
    ] {
        assert_eq!(arguments(&stored_item(draw_item(&args))), json!({"records":[]}), "{args}");
    }
}

#[test]
fn no_mark_s_box_or_display_reaches_a_debug_a_result_or_a_stored_box() {
    const LABEL: &str = "zq-label-7319";
    const BOX: &str = "917.375";
    const DISPLAY: [&str; 2] = ["2731", "1537"];
    let geometry = Geometry {
        display: ScreenDisplay {
            origin: [0, 0],
            size: [2731, 1537],
            dpi: 97,
        },
        picture: [1280, 720],
    };
    let step = format!(
        r#"{{"id":"s1","put":[{{"highlight":{{"id":"m","target":{{"box":[{BOX},300,50,40]}},"style":"box"}}}},{{"callout":{{"id":"l","target":{{"box":[{BOX},300,50,40]}},"text":"{LABEL}","side":"top"}}}}]}}"#
    );
    let args = envelope(&screen_begin("marks", ""), &[step]);
    let mut drawing = told(Ok(geometry));
    let mut store = Store::default();
    let out = store.run(&mut drawing, call(1, "c", args.clone()));
    assert_eq!(out.calls[0].drawn, [wire("s1")]);
    let absent = |text: &str, marker: &str| {
        let bytes = format!("{:?}", marker.as_bytes());
        !text.contains(marker) && !text.contains(bytes.trim_matches(['[', ']']))
    };
    let held = drawing.scenes[0].state.step(0).expect("the step");
    let debugs = [
        format!("{held:?}"),
        format!("{:?}", out.effects),
        format!("{:?}", out.calls),
        format!("{:?}", store.scenes),
        out.calls[0].tool_text(),
    ];
    for text in &debugs {
        for marker in [LABEL, BOX, DISPLAY[0], DISPLAY[1]] {
            assert!(absent(text, marker), "{marker} in {text}");
        }
    }
    let row = serde_json::to_string(&stored_step(&store, 0, 0)).expect("JSON");
    let item = String::from_utf8(
        stored_item(draw_item(&String::from_utf8(args).expect("JSON")))
            .bytes()
            .to_vec(),
    )
    .expect("UTF-8");
    for stored in [&row, &item] {
        assert!(stored.contains(LABEL), "{stored}");
        assert!(absent(stored, BOX), "{stored}");
        assert!(
            DISPLAY.iter().all(|marker| absent(stored, marker)),
            "{stored}"
        );
    }
    let header = serde_json::to_string(&store.scenes[0].header).expect("JSON");
    assert!(absent(&header, BOX) && absent(&header, LABEL), "{header}");
    assert!(
        DISPLAY.iter().all(|marker| header.contains(marker)),
        "{header}"
    );
}

#[test]
fn a_label_with_no_room_after_a_mark_names_its_own_put_index() {
    let mark = r#"{"highlight":{"id":"m","target":{"box":[40,40,20,20]},"style":"box"}},"#;
    let label = r#"{"callout":{"id":"l","target":{"box":[0,0,1280,720]},"text":"everything"}}"#;
    for (index, prefix) in [(0, ""), (1, mark)] {
        let mut drawing = told(Ok(Geometry::FIXTURE));
        let mut store = Store::default();
        let crowded = format!(r#"{{"id":"s1","put":[{prefix}{label}]}}"#);
        let out = store.run(
            &mut drawing,
            screen_call(1, "c", &screen_begin("marks", ""), &[crowded]),
        );
        assert_eq!(
            out.calls[0].tool_text(),
            format!(
                "drawn: []; stopped: step s1: put[{index}].callout: scene.NoRoom: no free side outside the other marks has room for this mark{RETRY}{NOT_KEPT}"
            )
        );
        assert_eq!(store.scenes.len(), 0);
    }
}

const OFF: &str = "surface: drawing.ScreenOff; the user turned off sharing the screen; explain in words or draw a card";

/// The screen scene headers and steps `out` sends the shell.
fn shown(out: &Output) -> usize {
    out.effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::Data(DataToShell::SceneBegin { .. } | DataToShell::SceneStepCommit { .. })
            )
        })
        .count()
}

fn texts(outs: &[&Output]) -> Vec<String> {
    outs.iter()
        .flat_map(|out| out.calls.iter().map(CallEnd::tool_text))
        .collect()
}

#[test]
fn turning_sharing_off_ends_an_open_screen_call_and_refuses_its_later_steps_and_continuations() {
    const KEEP: &str = r#","others":"keep""#;
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    store.run(
        &mut drawing,
        call(1, "card", args("card", &[text("a", "x")])),
    );
    store.run(
        &mut drawing,
        record_of(1, "c", 0, &screen_begin("marks", KEEP)),
    );
    let first = store.run(
        &mut drawing,
        record_of(1, "c", 1, &step(&marked("s1", "x"))),
    );
    assert_eq!(shown(&first), 2);
    let off = store.run(&mut drawing, Input::ScreenOff);
    assert_eq!(
        texts(&[&off]),
        [format!("drawn: [s1]; stopped: {OFF}{NOT_KEPT}")]
    );
    let later = drawing
        .handle(record_of(1, "c", 2, &step(&marked("s2", "y"))))
        .map(|out| out.effects.len());
    assert_eq!(later, Err(crate::coordinator::Stale));
    let again = store.run(
        &mut drawing,
        screen_call(1, "d", &screen_begin("marks", KEEP), &[marked("s3", "z")]),
    );
    assert_eq!(texts(&[&again]), [format!("drawn: []; stopped: {OFF}")]);
    assert_eq!(shown(&again), 0);
    let live: Vec<_> = drawing
        .scenes
        .iter()
        .filter(|held| !held.gone)
        .map(|held| held.state.header().surface)
        .collect();
    assert_eq!(live, [Surface::Overlay]);
    let card = store.run(&mut drawing, call(1, "e", args("card2", &[text("b", "y")])));
    assert_eq!(
        texts(&[&card]),
        [
            "drawn: [b]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked"
        ]
    );
}

#[test]
fn a_screen_call_waiting_on_its_lookup_its_layout_or_its_write_when_sharing_goes_off_shows_nothing()
{
    for wait in ["lookup", "layout", "write"] {
        let mut drawing = told(Ok(Geometry::FIXTURE));
        drawing.defer_preparation = wait == "layout";
        let mut store = Store::default();
        let lookup = drawing
            .handle(screen_call(
                1,
                "c",
                &screen_begin("marks", ""),
                &[marked("s1", "x")],
            ))
            .expect("a call");
        assert_eq!(trace(&lookup), ["lookup"]);
        let (off, settled) = match wait {
            "lookup" => {
                let off = drawing.handle(Input::ScreenOff).expect("the setting");
                let found = reply(&mut drawing, &lookup, Ok(Reply::Lookup(None)));
                (off, store.settle(&mut drawing, found))
            }
            "layout" => {
                let laid = reply(&mut drawing, &lookup, Ok(Reply::Lookup(None)));
                let job = laid
                    .effects
                    .iter()
                    .find_map(|effect| match effect {
                        Effect::PrepareDrawing(job) => Some(job.clone()),
                        _ => None,
                    })
                    .expect("a step to lay out");
                let off = drawing.handle(Input::ScreenOff).expect("the setting");
                let prepared = drawing.handle(job.run()).expect("the pending preparation");
                (off, store.settle(&mut drawing, prepared))
            }
            _ => {
                let written = reply(&mut drawing, &lookup, Ok(Reply::Lookup(None)));
                assert_eq!(trace(&written), ["write step 1"]);
                let off = drawing.handle(Input::ScreenOff).expect("the setting");
                let mut both = written;
                merge(
                    &mut both,
                    Output {
                        effects: off.effects.clone(),
                        ..Output::default()
                    },
                );
                (off, store.settle(&mut drawing, both))
            }
        };
        let drawn = if wait == "write" { "s1" } else { "" };
        assert_eq!(
            texts(&[&off, &settled]),
            [format!("drawn: [{drawn}]; stopped: {OFF}{NOT_KEPT}")],
            "{wait}"
        );
        assert_eq!(shown(&off) + shown(&settled), 0, "{wait}");
        assert!(drawing.scenes.iter().all(|held| held.gone), "{wait}");
    }
}

#[test]
fn a_held_screen_scene_s_step_being_written_when_sharing_goes_off_shows_nothing() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let first = store.run(
        &mut drawing,
        screen_call(1, "b", &screen_begin("marks", ""), &[marked("s1", "x")]),
    );
    assert_eq!(shown(&first), 2);
    let written = drawing
        .handle(screen_call(
            1,
            "c",
            &screen_begin("marks", ""),
            &[marked("s2", "y")],
        ))
        .expect("a call");
    assert_eq!(trace(&written), ["write step 2"]);
    let off = drawing.handle(Input::ScreenOff).expect("the setting");
    let mut both = written;
    merge(
        &mut both,
        Output {
            effects: off.effects.clone(),
            ..Output::default()
        },
    );
    let settled = store.settle(&mut drawing, both);
    assert_eq!(
        texts(&[&off, &settled]),
        [format!("drawn: [s2]; stopped: {OFF}{NOT_KEPT}")]
    );
    assert_eq!(shown(&off) + shown(&settled), 0);
    assert!(drawing.scenes.iter().all(|held| held.gone));
}

pub(crate) const CHANGED: &str = "surface: drawing.ScreenChanged; only the marks were skipped, because the screen may have changed. You still have this turn's screenshot: answer from it in words. Don't mark again this turn and don't ask for an upload. The user can ask again with the screen included, without clicking or typing until the mark appears.";

/// The visible screen scene.
fn screen_scene(drawing: &Drawing) -> SceneId {
    drawing
        .scenes
        .iter()
        .find(|held| !held.gone && held.state.header().surface == Surface::Screen)
        .map(|held| held.scene)
        .expect("a visible screen scene")
}

#[test]
fn a_skipped_screen_scene_ends_its_open_call_as_changed_and_closes_its_run_s_screen() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    store.run(
        &mut drawing,
        record_of(1, "c", 0, &screen_begin("marks", "")),
    );
    let first = store.run(
        &mut drawing,
        record_of(1, "c", 1, &step(&marked("s1", "x"))),
    );
    assert_eq!(shown(&first), 2);
    let scene = screen_scene(&drawing);
    assert_eq!(scene, SceneId(1));
    let skipped = store.run(&mut drawing, Input::SceneSkipped { scene });
    assert_eq!(
        texts(&[&skipped]),
        [format!("drawn: [s1]; stopped: {CHANGED}{NOT_KEPT}")]
    );
    assert_eq!(trace(&skipped), ["end 1 false", "removed 1", "clear 1"]);
    assert!(drawing.scenes.iter().all(|held| held.gone));
    assert!(
        !drawing.drew_nothing(RunId(1)),
        "the skipped step stays drawn"
    );
    let late = store.run(&mut drawing, Input::SceneSkipped { scene });
    assert_eq!((late.effects.len(), late.calls.len()), (0, 0));
    let again = store.run(
        &mut drawing,
        screen_call(1, "d", &screen_begin("again", ""), &[marked("s2", "y")]),
    );
    assert_eq!(texts(&[&again]), [format!("drawn: []; stopped: {CHANGED}")]);
    assert_eq!(shown(&again), 0);
    let forward = r#"{"id":"a","start":{"after":"later","ms":0}}"#.to_owned();
    let failed = store.run(&mut drawing, call(1, "e", args("card", &[forward])));
    assert_eq!(error(&failed.calls[0]), ErrorCode::ForwardRef);
    let repair = store.run(&mut drawing, call(1, "f", args("card2", &[text("b", "y")])));
    assert_eq!(
        texts(&[&repair]),
        [
            "drawn: [b]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked"
        ],
        "neither screen ending opened the repair round"
    );
}

#[test]
fn a_skip_closes_the_screen_for_a_later_run_continuing_the_scene_before_its_first_step() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    store.run(
        &mut drawing,
        screen_call(1, "b", &screen_begin("marks", ""), &[marked("s1", "x")]),
    );
    store.run(
        &mut drawing,
        Input::RunClosed {
            run: RunId(1),
            loss: Loss::Drop,
        },
    );
    drawing.canvas(RunId(2), Ok(Geometry::FIXTURE), None);
    let scene = screen_scene(&drawing);
    let begun = store.run(
        &mut drawing,
        record_of(2, "c", 0, &screen_begin("marks", "")),
    );
    assert_eq!(begun.calls, []);
    let skipped = store.run(&mut drawing, Input::SceneSkipped { scene });
    assert_eq!(
        texts(&[&skipped]),
        [format!("drawn: []; stopped: {CHANGED}{NOT_KEPT}")]
    );
    let again = store.run(
        &mut drawing,
        screen_call(2, "d", &screen_begin("again", ""), &[marked("s2", "y")]),
    );
    assert_eq!(texts(&[&again]), [format!("drawn: []; stopped: {CHANGED}")]);
}

#[test]
fn a_skipped_scene_s_step_being_written_settles_into_its_one_result_and_shows_nothing() {
    for cancel in ["none", "before", "after"] {
        let mut drawing = told(Ok(Geometry::FIXTURE));
        let mut store = Store::default();
        let first = store.run(
            &mut drawing,
            screen_call(1, "b", &screen_begin("marks", ""), &[marked("s1", "x")]),
        );
        assert_eq!(shown(&first), 2);
        let scene = screen_scene(&drawing);
        let written = drawing
            .handle(screen_call(
                1,
                "c",
                &screen_begin("marks", ""),
                &[marked("s2", "y")],
            ))
            .expect("a call");
        assert_eq!(trace(&written), ["write step 2"]);
        let cancelled = || Input::CallFinished {
            thread: THREAD,
            run: RunId(1),
            call: CallId::new("c").expect("call id"),
            error: Some(CallError::Interrupted),
        };
        let mut ending = Vec::new();
        if cancel == "before" {
            ending.push(drawing.handle(cancelled()).expect("the cancel"));
        }
        ending.push(
            drawing
                .handle(Input::SceneSkipped { scene })
                .expect("the skip"),
        );
        if cancel == "after" {
            ending.push(drawing.handle(cancelled()).expect("the cancel"));
        }
        let mut both = written;
        for out in &ending {
            merge(
                &mut both,
                Output {
                    effects: out.effects.clone(),
                    ..Output::default()
                },
            );
        }
        let settled = store.settle(&mut drawing, both);
        let mut outs: Vec<&Output> = ending.iter().collect();
        outs.push(&settled);
        let stopped = if cancel == "before" {
            "drawing.Interrupted".to_owned()
        } else {
            CHANGED.to_owned()
        };
        assert_eq!(
            texts(&outs),
            [format!("drawn: [s2]; stopped: {stopped}{NOT_KEPT}")],
            "{cancel}"
        );
        assert_eq!(
            outs.iter().map(|out| shown(out)).sum::<usize>(),
            0,
            "{cancel}"
        );
        assert!(drawing.scenes.iter().all(|held| held.gone), "{cancel}");
    }
}

#[test]
fn a_skip_changes_nothing_for_a_card_and_never_replaces_an_earlier_reason() {
    const NO_PICTURE: &str = "surface: drawing.NoScreenPicture; no picture of the user's screen was sent in this turn, so the screen can't be marked; explain in words or draw a card";
    let mut drawing = told(Err(NoCanvas::NoPicture));
    let mut store = Store::default();
    let card = store.run(&mut drawing, call(1, "a", args("card", &[text("a", "x")])));
    assert_eq!(
        texts(&[&card]),
        [
            "drawn: [a]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked"
        ]
    );
    let skipped = store.run(&mut drawing, Input::SceneSkipped { scene: SceneId(1) });
    assert_eq!((skipped.effects.len(), skipped.calls.len()), (0, 0));
    assert!(drawing.scenes.iter().any(|held| !held.gone));
    let refused = store.run(
        &mut drawing,
        screen_call(1, "b", &screen_begin("marks", ""), &[marked("s1", "x")]),
    );
    assert_eq!(
        texts(&[&refused]),
        [format!("drawn: []; stopped: {NO_PICTURE}")]
    );

    let mut drawing = told(Ok(Geometry::FIXTURE));
    store.run(
        &mut drawing,
        screen_call(1, "b", &screen_begin("marks", ""), &[marked("s1", "x")]),
    );
    let scene = screen_scene(&drawing);
    drawing.canvas(RunId(1), Err(NoCanvas::NoPicture), None);
    store.run(&mut drawing, Input::SceneSkipped { scene });
    let refused = store.run(
        &mut drawing,
        screen_call(1, "c", &screen_begin("again", ""), &[marked("s2", "y")]),
    );
    assert_eq!(
        texts(&[&refused]),
        [format!("drawn: []; stopped: {NO_PICTURE}")]
    );
}

#[test]
fn a_skip_s_changed_screen_outlasts_the_picture_announced_again_but_not_sharing_turned_off() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    store.run(
        &mut drawing,
        screen_call(1, "b", &screen_begin("marks", ""), &[marked("s1", "x")]),
    );
    let scene = screen_scene(&drawing);
    store.run(&mut drawing, Input::SceneSkipped { scene });
    drawing.canvas(RunId(1), Ok(Geometry::FIXTURE), None);
    let again = store.run(
        &mut drawing,
        screen_call(1, "c", &screen_begin("again", ""), &[marked("s2", "y")]),
    );
    assert_eq!(texts(&[&again]), [format!("drawn: []; stopped: {CHANGED}")]);
    drawing.canvas(RunId(1), Err(NoCanvas::Off), None);
    let off = store.run(
        &mut drawing,
        screen_call(1, "d", &screen_begin("again", ""), &[marked("s3", "z")]),
    );
    assert_eq!(texts(&[&off]), [format!("drawn: []; stopped: {OFF}")]);
}

/// Arguments with a screen scene after an ordinary records array: a second envelope, and a second
/// `records` member of the same object. The reducer never reads it.
const SUFFIXED: [&str; 2] = [
    r#"{"records":[{"begin":{"scene":"card","surface":"overlay","alt":"a"}},{"end":{}}]} {"records":[{"begin":{"scene":"marks","surface":"screen","alt":"a"}},{"step":{"id":"s1","put":[{"highlight":{"id":"m","target":{"box":[917.375,300,50,40]}}}]}},{"end":{}}]}"#,
    r#"{"records":[{"begin":{"scene":"card","surface":"overlay","alt":"a"}},{"end":{}}],"records":[{"begin":{"scene":"marks","surface":"screen","alt":"a","display":{"origin":[0,0],"size":[2731,1537],"dpi":97}}},{"step":{"id":"s1","put":[{"highlight":{"id":"m","target":{"box":[917.375,300,50,40]}}}]}},{"end":{}}]}"#,
];

/// A screen call keeps no records when its arguments say anything after the records array, or its
/// envelope names the screen anywhere but isn't one screen scene the surface admits, so none of
/// its numbers reach the stored item.
#[test]
fn a_mixed_or_forbidden_screen_call_is_stored_with_no_records() {
    const OVERLAY: &str = r#"{"begin":{"scene":"card","surface":"overlay","alt":"a"}}"#;
    const WRITTEN: &str = r#"{"begin":{"scene":"marks","surface":"screen","alt":"marks","display":{"origin":[0,0],"size":[2731,1537],"dpi":97}}}"#;
    const END: &str = r#"{"end":{}}"#;
    let one = |put: &str| format!(r#"{{"step":{{"id":"s1","put":[{put}]}}}}"#);
    let screen = screen_begin("marks", "");
    let mark =
        one(r#"{"highlight":{"id":"m","target":{"box":[917.375,300,50,40]},"style":"box"}}"#);
    let forbidden = [
        one(r##"{"shape":{"id":"m","kind":"rect","box":[917.375,300,50,40],"fill":"#ffffff"}}"##),
        one(r#"{"highlight":{"id":"m","target":[917.375,300],"style":"box"}}"#),
        one(r#"{"callout":{"id":"l","target":[917.375,300],"text":"here","at":[917.375,300]}}"#),
    ];
    for step in &forbidden {
        assert!(
            kumochi_scene::parse_screen_draw_record(step.as_bytes()).is_ok(),
            "{step}"
        );
    }
    let mut envelopes = vec![
        vec![
            OVERLAY.to_owned(),
            screen.clone(),
            mark.clone(),
            END.to_owned(),
        ],
        vec![OVERLAY.to_owned(), mark.clone(), WRITTEN.to_owned()],
        vec![screen.clone(), mark.clone(), WRITTEN.to_owned()],
        vec![screen.clone(), END.to_owned(), mark, END.to_owned()],
        vec![END.to_owned()],
    ];
    envelopes.extend(
        forbidden
            .iter()
            .map(|step| vec![screen.clone(), step.clone(), END.to_owned()]),
    );
    let mut calls: Vec<String> = envelopes
        .iter()
        .map(|records| format!(r#"{{"records":[{}]}}"#, records.join(",")))
        .collect();
    calls.extend(SUFFIXED.map(str::to_owned));
    for args in calls {
        let stored = stored_item(draw_item(&args));
        assert_eq!(arguments(&stored), json!({"records": []}), "{args}");
        let text = String::from_utf8(stored.bytes().to_vec()).expect("UTF-8");
        for marker in ["917.375", "2731"] {
            let listed = format!("{:?}", marker.as_bytes());
            crate::test_support::assert_no_preview(&text, marker);
            assert!(!text.contains(listed.trim_matches(['[', ']'])), "{text}");
        }
    }
}

/// The digests of a thread with an overlay scene, then with a screen scene too, stamped from
/// the fixture's picture as only a run whose route takes screen pictures can draw one. Each
/// field a line carries holds a marker: scene names, the screen scene's title and alt, and
/// object ids.
pub(crate) fn overlay_then_screen() -> (crate::drawing::Digest, crate::drawing::Digest) {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    store.run(
        &mut drawing,
        call(
            1,
            "c1",
            envelope(
                &begin("overlay_scene_kept", "overlay_alt_kept"),
                &[text("o1", "overlay_object_kept")],
            ),
        ),
    );
    let overlay = drawing.digest(THREAD);
    drawing.canvas(
        RunId(1),
        Ok(Geometry::FIXTURE),
        Some(&crate::context::PictureRecipient {
            route: crate::context::Route::chatgpt(7),
            model: kumochi_protocol::message::ModelSlug::new("gpt-6-luna").unwrap(),
        }),
    );
    store.run(
        &mut drawing,
        screen_call(
            1,
            "c2",
            r#"{"begin":{"scene":"screen_scene_marker","surface":"screen","title":"screen_title_marker","alt":"screen_alt_marker","others":"keep"}}"#,
            &[marked("screen_step_marker", "label")],
        ),
    );
    (overlay, drawing.digest(THREAD))
}

#[test]
fn a_thread_with_only_overlay_scenes_has_one_line_for_every_route() {
    let (overlay, _) = overlay_then_screen();
    let line = r#"[{"begin":{"alt":"overlay_alt_kept","others":"keep","scene":"overlay_scene_kept","size":null,"surface":"overlay","title":null,"v":1},"objects":[["overlay_object_kept","text"]]}]"#;
    assert_eq!(overlay.off_screen(), overlay.as_str());
    let parsed: Value = serde_json::from_str(overlay.as_str()).expect("a JSON line");
    let expected: Value = serde_json::from_str(line).expect("a JSON line");
    assert_eq!(parsed, expected);
}

#[test]
fn the_line_without_screen_scenes_has_a_cap_of_its_own() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    // 600 pairs of 16 bytes with their commas: past the 8 KiB cap on their own.
    store.run(
        &mut drawing,
        call(
            1,
            "c1",
            envelope(&begin("big", ""), &super::texts("o", 0, 600)),
        ),
    );
    store.run(
        &mut drawing,
        screen_call(
            1,
            "c2",
            &screen_begin("marks", r#","others":"keep""#),
            &[marked("s1", "the question")],
        ),
    );
    let digest = drawing.digest(THREAD);
    let all: Value = serde_json::from_str(digest.as_str()).expect("a JSON line");
    let off_screen: Value = serde_json::from_str(digest.off_screen()).expect("a JSON line");
    // The screen scene is newest, so its 47 bytes of pairs come first in the full line.
    assert_eq!(
        all[1]["objects"],
        json!([["s1-mark", "highlight"], ["s1-label", "callout"]])
    );
    assert_eq!(all[0]["objects"].as_array().map(Vec::len), Some(509));
    assert_eq!(all[0]["more"], json!(91));
    assert_eq!(off_screen.as_array().map(Vec::len), Some(1));
    assert_eq!(off_screen[0]["begin"]["scene"], json!("big"));
    assert_eq!(off_screen[0]["objects"].as_array().map(Vec::len), Some(512));
    assert_eq!(off_screen[0]["objects"][0], json!(["o088", "text"]));
    assert_eq!(off_screen[0]["more"], json!(88));
}

fn recipient(slug: &str) -> crate::context::PictureRecipient {
    crate::context::PictureRecipient {
        route: crate::context::Route::chatgpt(7),
        model: kumochi_protocol::message::ModelSlug::new(slug).unwrap(),
    }
}

/// An overlay is its authoring runs' recipient's, as a screen scene is: one drawn only by runs
/// that carried nothing protected goes to every model, a protected step makes it that
/// recipient's, a later unprotected step can't undo that, and a second recipient's step makes it
/// no model's. A protected run's step marks its store write, so a restored overlay one drew is
/// no model's.
#[test]
fn an_overlay_belongs_to_what_its_authors_were_sent() {
    let (seen, other) = (recipient("seen"), recipient("other"));
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let mut draw = |drawing: &mut Drawing,
                    run: u64,
                    author: Option<&crate::context::PictureRecipient>,
                    scene: &str,
                    object: &str| {
        drawing.author(RunId(run), author);
        store.run(
            drawing,
            call(
                run,
                &format!("c{run}"),
                envelope(&begin(scene, "kept_alt"), &[text(object, object)]),
            ),
        );
    };
    draw(&mut drawing, 1, None, "public_scene", "public_object");
    draw(&mut drawing, 2, Some(&seen), "seen_scene", "seen_object");
    let digest = drawing.digest(THREAD);
    assert!(digest.off_screen().contains("public_object"));
    assert!(!digest.off_screen().contains("seen_scene"));
    assert!(!digest.off_screen().contains("seen_object"));
    let line = digest.line_for(&seen).expect("the recipient's line");
    assert!(line.contains("public_object") && line.contains("seen_object"));
    assert_eq!(digest.line_for(&other), None);

    draw(&mut drawing, 3, Some(&seen), "public_scene", "seen_later");
    draw(&mut drawing, 4, None, "seen_scene", "public_later");
    let digest = drawing.digest(THREAD);
    assert_eq!(digest.off_screen(), "[]");
    let line = digest.line_for(&seen).expect("the recipient's line");
    for object in ["public_object", "seen_later", "seen_object", "public_later"] {
        assert!(line.contains(object), "{object}");
    }

    draw(&mut drawing, 5, Some(&other), "seen_scene", "other_object");
    let digest = drawing.digest(THREAD);
    let line = digest
        .line_for(&seen)
        .expect("public_scene is still the recipient's");
    assert!(line.contains("seen_later"));
    assert!(!line.contains("seen_object") && !line.contains("other_object"));
    assert_eq!(digest.line_for(&other), None);
    assert_eq!(digest.off_screen(), "[]");

    let (recovered, skipped) = Drawing::recover(store.visible());
    assert_eq!(skipped, Vec::<SceneId>::new());
    assert_eq!(recovered.snapshot().scenes.len(), 2, "both stay visible");
    let digest = recovered.digest(THREAD);
    assert_eq!(digest.off_screen(), "[]");
    assert_eq!(digest.recipients().count(), 0);
}

/// What a model on this computer drew is that server's to read: no cloud line lists it, not even
/// once a cloud model draws in it too, and another server's line doesn't. Restored, it's no
/// model's.
#[test]
fn a_local_models_drawing_is_read_only_by_its_own_server() {
    use crate::context::{ConnectionTag, PictureRecipient, Route};

    let cloud = recipient("seen");
    let (own, other) = (ConnectionTag(7), ConnectionTag(9));
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let mut draw = |drawing: &mut Drawing, run: u64, scene: &str, object: &str| {
        store.run(
            drawing,
            call(
                run,
                &format!("c{run}"),
                envelope(&begin(scene, "kept_alt"), &[text(object, object)]),
            ),
        );
    };
    draw(&mut drawing, 1, "public_scene", "public_object");
    drawing.local_author(RunId(2), own);
    draw(&mut drawing, 2, "local_scene", "local_object");
    drawing.author(RunId(3), Some(&cloud));
    draw(&mut drawing, 3, "seen_scene", "seen_object");
    let digest = drawing.digest(THREAD);
    let own_line = digest.line_on(own);
    assert!(own_line.contains("public_object") && own_line.contains("local_object"));
    assert!(!own_line.contains("seen_object"));
    for line in [
        digest.off_screen(),
        digest.line_on(other),
        digest.line_for(&cloud).expect("the recipient's line"),
    ] {
        assert!(line.contains("public_object"), "{line}");
        assert!(
            !line.contains("local_object") && !line.contains("local_scene"),
            "{line}"
        );
    }

    // The same server's pictured run reads it beside the screen's own.
    let sees = PictureRecipient {
        route: Route::local(own),
        ..recipient("local")
    };
    drawing.local_author(RunId(4), own);
    drawing.author(RunId(4), Some(&sees));
    draw(&mut drawing, 4, "local_seen", "local_seen_object");
    let digest = drawing.digest(THREAD);
    let line = digest.line_for(&sees).expect("its line");
    assert!(line.contains("local_object") && line.contains("local_seen_object"));
    assert!(!digest.line_on(own).contains("local_seen_object"));

    // A run it's kept from can't draw in it either, and a cloud one that ends up beside a local
    // step loses its scene.
    draw(&mut drawing, 5, "local_scene", "cloud_later");
    draw(&mut drawing, 6, "public_scene", "public_later");
    drawing.local_author(RunId(7), own);
    draw(&mut drawing, 7, "public_scene", "local_later");
    let digest = drawing.digest(THREAD);
    assert!(!digest.off_screen().contains("local_scene"));
    assert!(
        !digest.off_screen().contains("public_scene"),
        "now local too"
    );
    assert!(digest.line_on(own).contains("local_object"));
    assert!(!digest.line_on(own).contains("cloud_later"));

    let (recovered, _) = Drawing::recover(store.visible());
    let digest = recovered.digest(THREAD);
    assert_eq!((digest.off_screen(), digest.line_on(own)), ("[]", "[]"));
}

/// All a cloud run hears of a local scene is that its name is taken, whatever header it sends,
/// live or restored.
#[test]
fn a_cloud_run_hears_only_that_a_local_scenes_name_is_taken() {
    use crate::context::ConnectionTag;

    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), ConnectionTag(7));
    store.run(
        &mut drawing,
        call(
            1,
            "c1",
            envelope(&begin("taken", "secret"), &[text("a", "secret")]),
        ),
    );
    store.scenes[0].cloud = false;
    let (mut restored, _) = Drawing::recover(store.visible());
    let mut heard = Vec::new();
    for (drawing, runs) in [(&mut drawing, [2, 3]), (&mut restored, [4, 5])] {
        for (run, begin, object) in [
            (runs[0], begin("taken", "secret"), "secret"),
            (runs[1], sized("taken"), "b"),
        ] {
            let out = store.run(
                drawing,
                call(
                    run,
                    &format!("c{run}"),
                    envelope(&begin, &[text("b", object)]),
                ),
            );
            assert_eq!(error(&out.calls[0]), ErrorCode::SceneCleared);
            heard.push(out.calls[0].tool_text());
        }
    }
    heard.dedup();
    assert_eq!(heard.len(), 1, "one answer for all four: {heard:?}");
    assert!(!heard[0].contains("secret"), "{heard:?}");
    assert_eq!(store.log(SceneId(1)).len(), 1, "nothing was drawn in it");
}

/// A cloud call under way loses its scene the moment a local run is in it: whether that run drew
/// in a scene the call had begun, or stored its name first under another header.
#[test]
fn a_cloud_call_under_way_loses_a_scene_a_local_run_drew_in() {
    use crate::context::ConnectionTag;

    let mut heard = Vec::new();
    for stored in [true, false] {
        let mut drawing = Drawing::default();
        let mut store = Store::default();
        if stored {
            let first = args("plan", &[text("a", "a")]);
            store.run(&mut drawing, call(1, "c1", first));
        }
        store.run(&mut drawing, record_of(2, "c2", 0, &begin("plan", "")));
        drawing.local_author(RunId(3), ConnectionTag(7));
        let begins = if stored {
            begin("plan", "")
        } else {
            sized("plan")
        };
        let mut out = store.run(
            &mut drawing,
            call(3, "c3", envelope(&begins, &[text("b", "secret")])),
        );
        if stored {
            out = store.run(
                &mut drawing,
                record_of(2, "c2", 1, &step(&text("c", "mine"))),
            );
        }
        let end = (out.calls.iter().find(|end| end.run == RunId(2))).expect("the call ended");
        assert_eq!(error(end), ErrorCode::SceneCleared, "{stored}");
        heard.push(end.tool_text());
    }
    assert!(
        heard.iter().all(|text| !text.contains("secret")),
        "{heard:?}"
    );
}

/// Past the most scenes shown at once, a cloud run's new one takes a local scene's place before
/// one it can see, so its own going never tells it there were others.
#[test]
fn a_cloud_scene_takes_a_local_ones_place_before_its_own() {
    use crate::context::ConnectionTag;

    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let most = u64::try_from(kumochi_protocol::message::MAX_VISIBLE_SCENES).expect("small");
    for run in 1..=most + 1 {
        if (2..=most).contains(&run) {
            drawing.local_author(RunId(run), ConnectionTag(7));
        }
        let args = args(&format!("s{run}"), &[text("a", "a")]);
        let out = store.run(&mut drawing, call(run, &format!("c{run}"), args));
        assert_eq!(out.calls[0].error, None);
    }
    let shown: Vec<_> = store.visible().iter().map(|row| row.scene.0).collect();
    let kept: Vec<_> = (1..=most + 1).filter(|&scene| scene != 2).collect();
    assert_eq!(shown, kept);
}

/// A cloud run never hears that local scenes fill what all scenes share: they leave the screen and
/// its step is drawn. Without them it hears the budget is spent only for what it can see.
#[test]
fn local_scenes_make_room_for_a_cloud_run_instead_of_telling_it_they_are_there() {
    use crate::context::ConnectionTag;

    for local in [true, false] {
        let mut drawing = Drawing::default();
        let mut store = Store::default();
        for run in 1..=3 {
            if local {
                drawing.local_author(RunId(run), ConnectionTag(7));
            }
            let args = args(&format!("s{run}"), &[crowd("w", 450, "")]);
            let out = store.run(&mut drawing, call(run, &format!("c{run}"), args));
            assert_eq!(out.calls[0].error, None);
        }
        let out = store.run(
            &mut drawing,
            call(4, "c4", args("mine", &[crowd("w", 300, "")])),
        );
        let shown: Vec<_> = store.visible().iter().map(|row| row.scene).collect();
        if local {
            assert_eq!(out.calls[0].error, None);
            assert_eq!(shown, [SceneId(4)]);
        } else {
            assert_eq!(
                error(&out.calls[0]),
                ErrorCode::OverBudget(Budget::LiveObjects)
            );
            assert_eq!(shown, [SceneId(1), SceneId(2), SceneId(3)]);
        }
    }
}

/// A step named `id` that puts `count` objects, with `rest` after them.
fn crowd(id: &str, count: usize, rest: &str) -> String {
    let puts: Vec<String> = (0..count)
        .map(|n| format!(r#"{{"text":{{"id":"{id}{n}","text":"","at":[0,0]}}}}"#))
        .collect();
    format!(r#"{{"id":"{id}","put":[{}]{rest}}}"#, puts.join(","))
}

/// A cloud call's scene that a local run then filled is refused before any budget is asked, with
/// the answer it always gets, though local scenes fill what all scenes share. Mutation: ask the
/// budgets first.
#[test]
fn a_hidden_target_is_refused_before_any_budget() {
    use crate::context::ConnectionTag;

    let mut heard = Vec::new();
    for (inside, others) in [(1, 1), (449, 500)] {
        let mut drawing = Drawing::default();
        let mut store = Store::default();
        let first = args("plan", &[text("a", "a")]);
        store.run(&mut drawing, call(1, "c1", first));
        store.run(&mut drawing, record_of(2, "c2", 0, &begin("plan", "")));
        for (run, scene, count) in [(3, "plan", inside), (4, "s4", others), (5, "s5", others)] {
            drawing.local_author(RunId(run), ConnectionTag(7));
            let args = args(scene, &[crowd("w", count, "")]);
            let out = store.run(&mut drawing, call(run, &format!("c{run}"), args));
            let end = (out.calls.iter().find(|end| end.run == RunId(run))).expect("it ended");
            assert_eq!(end.error, None, "{scene}");
        }
        let out = store.run(
            &mut drawing,
            record_of(2, "c2", 1, &step(&crowd("mine", 60, ""))),
        );
        let end = (out.calls.iter().find(|end| end.run == RunId(2))).expect("the call ended");
        assert_eq!(error(end), ErrorCode::SceneCleared);
        heard.push(end.tool_text());
        assert_eq!(store.visible().len(), 3, "no local scene left for it");
    }
    assert_eq!(heard[0], heard[1], "how full they are changes nothing");
}

/// A cloud run's step that's wrong anyway gets the answer it would with no local scene there, and
/// none leaves for it, whether it starts a scene or adds to one. Mutation: say the budget all
/// scenes share is spent.
#[test]
fn a_wrong_step_hears_the_same_with_or_without_local_scenes() {
    use crate::context::ConnectionTag;

    let removes_nothing = r#","remove":["nope"]"#;
    for adds in [false, true] {
        let mut heard = Vec::new();
        for local in [0, 3] {
            let mut drawing = Drawing::default();
            let mut store = Store::default();
            if adds {
                let first = args("mine", &[text("a", "a")]);
                store.run(&mut drawing, call(9, "c9", first));
            }
            for run in 1..=local {
                drawing.local_author(RunId(run), ConnectionTag(7));
                let args = args(&format!("s{run}"), &[crowd("w", 450, "")]);
                let out = store.run(&mut drawing, call(run, &format!("c{run}"), args));
                assert_eq!(out.calls[0].error, None);
            }
            let shown = store.visible().len();
            let wrong = args("mine", &[crowd("x", 300, removes_nothing)]);
            let out = store.run(&mut drawing, call(10, "c10", wrong));
            assert_eq!(
                error(&out.calls[0]),
                ErrorCode::UnknownRef,
                "{adds} {local}"
            );
            heard.push(out.calls[0].tool_text());
            assert_eq!(store.visible().len(), shown, "{adds} {local}");
        }
        assert_eq!(heard[0], heard[1], "{adds}");
    }
}
