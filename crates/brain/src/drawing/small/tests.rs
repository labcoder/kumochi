use std::sync::{Arc, atomic::AtomicBool};

use kumochi_scene::display::WideMeasure;
use kumochi_scene::geom::{Rect, Vec2};
use kumochi_scene::layout::{LayoutState, SurfaceGeometry, recover};
use kumochi_scene::theme::Theme;
use kumochi_scene::{Admission, GlobalBudget, Op, Record, Step, StopCut, parse_record};
use serde_json::json;

use super::*;

fn id(name: &str) -> WireId {
    name.to_owned().try_into().expect("fixture id")
}

fn new(raw: &str) -> Result<Expansion, SmallError> {
    expand(raw.as_bytes(), &id("sheet"), None)
}

fn continuing(raw: &str, current: &SceneState) -> Result<Expansion, SmallError> {
    expand(raw.as_bytes(), &id("next"), Some(current))
}

fn records(expansion: Expansion) -> (SceneState, Vec<Step>) {
    let (records, after) = match expansion.plan {
        Plan::Draw(records) | Plan::Replace(records) => records.into_parts(),
        Plan::Unchanged => panic!("checked records"),
    };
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
fn a_lone_shape_stays_on_the_side_it_was_asked_for() {
    let stage = Rect {
        origin: Vec2::new(0.0, 0.0),
        size: Vec2::new(1000.0, 640.0),
    };
    let center = |raw: &str| {
        let (mut scene, steps) = records(new(raw).expect("one drawing"));
        commit(&mut scene, &mut GlobalBudget::default(), &steps[0]);
        let card = picture(&scene).1.card_in_band(stage, stage.into());
        let middle = card.expect("a card that fits").0.center();
        [middle.x, middle.y]
    };
    for (position, at) in [
        ("center", [500.0, 320.0]),
        ("left", [240.0, 320.0]),
        ("right", [760.0, 320.0]),
        ("top", [500.0, 160.0]),
        ("bottom", [500.0, 480.0]),
    ] {
        let raw = json!({"alt":"Mark","shapes":[{"kind":"square","position":position}]});
        assert_eq!(center(&raw.to_string()), at, "{position}");
    }
    assert_eq!(
        center(r#"{"alt":"Box","links":[{"from":"Alone"}]}"#),
        [500.0, 320.0]
    );
}

#[test]
fn only_marks_that_lean_declare_a_canvas_and_only_as_long_as_they_need() {
    for (shapes, size) in [
        (r#"[{"kind":"square"}]"#, json!(null)),
        (
            r#"[{"kind":"square","position":"left"},{"kind":"text","text":"Hi"},{"kind":"circle","position":"right"}]"#,
            json!(null),
        ),
        (
            r#"[{"kind":"square","position":"top"},{"kind":"circle","position":"bottom","size":"large"}]"#,
            json!(null),
        ),
        (
            r#"[{"kind":"square","position":"left"}]"#,
            json!([960., 198.]),
        ),
        (
            r#"[{"kind":"square"},{"kind":"circle","position":"bottom","size":"large"}]"#,
            json!([318., 600.]),
        ),
        (
            r#"[{"kind":"square","position":"left"},{"kind":"circle","position":"top"}]"#,
            json!([960., 600.]),
        ),
    ] {
        let raw = format!(r#"{{"alt":"Marks","shapes":{shapes}}}"#);
        let (scene, _) = records(new(&raw).expect("marks"));
        assert_eq!(json!(scene.header())["size"], size, "{shapes}");
    }
}

#[test]
fn staged_links_make_only_the_requested_nodes_and_arrows() {
    let expansion = new(
        r#"{"alt":"Stages","links":[{"from":"Start","to":"Fork"},{"from":"Fork","to":"Left","stage":2},{"from":"Fork","to":"Right","stage":2}]}"#,
    )
    .expect("valid links");
    assert_eq!(expansion.notes, Vec::<&str>::new());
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
fn shapes_that_links_replace_are_never_read() {
    const LINKS: &str = r#""alt":"Diagram","links":[{"from":"A","to":"B"}]"#;
    for shapes in [
        r#"[{"kind":"square","position":"far_right"}]"#,
        r#"[{"kind":"hexagon"}]"#,
        "null",
    ] {
        let raw = format!(r#"{{{LINKS},"shapes":{shapes}}}"#);
        let expansion = new(&raw).expect("links win");
        assert_eq!(expansion.notes, ["Used links and skipped the shapes."]);
        let (_, steps) = records(expansion);
        assert!(matches!(
            &*steps[0].put,
            [Op::Node(_), Op::Node(_), Op::Edge(_)]
        ));
        assert!(!screen_safe(raw.as_bytes()), "{shapes}");
        let raw = format!(r#"{{"alt":"Marks","links":[],"shapes":{shapes}}}"#);
        assert_eq!(new(&raw).unwrap_err(), SmallError::Invalid);
    }
    let raw = format!(r#"{{{LINKS},"shapes":[]}}"#);
    assert_eq!(new(&raw).expect("links").notes, ["Ignored empty shapes."]);
    assert!(screen_safe(raw.as_bytes()));
}

#[test]
fn shapes_beside_links_are_refused_only_for_words_no_link_names() {
    let beside = |shapes: &str| {
        new(&format!(
            r#"{{"alt":"Flow","links":[{{"from":"Idea","to":"Draft"}},{{"from":"Aside"}}],"shapes":{shapes}}}"#
        ))
    };
    for (shapes, boxes) in [
        (
            r#"[{"kind":"rectangle","text":"Idea"},{"kind":"rectangle","position":"bottom","text":"Notes"}]"#,
            r#"[{"from":"Notes"}]"#,
        ),
        (
            r#"[{"kind":"text","text":"idea"},{"kind":"circle","text":" A \"b\" "},{"kind":"text","text":"idea"}]"#,
            r#"[{"from":"idea"},{"from":"A \"b\""}]"#,
        ),
    ] {
        let error = beside(shapes).unwrap_err();
        assert_eq!(
            error.tool_text(),
            format!(
                "Shapes beside links are not drawn, so a box would be lost. Add {boxes} to links, leave out shapes, and call draw again."
            )
        );
        for shown in [format!("{error:?}"), error.to_string()] {
            assert_eq!(
                shown,
                "Shapes beside links are not drawn, and some have words no link names."
            );
        }
    }
    for shapes in [
        r#"[{"kind":"rectangle","text":"Idea"},{"kind":"circle","text":" Draft "},{"kind":"text","text":"Aside"}]"#,
        r#"[{"kind":"circle"},{"kind":"square","text":"  "}]"#,
        r#"[{"kind":"hexagon"},{"kind":"rectangle","text":"Notes"}]"#,
    ] {
        let expansion = beside(shapes).expect("links win");
        assert_eq!(expansion.notes, ["Used links and skipped the shapes."]);
        assert_eq!(
            records(expansion).1,
            records(beside("[]").expect("links")).1
        );
    }
}

#[test]
fn a_refused_box_comes_back_as_a_link_that_is_drawn() {
    for (links, lost) in [
        (r#"{"from":"Idea","to":"Draft"}"#, r#"{"from":"Aside"}"#),
        (
            r#"{"from":"Idea","stage":1,"to":"Draft"},{"from":"Draft","stage":2,"to":"Book"}"#,
            r#"{"from":"Aside","stage":2}"#,
        ),
    ] {
        let refused = new(&format!(
            r#"{{"alt":"Flow","links":[{links}],"shapes":[{{"kind":"square","text":"Aside"}}]}}"#
        ));
        let told = refused.unwrap_err().tool_text();
        assert!(told.contains(&format!("Add [{lost}] to links")), "{told}");
        new(&format!(r#"{{"alt":"Flow","links":[{links},{lost}]}}"#)).expect("drawn as told");
    }
}

#[test]
fn stages_that_step_back_are_grouped_by_number_and_not_repaired_otherwise() {
    let staged = |links: &[(&str, &str, Option<usize>)]| {
        let links: Vec<_> = links
            .iter()
            .map(|(from, to, stage)| match stage {
                Some(stage) => json!({"from":from,"to":to,"stage":stage}),
                None => json!({"from":from,"to":to}),
            })
            .collect();
        new(&json!({"alt":"Family","links":links}).to_string())
    };
    let (rosa, ines, leo) = (("Rosa", "Leo"), ("Rosa", "Ines"), ("Ines", "Max"));
    let back = [
        (rosa.0, rosa.1, Some(1)),
        (ines.0, ines.1, Some(2)),
        (leo.0, leo.1, Some(1)),
    ];
    let steps = records(staged(&back).expect("stages 1, 2, 1")).1;
    assert_eq!(steps.len(), 2);
    assert_eq!(
        steps,
        records(staged(&[back[0], back[2], back[1]]).expect("stages 1, 1, 2")).1
    );
    for stages in [
        [Some(1), Some(3), Some(1)],
        [Some(2), Some(3), Some(2)],
        [Some(1), Some(2), None],
    ] {
        let links: Vec<_> = back
            .iter()
            .zip(stages)
            .map(|((from, to, _), stage)| (*from, *to, stage))
            .collect();
        assert_eq!(staged(&links).unwrap_err(), SmallError::Stage, "{stages:?}");
    }
}

#[test]
fn a_shape_in_the_default_color_is_drawn_as_one_with_none() {
    let steps = |color: &str| {
        let raw = format!(
            r#"{{"alt":"Marks","shapes":[{{"kind":"circle"{color}}},{{"kind":"text","text":"Hi"{color}}}]}}"#
        );
        records(new(&raw).expect("two marks")).1
    };
    assert_eq!(steps(r#","color":"default""#), steps(""));
    assert_ne!(steps(r#","color":"red""#), steps(""));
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
        json!([480., 159.])
    );
    assert_eq!(circle.r.expect("radius").get().to_bits(), 135_f32.to_bits());
    assert_eq!(circle.label.as_ref().expect("label").as_str(), "OK");
    assert_eq!(
        serde_json::to_value(right).expect("text JSON")["at"],
        json!([740., 159.])
    );
    assert_eq!(lowercase.text.as_str(), "ok");

    let expansion = new(
        r#"{"alt":"Two matches","shapes":[{"kind":"circle","text":"OK"},{"kind":"square","text":"OK"},{"kind":"text","text":"OK"}]}"#,
    )
    .expect("ambiguous repeat remains authored text");
    assert_eq!(expansion.notes, Vec::<&str>::new());
    let (_, steps) = records(expansion);
    assert!(matches!(
        &*steps[0].put,
        [Op::Shape(_), Op::Shape(_), Op::Text(_)]
    ));
}

#[test]
fn only_marks_that_hide_one_another_are_refused_and_none_is_moved() {
    let drawn = |shapes: &str, same_spot| {
        let raw = format!(r#"{{"alt":"Marks","shapes":{shapes}}}"#);
        create_or_add(raw.as_bytes(), &id("sheet"), Ok(Vec::new()), same_spot)
    };
    for shapes in [
        r#"[{"kind":"square"},{"kind":"square","position":"center","size":"normal","text":"Hi"}]"#,
        r#"[{"kind":"circle","position":"left"},{"kind":"square"},{"kind":"circle","position":"left"}]"#,
    ] {
        assert_eq!(
            drawn(shapes, SameSpot::Refused).unwrap_err(),
            SmallError::SameSpot
        );
        let (_, sent) = records(drawn(shapes, SameSpot::Drawn).expect("drawn as sent"));
        assert_eq!(
            sent,
            records(new(&format!(r#"{{"alt":"Marks","shapes":{shapes}}}"#)).expect("marks")).1
        );
    }
    let put = records(
        drawn(
            r#"[{"kind":"square"},{"kind":"circle"}]"#,
            SameSpot::Refused,
        )
        .expect("two marks"),
    );
    let [Op::Shape(square), Op::Shape(circle)] = &*put.1[0].put else {
        panic!("both marks");
    };
    assert_eq!(json!(square)["box"], json!([405., 225., 150., 150.]));
    assert_eq!(json!(circle)["at"], json!([480., 300.]));
    for apart in [
        r#"[{"kind":"circle"},{"kind":"circle","size":"small"}]"#,
        r#"[{"kind":"circle","position":"left"},{"kind":"circle","position":"right"}]"#,
        r#"[{"kind":"square"},{"kind":"text","text":"Hi"},{"kind":"text","text":"there"}]"#,
    ] {
        assert!(drawn(apart, SameSpot::Refused).is_ok(), "{apart}");
    }
}

#[test]
fn an_existing_directed_link_is_a_no_op_but_a_reverse_link_is_new() {
    let forward = r#"{"alt":"Graph","links":[{"from":"A","to":"B"}]}"#;
    let (mut scene, steps) = records(new(forward).expect("new graph"));
    let mut budget = GlobalBudget::default();
    commit(&mut scene, &mut budget, &steps[0]);
    let (_, before) = picture(&scene);
    let no_op = continuing(forward, &scene).expect("no-op result");
    assert!(matches!(no_op.plan, Plan::Unchanged));
    assert_eq!(no_op.notes, ["Links already shown. Nothing changed."]);
    assert_eq!(scene.recovery_log().len(), 1);

    let change = continuing(
        r#"{"alt":"Graph","links":[{"from":"A","to":"B"},{"from":"B","to":"A","stage":2}]}"#,
        &scene,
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
        continuing(
            r#"{"alt":"Stages","links":[{"from":"B","to":"C"}]}"#,
            &recovered,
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
fn a_small_addition_skips_an_id_reserved_by_a_stopped_mermaid_step() {
    let (mut scene, steps) =
        records(new(r#"{"alt":"Graph","links":[{"from":"A"}]}"#).expect("first box"));
    let mut budget = GlobalBudget::default();
    commit(&mut scene, &mut budget, &steps[0]);
    let late = json!({"step":{"id":"late","put":[
        {"diagram":{"id":"aux"}},
        {"mermaid":{"in":"aux","src":"flowchart TB\nsmall-3[Reserved]"}}
    ]}});
    let Record::Step(late) = parse_record(late.to_string().as_bytes()).expect("Mermaid step")
    else {
        panic!("step fixture");
    };
    commit(&mut scene, &mut budget, &late);
    assert!(scene.handle(&id("small-3")).is_some());
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(vec![scene.handle(&id("small-1")).expect("first box")])
                    .expect("one handle"),
            },
            &mut budget,
        )
        .expect("drop the Mermaid step");
    let (recovered, _) = picture(&scene);
    assert_eq!(recovered.handle(&id("small-3")), None);

    let (_, added) = records(
        continuing(
            r#"{"alt":"Graph","links":[{"from":"A","to":"B"}]}"#,
            &recovered,
        )
        .expect("new link"),
    );
    let [Op::Node(b), Op::Edge(ab)] = &*added[0].put else {
        panic!("one new box and one arrow");
    };
    assert_eq!((&b.id, &ab.id), (&id("small-4"), &id("small-5")));
    commit(&mut scene, &mut budget, &added[0]);
    assert_eq!(scene.handle(&id("small-3")), None);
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
        continuing(
            r#"{"alt":"Graph","redraw":true,"links":[{"from":"B","to":"C"}]}"#,
            &scene
        )
        .unwrap_err(),
        SmallError::AmbiguousBox
    );
    assert_eq!(scene.object_count(), 4);
}

#[test]
fn reader_rejects_undocumented_fields_types_and_stage_skips() {
    for raw in [
        r#"{"alt":"x","alt":"y","shapes":[{"kind":"circle"}]}"#,
        r#"{"alt":"x","links":null,"shapes":[{"kind":"circle"}]}"#,
        r#"{"alt":"x","redraw":null,"links":[{"from":"A"}]}"#,
        r#"{"alt":"x","links":[{"from":"A","to":null}]}"#,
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
fn byte_and_small_offer_item_bounds_accept_the_limit_and_refuse_one_more() {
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
        records(new(&staged(MAX_ITEMS)).expect("at the link item limit"))
            .1
            .len(),
        1,
        "duplicate links do not make empty steps"
    );
    assert_eq!(
        new(&staged(MAX_ITEMS + 1)).unwrap_err(),
        SmallError::TooLarge
    );
    let beside = |last| {
        let shape = r#""shapes":[{"kind":"square","text":"C"}],"#;
        new(&staged(last).replacen('{', &format!("{{{shape}"), 1)).unwrap_err()
    };
    let stage = MAX_ITEMS - 1;
    let last = json!({"from":"C","stage":stage});
    assert_eq!(beside(stage), SmallError::LooseBox(vec![last]));
    assert_eq!(beside(MAX_ITEMS), SmallError::TooLarge, "no room to add it");
    let shapes =
        |count| json!({"alt":"x","shapes":vec![json!({"kind":"circle"}); count]}).to_string();
    assert_eq!(
        records(new(&shapes(MAX_ITEMS)).expect("at the shape item limit")).1[0]
            .put
            .len(),
        MAX_ITEMS
    );
    assert_eq!(
        new(&shapes(MAX_ITEMS + 1)).unwrap_err(),
        SmallError::TooLarge
    );
}

#[test]
fn final_offer_accepts_a_standalone_box_and_explicit_add() {
    let expansion = new(
        r#"{"alt":"Park and Zoo","redraw":false,"links":[{"from":"Park","to":"Lake"},{"from":"Zoo"}]}"#,
    )
    .expect("ordinary links and one standalone box");
    let (_, steps) = records(expansion);
    let [
        Op::Node(park),
        Op::Node(lake),
        Op::Edge(link),
        Op::Node(zoo),
    ] = &*steps[0].put
    else {
        panic!("exact boxes and link");
    };
    assert_eq!(park.label.as_str(), "Park");
    assert_eq!(lake.label.as_str(), "Lake");
    assert_eq!((&link.from, &link.to), (&park.id, &lake.id));
    assert_eq!(zoo.label.as_str(), "Zoo");
}

#[test]
fn final_offer_refuses_to_redraw_without_a_current_diagram_or_links() {
    assert_eq!(
        new(r#"{"alt":"Park","redraw":true,"links":[{"from":"Park"}]}"#).unwrap_err(),
        SmallError::Target
    );
    assert_eq!(
        new(r#"{"alt":"Park","redraw":true,"links":[]}"#).unwrap_err(),
        SmallError::Empty
    );
}

fn park() -> SceneState {
    let (mut scene, steps) = records(
        new(r#"{"alt":"Park","links":[{"from":"Park","to":"Zoo"},{"from":"Park","to":"Lake"}]}"#)
            .expect("the original diagram"),
    );
    commit(&mut scene, &mut GlobalBudget::default(), &steps[0]);
    scene
}

#[test]
fn redraw_removes_an_arrow_or_a_box_only_by_planning_a_fresh_scene() {
    let old = park();
    let log = old.recovery_log().to_vec();
    for (links, keep_zoo) in [
        (r#"[{"from":"Park","to":"Lake"},{"from":"Zoo"}]"#, true),
        (r#"[{"from":"Park","to":"Lake"}]"#, false),
    ] {
        let raw = format!(r#"{{"alt":"Park and Lake","redraw":true,"links":{links}}}"#);
        let expanded = continuing(&raw, &old).expect("explicit redraw");
        assert!(matches!(expanded.plan, Plan::Replace(_)));
        let (mut new, steps) = records(expanded);
        assert_eq!(new.header().scene, id("next"));
        assert_eq!(new.header().others, Others::Keep);
        assert_eq!(steps.len(), 1);
        let step = &steps[0];
        assert_eq!(&*step.remove, []);
        let [Op::Node(park), Op::Node(lake), Op::Edge(link), rest @ ..] = &*step.put else {
            panic!("the fresh list");
        };
        assert_eq!(park.label.as_str(), "Park");
        assert_eq!(lake.label.as_str(), "Lake");
        assert_eq!((&link.from, &link.to), (&park.id, &lake.id));
        match rest {
            [Op::Node(zoo)] if keep_zoo => assert_eq!(zoo.label.as_str(), "Zoo"),
            [] if !keep_zoo => {}
            _ => panic!("only the first redraw keeps Zoo"),
        }
        commit(&mut new, &mut GlobalBudget::default(), step);
        assert_eq!(picture(&new).0.object_count(), 3 + usize::from(keep_zoo));
    }
    assert_eq!(old.recovery_log(), log);
}

#[test]
fn adding_omits_nothing_and_a_redraw_covering_the_old_graph_also_adds() {
    let scene = park();
    for (raw, expected) in [
        (
            r#"{"alt":"Add Bay","links":[{"from":"Park","to":"Lake"},{"from":"Lake","to":"Bay"}]}"#,
            2,
        ),
        (
            r#"{"alt":"Add Bay","redraw":true,"links":[{"from":"Park","to":"Zoo"},{"from":"Park","to":"Lake"},{"from":"Lake","to":"Bay"}]}"#,
            2,
        ),
        (
            r#"{"alt":"No change","redraw":true,"links":[{"from":"Park","to":"Zoo"},{"from":"Park","to":"Lake"}]}"#,
            0,
        ),
    ] {
        let resolved = continuing(raw, &scene).expect("add-only plan");
        if expected == 0 {
            assert!(matches!(resolved.plan, Plan::Unchanged));
            assert_eq!(resolved.notes, ["Links already shown. Nothing changed."]);
            continue;
        }
        assert!(matches!(resolved.plan, Plan::Draw(_)));
        let (same, steps) = records(resolved);
        assert_eq!(same.header().scene, scene.header().scene);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].put.len(), expected);
        assert_eq!(&*steps[0].remove, []);
        let [Op::Node(bay), Op::Edge(link)] = &*steps[0].put else {
            panic!("only Bay and its new link");
        };
        assert_eq!(bay.label.as_str(), "Bay");
        assert_eq!(link.to, bay.id);
        assert!(scene.handle(&link.from).is_some());
    }
    assert_eq!(
        continuing(
            r#"{"alt":"Bad","redraw":true,"links":[{"from":"Park"},{"from":"Lake","stage":2}]}"#,
            &scene
        )
        .unwrap_err(),
        SmallError::RedrawStage
    );
    assert_eq!(
        continuing(r#"{"alt":"Bad","redraw":true,"links":[]}"#, &scene).unwrap_err(),
        SmallError::Empty
    );
}

#[test]
fn an_addition_to_a_shapes_drawing_gets_an_addition_specific_refusal() {
    let (mut scene, steps) =
        records(new(r#"{"alt":"Badge","shapes":[{"kind":"circle"}]}"#).expect("one shape"));
    commit(&mut scene, &mut GlobalBudget::default(), &steps[0]);
    let error = continuing(
        r#"{"alt":"Add","links":[{"from":"Park","to":"Lake"}]}"#,
        &scene,
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "This drawing can't take additional boxes or links."
    );
}

#[test]
fn a_redraw_that_would_lose_details_refuses_but_an_addition_keeps_them() {
    for detail in [
        r#""sub":"Ticket office""#,
        r#""shape":"circle""#,
        r#""color":"red""#,
        r#""dash":true"#,
    ] {
        let (mut scene, _) =
            records(new(r#"{"alt":"Park","links":[{"from":"Park"}]}"#).expect("begin"));
        let (node, edge) = if detail.contains("dash") {
            (String::new(), format!(",{detail}"))
        } else {
            (format!(",{detail}"), String::new())
        };
        let raw = format!(
            r#"{{"step":{{"id":"map","put":[
            {{"node":{{"id":"park","label":"Park"{node}}}}},
            {{"node":{{"id":"lake","label":"Lake"}}}},
            {{"edge":{{"id":"path","from":"park","to":"lake"{edge}}}}}
            ]}}}}"#
        );
        let Record::Step(step) = parse_record(raw.as_bytes()).expect("styled diagram") else {
            panic!("styled step");
        };
        commit(&mut scene, &mut GlobalBudget::default(), &step);
        let old = scene.recovery_log().to_vec();
        let error = continuing(
            r#"{"alt":"Park","redraw":true,"links":[{"from":"Park"}]}"#,
            &scene,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "This drawing has details the small form can't keep. It was left unchanged."
        );
        let add = continuing(
            r#"{"alt":"Add Bay","links":[{"from":"Lake","to":"Bay"}]}"#,
            &scene,
        )
        .expect("adding preserves the original styled objects");
        assert!(matches!(add.plan, Plan::Draw(_)));
        assert_eq!(scene.recovery_log(), old);
    }
}

#[test]
fn stopped_text_and_boxes_are_not_live_but_their_ids_stay_taken() {
    let (mut scene, steps) = records(
        new(r#"{"alt":"Park","links":[{"from":"Park","to":"Zoo"},{"from":"Park","to":"Lake"}]}"#)
            .expect("prior diagram"),
    );
    let mut budget = GlobalBudget::default();
    commit(&mut scene, &mut budget, &steps[0]);
    let Record::Step(dropped) = parse_record(
        br#"{"step":{"id":"discarded","put":[{"text":{"id":"small-7","at":[20,20],"text":"Hi"}},{"node":{"id":"small-8","label":"Bay"}}]}}"#,
    ).expect("step with text and a box") else {
        panic!("later step");
    };
    commit(&mut scene, &mut budget, &dropped);
    let revealed = scene
        .objects()
        .filter(|(_, handle, _)| handle.revision() == 1)
        .map(|(_, handle, _)| handle)
        .collect();
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(revealed).expect("first step handles"),
            },
            &mut budget,
        )
        .expect("drop the text and box");

    let (_, added) = records(
        continuing(
            r#"{"alt":"Add Bay","links":[{"from":"Lake","to":"Bay"}]}"#,
            &scene,
        )
        .expect("the dropped step must not prevent adding"),
    );
    let [Op::Node(bay), Op::Edge(link)] = &*added[0].put else {
        panic!("Bay needs a fresh box and link");
    };
    assert_eq!(bay.label.as_str(), "Bay");
    assert_eq!(link.to, bay.id);
    assert_ne!(bay.id, id("small-7"));
    assert_ne!(bay.id, id("small-8"));
    commit(&mut scene, &mut budget, &added[0]);
    assert_eq!(scene.handle(&id("small-7")), None);
    assert_eq!(scene.handle(&id("small-8")), None);
}
