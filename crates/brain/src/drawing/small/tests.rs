use std::sync::{Arc, atomic::AtomicBool};

use kumochi_scene::display::WideMeasure;
use kumochi_scene::layout::{LayoutState, SurfaceGeometry, recover};
use kumochi_scene::theme::Theme;
use kumochi_scene::{Admission, GlobalBudget, Op, Record, Step, StopCut, parse_record};
use serde_json::json;

use super::*;

fn id(name: &str) -> WireId {
    name.to_owned().try_into().expect("fixture id")
}

fn new(raw: &str) -> Result<Expansion, SmallError> {
    expand(raw.as_bytes(), Target::New(&id("sheet")))
}

fn records(expansion: Expansion) -> (SceneState, Vec<Step>) {
    let (records, after) = expansion.records.expect("checked records").into_parts();
    assert!(!after);
    let mut records = records.into_iter().map(|record| record.record);
    let Some(Record::Begin(begin)) = records.next() else {
        panic!("overlay begin");
    };
    let mut records: Vec<_> = records.collect();
    assert!(matches!(records.pop(), Some(Record::End(_))));
    let steps = records
        .into_iter()
        .map(|record| match record {
            Record::Step(step) => step,
            _ => panic!("drawing step"),
        })
        .collect();
    (SceneState::begin(begin).expect("overlay scene"), steps)
}

fn commit(scene: &mut SceneState, budget: &mut GlobalBudget, step: &Step) {
    let Admission::New(candidate) = scene.admit(step, budget).expect("ordinary admission") else {
        panic!("fresh step");
    };
    scene.commit(candidate, budget).expect("ordinary commit");
}

fn picture(scene: &SceneState) -> (SceneState, LayoutState) {
    recover(
        scene.header().clone(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut WideMeasure,
        &AtomicBool::new(false),
        None,
    )
    .expect("ordinary layout recovery")
}

#[test]
fn staged_links_make_only_the_requested_nodes_and_arrows() {
    let expansion = new(
        r#"{"alt":"Stages","links":[{"from":"Start","to":"Fork"},{"from":"Fork","to":"Left","stage":2},{"from":"Fork","to":"Right","stage":2}]}"#,
    )
    .expect("valid links");
    assert_eq!(expansion.notes, [] as [&str; 0]);
    let (mut scene, steps) = records(expansion);
    let mut budget = GlobalBudget::default();
    assert_eq!(steps.len(), 2);
    for (step, (nodes, edges)) in steps.iter().zip([(2, 1), (2, 2)]) {
        assert_eq!(
            step.put
                .iter()
                .filter(|op| matches!(op, Op::Node(_)))
                .count(),
            nodes
        );
        assert_eq!(
            step.put
                .iter()
                .filter(|op| matches!(op, Op::Edge(_)))
                .count(),
            edges
        );
        commit(&mut scene, &mut budget, step);
    }
    assert_eq!(scene.object_count(), 7);
}

#[test]
fn empty_lists_and_a_mixed_call_have_explicit_feedback() {
    let expansion =
        new(r#"{"alt":"Badge","links":[],"shapes":[{"kind":"circle"}]}"#).expect("one shape");
    assert_eq!(expansion.notes, ["Ignored empty links."]);
    let (_, steps) = records(expansion);
    assert!(matches!(&*steps[0].put, [Op::Shape(_)]));

    let expansion =
        new(r#"{"alt":"Diagram","links":[{"from":"A","to":"B"}],"shapes":[{"kind":"square"}]}"#)
            .expect("links win");
    assert_eq!(expansion.notes, ["Used links and skipped the shapes."]);
    let (_, steps) = records(expansion);
    assert!(matches!(
        &*steps[0].put,
        [Op::Node(_), Op::Node(_), Op::Edge(_)]
    ));
    assert_eq!(
        new(r#"{"alt":"Empty","links":[],"shapes":[]}"#).unwrap_err(),
        SmallError::Empty
    );
}

#[test]
fn shape_text_only_merges_with_one_matching_label_at_the_same_position() {
    let expansion = new(
        r#"{"alt":"Badge","shapes":[{"kind":"circle","color":"blue","size":"large","text":"OK"},
           {"kind":"text","text":"OK"},{"kind":"text","position":"right","text":"OK"},
           {"kind":"text","text":"ok"}]}"#,
    )
    .expect("badge");
    assert_eq!(expansion.notes, ["Merged repeated label."]);
    let (_, steps) = records(expansion);
    let [Op::Shape(circle), Op::Text(right), Op::Text(lowercase)] = &*steps[0].put else {
        panic!("circle and the two distinct text marks");
    };
    assert_eq!(
        serde_json::to_value(circle).expect("shape JSON")["at"],
        json!([480., 300.])
    );
    assert_eq!(circle.r.expect("radius").get().to_bits(), 135_f32.to_bits());
    assert_eq!(circle.label.as_ref().expect("label").as_str(), "OK");
    assert_eq!(
        serde_json::to_value(right).expect("text JSON")["at"],
        json!([740., 300.])
    );
    assert_eq!(lowercase.text.as_str(), "ok");

    let expansion = new(
        r#"{"alt":"Two matches","shapes":[{"kind":"circle","text":"OK"},{"kind":"square","text":"OK"},{"kind":"text","text":"OK"}]}"#,
    )
    .expect("ambiguous repeat remains authored text");
    assert_eq!(expansion.notes, [] as [&str; 0]);
    let (_, steps) = records(expansion);
    assert!(matches!(
        &*steps[0].put,
        [Op::Shape(_), Op::Shape(_), Op::Text(_)]
    ));
}

#[test]
fn an_existing_directed_link_is_a_no_op_but_a_reverse_link_is_new() {
    let forward = r#"{"alt":"Graph","links":[{"from":"A","to":"B"}]}"#;
    let (mut scene, steps) = records(new(forward).expect("new graph"));
    let mut budget = GlobalBudget::default();
    commit(&mut scene, &mut budget, &steps[0]);
    let (_, before) = picture(&scene);
    let no_op = expand(forward.as_bytes(), Target::Continue(&scene)).expect("no-op result");
    assert!(no_op.records.is_none());
    assert_eq!(no_op.notes, ["Links already shown. Nothing changed."]);
    assert_eq!(scene.recovery_log().len(), 1);

    let change = expand(
        br#"{"alt":"Graph","links":[{"from":"A","to":"B"},{"from":"B","to":"A","stage":2}]}"#,
        Target::Continue(&scene),
    )
    .expect("reverse link");
    let (_, added) = records(change);
    let [Op::Node(a), Op::Node(b), Op::Edge(old)] = &*steps[0].put else {
        panic!("original graph");
    };
    let [Op::Edge(edge)] = &*added[0].put else {
        panic!("only the reverse link");
    };
    assert_eq!((&edge.from, &edge.to), (&b.id, &a.id));
    assert_ne!(edge.id, old.id);
    assert_eq!(added.len(), 1);
    commit(&mut scene, &mut budget, &added[0]);
    let (replayed, after) = picture(&scene);
    assert_eq!(
        scene.objects().collect::<Vec<_>>(),
        replayed.objects().collect::<Vec<_>>()
    );
    for node in [&a.id, &b.id] {
        assert_eq!(before.handle(node), after.handle(node));
        assert_eq!(
            before.bounds(node).expect("before").expect("box"),
            after.bounds(node).expect("after").expect("box")
        );
    }
}

#[test]
fn stop_drops_a_link_without_releasing_its_ids() {
    let (mut scene, steps) = records(
        new(r#"{"alt":"Stages","links":[{"from":"A","to":"B"},{"from":"B","to":"C","stage":2}]}"#)
            .expect("two stages"),
    );
    let mut budget = GlobalBudget::default();
    for step in &steps {
        commit(&mut scene, &mut budget, step);
    }
    let [Op::Node(dropped), Op::Edge(link)] = &*steps[1].put else {
        panic!("second stage adds a box and link");
    };
    let revealed = scene
        .objects()
        .filter(|(_, handle, _)| handle.revision() == 1)
        .map(|(_, handle, _)| handle)
        .collect();
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(revealed).expect("three handles"),
            },
            &mut budget,
        )
        .expect("stop after stage 1");
    assert_eq!(scene.handle(&dropped.id), None);

    let (recovered, before) = picture(&scene);
    let (_, added) = records(
        expand(
            br#"{"alt":"Stages","links":[{"from":"B","to":"C"}]}"#,
            Target::Continue(&recovered),
        )
        .expect("add the dropped stage again"),
    );
    let [Op::Node(c), Op::Edge(bc)] = &*added[0].put else {
        panic!("restore only the dropped box and link");
    };
    assert_eq!(c.label.as_str(), "C");
    assert_eq!(bc.to, c.id);
    assert_ne!(c.id, dropped.id);
    assert_ne!(bc.id, link.id);
    assert_ne!(added[0].id, steps[1].id);
    let from = before
        .bounds(&bc.from)
        .expect("safe bounds")
        .expect("retained box");
    commit(&mut scene, &mut budget, &added[0]);
    assert_eq!(
        picture(&scene).1.bounds(&bc.from).expect("safe bounds"),
        Some(from)
    );
}

#[test]
fn ambiguous_box_labels_never_pick_a_target() {
    let (mut scene, mut steps) =
        records(new(r#"{"alt":"Graph","links":[{"from":"A","to":"B"}]}"#).expect("new graph"));
    let mut budget = GlobalBudget::default();
    commit(&mut scene, &mut budget, &steps.remove(0));
    let Record::Step(other) =
        parse_record(br#"{"step":{"id":"duplicate","put":[{"node":{"id":"other","label":"B"}}]}}"#)
            .expect("a scene can have identical labels")
    else {
        panic!("step");
    };
    commit(&mut scene, &mut budget, &other);
    assert_eq!(
        expand(
            br#"{"alt":"Graph","links":[{"from":"B","to":"C"}]}"#,
            Target::Continue(&scene)
        )
        .unwrap_err(),
        SmallError::Ambiguous
    );
    assert_eq!(scene.object_count(), 4);
}

#[test]
fn reader_rejects_undocumented_fields_types_and_stage_skips() {
    for raw in [
        r#"{"alt":"x","alt":"y","shapes":[{"kind":"circle"}]}"#,
        r#"{"alt":"x","links":null,"shapes":[{"kind":"circle"}]}"#,
        r#"{"alt":"x","links":[{"from":"A","to":"B","action":"remove"}]}"#,
        r#"{"alt":"x","links":[{"from":"A ","to":"B"}]}"#,
        r#"{"alt":"x","shapes":[{"kind":"text","text":"  "}]}"#,
        r#"{"alt":"x","shapes":[{"kind":"ellipse"}]}"#,
        r#"{"alt":"x","links":[{"from":"A","to":"B","stage":1.5}]}"#,
    ] {
        assert_eq!(new(raw).unwrap_err(), SmallError::Invalid);
    }
    assert_eq!(
        new(r#"{"alt":"x","links":[{"from":"A","to":"B","stage":2}]}"#).unwrap_err(),
        SmallError::Stage
    );
}

#[test]
fn complete_argument_and_stage_bounds_accept_the_limit_and_refuse_one_more() {
    let picture = r#"{"alt":"x","shapes":[{"kind":"circle"}]}"#;
    let mut at_limit = format!("{picture}{}", " ".repeat(MAX_ARGS - picture.len()));
    assert_eq!(
        records(new(&at_limit).expect("at the argument limit"))
            .1
            .len(),
        1
    );
    at_limit.push(' ');
    assert_eq!(new(&at_limit).unwrap_err(), SmallError::TooLarge);
    let long = "x".repeat(280);
    let links: Vec<_> = (0..24)
        .map(|i| json!({"from":format!("A{i}{long}"),"to":format!("B{i}{long}")}))
        .collect();
    let oversized_expansion = json!({"alt":"x","links":links}).to_string();
    assert!(oversized_expansion.len() < MAX_ARGS);
    assert_eq!(new(&oversized_expansion).unwrap_err(), SmallError::TooLarge);
    let staged = |last| {
        json!({"alt":"x","links":(1..=last)
            .map(|stage| json!({"from":"A","to":"B","stage":stage})).collect::<Vec<_>>()
        })
        .to_string()
    };
    assert_eq!(
        records(new(&staged(MAX_STEPS)).expect("at the stage limit"))
            .1
            .len(),
        1,
        "duplicate links do not make empty steps"
    );
    assert_eq!(new(&staged(MAX_STEPS + 1)).unwrap_err(), SmallError::Stage);
}
