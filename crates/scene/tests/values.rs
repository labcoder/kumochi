//! Values admission would refuse, read as what they plainly mean in a new call.
use kumochi_scene::{
    ErrorCode, GlobalBudget, Record, SceneState, Step, parse_draw_record, parse_record,
};
use serde_json::{Value, json};

fn step(read: impl Fn(&[u8]) -> Result<Record, kumochi_scene::StepError>, ops: &[&Value]) -> Step {
    let mut put = vec![json!({"shape":{"id":"b","kind":"rect","box":[0,0,9,9]}})];
    put.extend(ops.iter().copied().cloned());
    let record = json!({"step":{"id":"s","put":put}});
    match read(&serde_json::to_vec(&record).expect("step JSON")) {
        Ok(Record::Step(step)) => step,
        other => panic!("{ops:?}: {other:?}"),
    }
}

fn scene() -> SceneState {
    match parse_draw_record(br#"{"begin":{"scene":"s","alt":""}}"#) {
        Ok(Record::Begin(begin)) => SceneState::begin(begin).expect("scene"),
        other => panic!("{other:?}"),
    }
}

fn admit(step: &Step) -> Result<(), ErrorCode> {
    scene()
        .admit(step, &GlobalBudget::default())
        .map(drop)
        .map_err(|error| error.code)
}

#[test]
fn a_new_call_reads_a_harmless_value_and_a_saved_one_does_not() {
    let line = |kind: &str, field: &str, value: Value| {
        let mut op = json!({kind:{"id":"a","from":[0,0],"to":[9,9]}});
        op[kind][field] = value;
        op
    };
    let mark = |pad: Value| json!({"highlight":{"id":"a","target":{"ref":"b"},"pad":pad}});
    let path = |width: Value| json!({"path":{"id":"a","d":"M0 0L9 9","width":width}});
    for (slip, meant) in [
        (
            line("arrow", "opacity", json!(1.2)),
            line("arrow", "opacity", json!(1)),
        ),
        (
            line("arrow", "width", json!(0)),
            line("arrow", "width", Value::Null),
        ),
        (
            line("line", "width", json!(0)),
            line("line", "width", Value::Null),
        ),
        (path(json!(0)), path(Value::Null)),
        (mark(json!(0)), mark(Value::Null)),
    ] {
        let read = step(parse_draw_record, &[&slip]);
        assert_eq!(read, step(parse_record, &[&meant]), "{slip}");
        assert_eq!(admit(&read), Ok(()), "{slip}");
        assert_eq!(
            admit(&step(parse_record, &[&slip])),
            Err(ErrorCode::OutOfRange),
            "saved: {slip}"
        );
    }
    for slip in [
        line("arrow", "opacity", json!(2)),
        line("arrow", "opacity", json!(80)),
        line("arrow", "opacity", json!(-0.1)),
        line("arrow", "width", json!(-1)),
        json!({"shape":{"id":"a","kind":"rect","box":[0,0,0,9]}}),
    ] {
        assert_eq!(
            admit(&step(parse_draw_record, &[&slip])),
            Err(ErrorCode::OutOfRange),
            "{slip}"
        );
    }
}

#[test]
fn an_animation_of_something_never_drawn_is_left_out_only_when_the_rest_draws() {
    let anim = |target: &str| json!({"anim":{"target":target,"track":"x","keys":[[0,0],[9,9]]}});
    let kept = |ops: &[&Value]| {
        scene()
            .without_lone_anims(&step(parse_draw_record, ops))
            .map(|rest| rest.put.len())
    };
    assert_eq!(kept(&[&anim("ghost"), &anim("b")]), Some(2));
    assert_eq!(
        kept(&[&anim("b"), &anim("b")]),
        None,
        "nothing to leave out"
    );
    let lost = json!({"line":{"id":"a","from":{"ref":"b"},"to":{"ref":"ghost"}}});
    assert_eq!(kept(&[&anim("ghost"), &lost]), None);
    let diagram = json!({"diagram":{"id":"d"}});
    let mermaid = json!({"mermaid":{"in":"d","src":"flowchart LR\nghost --> b2"}});
    assert_eq!(kept(&[&anim("ghost"), &diagram]), Some(2));
    assert_eq!(kept(&[&anim("ghost"), &diagram, &mermaid]), None);

    let only = parse_draw_record(
        &serde_json::to_vec(&json!({"step":{"id":"s","say":"Hi","put":[anim("ghost")]}}))
            .expect("step JSON"),
    );
    let Ok(Record::Step(only)) = only else {
        panic!("{only:?}")
    };
    assert_eq!(scene().without_lone_anims(&only), None, "nothing is drawn");
}
