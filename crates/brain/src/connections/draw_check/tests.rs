use std::env::VarError;
use std::ffi::OsString;

use super::{BUDGET, Failure, PROMPTS, REFUSED, Reply, STOPPED, Verdict, check, limit, line, stop};
use crate::connections::model::error::ProviderError;

const RECORDED: [&str; 3] = [
    include_str!("../../../fixtures/responses/draw_water_cycle.json"),
    include_str!("../../../fixtures/responses/draw_y_squared_1.json"),
    include_str!("../../../fixtures/responses/draw_y_squared_2.json"),
];

#[test]
fn the_budget_is_one_request_per_prompt() {
    assert_eq!(usize::try_from(BUDGET), Ok(PROMPTS.len()));
}

#[test]
fn the_variable_can_only_lower_the_budget_of_three() {
    for (value, want) in [
        (None, 3),
        (Some("3"), 3),
        (Some(" 1 "), 1),
        (Some("0"), 0),
        (Some("4"), 3),
        (Some("4294967296"), 0),
        (Some("-1"), 0),
        (Some("x"), 0),
        (Some(""), 0),
    ] {
        assert_eq!(
            limit(value.map(str::to_owned).ok_or(VarError::NotPresent)),
            want,
            "{value:?}"
        );
    }
}

#[test]
fn a_budget_that_isn_t_unicode_allows_nothing() {
    assert_eq!(limit(Err(VarError::NotUnicode(OsString::from("2")))), 0);
}

#[test]
fn a_step_after_the_end_is_refused_and_not_drawn() {
    let arguments = r#"{"records":[{"begin":{"scene":"s","surface":"overlay","title":"t","alt":"a"}},{"end":{}},{"step":{"id":"a","put":[]}}]}"#;
    assert_eq!(
        check(arguments.as_bytes()),
        Verdict::Refused("scene.AfterEnd".to_owned(), "$".to_owned())
    );
    let reply = Reply {
        calls: 1,
        draw: Some(Ok(arguments.to_owned())),
    };
    assert!(!line(1, "water-cycle", 10, Ok(()), &reply, 5).1);
}

#[test]
fn a_scene_that_puts_nothing_is_not_counted_as_drawn() {
    for arguments in [
        r#"{"records":[{"begin":{"scene":"s","surface":"overlay","title":"t","alt":"a"}},{"end":{}}]}"#,
        r#"{"records":[{"begin":{"scene":"s","surface":"overlay","title":"t","alt":"a"}},{"step":{"id":"a","say":"Here it is.","put":[]}},{"end":{}}]}"#,
    ] {
        assert_eq!(
            check(arguments.as_bytes()),
            Verdict::Drawn(0),
            "{arguments}"
        );
        let reply = Reply {
            calls: 1,
            draw: Some(Ok(arguments.to_owned())),
        };
        assert!(!line(1, "overlay-diagram", 10, Ok(()), &reply, 5).1);
    }
}

#[test]
fn a_reply_not_read_whole_or_a_refused_account_stops_the_run() {
    let provider = |status| Err(Failure::Provider(ProviderError::answered(status, b"")));
    for (result, want) in [
        (Err(Failure::Truncated), Some(STOPPED)),
        (Err(Failure::Transport), Some(STOPPED)),
        (Err(Failure::Protocol), Some(STOPPED)),
        (provider(429), Some(REFUSED)),
        (provider(401), Some(REFUSED)),
        (provider(400), None),
        (Err(Failure::Incomplete), None),
        (Err(Failure::Spent), None),
        (Ok(()), None),
    ] {
        assert_eq!(stop(result), want, "{result:?}");
    }
}

#[test]
fn the_recorded_calls_draw_and_each_refusal_names_only_its_code_and_field() {
    for recorded in RECORDED {
        assert_eq!(check(recorded.as_bytes()), Verdict::Drawn(1));
    }
    let lone = r#"{"records":[{"begin":{"scene":"s","surface":"overlay","title":"t","alt":"a"}},{"step":{"id":"a","put":[{"shape":{"id":"b","kind":"rect","box":[0,0,9,9]}},{"anim":{"target":"ghost","track":"x","keys":[[0,0],[9,9]]}}]}}]}"#;
    assert_eq!(check(lone.as_bytes()), Verdict::Drawn(1));
    let refused = |code: &str, field: &str| Verdict::Refused(code.to_owned(), field.to_owned());
    for (arguments, want) in [
        (
            r#"{"records":[{"begin":{"scene":"s","surface":"inline","title":"t","alt":"a"}}]}"#,
            refused("scene.Unsupported", "surface"),
        ),
        (
            r#"{"records":[{"begin":{"scene":"s","surface":"screen","title":"t","alt":"a"}}]}"#,
            refused("drawing.NoScreenPicture", "surface"),
        ),
        (
            r#"{"records":[{"step":{"id":"a","put":[]}}]}"#,
            refused("scene.BeforeBegin", "$"),
        ),
        (
            r#"{"records":[{"begin":{"scene":"s","surface":"overlay","title":"t","alt":"a"}},{"begin":{"scene":"t","surface":"overlay","title":"t","alt":"a"}}]}"#,
            refused("check.SecondBegin", "begin"),
        ),
        (r#"{"records":[]}"#, refused("scene.BeforeBegin", "$")),
    ] {
        assert_eq!(check(arguments.as_bytes()), want, "{arguments}");
    }
}

#[test]
fn the_recorded_y_squared_call_opens_upward() {
    use std::sync::{Arc, atomic::AtomicBool};

    use kumochi_scene::display::{Prim, WideMeasure};
    use kumochi_scene::layout::{LayoutState, PrepareInput, SurfaceGeometry, prepare};
    use kumochi_scene::theme::Theme;
    use kumochi_scene::{Admission, Frame, GlobalBudget, Record, SceneState, SceneView, WireId};

    let recorded: serde_json::Value =
        serde_json::from_str(RECORDED[1]).expect("the recorded call is JSON");
    let begin = serde_json::to_vec(&recorded["records"][0]).expect("the begin record");
    let Record::Begin(begin) = crate::dispatch::validate_draw_record(&begin, 0)
        .expect("a typed begin")
        .record
    else {
        panic!("the recorded scene begins");
    };
    let mut state = SceneState::begin(begin).expect("a valid begin");
    let mut budget = GlobalBudget::default();
    let mut view = SceneView::new(&LayoutState::new(&state), 0);
    let mut frame = Frame::new();
    let step = recorded["records"][1].to_string();
    let Record::Step(step) = crate::dispatch::validate_draw_record(step.as_bytes(), 1)
        .expect("a typed step")
        .record
    else {
        panic!("the recorded step is a step");
    };
    let Admission::New(admission) = state.admit(&step, &budget).expect("an admitted step") else {
        panic!("the recorded step is new");
    };
    let committed = state
        .commit(admission, &mut budget)
        .expect("a committed step");
    let input = PrepareInput::new(
        committed.preparation,
        view.layout().clone(),
        SurfaceGeometry::default(),
        Arc::new(Theme::default()),
    )
    .expect("a consecutive preparation");
    let prepared =
        prepare(input, &mut WideMeasure, &AtomicBool::new(false)).expect("a prepared step");
    view.activate(prepared, 0, 0, &mut frame)
        .expect("a fresh activation");
    view.frame(1900, &mut frame).expect("a settled frame");
    let curve = view
        .layout()
        .handle(&WireId::try_from("curve".to_owned()).expect("a wire id"))
        .expect("the curve is laid out");
    let points = frame
        .paint_items()
        .filter(|(item, _, _)| item.handle == curve)
        .flat_map(|(_, _, primitives)| primitives)
        .find_map(|primitive| match primitive {
            Prim::Line { points, .. } => Some(points),
            _ => None,
        })
        .expect("the curve strokes as one line");
    let vertex = points
        .iter()
        .copied()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("a stroked curve has points");
    assert_eq!(
        [vertex.x, vertex.y],
        [340.0, 280.0],
        "the vertex is the lowest point on screen, since scene y runs down"
    );
    assert_eq!(
        (
            points.first().map(|point| [point.x, point.y]),
            points.last().map(|point| [point.x, point.y]),
        ),
        (Some([60.0, 90.0]), Some([620.0, 90.0])),
        "both arms rise from the vertex to the same height"
    );
}

#[test]
fn a_refused_or_truncated_call_prints_no_model_text() {
    let marker = "zqxdrawchecksentinel";
    for arguments in [
        format!(r#"{{"records":[{{"begin":{{"scene":"{marker}","surface":"{marker}"}}}}]}}"#),
        format!(
            r#"{{"records":[{{"begin":{{"scene":"{marker}","surface":"overlay","title":"{marker}"#
        ),
        format!(
            r#"{{"records":[{{"begin":{{"scene":"{marker}","surface":"overlay"}}}},{{"step":{{"id":"{marker}","put":[{{"line":{{"id":"{marker}","from":["{marker}"]}}}}]}}}}]}}"#
        ),
    ] {
        let reply = Reply {
            calls: 1,
            draw: Some(Ok(arguments)),
        };
        let (text, drawn) = line(1, "water-cycle", 10, Ok(()), &reply, 5);
        assert!(!drawn, "{text}");
        assert!(text.contains(" draw=refused error="), "{text}");
        crate::test_support::assert_no_preview(&text, marker);
    }
}
