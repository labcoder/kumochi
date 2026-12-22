//! Compound graph admission, placement and legal-cap preparation measurements.
use kumochi_scene::{
    Admission, Budget, ErrorCode, Frame, GlobalBudget, Record, SceneEvent, SceneState, SceneView,
    StopCut,
    display::{MeasureError, Prim, TextMeasure, TextStyle},
    geom::{Rect, Vec2},
    layout::{
        LayoutState, PrepareError, PrepareInput, RecoveryError, SurfaceGeometry, prepare, recover,
        recover_all,
    },
    parse_record,
    text::Bounded,
    theme::Theme,
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

#[path = "support/compound.rs"]
mod fixtures;
#[path = "support/scene.rs"]
mod scene_support;

use scene_support::{
    Measure, id, new_scene as named_scene, prepared as picture, prepared_on as picture_on,
};

fn bounds(layout: &LayoutState, name: &str) -> Rect {
    layout
        .bounds(&id(name))
        .expect("safe bounds")
        .expect("object")
}

fn assert_rect(actual: Rect, origin: [f32; 2], size: [f32; 2]) {
    assert_eq!(
        [
            actual.origin.x,
            actual.origin.y,
            actual.size.x,
            actual.size.y
        ]
        .map(f32::to_bits),
        [origin[0], origin[1], size[0], size[1]].map(f32::to_bits),
        "the ranked rectangle has its derived position and size"
    );
}

fn rejected(scene: &SceneState, budget: &GlobalBudget, value: Value, code: ErrorCode) {
    let before = (
        scene.revision(),
        scene.usage(),
        scene.recovery_log().len(),
        budget.usage(),
        budget.generation(),
    );
    let envelope = serde_json::Map::from_iter([("step".to_owned(), value)]);
    let bytes = serde_json::to_vec(&envelope).expect("step JSON");
    let Record::Step(step) = parse_record(&bytes).expect("typed step") else {
        panic!("step fixture");
    };
    assert_eq!(
        scene.admit(&step, budget).expect_err("rejected step").code,
        code,
        "the intended admission limit refuses the step"
    );
    assert_eq!(
        (
            scene.revision(),
            scene.usage(),
            scene.recovery_log().len(),
            budget.usage(),
            budget.generation(),
        ),
        before,
        "failed admission leaves the scene and global budget unchanged"
    );
}

fn scene() -> SceneState {
    named_scene("compound")
}

fn groups() -> Vec<Value> {
    vec![
        json!({"diagram":{"id":"outer"}}),
        json!({"diagram":{"id":"left","in":"outer"}}),
        json!({"diagram":{"id":"deep","in":"left"}}),
        json!({"diagram":{"id":"right","in":"outer"}}),
        json!({"node":{"id":"a","in":"deep","label":"A"}}),
        json!({"node":{"id":"b","in":"right","label":"B"}}),
        json!({"node":{"id":"direct","in":"left","label":"Direct"}}),
        json!({"node":{"id":"c","in":"deep","label":"C"}}),
    ]
}

#[test]
fn an_untitled_kitchen_and_serve_get_separate_space_without_moving_earlier_boxes() {
    let kitchen = [
        json!({"diagram":{"id":"kitchen"}}),
        json!({"node":{"id":"prep","in":"kitchen","label":"Prep"}}),
        json!({"node":{"id":"cook","in":"kitchen","label":"Cook"}}),
        json!({"edge":{"id":"inside","from":"prep","to":"cook"}}),
    ];
    let serve = json!({"node":{"id":"serve","label":"Serve"}});
    let edge = json!({"edge":{"id":"outside","from":"cook","to":"serve"}});
    for surface in [
        SurfaceGeometry::Overlay {
            default_canvas: [960.0, 600.0],
        },
        SurfaceGeometry::default(),
    ] {
        let mut header = scene().header().clone();
        if matches!(surface, SurfaceGeometry::Overlay { .. }) {
            header.surface = kumochi_scene::record::Surface::Overlay;
        }
        for (first, next) in [
            (
                vec![],
                [kitchen.to_vec(), vec![serve.clone(), edge.clone()]].concat(),
            ),
            (kitchen.to_vec(), vec![serve.clone(), edge.clone()]),
            (
                vec![serve.clone()],
                [kitchen.to_vec(), vec![edge.clone()]].concat(),
            ),
        ] {
            let mut scene = SceneState::begin(header.clone()).expect("scene");
            let mut budget = GlobalBudget::default();
            let mut before = LayoutState::new(&scene);
            if !first.is_empty() {
                before = picture_on(
                    &mut scene,
                    &mut budget,
                    &before,
                    json!({"id":"first","put":first}),
                    surface,
                )
                .after;
            }
            let after = picture_on(
                &mut scene,
                &mut budget,
                &before,
                json!({"id":"next","put":next}),
                surface,
            )
            .after;
            for name in ["prep", "cook", "serve"] {
                if let Some(old) = before.bounds(&id(name)).expect("safe bounds") {
                    assert_eq!(bounds(&after, name), old, "{name} moved");
                }
            }
            let group = bounds(&after, "kitchen");
            let outside = bounds(&after, "serve");
            assert!(!group.intersects(outside), "{group:?} overlaps {outside:?}");
            if before.handle(&id("serve")).is_none() {
                let (origin, arrow) = match surface {
                    SurfaceGeometry::Overlay { .. } => ([668.0, 16.0], Vec2::new(72.0, 8.0)),
                    SurfaceGeometry::Inline { .. } => ([140.0, 240.0], Vec2::new(8.0, 72.0)),
                };
                assert_rect(outside, origin, [80.0, 40.0]);
                assert_eq!(bounds(&after, "outside").size, arrow);
            }
            let (_, replay) = recover(
                scene.header().clone(),
                scene.recovery_log(),
                surface,
                &Arc::new(Theme::default()),
                &mut Measure,
                &AtomicBool::new(false),
                None,
            )
            .expect("replay");
            assert_eq!(replay.items(), after.items());
        }
    }
}

#[test]
fn a_loose_box_can_use_the_empty_space_between_group_members() {
    for (spread, y) in [(25, 16.0), (24, 128.0)] {
        let mut scene = scene();
        let before = LayoutState::new(&scene);
        let after = picture(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"across","put":[
                {"diagram":{"id":"pair"}},
                {"node":{"id":"a","label":"A","in":"pair"}},
                {"node":{"id":"b","label":"B","in":"pair"}},
                {"anim":{"target":"a","track":"x","keys":[[0,-spread]]}},
                {"anim":{"target":"b","track":"x","keys":[[0,spread]]}},
                {"node":{"id":"middle","label":"Middle"}}
            ]}),
        )
        .after;
        assert_rect(bounds(&after, "middle"), [140.0, y], [80.0, 40.0]);
    }
}

#[test]
fn a_loose_node_clears_the_title_inside_an_untitled_root() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let after = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"all","put":[
            {"diagram":{"id":"kitchen"}},
            {"diagram":{"id":"area","in":"kitchen","title":"Prep area"}},
            {"node":{"id":"prep","in":"area","label":"Prep"}},
            {"node":{"id":"serve","label":"Serve"}}
        ]}),
    )
    .after;
    let serve = bounds(&after, "serve");
    assert!(!serve.intersects(bounds(&after, "prep")));
    assert!(!serve.intersects(bounds(&after, "area")));
}

#[test]
fn a_new_root_keeps_its_nested_group_with_its_direct_nodes() {
    let kitchen = json!({"id":"group","put":[
        {"diagram":{"id":"kitchen"}},
        {"diagram":{"id":"area","in":"kitchen"}},
        {"node":{"id":"prep","in":"area","label":"Prep"}},
        {"node":{"id":"cook","in":"kitchen","label":"Cook"}},
        {"node":{"id":"pack","in":"kitchen","label":"Pack"}},
        {"edge":{"id":"e","from":"cook","to":"prep"}}
    ]});
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let empty = LayoutState::new(&scene);
    let alone = picture(&mut scene, &mut budget, &empty, kitchen.clone()).after;
    let mut scene = named_scene("serve-first");
    let mut budget = GlobalBudget::default();
    let empty = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &empty,
        json!({"id":"loose","put":[
            {"node":{"id":"serve","label":"Serve"}}
        ]}),
    )
    .after;
    let after = picture(&mut scene, &mut budget, &first, kitchen).after;
    assert_eq!(bounds(&first, "serve"), bounds(&after, "serve"));
    assert!(!bounds(&after, "serve").intersects(bounds(&after, "kitchen")));
    let delta = bounds(&after, "cook").origin - bounds(&alone, "cook").origin;
    for id in ["area", "prep", "pack", "e"] {
        assert_eq!(
            bounds(&after, id).origin - bounds(&alone, id).origin,
            delta,
            "{id}"
        );
    }
}

#[test]
fn a_new_empty_title_clears_an_existing_loose_node() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let empty = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &empty,
        json!({"id":"loose","put":[
            {"node":{"id":"serve","label":"Serve"}}
        ]}),
    )
    .after;
    let after = picture(
        &mut scene,
        &mut budget,
        &first,
        json!({"id":"nested","put":[
            {"diagram":{"id":"kitchen"}},
            {"diagram":{"id":"area","in":"kitchen","title":"Prep area"}}
        ]}),
    )
    .after;
    assert_eq!(bounds(&first, "serve"), bounds(&after, "serve"));
    assert!(!bounds(&after, "area").intersects(bounds(&after, "serve")));
}

#[test]
fn a_loose_node_uses_the_space_a_frame_releases_after_stop() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let empty = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &empty,
        json!({"id":"row","put":[
            {"diagram":{"id":"group"}},
            {"diagram":{"id":"area","in":"group","title":"Area"}},
            {"node":{"id":"a","in":"area","label":"A"}},
            {"node":{"id":"b","in":"area","label":"B"}},
            {"node":{"id":"c","in":"area","label":"C"}}
        ]}),
    )
    .after;
    let revealed = ["group", "area", "c"].map(|name| first.handle(&id(name)).expect("survivor"));
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(revealed.to_vec()).expect("bounded cut"),
            },
            &mut budget,
        )
        .expect("cut");
    let cut = first.cut(&scene).expect("kept layout");
    let after = picture(
        &mut scene,
        &mut budget,
        &cut,
        json!({"id":"next","put":[
            {"node":{"id":"loose","label":"Loose"}}
        ]}),
    )
    .after;
    let loose = bounds(&after, "loose");
    assert!(!loose.intersects(bounds(&after, "area")));
    assert_rect(loose, [140.0, 16.0], [80.0, 40.0]);
}

#[test]
fn edges_belong_to_the_exact_least_common_diagram_of_their_nodes() {
    for (from, to, parent) in [
        ("a", "b", "outer"),
        ("a", "direct", "left"),
        ("a", "c", "deep"),
        ("a", "a", "deep"),
    ] {
        let mut scene = scene();
        let before = LayoutState::new(&scene);
        let mut put = groups();
        put.push(json!({"edge":{"id":"edge","in":parent,"from":from,"to":to}}));
        let prepared = picture(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"edges","put":put}),
        );
        let handle = prepared.after.handle(&id("edge")).expect("prepared edge");
        let items = prepared.after.items();
        let edge = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("edge item");
        assert!(
            edge.primitives
                .iter()
                .any(|prim| matches!(prim, Prim::Line { points, .. } if points.len() >= 2)),
            "the accepted least-common-group edge {from} → {to} is drawn"
        );
    }
}

#[test]
fn wrong_group_and_non_node_endpoints_fail_without_mutating_the_scene() {
    for (from, to, parent, code, field) in [
        ("a", "b", "left", ErrorCode::OutOfRange, "from"),
        ("a", "c", "outer", ErrorCode::OutOfRange, "from"),
        ("a", "b", "right", ErrorCode::OutOfRange, "from"),
        ("left", "b", "outer", ErrorCode::OutOfRange, "from"),
        ("a", "right", "outer", ErrorCode::OutOfRange, "to"),
        ("a", "missing", "outer", ErrorCode::UnknownRef, "to"),
        ("missing", "b", "outer", ErrorCode::UnknownRef, "from"),
    ] {
        let scene = scene();
        let budget = GlobalBudget::default();
        let mut put = groups();
        put.push(json!({"edge":{"id":"edge","in":parent,"from":from,"to":to}}));
        let bytes =
            serde_json::to_vec(&json!({"step":{"id":"edges","put":put}})).expect("step JSON");
        let Record::Step(step) = parse_record(&bytes).expect("typed step") else {
            panic!("step fixture");
        };
        let error = scene.admit(&step, &budget).expect_err("invalid edge");
        assert_eq!(error.code, code);
        assert_eq!(error.path.as_str(), format!("put[8].edge.{field}"));
        assert_eq!(scene.object_count(), 0);
        assert_eq!(scene.revision(), 0);
        assert_eq!(scene.recovery_log().len(), 0);
        assert_eq!(budget.usage().objects, 0);
    }
}

#[test]
fn a_table_is_not_an_implicit_graph_cluster() {
    let scene = scene();
    let budget = GlobalBudget::default();
    let bytes = serde_json::to_vec(&json!({"step":{"id":"mixed","put":[
        {"diagram":{"id":"outer"}},
        {"table":{"id":"table","in":"outer","cols":["V"]}},
        {"diagram":{"id":"nested","in":"table"}},
        {"node":{"id":"a","in":"nested","label":"A"}},
        {"node":{"id":"b","in":"outer","label":"B"}},
        {"edge":{"id":"edge","in":"outer","from":"a","to":"b"}}
    ]}}))
    .expect("step JSON");
    let Record::Step(step) = parse_record(&bytes).expect("typed step") else {
        panic!("step fixture");
    };
    let error = scene
        .admit(&step, &budget)
        .expect_err("non-diagram barrier");
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert_eq!(error.path.as_str(), "put[5].edge.from");
    assert_eq!(scene.object_count(), 0);
    assert_eq!(budget.usage().objects, 0);
}

#[test]
fn nested_groups_inherit_direction_and_an_explicit_child_direction_wins() {
    for (outer, inner, offset) in [
        ("right", None, Vec2::new(152.0, 0.0)),
        ("down", None, Vec2::new(0.0, 112.0)),
        ("down", Some("right"), Vec2::new(152.0, 0.0)),
        ("right", Some("down"), Vec2::new(0.0, 112.0)),
    ] {
        let mut scene = scene();
        let before = LayoutState::new(&scene);
        let prepared = picture(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"nested","put":[
                {"diagram":{"id":"outer","dir":outer}},
                {"diagram":{"id":"inner","in":"outer","dir":inner}},
                {"diagram":{"id":"deep","in":"inner"}},
                {"node":{"id":"a","in":"deep","label":"A"}},
                {"node":{"id":"b","in":"deep","label":"B"}},
                {"edge":{"id":"edge","in":"deep","from":"a","to":"b"}}
            ]}),
        );
        let a = bounds(&prepared.after, "a");
        let b = bounds(&prepared.after, "b");
        assert_eq!(
            [a.size.x, a.size.y, b.size.x, b.size.y].map(f32::to_bits),
            [80.0_f32, 40.0, 80.0, 40.0].map(f32::to_bits)
        );
        let delta = b.origin - a.origin;
        assert_eq!(
            [delta.x, delta.y].map(f32::to_bits),
            [offset.x, offset.y].map(f32::to_bits)
        );
    }
}

#[test]
fn clusters_measure_table_only_and_boxed_diagram_only_contents_before_ranking() {
    for table in [true, false] {
        let mut scene = scene();
        let before = LayoutState::new(&scene);
        let child = if table {
            json!({"table":{"id":"content","in":"left","box":[0,0,180,120],"cols":["ABCDEFGHIJKLMNOPQRST"]}})
        } else {
            json!({"diagram":{"id":"content","in":"left","box":[0,0,180,120]}})
        };
        let prepared = picture(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"contents","put":[
                {"diagram":{"id":"outer","box":[0,0,360,300]}},
                {"diagram":{"id":"left","in":"outer"}},
                child,
                {"diagram":{"id":"right","in":"outer"}},
                {"node":{"id":"b","in":"right","label":"B"}}
            ]}),
        );
        let left = bounds(&prepared.after, "left");
        let right = bounds(&prepared.after, "right");
        if table {
            assert!((left.origin.x - 19.0).abs() < 0.01);
            assert!((left.origin.y - 36.225).abs() < 0.01);
            assert!((left.size.x - 180.0).abs() < 0.01);
            assert!((left.size.y - 31.55).abs() < 0.01);
            assert_rect(right, [261.0, 32.0], [80.0, 40.0]);
        } else {
            assert_rect(left, [19.0, 32.0], [180.0, 120.0]);
            assert_rect(right, [261.0, 72.0], [80.0, 40.0]);
        }
        assert_eq!(bounds(&prepared.after, "content"), left);
    }
}

#[test]
fn a_boxed_child_keeps_its_box_outside_its_parents_ranking() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"boxed","put":[
            {"diagram":{"id":"outer"}},
            {"diagram":{"id":"boxed","in":"outer","box":[10,200,100,60]}},
            {"node":{"id":"a","in":"outer","label":"A"}},
            {"node":{"id":"b","in":"outer","label":"B"}}
        ]}),
    );
    assert_rect(
        bounds(&prepared.after, "boxed"),
        [10.0, 200.0],
        [100.0, 60.0],
    );
    assert_rect(bounds(&prepared.after, "a"), [85.0, 16.0], [80.0, 40.0]);
    assert_rect(bounds(&prepared.after, "b"), [195.0, 16.0], [80.0, 40.0]);
}

#[test]
fn a_nested_overlay_group_inherits_the_surface_default_direction() {
    let bytes = serde_json::to_vec(&json!({"begin":{
        "v":1,"scene":"overlay","surface":"overlay","alt":""
    }}))
    .expect("header JSON");
    let Record::Begin(begin) = parse_record(&bytes).expect("begin") else {
        panic!("begin fixture");
    };
    let mut scene = SceneState::begin(begin).expect("overlay scene");
    let before = LayoutState::new(&scene);
    let prepared = picture_on(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"overlay","put":[
            {"diagram":{"id":"outer"}},
            {"diagram":{"id":"inner","in":"outer"}},
            {"diagram":{"id":"deep","in":"inner"}},
            {"node":{"id":"a","in":"deep","label":"A"}},
            {"node":{"id":"b","in":"deep","label":"B"}},
            {"edge":{"id":"ab","in":"deep","from":"a","to":"b"}}
        ]}),
        SurfaceGeometry::Overlay {
            default_canvas: [800.0, 600.0],
        },
    );
    let a = bounds(&prepared.after, "a");
    let b = bounds(&prepared.after, "b");
    assert_eq!((b.origin.x - a.origin.x).to_bits(), 152.0_f32.to_bits());
    assert_eq!(b.origin.y.to_bits(), a.origin.y.to_bits());
    assert_eq!(
        [a.size.x, a.size.y, b.size.x, b.size.y].map(f32::to_bits),
        [80.0_f32, 40.0, 80.0, 40.0].map(f32::to_bits)
    );
}

#[test]
fn a_cross_group_edge_ranks_clusters_and_routes_between_world_space_endpoints() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"cross","put":[
            {"diagram":{"id":"outer","dir":"right"}},
            {"diagram":{"id":"left","in":"outer"}},
            {"diagram":{"id":"right","in":"outer"}},
            {"node":{"id":"a","in":"left","label":"A"}},
            {"node":{"id":"b","in":"right","label":"B"}},
            {"edge":{"id":"edge","in":"outer","from":"a","to":"b"}}
        ]}),
    );
    let a = bounds(&prepared.after, "a");
    let b = bounds(&prepared.after, "b");
    assert_eq!(b.origin - a.origin, Vec2::new(184.0, 0.0));
    assert_eq!(
        bounds(&prepared.after, "right").origin.x.to_bits(),
        (bounds(&prepared.after, "left").max().x + 104.0).to_bits()
    );
    let view = SceneView::new(&prepared.after, 1);
    let mut frame = Frame::new();
    view.frame(0, &mut frame).expect("rest frame");
    let handle = prepared.after.handle(&id("edge")).expect("edge handle");
    let edge = frame
        .items()
        .iter()
        .find(|item| item.handle == handle)
        .expect("edge item");
    let points = edge
        .primitives
        .iter()
        .find_map(|prim| match prim {
            Prim::Line {
                points,
                closed: false,
                ..
            } => Some(points),
            _ => None,
        })
        .expect("edge path");
    assert_eq!(
        edge.transform.point(points[0]),
        Vec2::new(a.max().x, a.center().y)
    );
    assert_eq!(
        edge.transform.point(*points.last().expect("path endpoint")),
        Vec2::new(b.origin.x, b.center().y)
    );
}

struct Proportional;

impl TextMeasure for Proportional {
    fn measure(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: Option<f32>,
    ) -> Result<[f32; 2], MeasureError> {
        let full = text
            .chars()
            .map(|c| match c {
                'i' | 'l' | 't' | 'f' | 'j' | ' ' | 'r' => 0.2783,
                'm' | 'w' | 'M' | 'W' => 0.8331,
                'A'..='Z' => 0.6673,
                _ => 0.5562,
            })
            .sum::<f32>()
            * style.size;
        let width = full.min(max_width.unwrap_or(full.max(1.0))).max(1.0);
        Ok([width, (full / width).ceil().max(1.0) * style.size * 1.3])
    }
}

#[test]
fn unrelated_text_does_not_replace_unchanged_arrows() {
    let Record::Begin(begin) =
        parse_record(br#"{"begin":{"v":1,"scene":"s","surface":"overlay","alt":""}}"#)
            .expect("overlay header")
    else {
        panic!("begin fixture");
    };
    let mut scene = SceneState::begin(begin).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut put = Vec::new();
    for group in 0..4 {
        let g = format!("g{group}");
        let node = |i| format!("{g}n{i}");
        put.push(json!({"diagram":{"id":g,"dir":"right"}}));
        for i in 0..48 {
            put.push(json!({"node":{"id":node(i),"label":"A","in":g}}));
        }
        for (kind, offset) in [("e", 1), ("s", 2)] {
            for i in 0..48 - offset {
                put.push(json!({"edge":{
                    "id":format!("{g}{kind}{i}"),"from":node(i),"to":node(i + offset),"in":g
                }}));
            }
        }
    }
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"s0","put":put[..290]}),
    );
    let arrows = picture(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"s1","put":put[290..]}),
    );
    let text = picture(
        &mut scene,
        &mut budget,
        &arrows.after,
        json!({"id":"s2","put":[{"text":{"id":"t","text":"x","at":[0,0]}}]}),
    );
    let mut items = text.after.items();
    let t = items.pop().expect("text is the newest item");
    assert!(
        items == arrows.after.items(),
        "resting geometry is unchanged"
    );
    let changed: Vec<_> = text.display.items.iter().map(|item| item.handle).collect();
    assert_eq!(changed.len(), 1, "only the new text needs a replacement");
    assert_eq!(changed, [t.handle]);
}

#[test]
fn a_cut_releases_a_detour_around_an_unrevealed_node() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"chain","put":[
            {"diagram":{"id":"g","dir":"right"}},
            {"node":{"id":"a","label":"A","in":"g"}},
            {"node":{"id":"b","label":"B","in":"g"}},
            {"node":{"id":"c","label":"C","in":"g"}},
            {"edge":{"id":"ab","from":"a","to":"b","in":"g"}},
            {"edge":{"id":"bc","from":"b","to":"c","in":"g"}},
            {"edge":{"id":"ac","from":"a","to":"c","in":"g"}}
        ]}),
    );
    let arrow = first.after.handle(&id("ac")).expect("skip arrow");
    let stroke = |layout: &LayoutState| {
        let edge = layout
            .items()
            .into_iter()
            .find(|item| item.handle == arrow)
            .expect("surviving skip arrow");
        let Prim::Line { points, .. } = &edge.primitives[0] else {
            panic!("edge starts with its stroke");
        };
        Arc::clone(points)
    };
    let bent = stroke(&first.after);
    assert!(bent.iter().any(|point| (point.y - bent[0].y).abs() > 4.0));
    let revealed =
        ["g", "a", "c", "ac"].map(|name| first.after.handle(&id(name)).expect("revealed object"));
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(revealed.to_vec()).expect("bounded cut"),
            },
            &mut budget,
        )
        .expect("cut");
    let cut = first.after.cut(&scene).expect("kept layout");
    let next = picture(
        &mut scene,
        &mut budget,
        &cut,
        json!({"id":"caption","put":[{"text":{"id":"t","text":"Done","at":[0,0]}}]}),
    );
    let straight = stroke(&next.after);
    assert_eq!(straight.first(), bent.first());
    assert_eq!(straight.last(), bent.last());
    assert!(
        straight
            .iter()
            .all(|point| (point.y - straight[0].y).abs() < 0.001),
        "the cut's missing node no longer bends the surviving arrow"
    );
}

fn motion_graph(label: &str, shape: &str) -> Value {
    json!({"id":"graph","put":[
            {"diagram":{"id":"g","dir":"down"}},
            {"diagram":{"id":"h","in":"g"}},
            {"node":{"id":"n0","label":label,"in":"g","shape":shape}},
            {"node":{"id":"n1","label":"Notify the owner","in":"g"}},
            {"node":{"id":"n2","label":"Check","in":"h"}},
            {"edge":{"id":"e0","from":"n0","to":"n1","in":"g"}},
            {"edge":{"id":"e1","from":"n1","to":"n2","in":"g"}},
            {"edge":{"id":"e6","from":"n2","to":"n0","in":"g"}}
    ]})
}

fn near_limit_motion() -> Value {
    json!({"id":"move","put":[
        {"anim":{"target":"g","track":"pos","keys":[[0,[0,0]],[400,[18702,0]],[800,[0,0]]]}}
    ]})
}

#[test]
fn a_saved_diamond_with_near_limit_motion_is_refused_without_blocking_new_drawings() {
    let graph = motion_graph("Cache lookup", "diamond");
    let events = [graph.clone(), near_limit_motion()].map(|value| {
        let Record::Step(step) =
            parse_record(json!({"step":value}).to_string().as_bytes()).expect("the saved step")
        else {
            panic!("step fixture");
        };
        Arc::new(step)
    });
    let log = [
        SceneEvent::Step {
            revision: 1,
            step: Arc::clone(&events[0]),
        },
        SceneEvent::Step {
            revision: 2,
            step: Arc::clone(&events[1]),
        },
    ];
    let moving = named_scene("moving");
    let still = named_scene("still");
    let surface = SurfaceGeometry::Inline { width: 2400.0 };
    let (results, mut budget) = recover_all(
        &[(moving.header(), &log), (still.header(), &log[..1])],
        surface,
        &Arc::new(Theme::default()),
        &mut Proportional,
        &AtomicBool::new(false),
        None,
    );
    let [moving, still] = <[_; 2]>::try_from(results).expect("two recovery results");
    assert!(matches!(
        moving,
        Err(RecoveryError {
            revision: 2,
            error: PrepareError::Layout(error),
        }) if error.code == ErrorCode::OutOfRange
    ));
    let (still, layout) = still.expect("the same drawing without the motion recovers");
    assert_eq!(still.revision(), 1);
    assert_eq!(budget.usage().scenes, 1);

    let mut fresh = named_scene("fresh");
    let before = LayoutState::new(&fresh);
    let next = scene_support::prepared_with(
        &mut fresh,
        &mut budget,
        &before,
        graph,
        surface,
        &mut Proportional,
    );
    assert_eq!(fresh.revision(), 1);
    assert_eq!(budget.usage().scenes, 2);
    assert_eq!(bounds(&layout, "n0"), bounds(&next.after, "n0"));
}

#[test]
fn a_new_motion_peak_rechecks_a_detour_even_with_the_same_resting_pose() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = scene_support::prepared_with(
        &mut scene,
        &mut budget,
        &before,
        motion_graph("Cache lookup output", "circle"),
        SurfaceGeometry::Inline { width: 2400.0 },
        &mut Proportional,
    );
    let moving = scene_support::prepared_with(
        &mut scene,
        &mut budget,
        &first.after,
        near_limit_motion(),
        SurfaceGeometry::Inline { width: 360.0 },
        &mut Proportional,
    );
    let edge = moving.after.handle(&id("e1")).expect("cross-group arrow");
    let bounds = |layout: &LayoutState| {
        layout
            .items()
            .into_iter()
            .find(|item| item.handle == edge)
            .expect("retained arrow")
            .bounds
    };
    assert!(bounds(&first.after).max().x + 18_702.0 > 20_000.0);
    let straight = bounds(&moving.after);
    assert_eq!(
        [straight.origin.x.to_bits(), straight.size.x.to_bits()],
        [1196.0_f32.to_bits(), 8.0_f32.to_bits()],
        "the detour gives way to the ordinary stroke so the motion fits"
    );
}

#[test]
fn a_motion_peak_restores_a_labelled_arrow_as_one_item() {
    const PEAK: f32 = 18_716.0;
    let graph = |opacity| {
        json!({"id":"graph","put":[
            {"diagram":{"id":"g","dir":"down"}},
            {"diagram":{"id":"h","in":"g"}},
            {"node":{"id":"n0","label":"Cache lookup","in":"g","shape":"circle","opacity":opacity}},
            {"node":{"id":"n1","label":"Notify the owner","in":"g"}},
            {"node":{"id":"n2","label":"Check","in":"h"}},
            {"edge":{"id":"e0","from":"n0","to":"n1","in":"g"}},
            {"edge":{"id":"e1","from":"n1","to":"n2","in":"g","label":"x"}},
            {"edge":{"id":"e6","from":"n2","to":"n0","in":"g"}}
        ]})
    };
    let initial = |scene: &mut SceneState, budget: &mut GlobalBudget, opacity| {
        scene_support::prepared_with(
            scene,
            budget,
            &LayoutState::new(scene),
            graph(opacity),
            SurfaceGeometry::Inline { width: 2400.0 },
            &mut Proportional,
        )
    };
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let first = initial(&mut scene, &mut budget, 1);
    let ordinary = initial(
        &mut named_scene("ordinary"),
        &mut GlobalBudget::default(),
        0,
    );
    let edge = |layout: &LayoutState| {
        let handle = layout.handle(&id("e1")).expect("labelled arrow");
        layout
            .items()
            .into_iter()
            .find(|item| item.handle == handle)
            .expect("whole arrow item")
    };
    let ordinary = edge(&ordinary.after);
    let detoured = edge(&first.after);
    let Prim::Rect { rect: chip, .. } = ordinary.primitives[2] else {
        panic!("ordinary label chip");
    };
    let Prim::Rect {
        rect: moved_chip, ..
    } = detoured.primitives[2]
    else {
        panic!("detoured label chip");
    };
    let Prim::Line { points, .. } = &detoured.primitives[0] else {
        panic!("detoured stroke");
    };
    assert_ne!(ordinary.primitives[0], detoured.primitives[0]);
    assert_ne!(chip, moved_chip);
    assert!(points.iter().all(|p| p.x + PEAK < 20_000.0));
    assert!(moved_chip.max().x + PEAK > 20_000.0);
    let moving = scene_support::prepared_with(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"move","put":[
            {"anim":{"target":"g","track":"pos","keys":[[0,[0,0]],[400,[PEAK,0]],[800,[0,0]]]}}
        ]}),
        SurfaceGeometry::Inline { width: 360.0 },
        &mut Proportional,
    );
    assert_eq!(edge(&moving.after), ordinary);
    assert_eq!(
        moving
            .display
            .items
            .iter()
            .find(|item| item.handle == ordinary.handle),
        Some(&ordinary),
    );
}

#[test]
fn a_blocked_sibling_bow_retries_from_the_ordinary_stroke() {
    let Record::Begin(begin) =
        parse_record(br#"{"begin":{"v":1,"scene":"fallback","surface":"overlay","alt":""}}"#)
            .expect("overlay header")
    else {
        panic!("begin fixture");
    };
    let mut scene = SceneState::begin(begin).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = scene_support::prepared_with(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"graph","put":[
            {"diagram":{"id":"g","dir":"right"}},
            {"diagram":{"id":"h","in":"g"}},
            {"node":{"id":"n0","label":"Start","in":"g"}},
            {"node":{"id":"n1","label":"Is it ready?","in":"g"}},
            {"node":{"id":"n2","label":"Collect data","in":"h"}},
            {"node":{"id":"n3","label":"DB","in":"h"}},
            {"node":{"id":"n4","label":"Cache lookup","in":"h"}},
            {"node":{"id":"n5","label":"Start","in":"h"}},
            {"node":{"id":"n6","label":"Ship it","in":"g"}},
            {"node":{"id":"n7","label":"Ship it","in":"g"}},
            {"edge":{"id":"e0","from":"n0","to":"n1","in":"g"}},
            {"edge":{"id":"e1","from":"n0","to":"n2","in":"g"}},
            {"edge":{"id":"e2","from":"n1","to":"n3","in":"g"}},
            {"edge":{"id":"e3","from":"n3","to":"n4","in":"h"}},
            {"edge":{"id":"e4","from":"n3","to":"n5","in":"h","label":"sends data to"}},
            {"edge":{"id":"e5","from":"n4","to":"n6","in":"g"}},
            {"edge":{"id":"e6","from":"n6","to":"n7","in":"g"}},
            {"edge":{"id":"skip","from":"n0","to":"n6","in":"g"}},
            {"edge":{"id":"e8","from":"n0","to":"n4","in":"g"}}
        ]}),
        SurfaceGeometry::default(),
        &mut Proportional,
    );
    let handle = prepared.after.handle(&id("skip")).expect("skip");
    let stroke = |layout: &LayoutState| {
        let mut frame = Frame::new();
        SceneView::new(layout, 0)
            .frame(u64::MAX, &mut frame)
            .expect("resting drawing");
        let edge = frame
            .items()
            .iter()
            .find(|item| item.handle == handle)
            .expect("edge item");
        let Prim::Line { points, .. } = &edge.primitives[0] else {
            panic!("stroke fixture");
        };
        points
            .iter()
            .map(|&p| edge.transform.point(p))
            .collect::<Vec<_>>()
    };
    let points = stroke(&prepared.after);
    let from = bounds(&prepared.after, "n0");
    let to = bounds(&prepared.after, "n6");
    let start = points[0];
    let end = points[points.len() - 1];
    assert!((start.x - from.max().x).abs() < 0.001);
    assert!((end.x - to.origin.x).abs() < 0.001);
    let sibling = bounds(&prepared.after, "n1");
    assert!(sibling.origin.y < start.y && start.y < sibling.max().y);
    let unrelated = bounds(&prepared.after, "n4");
    assert!(unrelated.max().y < start.y);
    assert!(
        points.iter().all(|point| (point.y - start.y).abs() < 0.001),
        "when neither lane is clear, the stroke stays flat at its ports"
    );
    let moved = picture(
        &mut scene,
        &mut budget,
        &prepared.after,
        json!({"id":"open-lane","put":[{"anim":{"target":"n5","track":"y","keys":[[0,70]]}}]}),
    );
    let points = stroke(&moved.after);
    assert_eq!(points.first(), Some(&start));
    assert_eq!(points.last(), Some(&end));
    let middle = points[points.len() / 2];
    assert!(middle.y > bounds(&moved.after, "n3").max().y);
    assert!((middle.y - start.y) <= 72.0);
}

#[test]
fn a_diagram_can_rank_48_direct_nodes_alongside_child_clusters() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut put = vec![json!({"diagram":{"id":"outer"}})];
    put.extend((0..48).map(|index| {
        json!({"node":{
            "id":format!("n{index}"),"in":"outer","label":"N"
        }})
    }));
    for group in ["left", "right"] {
        put.push(json!({"diagram":{"id":group,"in":"outer"}}));
        put.push(json!({"node":{"id":format!("{group}node"),"in":group,"label":"N"}}));
    }
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"node-caps","put":put}),
    );
    assert_eq!(scene.usage().objects, 53);
    assert_eq!(prepared.after.items().len(), 53);
    let members: Vec<_> = (0..48)
        .map(|index| bounds(&prepared.after, &format!("n{index}")))
        .chain(["left", "right"].map(|name| bounds(&prepared.after, name)))
        .collect();
    for (index, member) in members.iter().enumerate() {
        for other in &members[index + 1..] {
            assert!(
                !member.intersects(*other),
                "ranked members must not overlap"
            );
        }
    }
    rejected(
        &scene,
        &budget,
        json!({"id":"node49","put":[{"node":{"id":"extra","in":"outer","label":"N"}}]}),
        ErrorCode::OverBudget(Budget::DiagramNodes),
    );
}

/// A step of `count` texts, which charge no path segments.
fn texts(count: usize) -> Value {
    let put: Vec<_> = (0..count)
        .map(|n| json!({"text":{"id":format!("t{n:x}"),"at":[0,0],"text":"T"}}))
        .collect();
    json!({"id":"caps","put":put})
}

#[test]
fn compound_cap_fixtures_share_the_global_object_budget() {
    for fixture in [fixtures::Fixture::Local, fixtures::Fixture::CrossGroup] {
        let mut budget = GlobalBudget::default();
        let mut retained = Vec::new();
        // Edge halos double every edge's segments, so a second pair of capped diagrams would
        // pass the path-segment cap before the object cap: the other two scenes are text.
        let scenes = [(600, true), (600, false), (150, true), (150, false)];
        for (index, (count, compound)) in scenes.into_iter().enumerate() {
            let mut scene = named_scene(&format!("caps{index}"));
            let before = LayoutState::new(&scene);
            let step = if compound {
                fixtures::capped_step(count, fixture)
            } else {
                texts(count)
            };
            let prepared = picture(&mut scene, &mut budget, &before, step);
            assert_eq!(scene.usage().objects, count);
            assert_eq!(prepared.after.items().len(), count);
            if compound && count == 600 && matches!(fixture, fixtures::Fixture::CrossGroup) {
                let items = prepared.after.items();
                let root = prepared.after.handle(&id("g0")).expect("root");
                assert_eq!(
                    items
                        .iter()
                        .find(|item| item.handle == root)
                        .expect("root item")
                        .transform
                        .0[0]
                        .to_bits(),
                    0.8_f32.to_bits()
                );
                let clusters = ["g1", "ge", "gf", "g10"].map(|name| {
                    let handle = prepared.after.handle(&id(name)).expect("cluster");
                    let item = items
                        .iter()
                        .find(|item| item.handle == handle)
                        .expect("cluster item");
                    assert_eq!(item.parent, Some(root));
                    item.transform.bounds(item.bounds)
                });
                for pair in clusters.windows(2) {
                    assert_eq!(
                        pair[1].origin.y.to_bits(),
                        (pair[0].max().y + 104.0).to_bits()
                    );
                    assert_eq!(pair[1].center().x.to_bits(), pair[0].center().x.to_bits());
                }
                for index in 0..96 {
                    let handle = prepared
                        .after
                        .handle(&id(&format!("x{:x}", 288 + index)))
                        .expect("cross edge handle");
                    let edge = items
                        .iter()
                        .find(|item| item.handle == handle)
                        .expect("cross edge item");
                    assert_eq!(edge.parent, prepared.after.handle(&id("g0")));
                    assert!(
                        edge.primitives
                            .iter()
                            .any(|primitive| matches!(primitive, Prim::Line { closed: false, .. })),
                        "cross edge {index} has a routed path"
                    );
                }
            }
            retained.push((scene, prepared));
        }
        assert_eq!(budget.usage().scenes, 4);
        assert_eq!(budget.usage().objects, 1500);
        assert_eq!(retained.len(), 4);
        rejected(
            &retained[2].0,
            &budget,
            json!({"id":"overflow","put":[{"line":{"id":"extra","from":[0,0],"to":[1,1]}}]}),
            ErrorCode::OverBudget(Budget::LiveObjects),
        );
        if matches!(fixture, fixtures::Fixture::CrossGroup) {
            let chain = growing_chain(fixture);
            let sources: Vec<_> = std::iter::once(&chain)
                .chain(retained.iter().skip(1).map(|(scene, _)| scene))
                .map(|scene| (scene.header(), scene.recovery_log()))
                .collect();
            let (results, recovered_budget) = recover_all(
                &sources,
                SurfaceGeometry::default(),
                &Arc::new(Theme::default()),
                &mut Measure,
                &AtomicBool::new(false),
                None,
            );
            let recovered: Vec<_> = results
                .into_iter()
                .map(|result| {
                    let (scene, layout) = result.expect("recovered capped view");
                    (scene.revision(), layout.items().len())
                })
                .collect();
            assert_eq!(recovered, [(64, 600), (1, 600), (1, 150), (1, 150)]);
            assert_eq!(recovered_budget.usage().objects, 1500);
        }
    }
}

#[test]
fn the_97th_outer_owned_edge_is_rejected_without_charging_the_budget() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut put = vec![
        json!({"diagram":{"id":"outer"}}),
        json!({"diagram":{"id":"left","in":"outer"}}),
        json!({"diagram":{"id":"right","in":"outer"}}),
        json!({"node":{"id":"a","in":"left","label":"A"}}),
        json!({"node":{"id":"b","in":"right","label":"B"}}),
    ];
    put.extend((0..96).map(|index| {
        json!({"edge":{
            "id":format!("e{index}"),"in":"outer","from":"a","to":"b"
        }})
    }));
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"edges","put":put}),
    );
    assert_rect(bounds(&prepared.after, "left"), [140.0, 32.0], [80.0, 40.0]);
    assert_rect(
        bounds(&prepared.after, "right"),
        [140.0, 176.0],
        [80.0, 40.0],
    );
    rejected(
        &scene,
        &budget,
        json!({"id":"edge97","put":[{"edge":{
            "id":"extra","in":"outer","from":"a","to":"b"
        }}]}),
        ErrorCode::OverBudget(Budget::DiagramEdges),
    );
}

#[test]
fn a_new_cluster_takes_a_free_slot_without_moving_earlier_nodes() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"first","put":[
            {"diagram":{"id":"outer","dir":"right"}},
            {"diagram":{"id":"left","in":"outer"}},
            {"node":{"id":"a","in":"left","label":"A"}},
            {"node":{"id":"b","in":"left","label":"B"}},
            {"edge":{"id":"ab","in":"left","from":"a","to":"b"}}
        ]}),
    );
    let a = bounds(&first.after, "a");
    let b = bounds(&first.after, "b");
    let second = picture(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"second","put":[
            {"diagram":{"id":"right","in":"outer"}},
            {"node":{"id":"c","in":"right","label":"C"}}
        ]}),
    );
    assert_eq!(bounds(&second.after, "a"), a);
    assert_eq!(bounds(&second.after, "b"), b);
    assert_eq!(bounds(&second.after, "left"), bounds(&first.after, "left"));
    assert_eq!(
        bounds(&second.after, "right").origin.y.to_bits(),
        (bounds(&second.after, "left").max().y + 62.0).to_bits()
    );
}

#[test]
fn removing_a_cluster_node_releases_its_bound_before_a_sibling_is_added() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"first","put":[
            {"diagram":{"id":"outer","box":[0,0,264,1000]}},
            {"diagram":{"id":"left","in":"outer","dir":"right"}},
            {"node":{"id":"a","in":"left","label":"A"}},
            {"node":{"id":"b","in":"left","label":"B"}},
            {"edge":{"id":"ab","in":"left","from":"a","to":"b"}}
        ]}),
    );
    assert_rect(bounds(&first.after, "left"), [16.0, 32.0], [232.0, 40.0]);
    let removed = picture(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"remove","remove":["ab","b"]}),
    );
    assert_rect(bounds(&removed.after, "left"), [16.0, 32.0], [80.0, 40.0]);
    let added = picture(
        &mut scene,
        &mut budget,
        &removed.after,
        json!({"id":"sibling","put":[
            {"diagram":{"id":"right","in":"outer"}},
            {"node":{"id":"c","in":"right","label":"C"}}
        ]}),
    );
    assert_rect(bounds(&added.after, "a"), [16.0, 32.0], [80.0, 40.0]);
    assert_rect(bounds(&added.after, "left"), [16.0, 32.0], [80.0, 40.0]);
    assert_rect(bounds(&added.after, "right"), [158.0, 32.0], [80.0, 40.0]);
    assert_rect(bounds(&added.after, "c"), [158.0, 32.0], [80.0, 40.0]);
}

#[test]
fn a_new_diagram_prepares_when_the_step_removes_an_edge_that_ranked_clusters() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"first","put":[
            {"diagram":{"id":"outer","box":[0,0,1000,1000]}},
            {"diagram":{"id":"left","in":"outer"}},
            {"diagram":{"id":"right","in":"outer"}},
            {"node":{"id":"a","in":"left","label":"A"}},
            {"node":{"id":"b","in":"right","label":"B"}},
            {"edge":{"id":"ab","in":"outer","from":"a","to":"b"}}
        ]}),
    );
    assert_rect(bounds(&first.after, "left"), [460.0, 32.0], [80.0, 40.0]);
    assert_rect(bounds(&first.after, "right"), [460.0, 176.0], [80.0, 40.0]);
    let second = picture(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"second","remove":["ab"],"put":[
            {"diagram":{"id":"new","in":"outer"}},
            {"node":{"id":"c","in":"new","label":"C"}}
        ]}),
    );
    assert!(
        second
            .after
            .bounds(&id("ab"))
            .expect("safe bounds")
            .is_none()
    );
    assert_rect(bounds(&second.after, "a"), [460.0, 32.0], [80.0, 40.0]);
    assert_rect(bounds(&second.after, "b"), [460.0, 176.0], [80.0, 40.0]);
    assert_rect(bounds(&second.after, "new"), [32.0, 32.0], [80.0, 40.0]);
    assert_rect(bounds(&second.after, "c"), [32.0, 32.0], [80.0, 40.0]);
}

#[test]
fn changing_a_clusters_colour_keeps_its_measured_size_for_new_siblings() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"first","put":[
            {"diagram":{"id":"outer","dir":"right"}},
            {"diagram":{"id":"cluster","in":"outer"}},
            {"node":{"id":"a","in":"cluster","label":"A"}},
            {"node":{"id":"b","in":"cluster","label":"B"}},
            {"edge":{"id":"ab","in":"cluster","from":"a","to":"b"}}
        ]}),
    );
    let cluster = bounds(&first.after, "cluster");
    let second = picture(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"second","set":[{"target":"cluster","color":"#abcdef"}],"put":[
            {"node":{"id":"sibling","in":"outer","label":"Sibling"}}
        ]}),
    );
    assert_eq!(bounds(&second.after, "cluster"), cluster);
    assert_eq!(
        bounds(&second.after, "sibling").origin.y.to_bits(),
        (cluster.max().y + 46.0).to_bits()
    );
}

#[test]
fn dropping_a_cluster_ancestor_preserves_world_bounds_and_recovery() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"cluster","put":[
            {"diagram":{"id":"outer"}},
            {"diagram":{"id":"inner","in":"outer"}},
            {"node":{"id":"a","in":"inner","label":"A"}},
            {"node":{"id":"b","in":"inner","label":"B"}},
            {"edge":{"id":"edge","in":"inner","from":"a","to":"b"}},
            {"anim":{"target":"outer","track":"x","keys":[[0,50]]}}
        ]}),
    );
    let survivors = ["inner", "a", "b", "edge"];
    let expected = survivors.map(|name| bounds(&prepared.after, name));
    let revealed = survivors.map(|name| prepared.after.handle(&id(name)).expect("survivor"));
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(revealed.to_vec()).expect("bounded cut"),
            },
            &mut budget,
        )
        .expect("ordered cut");
    let detached = prepared.after.cut(&scene).expect("detached cluster");
    let (_, recovered) = recover(
        scene.header().clone(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("recovered cluster");
    for layout in [&detached, &recovered] {
        assert_eq!(layout.items().len(), 4);
        assert_eq!(layout.handle(&id("outer")), None);
        for ((name, expected), handle) in survivors.into_iter().zip(expected).zip(revealed) {
            assert_eq!(bounds(layout, name), expected);
            assert_eq!(layout.handle(&id(name)), Some(handle));
        }
    }
}

#[test]
#[ignore = "release CPU timing on a quiet machine with no concurrent builds"]
fn prepare_four_views_at_caps() {
    use std::{hint::black_box, time::Instant};

    for fixture in [fixtures::Fixture::Local, fixtures::Fixture::CrossGroup] {
        let mut samples = Vec::with_capacity(64);
        for iteration in 0..69 {
            let mut budget = GlobalBudget::default();
            let mut inputs = Vec::with_capacity(4);
            let mut scenes = Vec::with_capacity(4);
            for (index, count) in [600, 600, 150, 150].into_iter().enumerate() {
                let mut scene = named_scene(&format!("caps{index}"));
                let before = LayoutState::new(&scene);
                let bytes =
                    serde_json::to_vec(&json!({"step":fixtures::capped_step(count, fixture)}))
                        .expect("step JSON");
                let Record::Step(step) = parse_record(&bytes).expect("typed step") else {
                    panic!("step fixture");
                };
                let Admission::New(candidate) = scene.admit(&step, &budget).expect("cap admission")
                else {
                    panic!("new step");
                };
                let committed = scene
                    .commit(candidate, &mut budget)
                    .expect("fresh admission");
                inputs.push(
                    PrepareInput::new(
                        committed.preparation,
                        before,
                        SurfaceGeometry::default(),
                        Arc::new(Theme::default()),
                    )
                    .expect("initial picture"),
                );
                scenes.push(scene);
            }
            assert_eq!(budget.usage().objects, 1500);
            let mut outputs = Vec::with_capacity(4);
            let cancel = AtomicBool::new(false);
            let start = Instant::now();
            for input in inputs {
                outputs
                    .push(prepare(black_box(input), &mut Measure, &cancel).expect("cap picture"));
            }
            let elapsed = start.elapsed().as_secs_f64() * 1e6;
            assert_eq!(
                outputs
                    .iter()
                    .map(|step| step.after.items().len())
                    .sum::<usize>(),
                1500
            );
            assert_eq!(scenes.len(), 4);
            if iteration >= 5 {
                samples.push(elapsed);
            }
        }
        let mut sorted = samples.clone();
        sorted.sort_by(f64::total_cmp);
        println!(
            "workload={} samples=64 p50_us={} p95_us={} p99_us={} max_us={}",
            if matches!(fixture, fixtures::Fixture::CrossGroup) {
                "compound-cross-at-caps"
            } else {
                "compound-control-at-caps"
            },
            sorted[31],
            sorted[60],
            sorted[63],
            sorted[63]
        );
        for (index, sample) in samples.into_iter().enumerate() {
            println!("sample {index} {sample:.3}");
        }
    }
}

fn committed_scene(name: &str, steps: impl IntoIterator<Item = Value>) -> SceneState {
    let mut scene = named_scene(name);
    let mut budget = GlobalBudget::default();
    for value in steps {
        let bytes = serde_json::to_vec(&json!({"step":value})).expect("step JSON");
        assert!(
            bytes.len() <= kumochi_scene::limits::MAX_RECORD_BYTES,
            "fixture fits the record byte cap"
        );
        let Record::Step(step) = parse_record(&bytes).expect("typed step") else {
            panic!("step fixture");
        };
        let Admission::New(candidate) = scene.admit(&step, &budget).expect("admitted step") else {
            panic!("new step");
        };
        scene
            .commit(candidate, &mut budget)
            .expect("fresh admission");
    }
    scene
}

/// The 14-diagram chain fixture, grown one batch per step through a 64-step history.
fn growing_chain(fixture: fixtures::Fixture) -> SceneState {
    let step = fixtures::capped_step(600, fixture);
    let put = step["put"].as_array().expect("fixture put list");
    committed_scene(
        "chain",
        (0..64).map(|batch| {
            let batch_put = &put[batch * put.len() / 64..(batch + 1) * put.len() / 64];
            json!({"id":format!("b{batch}"),"put":batch_put})
        }),
    )
}

/// 600 objects: a root, 17 clusters of 17 single-node clusters each, and four lines.
fn many_clusters() -> Value {
    let mut put = vec![json!({"diagram":{"id":"r","dir":"down"}})];
    for group in 0..17 {
        let owner = format!("m{group:x}");
        put.push(json!({"diagram":{"id":owner,"in":"r","dir":"right"}}));
        for member in 0..17 {
            let index = group * 17 + member;
            let cluster = format!("c{index:x}");
            put.push(json!({"diagram":{"id":cluster,"in":owner}}));
            put.push(json!({"node":{"id":format!("n{index:x}"),"in":cluster,"label":"N"}}));
        }
    }
    for index in 0..4 {
        put.push(json!({"line":{"id":format!("p{index}"),"from":[0,0],"to":[1,1]}}));
    }
    assert_eq!(put.len(), 600, "fixture reaches the object cap");
    json!({"id":"clusters","put":put})
}

#[test]
#[ignore = "release CPU timing on a quiet machine with no concurrent builds"]
fn recover_at_the_caps() {
    use std::{hint::black_box, time::Instant};

    let chain = growing_chain(fixtures::Fixture::Local);
    let cross = growing_chain(fixtures::Fixture::CrossGroup);
    let clusters = committed_scene("clusters", [many_clusters()]);
    let small_local = committed_scene(
        "small-local",
        [fixtures::capped_step(150, fixtures::Fixture::Local)],
    );
    let small_cross = committed_scene(
        "small-cross",
        [fixtures::capped_step(150, fixtures::Fixture::CrossGroup)],
    );
    assert_eq!((chain.revision(), cross.revision()), (64, 64));
    let theme = Arc::new(Theme::default());
    let cancel = AtomicBool::new(false);
    for (workload, scenes, objects) in [
        ("recover-growing-chain-control", vec![&chain], 600),
        ("recover-growing-chain-cross", vec![&cross], 600),
        ("recover-many-clusters", vec![&clusters], 600),
        (
            "recover-batch-chain-and-clusters",
            vec![&chain, &clusters],
            1200,
        ),
        (
            "recover-four-scenes-global-cap",
            vec![&chain, &clusters, &small_local, &small_cross],
            1500,
        ),
    ] {
        let sources: Vec<_> = scenes
            .iter()
            .map(|scene| (scene.header(), scene.recovery_log()))
            .collect();
        let mut samples = Vec::with_capacity(16);
        let mut retained = 0_usize;
        for iteration in 0..19 {
            let start = Instant::now();
            let (results, global) = recover_all(
                black_box(&sources),
                SurfaceGeometry::default(),
                &theme,
                &mut Measure,
                &cancel,
                None,
            );
            let elapsed = start.elapsed().as_secs_f64() * 1e3;
            assert_eq!(global.usage().objects, objects);
            retained = results
                .iter()
                .map(|result| {
                    let (_, layout) = result.as_ref().expect("recovered at the caps");
                    layout.resident_bytes()
                })
                .sum();
            if iteration >= 3 {
                samples.push(elapsed);
            }
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "workload={workload} samples=16 warmups=3 p50_ms={:.3} max_ms={:.3} resident_bytes={retained}; fixed text measurement, no shaping",
            samples[8], samples[15]
        );
    }
}
