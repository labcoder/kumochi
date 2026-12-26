//! Literal geometry for alignment, initial fitting and incremental diagram views.
use kumochi_scene::{
    GlobalBudget, StopCut,
    display::{Item, Prim, TextMeasure, WideMeasure},
    geom::{Affine, Rect, Vec2},
    layout::{LayoutState, SurfaceGeometry},
    record::Align,
    text::Bounded,
};
use serde_json::json;

#[path = "support/scene.rs"]
mod scene_support;
use scene_support::{id, new_scene, prepared, prepared_on};

fn item(layout: &LayoutState, name: &str) -> Item {
    let handle = layout.handle(&id(name)).expect("prepared handle");
    layout
        .items()
        .into_iter()
        .find(|item| item.handle == handle)
        .expect("prepared item")
}

fn bounds(layout: &LayoutState, name: &str) -> Rect {
    layout
        .bounds(&id(name))
        .expect("valid world bounds")
        .expect("prepared bounds")
}

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.001, "{actual} vs {expected}");
}

fn ink(item: &Item, label: &str, measure: &mut impl TextMeasure) -> Rect {
    item.primitives
        .iter()
        .find_map(|p| match p {
            Prim::Text {
                origin,
                text,
                style,
                max_width,
                align,
                color,
            } if text.as_str() == label && color.opacity > 0.0 => {
                let [w, h] = measure
                    .measure(label, *style, *max_width)
                    .expect("measured ink");
                let spare = max_width.unwrap_or(w) - w;
                let x = match align {
                    Align::Left => 0.0,
                    Align::Center => spare * 0.5,
                    Align::Right => spare,
                };
                Some(Rect {
                    origin: *origin + Vec2::new(x, 0.0),
                    size: Vec2::new(w, h),
                })
            }
            _ => None,
        })
        .expect("painted label")
}

#[test]
fn a_titled_group_frames_its_title_band_and_member_with_eight_pixel_padding() {
    let mut scene = new_scene("group_frame");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"frame","put":[
            {"diagram":{"id":"diagram"}},
            {"mermaid":{"in":"diagram","src":"flowchart TB\nsubgraph g[Group]\nA\nend\n"}}
        ]}),
    );
    let world = &picture.after;
    let group = item(world, "g");
    let (frame, radius, paint, width) = group
        .primitives
        .iter()
        .find_map(|p| match p {
            Prim::Rect {
                rect,
                radius,
                fill: None,
                border: Some((paint, width)),
            } => Some((*rect, *radius, *paint, *width)),
            _ => None,
        })
        .expect("unfilled group outline");
    assert!(radius > 0.0);
    assert_eq!(
        (paint, width),
        (kumochi_scene::theme::Theme::default().line.into(), 1.0)
    );
    let title = ink(&group, "Group", &mut scene_support::Measure);
    let frame_world = bounds(world, "g");
    let title_world = title.origin + frame_world.origin - frame.origin;
    let member = bounds(world, "A");
    near(title_world.y - frame_world.origin.y, 8.0);
    near(title_world.x + title.size.x * 0.5, frame_world.center().x);
    near(member.origin.x - frame_world.origin.x, 8.0);
    near(frame_world.max().x - member.max().x, 8.0);
    near(frame_world.max().y - member.max().y, 8.0);
    near(member.origin.y - (title_world.y + title.size.y), 16.0);
    assert_eq!(group.bounds, frame);
}

fn labelled_pair(labels: [&str; 2]) -> serde_json::Value {
    json!({"id":"labels","put":[
        {"diagram":{"id":"diagram","dir":"right","box":[0,0,360,300]}},
        {"node":{"id":"a","in":"diagram","label":"A"}},
        {"node":{"id":"b","in":"diagram","label":"B"}},
        {"edge":{"id":"e1","in":"diagram","from":"a","to":"b","label":labels[0]}},
        {"edge":{"id":"e2","in":"diagram","from":"a","to":"b","label":labels[1]}}
    ]})
}

fn chip(layout: &LayoutState, handle: kumochi_scene::Handle) -> Rect {
    let items = layout.items();
    let item = items
        .iter()
        .find(|item| item.handle == handle)
        .expect("edge item");
    item.primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("label chip")
}

#[test]
fn an_edge_label_chip_has_four_by_two_pixel_padding() {
    let mut scene = new_scene("label_chip");
    let before = LayoutState::new(&scene);
    let mut value = labelled_pair(["abc", "x"]);
    value["put"].as_array_mut().expect("put").pop();
    let picture = prepared(&mut scene, &mut GlobalBudget::default(), &before, value);
    let handle = scene.handle(&id("e1")).expect("edge");
    assert_eq!(
        chip(&picture.after, handle),
        Rect {
            origin: Vec2::new(164.0, 29.0),
            size: Vec2::new(32.0, 14.0)
        }
    );
    let items = picture.after.items();
    let item = items
        .iter()
        .find(|item| item.handle == handle)
        .expect("edge item");
    assert!(
        matches!(&item.primitives[2], Prim::Rect { radius: 4.0, fill: Some(fill), border: None, .. }
        if *fill == kumochi_scene::theme::Theme::default().surface.into())
    );
    assert!(
        matches!(&item.primitives[3], Prim::Text { origin, max_width: Some(180.0), .. }
        if *origin == Vec2::new(90.0, 31.0))
    );
}

#[test]
fn colliding_labels_nudge_along_the_curve_and_recenter_after_removal() {
    let mut scene = new_scene("label_nudge");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut value = labelled_pair(["x", "y"]);
    value["put"][4]["edge"]["in"] = json!("other");
    value["put"][4]["edge"]["from"] = json!("c");
    value["put"][4]["edge"]["to"] = json!("d");
    value["put"].as_array_mut().expect("put").extend([
        json!({"diagram":{"id":"other","dir":"right","box":[0,0,360,300]}}),
        json!({"node":{"id":"c","in":"other","label":"C"}}),
        json!({"node":{"id":"d","in":"other","label":"D"}}),
    ]);
    let picture = prepared(&mut scene, &mut budget, &before, value);
    let first = scene.handle(&id("e1")).expect("first edge");
    let second = scene.handle(&id("e2")).expect("second edge");
    let items = picture.after.items();
    let item = items
        .iter()
        .find(|item| item.handle == second)
        .expect("second item");
    let origin = item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Text { origin, .. } => Some(*origin),
            _ => None,
        })
        .expect("second label");
    assert_eq!(origin, Vec2::new(69.75, 31.0));
    assert_eq!(
        chip(&picture.after, first),
        Rect {
            origin: Vec2::new(172.0, 29.0),
            size: Vec2::new(16.0, 14.0)
        }
    );
    assert_eq!(
        chip(&picture.after, second),
        Rect {
            origin: Vec2::new(151.75, 29.0),
            size: Vec2::new(16.0, 14.0)
        }
    );
    let updated = prepared(
        &mut scene,
        &mut budget,
        &picture.after,
        json!({"id":"color","set":[{"target":"e2","color":"red"}]}),
    );
    assert_eq!(chip(&updated.after, second), chip(&picture.after, second));
    let removed = prepared(
        &mut scene,
        &mut budget,
        &updated.after,
        json!({"id":"remove","remove":["e1"]}),
    );
    assert_eq!(
        chip(&removed.after, second),
        Rect {
            origin: Vec2::new(172.0, 29.0),
            size: Vec2::new(16.0, 14.0)
        }
    );
}

#[test]
fn a_label_with_no_free_sample_on_its_line_goes_beside_it() {
    let mut scene = new_scene("full_edge");
    let before = LayoutState::new(&scene);
    let mut value = labelled_pair(["abcdefghijklmnopqrstuvwx", "abcdefghijklmnopqrstuvwx"]);
    value["put"][2]["node"]["label"] = json!("abcdefghijklmnopqrstuvwx");
    for index in [3, 4] {
        value["put"][index]["edge"]["to"] = json!("a");
    }
    value["put"][4]["edge"]["in"] = json!("overlap");
    value["put"][4]["edge"]["from"] = json!("c");
    value["put"][4]["edge"]["to"] = json!("c");
    value["put"].as_array_mut().expect("put").extend([
        json!({"anim":{"target":"b","track":"pos","keys":[[0,[0,-30]]]}}),
        json!({"diagram":{"id":"overlap","dir":"right","box":[0,0,360,300]}}),
        json!({"node":{"id":"c","in":"overlap","label":"A"}}),
    ]);
    let picture = prepared(&mut scene, &mut GlobalBudget::default(), &before, value);
    let [first, second] =
        ["e1", "e2"].map(|name| chip(&picture.after, scene.handle(&id(name)).expect("edge")));
    assert!(!second.intersects(first), "{second:?} covers {first:?}");
    for name in ["a", "b", "c"] {
        let node = bounds(&picture.after, name);
        assert!(
            !first.intersects(node) && !second.intersects(node),
            "{name}"
        );
    }
}

#[test]
fn edge_label_chips_paint_after_every_edge_stroke() {
    use kumochi_scene::motion::{Frame, SceneView};
    let mut scene = new_scene("chip_layers");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        labelled_pair(["x", "y"]),
    );
    let mut view = SceneView::new(&before, scene.activated());
    let mut frame = Frame::new();
    view.activate(picture, 0, 800, &mut frame)
        .expect("activate");
    view.frame(u64::MAX, &mut frame).expect("settled frame");
    let kinds: Vec<_> = frame
        .paint_items()
        .flat_map(|(_, _, primitives)| primitives)
        .map(|primitive| match primitive {
            Prim::Rect { .. } => "rect",
            Prim::Text { .. } => "text",
            Prim::Line { .. } => "line",
            Prim::Fill { .. } => "fill",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "rect", "text", "rect", "text", "line", "fill", "line", "fill", "rect", "text", "rect",
            "text"
        ]
    );
    assert_eq!(frame.items().len(), 4);
}

#[test]
fn a_chip_follows_the_bow_over_a_skipped_node() {
    let mut scene = new_scene("chip_node");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"skip","put":[
            {"diagram":{"id":"diagram","dir":"right","box":[0,0,600,300]}},
            {"node":{"id":"a","in":"diagram","label":"A"}},
            {"node":{"id":"b","in":"diagram","label":"B"}},
            {"node":{"id":"c","in":"diagram","label":"C"}},
            {"edge":{"id":"ab","in":"diagram","from":"a","to":"b"}},
            {"edge":{"id":"bc","in":"diagram","from":"b","to":"c"}},
            {"edge":{"id":"skip","in":"diagram","from":"a","to":"c","label":"x"}}
        ]}),
    );
    let handle = scene.handle(&id("skip")).expect("skip edge");
    assert_eq!(
        chip(&picture.after, handle),
        Rect {
            origin: Vec2::new(292.0, -3.0),
            size: Vec2::new(16.0, 14.0)
        }
    );
    let items = picture.after.items();
    let item = items
        .iter()
        .find(|item| item.handle == handle)
        .expect("skip item");
    let Prim::Line { points, .. } = &item.primitives[0] else {
        panic!("curve")
    };
    assert_eq!(points[8], Vec2::new(300.0, 4.0));
}

#[test]
fn labelled_skipped_ranks_leave_room_for_separate_chips() {
    let mut scene = new_scene("skip_labels");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"skip","put":[
            {"diagram":{"id":"diagram","dir":"right","box":[0,0,600,300]}},
            {"node":{"id":"a","in":"diagram","label":"A"}},
            {"node":{"id":"b","in":"diagram","label":"B"}},
            {"node":{"id":"c","in":"diagram","label":"C"}},
            {"edge":{"id":"e1","in":"diagram","from":"a","to":"b","label":"x"}},
            {"edge":{"id":"e2","in":"diagram","from":"b","to":"c","label":"x"}},
            {"edge":{"id":"e3","in":"diagram","from":"a","to":"c","label":"shared"}}
        ]}),
    );
    assert_eq!(
        picture.after.bounds(&id("c")).expect("last rank"),
        Some(Rect {
            origin: Vec2::new(412.0, 16.0),
            size: Vec2::new(80.0, 40.0)
        })
    );
    for (name, x, y, width) in [
        ("e1", 216.0, 29.0, 16.0),
        ("e2", 368.0, 29.0, 16.0),
        ("e3", 272.0, -3.0, 56.0),
    ] {
        assert_eq!(
            chip(&picture.after, scene.handle(&id(name)).expect("edge")),
            Rect {
                origin: Vec2::new(x, y),
                size: Vec2::new(width, 14.0)
            }
        );
    }
}

struct Proportional;
impl TextMeasure for Proportional {
    fn measure(
        &mut self,
        text: &str,
        style: kumochi_scene::display::TextStyle,
        max_width: Option<f32>,
    ) -> Result<[f32; 2], kumochi_scene::display::MeasureError> {
        let width = f32::from(u16::try_from(text.chars().count()).expect("fixture text"))
            * 0.55
            * style.size;
        let limit = max_width.unwrap_or(width.max(1.0));
        Ok([
            width.min(limit),
            (width / limit).ceil().max(1.0) * style.size * 1.3,
        ])
    }
}

#[test]
fn a_request_and_response_keep_distinct_curves_past_a_skipped_rank() {
    let mut scene = new_scene("request_response");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let picture = scene_support::prepared_with(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"request_response","put":[
            {"diagram":{"id":"g","dir":"right"}},
            {"node":{"id":"n0","label":"Check","in":"g"}},
            {"node":{"id":"n1","label":"Store results in the archive","in":"g"}},
            {"node":{"id":"n2","label":"Browser","in":"g"}},
            {"node":{"id":"n3","label":"Check","in":"g"}},
            {"edge":{"id":"e0","from":"n0","to":"n1","in":"g"}},
            {"edge":{"id":"e1","from":"n1","to":"n2","in":"g"}},
            {"edge":{"id":"e2","from":"n1","to":"n3","in":"g"}},
            {"edge":{"id":"e3","from":"n0","to":"n2","in":"g","label":"request"}},
            {"edge":{"id":"e4","from":"n2","to":"n0","in":"g","label":"response"}}
        ]}),
        SurfaceGeometry::default(),
        &mut Proportional,
    );
    let request = item(&picture.after, "e3");
    let response = item(&picture.after, "e4");
    let (Prim::Line { points: a, .. }, Prim::Line { points: b, .. }) =
        (&request.primitives[0], &response.primitives[0])
    else {
        panic!("edge strokes");
    };
    assert_eq!(a.first(), b.last());
    assert_eq!(a.last(), b.first());
    let separation = a
        .iter()
        .zip(b.iter().rev())
        .map(|(a, b)| (a.x - b.x).hypot(a.y - b.y))
        .fold(0.0, f32::max);
    assert!(separation >= 4.0, "the strokes share a lane: {separation}");
    let obstacle = item(&picture.after, "n1").bounds;
    assert!(a[8].y < obstacle.origin.y);
    assert!(b[8].y > obstacle.max().y);
    for (edge, points, label) in [(&request, a, "request"), (&response, b, "response")] {
        let Prim::Fill { points: head, .. } = &edge.primitives[1] else {
            panic!("arrowhead");
        };
        assert_eq!(Some(&head[0]), points.last());
        let center = chip(&picture.after, edge.handle).center();
        let ink_center = ink(edge, label, &mut Proportional).center();
        near(center.x, points[8].x);
        near(center.y, points[8].y);
        near(ink_center.x, center.x);
        near(ink_center.y, center.y);
    }
    let next = scene_support::prepared_with(
        &mut scene,
        &mut budget,
        &picture.after,
        json!({"id":"caption","put":[{"text":{"id":"t","text":"Done","at":[0,0]}}]}),
        SurfaceGeometry::default(),
        &mut Proportional,
    );
    assert_eq!(next.display.items.len(), 1);
    assert_eq!(item(&next.after, "e3"), request);
    assert_eq!(item(&next.after, "e4"), response);
}

#[test]
fn a_return_keeps_its_clear_detour_when_it_cannot_have_a_separate_lane() {
    let mut scene = new_scene("shared_clear_return");
    let before = LayoutState::new(&scene);
    let picture = scene_support::prepared_with(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"return","put":[
            {"diagram":{"id":"g","dir":"down"}},
            {"node":{"id":"n0","label":"Cache lookup","in":"g"}},
            {"node":{"id":"n1","label":"API gateway","in":"g"}},
            {"node":{"id":"n2","label":"Ship it","in":"g"}},
            {"node":{"id":"n3","label":"Review the plan","in":"g"}},
            {"node":{"id":"n4","label":"Check","in":"g"}},
            {"node":{"id":"n5","label":"Check","in":"g"}},
            {"edge":{"id":"e0","from":"n0","to":"n1","in":"g"}},
            {"edge":{"id":"e1","from":"n0","to":"n2","in":"g"}},
            {"edge":{"id":"e2","from":"n1","to":"n3","in":"g"}},
            {"edge":{"id":"e3","from":"n2","to":"n4","in":"g"}},
            {"edge":{"id":"e4","from":"n4","to":"n5","in":"g"}},
            {"edge":{"id":"e5","from":"n0","to":"n5","in":"g","label":"yes"}},
            {"edge":{"id":"e6","from":"n5","to":"n0","in":"g"}}
        ]}),
        SurfaceGeometry::default(),
        &mut Proportional,
    );
    let edge = item(&picture.after, "e6");
    let Prim::Line { points, .. } = &edge.primitives[0] else {
        panic!("return stroke");
    };
    near(points[8].x, 210.963_58);
    for name in ["n2", "n4"] {
        let node = item(&picture.after, name).bounds;
        assert!(
            points.iter().all(|p| p.x < node.origin.x),
            "return stays left of {name}"
        );
    }
}

fn rightward_chain() -> serde_json::Value {
    json!({"id":"chain","put":[
        {"diagram":{"id":"diagram","dir":"right"}},
        {"node":{"id":"a","in":"diagram","label":"abcdefghij"}},
        {"node":{"id":"b","in":"diagram","label":"B"}},
        {"node":{"id":"c","in":"diagram","label":"C"}},
        {"node":{"id":"last","in":"diagram","label":"D"}},
        {"edge":{"id":"ab","in":"diagram","from":"a","to":"b"}},
        {"edge":{"id":"bc","in":"diagram","from":"b","to":"c"}},
        {"edge":{"id":"cd","in":"diagram","from":"c","to":"last"}}
    ]})
}

#[test]
fn initial_fit_has_exact_unscaled_floor_and_clipped_boundaries() {
    for (width, scale, x, y) in [
        (592.0, 1.0, 0.0, 0.0),
        (591.0, 0.998_214_3, 0.527_679_44, 0.028_571_129),
        (522.0, 0.875, 32.625, 2.0),
        (480.0, 0.8, 48.0, 3.199_999_8),
        (479.0, 0.8, 48.4, 3.199_999_8),
        (300.0, 0.8, 120.0, 3.199_999_8),
    ] {
        let mut scene = new_scene("fit_boundary");
        let before = LayoutState::new(&scene);
        let picture = prepared_on(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            rightward_chain(),
            SurfaceGeometry::Inline { width },
        );
        let handle = scene.handle(&id("diagram")).expect("diagram");
        let items = picture.after.items();
        let diagram = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("diagram item");
        assert_eq!(diagram.transform, Affine([scale, 0.0, 0.0, scale, x, y]));
        assert_eq!(picture.glides.len(), 0);
        assert_eq!(scene.object_count(), 8);
    }
}

#[test]
fn a_long_horizontal_edge_label_widens_the_second_rank_origin() {
    let mut scene = new_scene("label_gap");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"ranks","put":[
            {"diagram":{"id":"diagram","dir":"right","box":[0,0,360,300]}},
            {"node":{"id":"a","in":"diagram","label":"A"}},
            {"node":{"id":"b","in":"diagram","label":"B"}},
            {"edge":{"id":"edge","in":"diagram","from":"a","to":"b","label":"abcdefgh"}}
        ]}),
    );
    let [a, b] = ["a", "b"].map(|name| bounds(&picture.after, name));
    let label = ink(
        &item(&picture.after, "edge"),
        "abcdefgh",
        &mut scene_support::Measure,
    );
    near(b.origin.x - a.max().x, (label.size.x + 24.0).max(72.0));
    near(b.center().y, a.center().y);
}

#[test]
fn a_long_diamond_label_needs_width_not_height() {
    let mut scene = new_scene("diamond_size");
    let before = LayoutState::new(&scene);
    let mut fixture = json!({"id":"diamond","put":[
        {"diagram":{"id":"diagram","box":[0,0,360,300]}},
        {"node":{"id":"diamond","in":"diagram","label":"abcdefghij","shape":"diamond"}},
        {"shape":{"id":"authored","kind":"polygon","points":[[80,5],[110,15],[80,25],[50,15]]}}
    ]});
    let long = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        fixture.clone(),
    );
    let mut scene = new_scene("short_diamond");
    let before = LayoutState::new(&scene);
    fixture["put"][1]["node"]["label"] = json!("A");
    let short = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        fixture.clone(),
    );
    let mut scene = new_scene("wide_diamond");
    let before = LayoutState::new(&scene);
    let wide_label = "abcdefghijklmnopqr";
    fixture["put"][1]["node"]["label"] = json!(wide_label);
    let wide = prepared(&mut scene, &mut GlobalBudget::default(), &before, fixture);
    let long_node = item(&long.after, "diamond");
    let short_node = item(&short.after, "diamond");
    let wide_node = item(&wide.after, "diamond");
    assert_eq!(short_node.bounds.size, Vec2::new(80.0, 80.0));
    near(long_node.bounds.size.x, 166.4);
    near(long_node.bounds.size.y, 80.0);
    near(wide_node.bounds.size.x / wide_node.bounds.size.y, 2.2);
    assert_eq!(
        item(&long.after, "authored").bounds,
        Rect {
            origin: Vec2::new(50.0, 5.0),
            size: Vec2::new(60.0, 20.0),
        }
    );
    for (node, text) in [(long_node, "abcdefghij"), (wide_node, wide_label)] {
        let label = ink(&node, text, &mut scene_support::Measure);
        let center = node.bounds.center();
        for x in [label.origin.x - 12.0, label.max().x + 12.0] {
            for y in [label.origin.y - 10.0, label.max().y + 10.0] {
                near(
                    (x - center.x).abs() / (node.bounds.size.x * 0.5)
                        + (y - center.y).abs() / (node.bounds.size.y * 0.5),
                    1.0,
                );
            }
        }
    }
}

#[test]
fn a_wrapped_diamond_keeps_a_gap_to_a_hand_placed_box() {
    let mut scene = new_scene("diamond_neighbor");
    let before = LayoutState::new(&scene);
    let text = "Recording has already started now";
    let picture = scene_support::prepared_with(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"diamond","put":[
            {"diagram":{"id":"diagram","box":[180,150,600,400]}},
            {"node":{"id":"decision","in":"diagram","label":text,"shape":"diamond"}},
            {"shape":{"id":"hand","kind":"rect","box":[644.5,235.5,80,80]}}
        ]}),
        SurfaceGeometry::Inline { width: 960.0 },
        &mut WideMeasure,
    );
    let decision = item(&picture.after, "decision");
    let hand = item(&picture.after, "hand");
    assert_eq!(
        hand.bounds,
        Rect {
            origin: Vec2::new(644.5, 235.5),
            size: Vec2::new(80.0, 80.0),
        },
    );
    near(hand.bounds.origin.x - decision.bounds.max().x, 4.0);
    let label = ink(&decision, text, &mut WideMeasure);
    near(label.size.y, 45.0);
    let half = decision.bounds.size * 0.5;
    near(
        (label.size.x * 0.5 + 12.0) / half.x + (label.size.y * 0.5 + 10.0) / half.y,
        1.0,
    );
}

#[test]
fn a_two_line_diamond_keeps_its_diagonal_port_on_the_outline() {
    let mut scene = new_scene("diamond_lines");
    let before = LayoutState::new(&scene);
    let label = "Needs the\nscreen?";
    let picture = scene_support::prepared_with(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"diamond","put":[
            {"diagram":{"id":"diagram","dir":"down","box":[0,0,400,400]}},
            {"node":{"id":"decision","in":"diagram","label":label,"shape":"diamond"}},
            {"node":{"id":"done","in":"diagram","label":"Done"}},
            {"edge":{"id":"arrow","in":"diagram","from":"decision","to":"done"}},
            {"anim":{"target":"done","track":"pos","keys":[[0,[80,0]]]}}
        ]}),
        SurfaceGeometry::Inline { width: 4000.0 },
        &mut WideMeasure,
    );
    let decision = item(&picture.after, "decision");
    let label = ink(&decision, label, &mut WideMeasure);
    assert_eq!(label.size.y.to_bits(), 45.0_f32.to_bits());
    let half = decision.bounds.size * 0.5;
    assert!(half.x > half.y);
    near(
        (label.size.x * 0.5 + 12.0) / half.x + (label.size.y * 0.5 + 10.0) / half.y,
        1.0,
    );
    let arrow = item(&picture.after, "arrow");
    let Prim::Line { points, .. } = &arrow.primitives[0] else {
        panic!("arrow stroke");
    };
    let delta = points[0] - decision.bounds.center();
    assert!(delta.x > 0.0 && delta.y > 0.0);
    near(delta.x / half.x + delta.y / half.y, 1.0);
}

#[test]
fn a_fitted_diagram_keeps_its_fit_and_old_local_nodes_when_it_grows() {
    let mut scene = new_scene("fit_growth");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let surface = SurfaceGeometry::Inline { width: 522.0 };
    let first = prepared_on(&mut scene, &mut budget, &before, rightward_chain(), surface);
    let a = item(&first.after, "a");
    near(bounds(&first.after, "a").origin.x, 16.0);
    near(bounds(&first.after, "last").max().x, 522.0 - 16.0);
    let fit = item(&first.after, "diagram").transform;
    assert_eq!(
        fit.point(Vec2::new(1.0, 0.0)) - fit.point(Vec2::default()),
        Vec2::new(0.875, 0.0)
    );
    let next = prepared_on(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"more","put":[
            {"node":{"id":"e","in":"diagram","label":"E"}},
            {"edge":{"id":"de","in":"diagram","from":"last","to":"e"}}
        ]}),
        surface,
    );
    assert_eq!(item(&next.after, "diagram").transform, fit);
    assert_eq!(item(&next.after, "a").bounds, a.bounds);
}

#[test]
fn an_empty_kept_diagram_restarts_centered_batch_placement() {
    let mut scene = new_scene("cut_reset");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = prepared(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"first","put":[
            {"diagram":{"id":"diagram"}},
            {"node":{"id":"a","in":"diagram","label":"A"}}
        ]}),
    );
    let root = scene.handle(&id("diagram")).expect("diagram");
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(vec![root]).expect("cut"),
            },
            &mut budget,
        )
        .expect("stop");
    let cut = first.after.cut(&scene).expect("kept empty diagram");
    assert_eq!(scene.handle(&id("a")), None);
    let next = prepared(
        &mut scene,
        &mut budget,
        &cut,
        json!({"id":"again","put":[{"node":{"id":"b","in":"diagram","label":"B"}}]}),
    );
    assert_eq!(scene.handle(&id("diagram")), Some(root));
    assert_eq!(
        next.after.bounds(&id("b")).expect("new batch"),
        Some(Rect {
            origin: Vec2::new(140.0, 16.0),
            size: Vec2::new(80.0, 40.0)
        })
    );
}

#[test]
fn updating_every_label_does_not_start_another_initial_fit() {
    let mut scene = new_scene("fit_update");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let surface = SurfaceGeometry::Inline { width: 522.0 };
    let first = prepared_on(&mut scene, &mut budget, &before, rightward_chain(), surface);
    let next = prepared_on(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"labels","set":[
            {"target":"a","label":"A"},
            {"target":"b","label":"B"},
            {"target":"c","label":"C"},
            {"target":"last","label":"D"}
        ]}),
        surface,
    );
    assert_eq!(
        item(&next.after, "diagram").transform,
        item(&first.after, "diagram").transform
    );
    let a = item(&next.after, "a");
    assert_eq!(
        ink(&a, "A", &mut scene_support::Measure).center(),
        a.bounds.center()
    );
    assert_eq!(next.glides.len(), 0);
}

#[test]
fn a_new_slot_does_not_fill_a_hole_outside_the_already_glided_view() {
    let mut scene = new_scene("glided_slot");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = prepared(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"first","put":[
            {"diagram":{"id":"diagram","box":[0,0,360,300],"dir":"down"}},
            {"node":{"id":"a","in":"diagram","label":"A"}},
            {"node":{"id":"b","in":"diagram","label":"B"}},
            {"node":{"id":"c","in":"diagram","label":"C"}}
        ]}),
    );
    let overflow = prepared(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"overflow","put":[{"node":{"id":"d","in":"diagram","label":"D"}}]}),
    );
    assert_eq!(overflow.glides.len(), 1);
    assert_eq!(overflow.glides[0].to, Vec2::new(-80.0, 0.0));
    let next = prepared(
        &mut scene,
        &mut budget,
        &overflow.after,
        json!({"id":"next","remove":["a"],"put":[{"node":{"id":"e","in":"diagram","label":"E"}}]}),
    );
    assert_eq!(next.glides.len(), 1);
    assert_eq!(next.glides[0].to, Vec2::new(-190.0, 0.0));
    assert_eq!(
        next.after.bounds(&id("e")).expect("visible new node"),
        Some(Rect {
            origin: Vec2::new(280.0, 16.0),
            size: Vec2::new(80.0, 40.0)
        })
    );
}

#[test]
fn a_small_model_scale_does_not_expand_a_new_slot_beyond_the_canvas() {
    for parent in [None, Some("outer")] {
        let mut scene = new_scene("scaled_slot");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let mut value = json!({"id":"first","put":[
            {"diagram":{"id":"diagram","in":parent,"dir":"right"}},
            {"node":{"id":"a","in":"diagram","label":"A"}},
            {"node":{"id":"b","in":"diagram","label":"B"}},
            {"edge":{"id":"ab","in":"diagram","from":"a","to":"b"}},
            {"anim":{"target":parent.unwrap_or("diagram"),"track":"scale","keys":[[0,0.005]]}}
        ]});
        if let Some(parent) = parent {
            value["put"]
                .as_array_mut()
                .expect("operations")
                .push(json!({"diagram":{"id":parent}}));
        }
        let first = prepared(&mut scene, &mut budget, &before, value);
        let root = scene.handle(&id("diagram")).expect("diagram");
        let retained = scene.handle(&id("b")).expect("retained node");
        scene
            .stop(
                &StopCut {
                    activated: 1,
                    revealed: Bounded::new(vec![root, retained]).expect("cut"),
                },
                &mut budget,
            )
            .expect("stop");
        let cut = first.after.cut(&scene).expect("retained higher rank");
        let next = prepared(
            &mut scene,
            &mut budget,
            &cut,
            json!({"id":"again","put":[
                {"node":{"id":"c","in":"diagram","label":"C"}}
            ]}),
        );
        let handle = scene.handle(&id("c")).expect("new node");
        let items = next.after.items();
        assert_eq!(
            items
                .iter()
                .find(|item| item.handle == handle)
                .expect("new item")
                .bounds,
            Rect {
                origin: Vec2::new(140.0, 16.0),
                size: Vec2::new(80.0, 40.0)
            }
        );
        assert_eq!(next.glides.len(), 0);
        assert_eq!(scene.object_count(), 3);
    }
}

#[test]
fn an_empty_detached_diagram_keeps_its_absorbed_parent_transform() {
    let cut_and_append = |position| {
        let mut scene = new_scene("detached_fit");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = prepared(
            &mut scene,
            &mut budget,
            &before,
            json!({"id":"first","put":[
                {"diagram":{"id":"root","box":[0,0,360,300]}},
                {"diagram":{"id":"child","in":"root"}},
                {"anim":{"target":"root","track":"pos","keys":[[0,position]]}}
            ]}),
        );
        let anchor = bounds(&first.after, "child").origin;
        let child = scene.handle(&id("child")).expect("child diagram");
        scene
            .stop(
                &StopCut {
                    activated: 1,
                    revealed: Bounded::new(vec![child]).expect("cut"),
                },
                &mut budget,
            )
            .expect("stop");
        let cut = first.after.cut(&scene).expect("detached empty diagram");
        assert_eq!(bounds(&cut, "child").origin, anchor);
        let next = prepared(
            &mut scene,
            &mut budget,
            &cut,
            json!({"id":"again","put":[
                {"node":{"id":"node","in":"child","label":"A"}}
            ]}),
        );
        assert_eq!(scene.object_count(), 2);
        bounds(&next.after, "node")
    };
    let moved = cut_and_append([40, 20]);
    let control = cut_and_append([0, 0]);
    assert_eq!(moved.origin - control.origin, Vec2::new(40.0, 20.0));
    assert_eq!(moved.size, control.size);
}

#[test]
fn wrapped_text_aligns_its_ink_at_the_anchor_without_shifting_its_bounds() {
    for (name, align, width, box_x, ink_x) in [
        ("left", Align::Left, Some(80_u16), 100.0, 100.0),
        ("center", Align::Center, Some(80), 60.0, 88.0),
        ("right", Align::Right, Some(80), 20.0, 76.0),
        ("left", Align::Left, None, 100.0, 100.0),
        ("center", Align::Center, None, 88.0, 88.0),
        ("right", Align::Right, None, 76.0, 76.0),
    ] {
        let mut scene = new_scene("text_alignment");
        let before = LayoutState::new(&scene);
        let picture = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"text","put":[{"text":{
                "id":"label","at":[100,100],"text":"abc","align":name,"max_width":width
            }}]}),
        );
        assert_eq!(
            picture.after.bounds(&id("label")).expect("bounds"),
            Some(Rect {
                origin: Vec2::new(ink_x, 95.0),
                size: Vec2::new(24.0, 10.0)
            })
        );
        let items = picture.after.items();
        assert_eq!(items.len(), 1);
        let [
            Prim::Text {
                origin,
                max_width,
                align: actual,
                ..
            },
        ] = &*items[0].primitives
        else {
            panic!("one text primitive");
        };
        assert_eq!(*origin, Vec2::new(box_x, 95.0));
        assert_eq!(*max_width, width.map(f32::from));
        assert_eq!(*actual, align);
    }
}

#[test]
fn a_centered_shape_label_uses_the_shape_width_as_its_alignment_box() {
    let mut scene = new_scene("shape_alignment");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"shape","put":[{"shape":{
            "id":"box","kind":"rect","at":[100,100],"size":[80,40],"label":"abc"
        }}]}),
    );
    assert_eq!(
        picture.after.bounds(&id("box")).expect("bounds"),
        Some(Rect {
            origin: Vec2::new(60.0, 80.0),
            size: Vec2::new(80.0, 40.0)
        })
    );
    let items = picture.after.items();
    let texts: Vec<_> = items[0]
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Text {
                origin,
                max_width,
                align,
                ..
            } => Some((*origin, *max_width, *align)),
            _ => None,
        })
        .collect();
    assert_eq!(texts, [(Vec2::new(60.0, 95.0), Some(80.0), Align::Center)]);
}

#[test]
fn diagonal_outline_ports_and_coincident_centers_survive_edge_updates() {
    for (shape, pose, start, middle, end) in [
        (
            "diamond",
            [80, -52],
            [200.0, 76.0],
            [210.0, 96.0],
            [240.0, 116.0],
        ),
        (
            "circle",
            [60, -52],
            [204.0, 88.0],
            [209.25, 102.0],
            [225.0, 116.0],
        ),
        (
            "diamond",
            [0, -132],
            [180.0, 56.0],
            [180.0, 56.0],
            [180.0, 56.0],
        ),
        (
            "circle",
            [0, -132],
            [180.0, 56.0],
            [180.0, 56.0],
            [180.0, 56.0],
        ),
    ] {
        let mut scene = new_scene("outline_ports");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = prepared(
            &mut scene,
            &mut budget,
            &before,
            json!({"id":"first","put":[
                {"diagram":{"id":"diagram","dir":"down","box":[0,0,360,300]}},
                {"node":{"id":"a","in":"diagram","label":"A","shape":shape}},
                {"node":{"id":"b","in":"diagram","label":"B"}},
                {"edge":{"id":"edge","in":"diagram","from":"a","to":"b"}},
                {"anim":{"target":"b","track":"pos","keys":[[0,pose]]}}
            ]}),
        );
        let changed = prepared(
            &mut scene,
            &mut budget,
            &first.after,
            json!({"id":"color","set":[{"target":"edge","color":"red"}]}),
        );
        let handle = scene.handle(&id("edge")).expect("edge");
        for layout in [&first.after, &changed.after] {
            let items = layout.items();
            let edge = items
                .iter()
                .find(|item| item.handle == handle)
                .expect("edge item");
            let Prim::Line { points, .. } = &edge.primitives[0] else {
                panic!("edge curve");
            };
            assert_eq!(points.len(), 17);
            assert_eq!(points[0], Vec2::new(start[0], start[1]));
            assert_eq!(points[8], Vec2::new(middle[0], middle[1]));
            assert_eq!(points[16], Vec2::new(end[0], end[1]));
        }
    }
}
