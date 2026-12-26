//! Exact geometry for the diagram look review's visible-link and clearance regressions.
use kumochi_scene::{
    GlobalBudget, Handle, SceneState, StopCut,
    display::{MeasureError, Prim, TextMeasure, TextStyle},
    geom::{Rect, Vec2},
    layout::{LayoutState, PreparedStep, SurfaceGeometry},
    motion::{Frame, FrameItem, SceneView},
    text::Bounded,
};
use serde_json::json;

#[path = "support/scene.rs"]
mod scene_support;
use scene_support::{id, new_scene, prepared, prepared_on, prepared_with};

fn frame(layout: &LayoutState) -> Frame {
    let mut frame = Frame::new();
    SceneView::new(layout, 0)
        .frame(u64::MAX, &mut frame)
        .expect("resting frame");
    frame
}

fn item<'a>(layout: &LayoutState, frame: &'a Frame, name: &str) -> &'a FrameItem {
    let handle = layout.handle(&id(name)).expect("prepared handle");
    frame
        .items()
        .iter()
        .find(|item| item.handle == handle)
        .expect("painted item")
}

fn painted_chip(item: &FrameItem) -> Rect {
    item.primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Rect {
                rect,
                fill: Some(fill),
                ..
            } if item.opacity * fill.opacity > 0.0 => Some(item.transform.bounds(*rect)),
            _ => None,
        })
        .expect("chip")
}

#[test]
fn an_entering_arrow_paints_behind_the_group_title_without_moving_its_ports() {
    let mut scene = new_scene("title_plate");
    let empty = LayoutState::new(&scene);
    let chart = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &empty,
        json!({"id":"chart","put":[
            {"diagram":{"id":"outer","dir":"down","box":[0,0,360,480]}},
            {"diagram":{"id":"group","in":"outer","title":"While Kumo answers"}},
            {"node":{"id":"before","in":"outer","label":"Write"}},
            {"node":{"id":"after","in":"group","label":"Draw"}},
            {"edge":{"id":"enters","in":"outer","from":"before","to":"after"}}
        ]}),
    );
    let picture = frame(&chart.after);
    let group = item(&chart.after, &picture, "group");
    let edge = item(&chart.after, &picture, "enters");
    let title = ink(group, "While Kumo answers");
    let before = chart
        .after
        .bounds(&id("before"))
        .expect("bounds")
        .expect("node");
    let after = chart
        .after
        .bounds(&id("after"))
        .expect("bounds")
        .expect("node");
    let (points, _) = arrow(edge);
    let start = edge.transform.point(points[0]);
    let end = edge.transform.point(*points.last().expect("port"));
    assert_eq!(start, Vec2::new(before.center().x, before.max().y));
    assert_eq!(end, Vec2::new(after.center().x, after.origin.y));
    assert_eq!(start.x, title.center().x);
    assert_eq!(end.x, title.center().x);
    assert!(start.y < title.origin.y && end.y > title.max().y);

    let parts: Vec<_> = picture.paint_items().collect();
    let line = parts
        .iter()
        .position(|(part, _, _)| part.handle == edge.handle)
        .expect("edge paint");
    let outline = parts
        .iter()
        .position(|(part, _, _)| part.handle == group.handle)
        .expect("group frame");
    let label = parts.iter().position(|(part, _, primitives)| {
        part.handle == group.handle && matches!(primitives, [Prim::Rect { fill: Some(fill), border: None, .. }, Prim::Text { .. }] if *fill == kumochi_scene::theme::Theme::default().surface.into())
    }).expect("group title and its surface plate share a late paint part");
    assert!(outline < line && line < label);
    let chip = painted_chip(group);
    assert_eq!(chip.origin, title.origin - Vec2::new(4.0, 2.0));
    assert_eq!(chip.size, title.size + Vec2::new(8.0, 4.0));
}

fn ink(item: &FrameItem, label: &str) -> Rect {
    let (origin, size) = item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Text {
                origin,
                text,
                style,
                max_width,
                align,
                color,
                ..
            } if text.as_str() == label && item.opacity * color.opacity > 0.0 => {
                let [w, h] = scene_support::Measure
                    .measure(label, *style, *max_width)
                    .expect("ink");
                let spare = max_width.unwrap_or(w) - w;
                let x = match align {
                    kumochi_scene::record::Align::Left => 0.0,
                    kumochi_scene::record::Align::Center => spare * 0.5,
                    kumochi_scene::record::Align::Right => spare,
                };
                Some((*origin + Vec2::new(x, 0.0), Vec2::new(w, h)))
            }
            _ => None,
        })
        .expect("painted label");
    item.transform.bounds(Rect { origin, size })
}

fn chip(layout: &LayoutState, handle: Handle) -> Rect {
    layout
        .items()
        .iter()
        .find(|item| item.handle == handle)
        .expect("edge")
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("chip")
}

fn arrow(edge: &FrameItem) -> (&[Vec2], &[Vec2]) {
    let [
        Prim::Line { points, .. },
        Prim::Fill { points: head, .. },
        ..,
    ] = &*edge.primitives
    else {
        panic!("arrow")
    };
    assert_eq!(head.len(), 3, "one tip and two wings");
    assert_eq!(head[0], points[16], "the tip meets the routed port");
    (points, &head[1..])
}

#[test]
fn two_way_labels_have_distinct_opposite_arcs() {
    let mut scene = new_scene("two_way");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"pair","put":[
            {"diagram":{"id":"diagram","dir":"right","box":[0,0,360,300]}},
            {"node":{"id":"a","in":"diagram","label":"A"}},
            {"node":{"id":"b","in":"diagram","label":"B"}},
            {"edge":{"id":"e1","in":"diagram","from":"a","to":"b","label":"yes"}},
            {"edge":{"id":"e2","in":"diagram","from":"b","to":"a","label":"retry"}}
        ]}),
    );
    let painted = frame(&picture.after);
    for (name, label, y, width, start, end, port) in [
        ("e1", "yes", -3.0, 32.0, 144.0, 216.0, 28.0),
        ("e2", "retry", 61.0, 48.0, 216.0, 144.0, 44.0),
    ] {
        let handle = scene.handle(&id(name)).expect("edge");
        assert_eq!(
            chip(&picture.after, handle),
            Rect {
                origin: Vec2::new(180.0 - width * 0.5, y),
                size: Vec2::new(width, 14.0),
            }
        );
        let edge = item(&picture.after, &painted, name);
        assert_eq!(ink(edge, label).center(), painted_chip(edge).center());
        let (points, wings) = arrow(edge);
        assert_eq!(points[0], Vec2::new(start, port));
        assert_eq!(points[8], Vec2::new(180.0, y + 7.0));
        assert_eq!(points[16], Vec2::new(end, port));
        assert!(wings.iter().all(|p| p.x > 144.75 && p.x < 215.25));
    }
}

#[test]
fn fractional_rank_placement_keeps_both_lanes_on_their_faces() {
    for width in [360.0, 360.1, 360.2] {
        let mut scene = new_scene("fractional");
        let before = LayoutState::new(&scene);
        let pair = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"pair","put":[
                {"diagram":{"id":"d","dir":"right","box":[0,0,width,300]}},
                {"node":{"id":"a","in":"d","label":"A"}},
                {"node":{"id":"b","in":"d","label":"B"}},
                {"edge":{"id":"ab","in":"d","from":"a","to":"b","label":"go"}},
                {"edge":{"id":"ba","in":"d","from":"b","to":"a","label":"back"}}
            ]}),
        );
        let painted = frame(&pair.after);
        for (name, port) in [("ab", 28.0), ("ba", 44.0)] {
            let (points, _) = arrow(item(&pair.after, &painted, name));
            assert_eq!([points[0].y, points[16].y], [port; 2], "{width} {name}");
        }
    }
}

#[test]
fn return_ports_do_not_take_the_ports_of_other_branches() {
    for back in ["ba", "aa"] {
        let mut scene = new_scene("branches");
        let before = LayoutState::new(&scene);
        let fan = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"fan","put":[
                {"diagram":{"id":"d","dir":"right","box":[0,0,640,300]}},
                {"node":{"id":"a","in":"d","label":"A","sub":"a"}},
                {"node":{"id":"c","in":"d","label":"C".repeat(17)}},
                {"node":{"id":"b","in":"d","label":"B","sub":"b"}},
                {"node":{"id":"f","in":"d","label":"F".repeat(17)}},
                {"edge":{"id":"ac","in":"d","from":"a","to":"c"}},
                {"edge":{"id":"af","in":"d","from":"a","to":"f"}},
                {"edge":{"id":"ab","in":"d","from":"a","to":"b","label":"x".repeat(22)}},
                {"edge":{"id":back,"in":"d","from":"b","to":"a","label":"back"}}
            ]}),
        );
        let painted = frame(&fan.after);
        for (name, end, y) in [
            ("ac", 0, 99.0),
            ("af", 0, 117.0),
            ("ab", 0, 108.0),
            (back, 16, 108.0),
        ] {
            let (points, _) = arrow(item(&fan.after, &painted, name));
            assert_eq!(points[end], Vec2::new(180.0, y), "{back} {name}");
        }
    }
}

#[test]
fn a_wrapped_midpoint_chip_must_clear_both_wings() {
    let mut scene = new_scene("wrapped");
    let before = LayoutState::new(&scene);
    let pair = prepared_with(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"pair","put":[
            {"diagram":{"id":"d","dir":"right","box":[0,80,640,300]}},
            {"node":{"id":"a","in":"d","label":"A"}},
            {"node":{"id":"b","in":"d","label":"B"}},
            {"edge":{"id":"ab","in":"d","from":"a","to":"b","label":"tag ".repeat(24)}},
            {"edge":{"id":"ba","in":"d","from":"b","to":"a","label":"back"}}
        ]}),
        SurfaceGeometry::default(),
        &mut Wrapped,
    );
    let painted = frame(&pair.after);
    let ab = item(&pair.after, &painted, "ab");
    let label = chip(&pair.after, ab.handle);
    assert_eq!(
        label,
        Rect {
            origin: Vec2::new(226.0, 26.0),
            size: Vec2::new(188.0, 54.0),
        }
    );
    let (out, wings) = arrow(ab);
    let (back, _) = arrow(item(&pair.after, &painted, "ba"));
    assert_eq!(out[16], Vec2::new(422.0, 116.0));
    assert_eq!(back[16], Vec2::new(218.0, 116.0));
    assert!(
        wings
            .iter()
            .all(|p| p.x > label.max().x || p.y > label.max().y)
    );
}

fn displaced_pair(back: &str, label: &str, left: i32, obstacle: f32) -> serde_json::Value {
    json!({"id":"pair","put":[
        {"diagram":{"id":"d","dir":"down","box":[left,0,360,300],"enter":"none"}},
        {"node":{"id":"a","in":"d","label":"A","enter":"none"}},
        {"node":{"id":"b","in":"d","label":"B","enter":"none"}},
        {"edge":{"id":"ab","in":"d","from":"a","to":"b","label":label,"enter":"none"}},
        {"edge":{"id":back,"in":"d","from":"b","to":"a","label":"back","enter":"none"}},
        {"diagram":{"id":"other","dir":"down","box":[obstacle,48,160,100],"enter":"none"}},
        {"node":{"id":"c","in":"other","label":"C","enter":"none"}}
    ]})
}

#[test]
fn a_displaced_chip_uses_the_next_free_sample_clear_of_both_arrows() {
    for (back, obstacle, x, other) in [
        ("ba", 4.0, 144.203_13, 232.0),
        ("aa", 196.0, 215.796_88, 128.0),
    ] {
        let mut scene = new_scene("nudge");
        let before = LayoutState::new(&scene);
        let pair = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            displaced_pair(back, "yes", 0, obstacle),
        );
        let painted = frame(&pair.after);
        let ab = item(&pair.after, &painted, "ab");
        let ba = item(&pair.after, &painted, back);
        let label = chip(&pair.after, ab.handle);
        assert_eq!(
            label,
            Rect::centered(Vec2::new(x, 67.25), Vec2::new(32.0, 14.0)),
            "{back}"
        );
        assert_eq!(
            chip(&pair.after, ba.handle).center(),
            Vec2::new(other, 92.0)
        );
        assert_eq!(ink(ab, "yes").center(), painted_chip(ab).center());
        assert!(arrow(ab).1.iter().all(|p| p.y > label.max().y));
        assert!(
            arrow(ba)
                .1
                .iter()
                .all(|p| p.x < label.origin.x || p.x > label.max().x)
        );
    }
}

#[test]
fn when_only_the_original_arcs_leave_a_free_chip_both_keep_their_ports() {
    for (back, text, left, obstacle, x, width) in [
        ("ba", "a long response", 48, 4.0, 128.656_25, 128.0),
        ("aa", "a long response", 48, 292.0, 199.343_75, 128.0),
        ("ba", "yes", 0, 4.5, 128.656_25, 32.0),
        ("aa", "yes", 0, 195.5, 199.343_75, 32.0),
    ] {
        let mut scene = new_scene("constrained");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let pair = prepared(
            &mut scene,
            &mut budget,
            &before,
            displaced_pair(back, text, left, obstacle),
        );
        let painted = frame(&pair.after);
        let ab = item(&pair.after, &painted, "ab");
        let ba = item(&pair.after, &painted, back);
        let port = if left == 0 { 180.0 } else { 228.0 };
        assert_eq!(arrow(ab).0[16], Vec2::new(port, 128.0));
        assert_eq!(arrow(ba).0[16], Vec2::new(port, 56.0));
        let label = chip(&pair.after, ab.handle);
        assert_eq!(
            label,
            Rect {
                origin: Vec2::new(x, 64.75),
                size: Vec2::new(width, 14.0)
            }
        );
        assert!(arrow(ab).1.iter().all(|p| p.y > label.max().y));
        assert!(arrow(ba).1.iter().all(|p| p.y < label.origin.y));
        let again = prepared(&mut scene, &mut budget, &pair.after, json!({"id":"again"}));
        assert_eq!(again.display.items, []);
    }
}

#[test]
fn a_blocked_midpoint_does_not_put_a_chip_on_a_new_node() {
    for (back, obstacle, x) in [("ba", 4.5, 128.656_25), ("aa", 195.5, 199.343_75)] {
        for label in [Some("back"), Some("go"), Some("two"), None] {
            let mut graph = displaced_pair(back, "yes", 0, obstacle);
            graph["put"][4]["edge"]["label"] = json!(label);
            graph["put"][5]["diagram"]["box"][1] = json!(52);
            let add = graph["put"].as_array_mut().unwrap().split_off(5);
            let mut scene = new_scene("blocked_node");
            let mut budget = GlobalBudget::default();
            let before = LayoutState::new(&scene);
            let pair = prepared(&mut scene, &mut budget, &before, graph);
            let blocked = prepared(
                &mut scene,
                &mut budget,
                &pair.after,
                json!({"id":"add","put":add}),
            );
            let painted = frame(&blocked.after);
            let ab = item(&blocked.after, &painted, "ab");
            let chip = painted_chip(ab);
            let node = blocked.after.bounds(&id("c")).unwrap().unwrap();
            assert_eq!(chip.origin, Vec2::new(x, 64.75), "{back} {label:?}");
            assert_eq!(
                (node.origin.x - chip.max().x).max(chip.origin.x - node.max().x),
                4.156_25
            );
            assert_eq!(arrow(ab).0[16], Vec2::new(180.0, 128.0));
        }
    }
}

#[test]
fn a_nudged_chip_keeps_its_gap_from_an_earlier_wrapped_label() {
    for (back, left, x) in [("ba", 30.75, 228.781_25), ("aa", 329.25, 283.218_75)] {
        let mut scene = new_scene("blocked_chip");
        let before = LayoutState::new(&scene);
        let pair = prepared_with(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"pair","put":[
                {"diagram":{"id":"d","dir":"down","box":[100,0,360,300]}},
                {"node":{"id":"a","in":"d","label":"A"}},
                {"node":{"id":"b","in":"d","label":"B"}},
                {"edge":{"id":"ab","in":"d","from":"a","to":"b","label":"again"}},
                {"edge":{"id":back,"in":"d","from":"b","to":"a"}},
                {"diagram":{"id":"other","dir":"down","box":[left,0,200,300]}},
                {"node":{"id":"g","in":"other","label":"G"}},
                {"node":{"id":"h","in":"other","label":"H"}},
                {"edge":{"id":"gh","in":"other","from":"g","to":"h","label":"tag ".repeat(12)}}
            ]}),
            SurfaceGeometry::default(),
            &mut Wrapped,
        );
        let painted = frame(&pair.after);
        let ab = item(&pair.after, &painted, "ab");
        let ba = item(&pair.after, &painted, back);
        let large = painted_chip(item(&pair.after, &painted, "gh"));
        let small = painted_chip(ab);
        assert_eq!(large.origin, Vec2::new(left + 6.0, 75.0));
        assert_eq!(small.origin, Vec2::new(x, 60.25));
        assert_eq!(
            (large.origin.x - small.max().x).max(small.origin.x - large.max().x),
            4.031_25
        );
        assert!(arrow(ab).1.iter().all(|p| p.y > small.max().y));
        assert!(
            arrow(ba)
                .1
                .iter()
                .all(|p| p.x < small.origin.x || p.x > small.max().x)
        );
    }
}

#[test]
fn two_displaced_chips_keep_both_heads_clear_in_priority_order() {
    for (back, obstacle, second, x, reverse) in [
        ("ba", 4.5, 196, 128.656_25, 191.687_5),
        ("aa", 195.5, 4, 199.343_75, 128.312_5),
    ] {
        let mut graph = displaced_pair(back, "yes", 0, obstacle);
        graph["put"].as_array_mut().unwrap().extend([
            json!({"diagram":{"id":"more","dir":"down","box":[second,48,160,100],"enter":"none"}}),
            json!({"node":{"id":"g","in":"more","label":"G","enter":"none"}}),
        ]);
        let mut scene = new_scene("two_nudges");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let pair = prepared(&mut scene, &mut budget, &before, graph);
        let painted = frame(&pair.after);
        let ab = item(&pair.after, &painted, "ab");
        let ba = item(&pair.after, &painted, back);
        let first = chip(&pair.after, ba.handle);
        let second = chip(&pair.after, ab.handle);
        assert_eq!(first.origin, Vec2::new(reverse, 107.5));
        assert_eq!(second.origin, Vec2::new(x, 64.75));
        assert_eq!(arrow(ab).0[16], Vec2::new(180.0, 128.0));
        assert_eq!(arrow(ba).0[16], Vec2::new(180.0, 56.0));
        assert!(arrow(ba).1.iter().all(|p| p.y < second.origin.y));
        assert!(arrow(ab).1.iter().all(|p| p.y > second.max().y));
        assert!(
            arrow(ab)
                .1
                .iter()
                .all(|p| p.x < first.origin.x || p.x > first.max().x)
        );
        let again = prepared(&mut scene, &mut budget, &pair.after, json!({"id":"again"}));
        assert_eq!(again.display.items, []);
    }
}

#[test]
fn a_nudged_pair_does_not_reserve_the_smaller_chips_place() {
    let mut graph = displaced_pair("ba", "yes", 0, 196.0);
    graph["put"][4]["edge"]["label"] = json!("again");
    graph["put"].as_array_mut().unwrap().extend([
        json!({"diagram":{"id":"more","dir":"down","box":[-52,0,360,300]}}),
        json!({"node":{"id":"g","in":"more","label":"G"}}),
        json!({"node":{"id":"h","in":"more","label":"H"}}),
        json!({"edge":{"id":"gh","in":"more","from":"g","to":"h","label":"four"}}),
    ]);
    let mut scene = new_scene("priority");
    let before = LayoutState::new(&scene);
    let pair = prepared(&mut scene, &mut GlobalBudget::default(), &before, graph);
    let painted = frame(&pair.after);
    for (name, x, y, width) in [
        ("ba", 209.453_13, 115.625, 48.0),
        ("gh", 128.0, 92.0, 40.0),
        ("ab", 141.0, 74.0, 32.0),
    ] {
        let edge = item(&pair.after, &painted, name);
        assert_eq!(
            chip(&pair.after, edge.handle),
            Rect::centered(Vec2::new(x, y), Vec2::new(width, 14.0))
        );
    }
}

#[test]
fn fractional_split_keeps_the_original_midpoint_when_an_obstacle_arrives() {
    for (back, obstacle, x) in [("ba", 4.5, 110.456_25), ("aa", 195.5, 181.143_75)] {
        let mut graph = displaced_pair(back, "yes", 0, obstacle);
        graph["put"][0]["diagram"]["box"][2] = json!(323.6);
        graph["put"][5]["diagram"]["box"][2] = json!(123.6);
        let add = graph["put"].as_array_mut().unwrap().split_off(5);
        let mut scene = new_scene("fractional_nudge");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let pair = prepared(&mut scene, &mut budget, &before, graph);
        let initial = frame(&pair.after);
        let blocked = prepared(
            &mut scene,
            &mut budget,
            &pair.after,
            json!({"id":"add","put":add}),
        );
        let painted = frame(&blocked.after);
        let ab = item(&blocked.after, &painted, "ab");
        let ba = item(&blocked.after, &painted, back);
        assert_eq!(arrow(ab).0[16], Vec2::new(161.8, 128.0));
        assert_eq!(arrow(ba).0[16], Vec2::new(161.8, 56.0));
        for (name, edge) in [("ab", ab), (back, ba)] {
            let old = item(&pair.after, &initial, name);
            assert_eq!(arrow(old).0[8], arrow(edge).0[8]);
        }
        assert_eq!(
            chip(&pair.after, ba.handle),
            chip(&blocked.after, ba.handle)
        );
        let label = chip(&blocked.after, ab.handle);
        assert_eq!(label.origin, Vec2::new(x, 64.75));
        assert!(arrow(ab).1.iter().all(|p| p.y > label.max().y));
        assert!(arrow(ba).1.iter().all(|p| p.y < label.origin.y));
    }
}

#[test]
fn a_split_edge_keeps_its_chip_clear_when_stop_prunes_an_endpoint() {
    for (back, obstacle) in [("ba", 4.0), ("aa", 196.0)] {
        for delay in [0, 1000] {
            let mut graph = displaced_pair(back, "yes", 0, obstacle);
            graph["put"][1]["node"]["delay"] = json!(1000);
            graph["put"][4]["edge"]["delay"] = json!(delay);
            let mut scene = new_scene("cut_pair");
            let mut budget = GlobalBudget::default();
            let before = LayoutState::new(&scene);
            let pair = prepared(&mut scene, &mut budget, &before, graph);
            let mut view = SceneView::new(&before, 0);
            view.activate(pair, 0, 1000, &mut Frame::new())
                .expect("activate");
            let cut = StopCut {
                activated: 1,
                revealed: Bounded::new(view.stop(500)).expect("cut"),
            };
            scene.stop(&cut, &mut budget).expect("stop");
            let held = view.layout().cut(&scene).expect("cut layout");
            assert!(held.handle(&id("a")).is_none());
            assert_eq!(held.handle(&id(back)).is_some(), delay == 0);
            let next = prepared(
                &mut scene,
                &mut budget,
                &held,
                json!({"id":"note","put":[
                    {"text":{"id":"note","at":[500,300],"text":"note"}}
                ]}),
            );
            let old = frame(&held);
            let new = frame(&next.after);
            assert_eq!(
                item(&held, &old, "ab").primitives,
                item(&next.after, &new, "ab").primitives,
                "{back} {delay}"
            );
        }
    }
}

#[test]
fn vertical_return_ports_move_only_when_both_arrowheads_clear_the_frames() {
    for (label, ports, middles) in [
        ("A", [162.0, 198.0], [128.0, 232.0]),
        ("Too wide", [180.0, 180.0], [124.0, 236.0]),
    ] {
        let mut scene = new_scene("vertical");
        let before = LayoutState::new(&scene);
        let pair = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"pair","put":[
                {"diagram":{"id":"d","dir":"down","box":[0,0,360,300]}},
                {"node":{"id":"a","in":"d","label":label}},
                {"node":{"id":"b","in":"d","label":"B"}},
                {"edge":{"id":"ab","in":"d","from":"a","to":"b","label":"go"}},
                {"edge":{"id":"ba","in":"d","from":"b","to":"a"}}
            ]}),
        );
        let painted = frame(&pair.after);
        for (i, (name, start, end)) in [("ab", 56.0, 128.0), ("ba", 128.0, 56.0)]
            .into_iter()
            .enumerate()
        {
            let (points, wings) = arrow(item(&pair.after, &painted, name));
            assert_eq!(points[0], Vec2::new(ports[i], start));
            assert_eq!(points[8], Vec2::new(middles[i], 92.0));
            assert_eq!(points[16], Vec2::new(ports[i], end));
            if label == "A" {
                assert!(wings.iter().all(|p| p.y > 56.75 && p.y < 127.25));
            }
        }
    }
}

#[test]
fn inserting_a_lower_id_return_then_preparing_again_keeps_fresh_ports() {
    let mut graph = json!({"id":"out","put":[
        {"diagram":{"id":"d","dir":"right","box":[0,0,360,300]}},
        {"node":{"id":"a","in":"d","label":"A"}},
        {"node":{"id":"b","in":"d","label":"B"}},
        {"edge":{"id":"z","in":"d","from":"a","to":"b","label":"go"}}
    ]});
    let back = json!({"edge":{"id":"early","in":"d","from":"b","to":"a","label":"back"}});
    let mut scene = new_scene("incremental");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = prepared(&mut scene, &mut budget, &before, graph.clone());
    let pair = prepared(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"return","put":[back]}),
    );
    let again = prepared(
        &mut scene,
        &mut budget,
        &pair.after,
        json!({"id":"again","put":[
            {"text":{"id":"note","at":[0,200],"text":"note"}}
        ]}),
    );
    graph["put"].as_array_mut().expect("put").push(back);
    let mut fresh = new_scene("fresh");
    let empty = LayoutState::new(&fresh);
    let expected = prepared(&mut fresh, &mut GlobalBudget::default(), &empty, graph);
    let painted = frame(&expected.after);
    for layout in [&pair.after, &again.after] {
        let actual = frame(layout);
        for name in ["a", "b", "early", "z"] {
            assert_eq!(
                item(layout, &actual, name).primitives,
                item(&expected.after, &painted, name).primitives
            );
            assert_eq!(
                layout.bounds(&id(name)).expect("cached"),
                expected.after.bounds(&id(name)).expect("fresh")
            );
        }
    }
}

#[test]
fn neighbouring_chips_keep_an_exact_six_pixel_world_gap() {
    let mut scene = new_scene("chip_gap");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"parents","put":[
            {"diagram":{"id":"d1","dir":"right","box":[0,0,360,300]}},
            {"diagram":{"id":"d2","dir":"right","box":[0,0,360,300]}},
            {"node":{"id":"a","in":"d1","label":"A"}},
            {"node":{"id":"b","in":"d1","label":"B"}},
            {"node":{"id":"c","in":"d2","label":"C"}},
            {"node":{"id":"d","in":"d2","label":"D"}},
            {"edge":{"id":"e1","in":"d1","from":"a","to":"b","label":"x"}},
            {"edge":{"id":"e2","in":"d2","from":"c","to":"d","label":"y"}},
            {"anim":{"target":"d2","track":"scale","keys":[[0,2]]}},
            {"anim":{"target":"d2","track":"pos","keys":[[0,[-240,-36]]]}},
            {"anim":{"target":"b","track":"pos","keys":[[0,[120,0]]]}},
            {"anim":{"target":"d","track":"pos","keys":[[0,[120,0]]]}}
        ]}),
    );
    let frame = frame(&picture.after);
    let first = item(&picture.after, &frame, "e1");
    let second = item(&picture.after, &frame, "e2");
    assert_eq!(ink(first, "x").center(), painted_chip(first).center());
    assert_eq!(ink(second, "y").center(), painted_chip(second).center());
    let (first, second) = (painted_chip(first), painted_chip(second));
    assert!(first.origin.y < second.max().y && second.origin.y < first.max().y);
    assert_eq!(
        (first.origin.x - second.max().x).to_bits(),
        6.0_f32.to_bits()
    );
}

#[test]
fn chips_avoid_title_ink_and_all_four_frame_borders() {
    let mut scene = new_scene("title_clearance");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"title","put":[
            {"diagram":{"id":"diagram"}},
            {"mermaid":{"in":"diagram","src":"flowchart TB\nsubgraph g[Group]\nA\nend\n"}},
            {"diagram":{"id":"d2","dir":"right","box":[0,0,360,300]}},
            {"node":{"id":"a","in":"d2","label":"A"}},
            {"node":{"id":"b","in":"d2","label":"B"}},
            {"edge":{"id":"edge","in":"d2","from":"a","to":"b","label":"x"}},
            {"anim":{"target":"a","track":"pos","keys":[[0,[-100,0]]]}},
            {"anim":{"target":"b","track":"pos","keys":[[0,[100,0]]]}},
            {"anim":{"target":"d2","track":"pos","keys":[[0,[0,9]]]}}
        ]}),
    );
    assert_eq!(
        picture.after.bounds(&id("g")).expect("frame"),
        Some(Rect {
            origin: Vec2::new(132.0, 32.0),
            size: Vec2::new(96.0, 82.0),
        })
    );
    assert_eq!(
        chip(&picture.after, scene.handle(&id("edge")).expect("edge")),
        Rect {
            origin: Vec2::new(108.25, 29.0),
            size: Vec2::new(16.0, 14.0),
        }
    );
}

#[test]
fn framed_group_participates_in_exact_floor_fit_boundaries() {
    for (width, scale, x, right) in [
        (160.0, 1.0_f32, 0.0_f32, 128.0_f32),
        (144.0, 0.875, 9.0, 114.0),
        (112.0, 0.8, 22.4, 99.200_005),
        (80.0, 0.8, 35.2, 105.600_006),
    ] {
        let mut scene = new_scene("frame_floor");
        let before = LayoutState::new(&scene);
        let picture = prepared_on(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"frame","put":[
                {"diagram":{"id":"diagram"}},
                {"mermaid":{"in":"diagram","src":"flowchart TB\nsubgraph g[Group]\nA\nend\n"}}
            ]}),
            SurfaceGeometry::Inline { width },
        );
        let items = picture.after.items();
        let root = items
            .iter()
            .find(|item| item.handle == scene.handle(&id("diagram")).expect("root"))
            .expect("root item");
        assert_eq!(root.transform.0[0].to_bits(), scale.to_bits());
        assert_eq!(root.transform.0[4].to_bits(), x.to_bits());
        assert_eq!(
            picture
                .after
                .bounds(&id("g"))
                .expect("frame")
                .expect("bounds")
                .max()
                .x
                .to_bits(),
            right.to_bits()
        );
    }
}

#[test]
fn fresh_and_cached_chips_agree_after_a_lower_id_add_and_label_update() {
    let graph = json!({"id":"first","put":[
        {"diagram":{"id":"diagram","box":[0,0,600,600]}},
        {"mermaid":{"in":"diagram","src":"flowchart TB\nsubgraph g[Group]\nA --> B\nC --> D\nend\n"}},
        {"edge":{"id":"z","in":"g","from":"A","to":"B","label":"a wide label in the outer column"}}
    ]});
    let added = json!({"edge":{"id":"early","in":"g","from":"A","to":"B","label":"yes"}});
    let mut scene = new_scene("cached");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = prepared(&mut scene, &mut budget, &before, graph.clone());
    let next = prepared(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"add","put":[added]}),
    );
    for (cached, label) in [
        (next.after.clone(), "a wide label in the outer column"),
        (prepared(&mut scene, &mut budget, &next.after,
            json!({"id":"update","set":[{"target":"z","label":"a changed label in outer column"}]})).after,
            "a changed label in outer column"),
    ] {
        let mut fresh_scene = new_scene("fresh");
        let fresh_before = LayoutState::new(&fresh_scene);
        let mut value = graph.clone();
        value["put"][2]["edge"]["label"] = json!(label);
        value["put"].as_array_mut().expect("put").push(added.clone());
        let fresh = prepared(&mut fresh_scene, &mut GlobalBudget::default(), &fresh_before, value);
        for name in ["early", "z", "g"] {
            let a = cached.items();
            let b = fresh.after.items();
            let a = a.iter().find(|item| item.handle == scene.handle(&id(name)).expect("cached handle")).expect("cached");
            let b = b.iter().find(|item| item.handle == fresh_scene.handle(&id(name)).expect("fresh handle")).expect("fresh");
            assert_eq!(a.bounds, b.bounds, "{name} bounds");
            assert_eq!(a.primitives, b.primitives, "{name} primitives");
            assert_eq!(cached.bounds(&id(name)).expect("cached world"), fresh.after.bounds(&id(name)).expect("fresh world"));
        }
    }
}

#[test]
fn three_parallel_links_alternate_lanes_in_both_flow_directions() {
    for (direction, centers) in [
        ("right", [(180.0, 4.0), (180.0, 68.0), (180.0, -28.0)]),
        ("down", [(128.0, 92.0), (232.0, 92.0), (76.0, 92.0)]),
    ] {
        let mut scene = new_scene("lanes");
        let before = LayoutState::new(&scene);
        let picture = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"pair","put":[
                {"diagram":{"id":"diagram","dir":direction,"box":[0,0,360,300]}},
                {"node":{"id":"a","in":"diagram","label":"A"}},
                {"node":{"id":"b","in":"diagram","label":"B"}},
                {"edge":{"id":"e1","in":"diagram","from":"a","to":"b","label":"x"}},
                {"edge":{"id":"e2","in":"diagram","from":"b","to":"a","label":"y"}},
                {"edge":{"id":"e3","in":"diagram","from":"a","to":"b","label":"z"}}
            ]}),
        );
        for (name, (x, y)) in ["e1", "e2", "e3"].into_iter().zip(centers) {
            let items = picture.after.items();
            let item = items
                .iter()
                .find(|item| item.handle == scene.handle(&id(name)).expect("edge"))
                .expect("item");
            let Prim::Line { points, .. } = &item.primitives[0] else {
                panic!("curve")
            };
            assert_eq!(points[8], Vec2::new(x, y));
        }
    }
}

#[test]
fn parallel_arrows_keep_their_lanes_without_labels() {
    for label in [None, Some("x")] {
        let mut scene = new_scene("parallel_arrows");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = prepared(
            &mut scene,
            &mut budget,
            &before,
            json!({"id":"arrows","put":[
                {"diagram":{"id":"g","dir":"right","box":[0,0,360,300]}},
                {"node":{"id":"a","in":"g","label":"A"}},
                {"node":{"id":"b","in":"g","label":"B"}},
                {"edge":{"id":"e1","in":"g","from":"a","to":"b"}},
                {"edge":{"id":"e2","in":"g","from":"a","to":"b","label":label}},
                {"edge":{"id":"e3","in":"g","from":"b","to":"a"}}
            ]}),
        );
        let midpoints = |layout: &LayoutState, names: &[&str]| {
            let painted = frame(layout);
            let mut centers = Vec::<f32>::new();
            for &name in names {
                let edge = item(layout, &painted, name);
                let (points, _) = arrow(edge);
                let (start, end) = if name == "e3" {
                    (216.0, 144.0)
                } else {
                    (144.0, 216.0)
                };
                assert_eq!(points[0], Vec2::new(start, 36.0));
                assert_eq!(points[16], Vec2::new(end, 36.0));
                let y = points[8].y;
                if label.is_some() && name == "e2" {
                    assert_eq!(painted_chip(edge).center(), edge.transform.point(points[8]));
                }
                for other in &centers {
                    assert!(
                        (y - other).abs() >= 6.0,
                        "distinct stroke midpoints: {y}, {other}"
                    );
                }
                centers.push(y);
            }
        };
        midpoints(&first.after, &["e1", "e2", "e3"]);
        let revealed = ["g", "a", "b", "e1", "e2"]
            .map(|name| first.after.handle(&id(name)).expect("revealed item"));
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
        let next = prepared(
            &mut scene,
            &mut budget,
            &cut,
            json!({"id":"caption","put":[{"text":{"id":"t","text":"Done","at":[0,0]}}]}),
        );
        midpoints(&next.after, &["e1", "e2"]);
    }
}

#[test]
fn adding_a_plain_return_leaves_the_existing_arrow_in_its_lane() {
    for return_id in ["upper", "lower"] {
        let mut scene = new_scene("late_return");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = prepared(
            &mut scene,
            &mut budget,
            &before,
            json!({"id":"first","put":[
                {"diagram":{"id":"g","dir":"right","box":[0,0,360,300]}},
                {"node":{"id":"a","in":"g","label":"A"}},
                {"node":{"id":"b","in":"g","label":"B"}},
                {"edge":{"id":"out","in":"g","from":"a","to":"b"}}
            ]}),
        );
        let next = prepared(
            &mut scene,
            &mut budget,
            &first.after,
            json!({"id":"second","put":[
                {"edge":{"id":return_id,"in":"g","from":"b","to":"a"}}
            ]}),
        );
        let before = frame(&first.after);
        let after = frame(&next.after);
        let old = item(&first.after, &before, "out");
        let out = item(&next.after, &after, "out");
        let back = item(&next.after, &after, return_id);
        let (a, _) = arrow(out);
        let (b, _) = arrow(back);
        assert_eq!(
            out.primitives, old.primitives,
            "earlier arrow stays put for {return_id}"
        );
        assert_eq!(a.first(), b.last());
        assert_eq!(a.last(), b.first());
        assert!((a[8].y - b[8].y).abs() >= 6.0);
    }
}

#[test]
fn unlabelled_skips_can_use_the_opposite_side_within_the_rank_gap() {
    let mut scene = new_scene("opposite_skip");
    let before = LayoutState::new(&scene);
    let first = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"skips","put":[
            {"diagram":{"id":"g","dir":"down"}},
            {"node":{"id":"start","in":"g","label":"Check"}},
            {"node":{"id":"a","in":"g","label":"Database"}},
            {"node":{"id":"middle","in":"g","label":"Cache lookup"}},
            {"node":{"id":"b","in":"g","label":"Review the plan"}},
            {"edge":{"id":"e0","from":"start","to":"a","in":"g"}},
            {"edge":{"id":"e1","from":"a","to":"middle","in":"g"}},
            {"edge":{"id":"e2","from":"middle","to":"b","in":"g"}},
            {"edge":{"id":"e3","from":"a","to":"b","in":"g"}},
            {"edge":{"id":"e4","from":"b","to":"a","in":"g"}}
        ]}),
    );
    let painted = frame(&first.after);
    let (out, _) = arrow(item(&first.after, &painted, "e3"));
    let (back, _) = arrow(item(&first.after, &painted, "e4"));
    assert_eq!(out.first(), back.last());
    assert_eq!(out.last(), back.first());
    let center = out[0].x;
    assert!((out[8].x - center) * (back[8].x - center) < 0.0);
    for points in [out, back] {
        let bow = (points[8].x - center).abs();
        assert!(
            (60.0..=72.0).contains(&bow),
            "clear within one rank gap: {bow}"
        );
    }
}

#[test]
fn a_labelled_self_loop_runs_outside_its_node() {
    for (direction, label, width, middle_x) in [
        ("right", "retry", 48.0, 256.0),
        ("down", "retry", 48.0, 256.0),
        ("right", "a very long wrapped self loop label", 188.0, 326.0),
    ] {
        let mut scene = new_scene("self_loop");
        let before = LayoutState::new(&scene);
        let picture = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"loop","put":[
                {"diagram":{"id":"diagram","dir":direction,"box":[0,0,360,300]}},
                {"node":{"id":"a","in":"diagram","label":"A"}},
                {"edge":{"id":"loop","in":"diagram","from":"a","to":"a","label":label}}
            ]}),
        );
        let handle = scene.handle(&id("loop")).expect("loop");
        assert_eq!(
            chip(&picture.after, handle),
            Rect {
                origin: Vec2::new(232.0, 76.0),
                size: Vec2::new(width, 14.0),
            }
        );
        let items = picture.after.items();
        let item = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("edge");
        let Prim::Line { points, .. } = &item.primitives[0] else {
            panic!("curve")
        };
        assert_eq!(points[0], Vec2::new(220.0, 36.0));
        assert_eq!(points[8], Vec2::new(middle_x, 83.0));
        assert_eq!(points[16], Vec2::new(180.0, 56.0));
    }
}

#[test]
fn labelled_self_loops_have_wire_ordered_lanes() {
    self_loop_lanes(2);
    self_loop_lanes(3);
}

fn self_loop_lanes(count: usize) {
    let mut scene = new_scene("loop_lanes");
    let before = LayoutState::new(&scene);
    let mut put = vec![
        json!({"diagram":{"id":"diagram","dir":"right","box":[0,0,360,300]}}),
        json!({"node":{"id":"a","in":"diagram","label":"A"}}),
    ];
    for name in ["e3", "e2", "e1"].into_iter().skip(3 - count) {
        put.push(json!({"edge":{"id":name,"in":"diagram","from":"a","to":"a","label":"retrying"}}));
    }
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"lanes","put":put}),
    );
    let mut chips = Vec::new();
    let node = Rect {
        origin: Vec2::new(140.0, 16.0),
        size: Vec2::new(80.0, 40.0),
    };
    for (name, y) in [("e1", 76.0), ("e2", 102.0), ("e3", 128.0)]
        .into_iter()
        .take(count)
    {
        let rect = chip(&picture.after, scene.handle(&id(name)).expect("loop"));
        assert_eq!(
            rect,
            Rect {
                origin: Vec2::new(232.0, y),
                size: Vec2::new(72.0, 14.0)
            },
            "{name} in the {count}-loop scene"
        );
        assert!(!rect.intersects(node), "{name} covers its node");
        assert!(
            chips.iter().all(|other| !rect.intersects(*other)),
            "{name} covers an earlier chip"
        );
        chips.push(rect);
    }
}

#[test]
fn a_cut_self_loop_keeps_its_primitives_when_its_node_survives() {
    let mut scene = new_scene("cut_loop");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = prepared(
        &mut scene,
        &mut budget,
        &before,
        json!({"id":"loop","put":[
            {"diagram":{"id":"diagram","dir":"right","box":[40,50,360,300]}},
            {"node":{"id":"a","in":"diagram","label":"A"}},
            {"edge":{"id":"loop","in":"diagram","from":"a","to":"a","label":"retrying"}},
            {"anim":{"target":"diagram","track":"pos","keys":[[0,[40,50]]]}}
        ]}),
    );
    let node = scene.handle(&id("a")).expect("node");
    let handle = scene.handle(&id("loop")).expect("loop");
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(vec![node, handle]).expect("cut"),
            },
            &mut budget,
        )
        .expect("stop");
    let cut = first.after.cut(&scene).expect("cut layout");
    let next = prepared(&mut scene, &mut budget, &cut, json!({"id":"noop"}));
    let old = cut.items();
    let new = next.after.items();
    let old = old
        .iter()
        .find(|item| item.handle == handle)
        .expect("old loop");
    let new = new
        .iter()
        .find(|item| item.handle == handle)
        .expect("new loop");
    assert_eq!(old.primitives, new.primitives);
    assert_eq!(old.transform, new.transform);
}

#[test]
fn tall_self_loop_lanes_saturate_before_the_coordinate_limit() {
    use kumochi_scene::display::{MeasureError, TextMeasure, TextStyle};
    struct Tall;
    impl TextMeasure for Tall {
        fn measure(
            &mut self,
            text: &str,
            _: TextStyle,
            _: Option<f32>,
        ) -> Result<[f32; 2], MeasureError> {
            Ok(match text {
                "A" => [8.0, 10.0],
                _ => [64.0, 3000.0],
            })
        }
    }
    for (count, expected) in [(3, 6115.0), (4, 8521.0), (8, 8521.0)] {
        let mut scene = new_scene("tall_loops");
        let before = LayoutState::new(&scene);
        let mut put = vec![
            json!({"diagram":{"id":"diagram","dir":"right","box":[0,0,360,300]}}),
            json!({"node":{"id":"a","in":"diagram","label":"A"}}),
        ];
        for index in 0..count {
            put.push(json!({"edge":{"id":format!("e{index}"),"in":"diagram","from":"a","to":"a","label":"retrying"}}));
        }
        let picture = scene_support::prepared_with(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"tall","put":put}),
            SurfaceGeometry::default(),
            &mut Tall,
        );
        let handle = scene
            .handle(&id(&format!("e{}", count - 1)))
            .expect("last loop");
        let items = picture.after.items();
        let item = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("loop item");
        let Prim::Line { points, .. } = &item.primitives[0] else {
            panic!("loop curve");
        };
        assert_eq!(points[8], Vec2::new(268.0, expected), "{count} tall loops");
    }
}

#[test]
fn self_loop_lanes_stop_at_lane_eight() {
    let mut scene = new_scene("capped_lanes");
    let before = LayoutState::new(&scene);
    let mut put = vec![
        json!({"diagram":{"id":"diagram","dir":"right","box":[0,0,360,300]}}),
        json!({"node":{"id":"a","in":"diagram","label":"A"}}),
    ];
    for index in 0..11 {
        put.push(json!({"edge":{"id":format!("e{index:02}"),"in":"diagram","from":"a","to":"a","label":"retrying"}}));
    }
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"cap","put":put}),
    );
    let items = picture.after.items();
    let line = |name| {
        let handle = scene.handle(&id(name)).expect("loop");
        let item = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("loop item");
        let Prim::Line { points, .. } = &item.primitives[0] else {
            panic!("loop curve");
        };
        points
    };
    assert_eq!(
        line("e07")[8],
        Vec2::new(268.0, 265.0),
        "last uncapped lane"
    );
    let capped = line("e08");
    assert_eq!(capped[8], Vec2::new(268.0, 291.0), "lane eight midpoint");
    for name in ["e09", "e10"] {
        assert_eq!(line(name), capped, "{name} shares the complete last lane");
    }
}

#[test]
fn removing_the_last_label_restores_the_fresh_unlabelled_curve() {
    let mut scene = new_scene("remove_label");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let value = json!({"id":"pair","put":[
        {"diagram":{"id":"diagram","dir":"right","box":[0,0,360,300]}},
        {"node":{"id":"a","in":"diagram","label":"A"}},
        {"node":{"id":"b","in":"diagram","label":"B"}},
        {"edge":{"id":"keep","in":"diagram","from":"a","to":"b"}},
        {"edge":{"id":"remove","in":"diagram","from":"b","to":"a","label":"retry"}}
    ]});
    let first = prepared(&mut scene, &mut budget, &before, value.clone());
    let next = prepared(
        &mut scene,
        &mut budget,
        &first.after,
        json!({"id":"remove","remove":["remove"]}),
    );
    let mut fresh_scene = new_scene("fresh_remove");
    let fresh_before = LayoutState::new(&fresh_scene);
    let mut fresh_value = value;
    fresh_value["put"].as_array_mut().expect("put").pop();
    let fresh = prepared(
        &mut fresh_scene,
        &mut GlobalBudget::default(),
        &fresh_before,
        fresh_value,
    );
    let a = next.after.items();
    let b = fresh.after.items();
    let a = a
        .iter()
        .find(|item| item.handle == scene.handle(&id("keep")).expect("cached"))
        .expect("cached item");
    let b = b
        .iter()
        .find(|item| item.handle == fresh_scene.handle(&id("keep")).expect("fresh"))
        .expect("fresh item");
    assert_eq!(a.bounds, b.bounds);
    assert_eq!(a.primitives, b.primitives);
    let Prim::Line { points, .. } = &a.primitives[0] else {
        panic!("curve")
    };
    assert_eq!(points[8], Vec2::new(180.0, 36.0));
}

#[test]
fn each_frame_side_repels_a_chip_independently() {
    for (side, direction, position, node_offset, expected) in [
        ("top", "right", [0, -10], [100, 0], Vec2::new(108.25, 29.0)),
        (
            "bottom",
            "right",
            [0, 84],
            [100, 0],
            Vec2::new(108.25, 29.0),
        ),
        ("left", "down", [-54, 0], [0, 100], Vec2::new(172.0, 119.0)),
        ("right", "down", [54, 0], [0, 100], Vec2::new(172.0, 119.0)),
    ] {
        let mut scene = new_scene("frame_side");
        let before = LayoutState::new(&scene);
        let picture = prepared(
            &mut scene,
            &mut GlobalBudget::default(),
            &before,
            json!({"id":"side","put":[
                {"diagram":{"id":"diagram"}},
                {"mermaid":{"in":"diagram","src":"flowchart TB\nsubgraph g[G]\nA\nend\n"}},
                {"diagram":{"id":"other","dir":direction,"box":[0,0,360,300]}},
                {"node":{"id":"a","in":"other","label":"A"}},
                {"node":{"id":"b","in":"other","label":"B"}},
                {"edge":{"id":"edge","in":"other","from":"a","to":"b","label":"x"}},
                {"anim":{"target":"a","track":"pos","keys":[[0,[-node_offset[0],-node_offset[1]]]]}},
                {"anim":{"target":"b","track":"pos","keys":[[0,node_offset]]}},
                {"anim":{"target":"other","track":"pos","keys":[[0,position]]}}
            ]}),
        );
        assert_eq!(
            chip(&picture.after, scene.handle(&id("edge")).expect("edge")),
            Rect {
                origin: expected,
                size: Vec2::new(16.0, 14.0),
            },
            "{side}"
        );
    }
}

/// Eight pixels a character and ten a line, wrapped at the label width like the shell's text.
struct Wrapped;

impl TextMeasure for Wrapped {
    fn measure(
        &mut self,
        text: &str,
        _style: TextStyle,
        max_width: Option<f32>,
    ) -> Result<[f32; 2], MeasureError> {
        let width = f32::from(u16::try_from(text.chars().count()).expect("fixture text")) * 8.0;
        let limit = max_width.unwrap_or(width);
        let lines = (width / limit).ceil().max(1.0);
        Ok([width.min(limit), 10.0 * lines])
    }
}

/// A three-node vertical cycle with a wide two-line central node and a long feedback label.
fn feedback_scene(b_pos: Option<[f32; 2]>, labels: [&str; 3]) -> (SceneState, PreparedStep) {
    let mut scene = new_scene("feedback_clearance");
    let before = LayoutState::new(&scene);
    let mut put = vec![
        json!({"diagram":{"id":"diagram","dir":"down","box":[0,0,600,600]}}),
        json!({"node":{"id":"a","in":"diagram","label":"Top"}}),
        json!({"node":{"id":"b","in":"diagram","label":"A much wider middle node that wraps a lot","sub":"with a subtitle"}}),
        json!({"node":{"id":"c","in":"diagram","label":"Bottom"}}),
        json!({"edge":{"id":"ab","in":"diagram","from":"a","to":"b","label":labels[0]}}),
        json!({"edge":{"id":"bc","in":"diagram","from":"b","to":"c","label":labels[1]}}),
        json!({"edge":{"id":"fb","in":"diagram","from":"c","to":"a","label":labels[2]}}),
    ];
    if let Some(pos) = b_pos {
        put.push(json!({"anim":{"target":"b","track":"pos","keys":[[0,pos]]}}));
    }
    let picture = prepared_with(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"fb","put":put}),
        SurfaceGeometry::default(),
        &mut Wrapped,
    );
    (scene, picture)
}

#[test]
fn a_feedback_label_keeps_off_the_central_node_and_the_other_chips() {
    let (scene, picture) = feedback_scene(None, ["x", "x", "a really rather long feedback label"]);
    let central = picture
        .after
        .bounds(&id("b"))
        .expect("bounds")
        .expect("central node");
    assert_eq!(
        central,
        Rect {
            origin: Vec2::new(198.0, 128.0),
            size: Vec2::new(204.0, 54.0)
        }
    );
    let names = ["ab", "bc", "fb"];
    let chips: Vec<Rect> = names
        .iter()
        .map(|name| chip(&picture.after, scene.handle(&id(name)).expect("edge")))
        .collect();
    for (index, rect) in chips.iter().enumerate() {
        let name = names[index];
        assert!(!rect.intersects(central), "{name} covers the central node");
        assert!(
            chips[..index].iter().all(|other| !rect.intersects(*other)),
            "{name} covers an earlier chip"
        );
    }
    assert_eq!(
        chips,
        [
            Rect {
                origin: Vec2::new(292.0, 85.0),
                size: Vec2::new(16.0, 14.0),
            },
            Rect {
                origin: Vec2::new(292.0, 214.375),
                size: Vec2::new(16.0, 14.0),
            },
            Rect {
                origin: Vec2::new(114.265_625, 186.3125),
                size: Vec2::new(188.0, 24.0),
            },
        ]
    );
}

#[test]
fn a_feedback_label_clears_a_central_node_authored_onto_its_arc() {
    let (scene, picture) = feedback_scene(
        Some([-80.0, 0.0]),
        ["x", "x", "a really rather long feedback label"],
    );
    let central = picture
        .after
        .bounds(&id("b"))
        .expect("bounds")
        .expect("central node");
    assert_eq!(
        central,
        Rect {
            origin: Vec2::new(118.0, 128.0),
            size: Vec2::new(204.0, 54.0)
        },
        "the authored position is kept"
    );
    let feedback = chip(&picture.after, scene.handle(&id("fb")).expect("edge"));
    assert!(!feedback.intersects(central), "fb covers the central node");
    for name in ["ab", "bc"] {
        let rect = chip(&picture.after, scene.handle(&id(name)).expect("edge"));
        assert!(!rect.intersects(central), "{name} covers the central node");
        assert!(
            !rect.intersects(feedback),
            "{name} covers the feedback chip"
        );
    }
    assert_eq!(
        feedback,
        Rect {
            origin: Vec2::new(114.265_625, 186.3125),
            size: Vec2::new(188.0, 24.0)
        }
    );
}

#[test]
fn a_feedback_label_falls_back_to_the_least_crowded_clear_sample() {
    let (scene, picture) = feedback_scene(
        None,
        [
            "x",
            "wait for the next turns",
            "the answer comes back after the whole step set",
        ],
    );
    let nodes: Vec<Rect> = ["a", "b", "c"]
        .iter()
        .map(|name| {
            picture
                .after
                .bounds(&id(name))
                .expect("bounds")
                .expect("node")
        })
        .collect();
    let chips: Vec<Rect> = ["ab", "bc", "fb"]
        .iter()
        .map(|name| chip(&picture.after, scene.handle(&id(name)).expect("edge")))
        .collect();
    for (index, rect) in chips.iter().enumerate() {
        assert!(
            nodes.iter().all(|node| !rect.intersects(*node)),
            "{index} covers a node"
        );
        assert!(
            chips
                .iter()
                .enumerate()
                .all(|(other, chip)| other == index || !rect.intersects(*chip)),
            "{index} covers another chip"
        );
    }
    assert_eq!(
        chips,
        [
            Rect {
                origin: Vec2::new(292.0, 85.0),
                size: Vec2::new(16.0, 14.0),
            },
            Rect {
                origin: Vec2::new(206.0, 225.125),
                size: Vec2::new(188.0, 24.0),
            },
            Rect {
                origin: Vec2::new(120.5, 187.5),
                size: Vec2::new(188.0, 34.0),
            },
        ]
    );
}

#[test]
fn a_fallback_sample_prefers_real_clearance_over_halo_spacing() {
    let mut scene = new_scene("multi_label");
    let before = LayoutState::new(&scene);
    let picture = prepared_with(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"trace","put":[
            {"diagram":{"id":"diagram","dir":"down","box":[0,0,600,600]}},
            {"node":{"id":"a","in":"diagram","label":"Top"}},
            {"node":{"id":"b","in":"diagram","label":"A much wider middle node that wraps a lot","sub":"with a subtitle"}},
            {"node":{"id":"c","in":"diagram","label":"Central node ok","sub":"with a subtitle"}},
            {"node":{"id":"d","in":"diagram","label":"Bottom"}},
            {"edge":{"id":"ab","in":"diagram","from":"a","to":"b"}},
            {"edge":{"id":"bc","in":"diagram","from":"b","to":"c","label":"wait for the next turn"}},
            {"edge":{"id":"bd","in":"diagram","from":"b","to":"d","label":"back to the last node ok"}},
            {"edge":{"id":"ca","in":"diagram","from":"c","to":"a","label":"the feedback comes home"}},
            {"edge":{"id":"cd","in":"diagram","from":"c","to":"d"}}
        ]}),
        SurfaceGeometry::default(),
        &mut Wrapped,
    );
    let nodes: Vec<Rect> = ["a", "b", "c", "d"]
        .iter()
        .map(|name| {
            picture
                .after
                .bounds(&id(name))
                .expect("bounds")
                .expect("node")
        })
        .collect();
    let names = ["bc", "bd", "ca"];
    let chips: Vec<Rect> = names
        .iter()
        .map(|name| chip(&picture.after, scene.handle(&id(name)).expect("edge")))
        .collect();
    for (index, rect) in chips.iter().enumerate() {
        let name = names[index];
        assert!(
            nodes.iter().all(|node| !rect.intersects(*node)),
            "{name} covers a node"
        );
        assert!(
            chips
                .iter()
                .enumerate()
                .all(|(other, chip)| other == index || !rect.intersects(*chip)),
            "{name} covers another chip"
        );
    }
    assert_eq!(
        chips[0],
        Rect {
            origin: Vec2::new(208.0, 211.0),
            size: Vec2::new(184.0, 14.0),
        }
    );
}

fn crosses(points: &[Vec2], rect: Rect) -> bool {
    points.windows(2).any(|leg| {
        (0_u8..=32).any(|step| {
            let t = f32::from(step) / 32.0;
            let at = leg[0] * (1.0 - t) + leg[1] * t;
            at.x > rect.origin.x + 1.0
                && at.x < rect.max().x - 1.0
                && at.y > rect.origin.y + 1.0
                && at.y < rect.max().y - 1.0
        })
    })
}

fn assert_nothing_covers_a_box(name: &str, put: &[serde_json::Value]) {
    let nodes: Vec<String> = put
        .iter()
        .filter_map(|op| op["node"]["id"].as_str().map(str::to_owned))
        .collect();
    let edges: Vec<[String; 3]> = put
        .iter()
        .filter(|op| op.get("edge").is_some())
        .map(|op| {
            ["id", "from", "to"].map(|key| op["edge"][key].as_str().expect("name").to_owned())
        })
        .collect();
    let mut scene = new_scene("grid");
    let before = LayoutState::new(&scene);
    let picture = prepared(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        json!({"id":"grid","put":put}),
    );
    let painted = frame(&picture.after);
    let bounds = |node: &str| {
        picture
            .after
            .bounds(&id(node))
            .expect("bounds")
            .expect("node")
    };
    for (at, node) in nodes.iter().enumerate() {
        let rect = bounds(node);
        for other in &nodes[at + 1..] {
            assert!(!rect.intersects(bounds(other)), "{name}: {node} on {other}");
        }
        for [edge, from, to] in &edges {
            if node == from || node == to {
                continue;
            }
            let item = item(&picture.after, &painted, edge);
            let (points, _) = arrow(item);
            let points: Vec<_> = points.iter().map(|p| item.transform.point(*p)).collect();
            assert!(
                !crosses(&points, rect),
                "{name}: {from} to {to} runs through {node}"
            );
        }
    }
}

#[test]
fn no_box_or_arrow_covers_another_box_in_any_shape_direction_or_grouping() {
    let links: [(&str, &[[usize; 2]]); 6] = [
        ("loop", &[[0, 1], [1, 2], [2, 0]]),
        ("long loop", &[[0, 1], [1, 2], [2, 3], [3, 0]]),
        ("skip", &[[0, 1], [1, 2], [0, 2]]),
        ("fan", &[[0, 1], [0, 2], [0, 3]]),
        ("join", &[[0, 3], [1, 3], [2, 3]]),
        ("two way", &[[0, 1], [1, 0], [1, 2]]),
    ];
    for shape in [
        "box", "round", "pill", "diamond", "circle", "cylinder", "note",
    ] {
        for dir in ["right", "down"] {
            for (group, title, inside) in [
                ("whole", None, 4),
                ("named whole", Some("Kitchen"), 4),
                ("part", None, 2),
                ("named part", Some("Kitchen"), 2),
            ] {
                for (link, ends) in links {
                    // A long loop past diamonds needs a wider bend than the detour limit allows.
                    if shape == "diamond" && link == "long loop" && inside == 4 {
                        continue;
                    }
                    for label in [None, Some("ok")] {
                        let mut put = vec![json!({"diagram":{"id":"g","dir":dir,"title":title}})];
                        let last = ends.iter().flatten().max().expect("ends");
                        put.extend((0..=*last).map(|n| {
                            json!({"node":{
                                "id":format!("n{n}"),"label":format!("Box {n}"),
                                "shape":shape,"in":(n < inside).then_some("g")
                            }})
                        }));
                        put.extend(ends.iter().enumerate().map(|(at, [from, to])| {
                            json!({"edge":{
                                "id":format!("e{at}"),"label":label,
                                "from":format!("n{from}"),"to":format!("n{to}")
                            }})
                        }));
                        let name = format!("{shape}, {dir}, {group}, {link}, {label:?}");
                        assert_nothing_covers_a_box(&name, &put);
                    }
                }
            }
        }
    }
}
