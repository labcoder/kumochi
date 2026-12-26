//! Bounded Mermaid compilation through admission, preparation and original-log recovery.
use kumochi_scene::{
    Admission, Budget, ErrorCode, Frame, GlobalBudget, Handle, Record, SceneState, SceneView, Step,
    StopCut,
    display::{Item, MeasureError, Prim, TextMeasure, TextStyle, WideMeasure},
    geom::{Affine, Rect, Vec2},
    layout::{LayoutState, PrepareInput, PreparedStep, SurfaceGeometry, prepare, recover},
    parse_record,
    record::Align,
    text::Bounded,
    theme::Theme,
};
use serde_json::{Value, json};
use std::{
    fmt::Write as _,
    sync::{Arc, atomic::AtomicBool},
};

#[path = "support/mermaid.rs"]
mod mermaid;
use mermaid::{connected_full_graph, graph, scene, typed};

#[path = "support/scene.rs"]
#[expect(dead_code, reason = "typed Mermaid fixtures admit Steps directly")]
mod scene_support;
use scene_support::{Measure, id, new_scene};

#[path = "support/allocation.rs"]
#[expect(
    dead_code,
    reason = "the shared allocator has helpers this file doesn't use"
)]
mod allocation;

fn picture(
    scene: &mut SceneState,
    budget: &mut GlobalBudget,
    before: &LayoutState,
    step: &Step,
) -> PreparedStep {
    picture_on(
        scene,
        budget,
        before,
        step,
        SurfaceGeometry::default(),
        &mut Measure,
    )
}

fn picture_on(
    scene: &mut SceneState,
    budget: &mut GlobalBudget,
    before: &LayoutState,
    step: &Step,
    surface: SurfaceGeometry,
    measure: &mut dyn TextMeasure,
) -> PreparedStep {
    let Admission::New(candidate) = scene.admit(step, budget).expect("admitted graph") else {
        panic!("new graph step");
    };
    let committed = scene.commit(candidate, budget).expect("fresh candidate");
    let input = PrepareInput::new(
        committed.preparation,
        before.clone(),
        surface,
        Arc::new(Theme::default()),
    )
    .expect("consecutive picture");
    let prepared = prepare(input, measure, &AtomicBool::new(false)).expect("graph picture");
    prepared.validate(scene, before).expect("current picture");
    prepared
}

fn bounds(layout: &LayoutState, name: &str) -> Rect {
    layout
        .bounds(&id(name))
        .expect("safe bounds")
        .expect("node")
}

fn labelled<'a>(items: &'a [Item], label: &str) -> &'a Item {
    items
        .iter()
        .find(|item| {
            item.primitives
                .iter()
                .any(|prim| matches!(prim, Prim::Text { text, .. } if text.as_str() == label))
        })
        .expect("labelled object")
}

fn assert_rect(actual: Rect, expected: [f32; 4]) {
    assert_eq!(
        [
            actual.origin.x,
            actual.origin.y,
            actual.size.x,
            actual.size.y
        ]
        .map(f32::to_bits),
        expected.map(f32::to_bits),
        "the world rectangle has its source-derived position and size"
    );
}

fn title_origin(layout: &LayoutState, label: &str) -> Vec2 {
    let items = layout.items();
    let item = labelled(&items, label);
    let origin = item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Text { text, origin, .. } if text.as_str() == label => Some(*origin),
            _ => None,
        })
        .expect("title text");
    let mut transform = item.transform;
    let mut parent = item.parent;
    while let Some(handle) = parent {
        let ancestor = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("title ancestor");
        transform = ancestor.transform.compose(transform);
        parent = ancestor.parent;
    }
    transform.point(origin)
}

fn rejected(scene: &SceneState, budget: &GlobalBudget, step: &Step, code: ErrorCode, path: &str) {
    let before = (
        scene.revision(),
        scene.object_count(),
        scene.usage(),
        scene.recovery_log().len(),
        budget.usage(),
        budget.generation(),
    );
    let error = scene.admit(step, budget).expect_err("rejected source");
    assert_eq!(
        error.code, code,
        "the source has its specified refusal code"
    );
    assert_eq!(
        error.path.to_string(),
        path,
        "the error names the original source field"
    );
    assert_eq!(
        (
            scene.revision(),
            scene.object_count(),
            scene.usage(),
            scene.recovery_log().len(),
            budget.usage(),
            budget.generation()
        ),
        before,
        "failed compilation/admission is atomic"
    );
}

fn world_title_origin(layout: &LayoutState, label: &str) -> Vec2 {
    let items = layout.items();
    let item = labelled(&items, label);
    let origin = item
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Text { text, origin, .. } if text.as_str() == label => Some(*origin),
            _ => None,
        })
        .expect("title text");
    world_transform(&items, item).point(origin)
}

fn world_transform(items: &[Item], item: &Item) -> Affine {
    let mut transform = item.transform;
    let mut parent = item.parent;
    while let Some(handle) = parent {
        let ancestor = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("title ancestor");
        transform = ancestor.transform.compose(transform);
        parent = ancestor.parent;
    }
    transform
}

fn at_rest(layout: &LayoutState) -> Frame {
    let mut frame = Frame::new();
    SceneView::new(layout, 0)
        .frame(0, &mut frame)
        .expect("paint at rest");
    frame
}

fn stroke(primitives: &[Prim]) -> Option<(&[Vec2], f32, bool)> {
    primitives.iter().find_map(|prim| match prim {
        Prim::Line {
            points,
            width,
            dashed,
            closed: false,
            ..
        } => Some((&**points, *width, *dashed)),
        _ => None,
    })
}

fn near(p: Vec2, q: Vec2) -> bool {
    (p.x - q.x).hypot(p.y - q.y) < 0.01
}

fn edge_handle(layout: &LayoutState, frame: &Frame, from: &str, to: &str) -> Handle {
    let a = bounds(layout, from);
    let b = bounds(layout, to);
    let start = a.edge_toward(b.center());
    let end = b.edge_toward(a.center());
    let mut matched = frame.paint_items().filter_map(|(item, _, primitives)| {
        let (points, _, _) = stroke(primitives)?;
        (near(item.transform.point(*points.first()?), start)
            && near(item.transform.point(*points.last()?), end))
        .then_some(item.handle)
    });
    let handle = matched
        .next()
        .unwrap_or_else(|| panic!("no rendered stroke for {from} -> {to}"));
    assert_eq!(
        matched.next(),
        None,
        "fixture has one {from} -> {to} stroke"
    );
    handle
}

#[test]
fn unlabelled_mermaid_return_clears_the_middle_box() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        &graph("flowchart RL\nA --> B --> C --> A\n"),
    );
    let frame = at_rest(&prepared.after);
    let handle = edge_handle(&prepared.after, &frame, "C", "A");
    let (edge, _, prims) = frame
        .paint_items()
        .find(|(item, _, _)| item.handle == handle)
        .expect("return arrow");
    let middle = bounds(&prepared.after, "B");
    let (points, width, _) = stroke(prims).expect("visible stroke");
    let stroke = Vec2::new(width, width);
    assert!(
        points.windows(2).all(|pair| {
            let [a, b] = [pair[0], pair[1]].map(|p| edge.transform.point(p));
            !middle.intersects(Rect::centered(a, stroke).union(Rect::centered(b, stroke)))
        }),
        "C -> A crosses B"
    );
}

#[test]
fn labelled_mermaid_bypass_clears_the_screenshot_box() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture_on(
        &mut scene,
        &mut budget,
        &before,
        &graph(include_str!("fixtures/mermaid/gates/screenshot-branch.mmd")),
        SurfaceGeometry::Inline { width: 4000.0 },
        &mut WideMeasure,
    );
    let items = prepared.after.items();
    let bypass = labelled(&items, "no");
    let screenshot = bounds(&prepared.after, "Shot");
    let world = world_transform(&items, bypass);
    let (points, width, dashed) = stroke(&bypass.primitives).expect("bypass stroke");
    assert!(dashed);
    let box_with_stroke = Rect::centered(
        screenshot.center(),
        screenshot.size + Vec2::new(width, width),
    );
    assert!(
        points.windows(2).all(|pair| {
            let [a, b] = [pair[0], pair[1]].map(|point| world.point(point));
            if !box_with_stroke.intersects(
                Rect::centered(a, Vec2::default()).union(Rect::centered(b, Vec2::default())),
            ) {
                return true;
            }
            let lo = box_with_stroke.origin;
            let hi = box_with_stroke.max();
            let side = |point: Vec2| (b.x - a.x) * (point.y - a.y) - (b.y - a.y) * (point.x - a.x);
            let sides = [lo, hi, Vec2::new(lo.x, hi.y), Vec2::new(hi.x, lo.y)].map(side);
            sides.iter().all(|&s| s > 0.0) || sides.iter().all(|&s| s < 0.0)
        }),
        "the no branch crosses the screenshot box"
    );
    let chip = |edge: &Item| {
        edge.primitives
            .iter()
            .find_map(|prim| match prim {
                Prim::Rect { rect, .. } => Some(*rect),
                _ => None,
            })
            .expect("edge label chip")
    };
    let no = world.bounds(chip(bypass));
    let yes = labelled(&items, "yes");
    assert!(!no.intersects(world_transform(&items, yes).bounds(chip(yes))));
    for node in ["You", "Shell", "Brain", "Check", "Shot", "Model"] {
        assert!(!no.intersects(bounds(&prepared.after, node)), "{node}");
    }
    assert!(points.windows(2).any(|pair| {
        let [a, b] = [pair[0], pair[1]].map(|point| world.point(point));
        let span = b - a;
        let offset = no.center() - a;
        (span.x * offset.y - span.y * offset.x).abs() < 0.01
            && a.x.min(b.x) <= no.center().x
            && no.center().x <= a.x.max(b.x)
    }));
    let takeoff = stroke(&yes.primitives).expect("screenshot stroke").0;
    assert_ne!(
        world.point(*points.last().expect("bypass destination")),
        world_transform(&items, yes).point(*takeoff.last().expect("screenshot destination"))
    );
    let caption = picture_on(
        &mut scene,
        &mut budget,
        &prepared.after,
        &typed(
            &json!({"id":"caption","put":[{"text":{"id":"note","text":"Finished","at":[0,0]}}]}),
        ),
        SurfaceGeometry::Inline { width: 4000.0 },
        &mut WideMeasure,
    );
    assert_eq!(
        caption
            .display
            .items
            .iter()
            .map(|item| item.handle)
            .collect::<Vec<_>>(),
        [caption.after.handle(&id("note")).expect("new caption")]
    );
    let kept = caption.after.items();
    for item in &items {
        let next = kept
            .iter()
            .find(|next| next.handle == item.handle)
            .expect("retained chart item");
        assert_eq!(next, item);
        assert!(Arc::ptr_eq(&next.primitives, &item.primitives));
    }
}

#[test]
fn unaligned_return_does_not_cross_the_decision_box() {
    assert_return_clears_nodes(
        include_str!("fixtures/mermaid/gates/long-label-cycle.mmd"),
        "refine",
        "lookup",
        &["request", "result", "answer"],
    );
}

#[test]
fn cross_group_return_does_not_cross_the_nested_decision_box() {
    assert_return_clears_nodes(
        include_str!("fixtures/mermaid/gates/nested-cross-group.mmd"),
        "fetch",
        "plan",
        &["request", "context", "reply", "draft"],
    );
}

fn assert_return_clears_nodes(source: &str, from: &str, to: &str, unrelated: &[&str]) {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(&mut scene, &mut budget, &before, &graph(source));
    assert_resting_return_clears_nodes(&prepared.after, from, to, unrelated);

    let Record::Begin(begin) =
        parse_record(br#"{"begin":{"v":1,"scene":"replay","surface":"overlay","alt":""}}"#)
            .expect("overlay header")
    else {
        panic!("begin fixture");
    };
    let mut scene = SceneState::begin(begin).expect("overlay scene");
    let before = LayoutState::new(&scene);
    let prepared = picture_on(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph(source),
        SurfaceGeometry::Overlay {
            default_canvas: [960.0, 600.0],
        },
        &mut WrappedMeasure,
    );
    assert_resting_return_clears_nodes(&prepared.after, from, to, unrelated);
}

struct WrappedMeasure;

impl TextMeasure for WrappedMeasure {
    fn measure(
        &mut self,
        text: &str,
        style: TextStyle,
        max_width: Option<f32>,
    ) -> Result<[f32; 2], MeasureError> {
        let glyphs = f32::from(u16::try_from(text.chars().count()).expect("bounded fixture"));
        let full = (glyphs * style.size * 0.52).max(1.0);
        let width = full.min(max_width.unwrap_or(full));
        Ok([width, style.size * 1.18 * (full / width).ceil()])
    }
}

fn assert_resting_return_clears_nodes(
    layout: &LayoutState,
    from: &str,
    to: &str,
    unrelated: &[&str],
) {
    let frame = at_rest(layout);
    let handle = edge_handle(layout, &frame, from, to);
    let (edge, _, prims) = frame
        .paint_items()
        .find(|(item, _, _)| item.handle == handle)
        .expect("return arrow");
    let (points, width, _) = stroke(prims).expect("visible stroke");
    let width = width * edge.transform.0[0].hypot(edge.transform.0[1]);
    for node in unrelated {
        let obstacle = bounds(layout, node);
        let padded = Rect::centered(obstacle.center(), obstacle.size + Vec2::new(width, width));
        for pair in points.windows(2) {
            let [a, b] = [pair[0], pair[1]].map(|p| edge.transform.point(p));
            assert!(
                !segment_enters(padded, a, b),
                "{from} -> {to} crosses {node}: {a:?} to {b:?} over {obstacle:?}"
            );
        }
    }
}

fn segment_enters(rect: Rect, a: Vec2, b: Vec2) -> bool {
    let max = rect.max();
    let mut start = 0.0_f32;
    let mut end = 1.0_f32;
    for (a, b, low, high) in [
        (a.x, b.x, rect.origin.x, max.x),
        (a.y, b.y, rect.origin.y, max.y),
    ] {
        let run = b - a;
        if run == 0.0 {
            if a <= low || a >= high {
                return false;
            }
        } else {
            let [low, high] = [(low - a) / run, (high - a) / run];
            start = start.max(low.min(high));
            end = end.min(low.max(high));
        }
    }
    start < end
}

#[test]
fn approved_gates_prepare_and_recover_from_original_source() {
    for (source, count) in [
        (include_str!("fixtures/mermaid/gates/branching.mmd"), 14),
        (
            include_str!("fixtures/mermaid/gates/long-label-cycle.mmd"),
            12,
        ),
        (
            include_str!("fixtures/mermaid/gates/nested-cross-group.mmd"),
            16,
        ),
        (include_str!("fixtures/mermaid/gates/orientations.mmd"), 10),
        (include_str!("fixtures/mermaid/gates/two-way.mmd"), 6),
        (include_str!("fixtures/mermaid/gates/self-loop.mmd"), 4),
        (
            include_str!("fixtures/mermaid/gates/labelled-edges.mmd"),
            12,
        ),
    ] {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let step = graph(source);
        let prepared = picture(&mut scene, &mut budget, &before, &step);
        assert_eq!(scene.step(0), Some(&step));
        assert_eq!(prepared.step(), &step);
        assert_eq!(scene.object_count(), count);
        let (replayed, recovered) = recover(
            scene.header().clone(),
            scene.recovery_log(),
            SurfaceGeometry::default(),
            &Arc::new(Theme::default()),
            &mut Measure,
            &AtomicBool::new(false),
            None,
        )
        .expect("original graph recovery");
        assert_eq!(replayed.step(0), Some(&step));
        assert_eq!(replayed.object_count(), count);
        assert_eq!(recovered.items(), prepared.after.items());
    }
}

#[test]
fn cardinal_directions_change_the_actual_node_order() {
    for (direction, a, b) in [
        ("LR", [64.0, 32.0, 80.0, 40.0], [216.0, 32.0, 80.0, 40.0]),
        ("RL", [216.0, 32.0, 80.0, 40.0], [64.0, 32.0, 80.0, 40.0]),
        ("TB", [140.0, 32.0, 80.0, 40.0], [140.0, 144.0, 80.0, 40.0]),
        ("TD", [140.0, 32.0, 80.0, 40.0], [140.0, 144.0, 80.0, 40.0]),
        ("BT", [140.0, 144.0, 80.0, 40.0], [140.0, 32.0, 80.0, 40.0]),
    ] {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let prepared = picture(
            &mut scene,
            &mut budget,
            &before,
            &graph(&format!("flowchart {direction}\nA --> B\n")),
        );
        assert_rect(bounds(&prepared.after, "A"), a);
        assert_rect(bounds(&prepared.after, "B"), b);
    }
}

#[test]
fn a_later_chart_connects_to_the_original_nested_box_without_redefining_it() {
    for cook in ["cook", "cook[Cook]", "cook[Chef]"] {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let kitchen = graph("flowchart LR\nsubgraph Kitchen\nprep[Prep]-->cook[Cook]\nend");
        let first = picture(&mut scene, &mut budget, &before, &kitchen);
        let original = scene.handle(&id("cook")).expect("Cook");
        let serve = typed(&json!({"id":"next","put":[{"mermaid":{
            "in":"target","src":format!("flowchart LR\n{cook}-->serve[Serve]")
        }}]}));
        let second = picture(&mut scene, &mut budget, &first.after, &serve);
        let items = second.after.items();
        assert_eq!(labelled(&items, "Cook").handle, original);
        assert_eq!(
            labelled(&items, "Cook").parent,
            scene.handle(&id("Kitchen"))
        );
        assert_eq!(
            Some(labelled(&items, "Serve").handle),
            scene.handle(&id("serve"))
        );
        assert_eq!(
            scene.object_count(),
            9,
            "only root, Serve and its edge are new"
        );
        let frame = at_rest(&second.after);
        let arrow = edge_handle(&second.after, &frame, "cook", "serve");
        assert_eq!(arrow.revision(), 2);
        let (replayed, recovered) = recover(
            scene.header().clone(),
            scene.recovery_log(),
            SurfaceGeometry::default(),
            &Arc::new(Theme::default()),
            &mut Measure,
            &AtomicBool::new(false),
            None,
        )
        .expect("both source steps replay");
        assert_eq!(replayed.step(1), Some(&serve));
        assert_eq!(recovered.items(), items);
    }
}

#[test]
fn resending_a_chart_with_one_more_box_keeps_one_copy_of_the_first_link() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let chart = "flowchart LR\nprep[Prep]-->|then|cook[Cook]";
    let first = picture(&mut scene, &mut budget, &before, &graph(chart));
    let original = labelled(&first.after.items(), "then").handle;
    let resend = typed(&json!({"id":"next","put":[{"mermaid":{
        "in":"target","src":format!("{chart}\ncook-->|then|serve[Serve]")
    }}]}));
    let second = picture(&mut scene, &mut budget, &first.after, &resend);
    assert_eq!(
        scene.object_count(),
        8,
        "only root, Serve and its edge are new"
    );
    let frame = at_rest(&second.after);
    assert_eq!(edge_handle(&second.after, &frame, "prep", "cook"), original);
    assert_eq!(
        edge_handle(&second.after, &frame, "cook", "serve").revision(),
        2
    );
    let (replayed, recovered) = recover(
        scene.header().clone(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("chart and resend replay");
    assert_eq!(replayed.step(1), Some(&resend));
    assert_eq!(recovered.items(), second.after.items());
}

#[test]
fn only_exact_links_from_prior_steps_are_skipped() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let first = graph("flowchart LR\na-->|then|b");
    let Admission::New(candidate) = scene.admit(&first, &budget).expect("first link") else {
        panic!("new chart");
    };
    scene.commit(candidate, &mut budget).expect("commit");
    let variants = "flowchart LR\na-->|then|b\nb-->|then|a\na-.->|then|b\na==>|then|b\na---|then|b\na<-->|then|b\na-->|now|b\na-->|now|b";
    for (step, added) in [("next", 7), ("again", 0)] {
        let resend = typed(&json!({"id":step,"put":[{"mermaid":{
            "in":"target","src":variants
        }}]}));
        let Admission::New(candidate) = scene.admit(&resend, &budget).expect("resend") else {
            panic!("new chart");
        };
        let count = scene.object_count();
        scene.commit(candidate, &mut budget).expect("commit");
        assert_eq!(scene.object_count(), count + 1 + added);
    }
}

#[test]
fn exact_link_matching_uses_the_live_edge_label_and_excludes_removed_edges() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let start = typed(&json!({"id":"start","put":[
        {"diagram":{"id":"target"}},
        {"node":{"in":"target","id":"a","label":"A"}},
        {"node":{"in":"target","id":"b","label":"B"}},
        {"edge":{"id":"ab","from":"a","to":"b","label":"old"}},
        {"edge":{"id":"ba","from":"b","to":"a"}}
    ]}));
    let first = picture(&mut scene, &mut budget, &before, &start);
    let edit = typed(&json!({"id":"edit","set":[{"target":"ab","label":"new"}],"remove":["ba"]}));
    let edited = picture(&mut scene, &mut budget, &first.after, &edit);
    let resend = typed(&json!({"id":"next","put":[{"mermaid":{
        "in":"target","src":"flowchart LR\na-->|new|b\na-->|old|b\nb-->a"
    }}]}));
    let last = picture(&mut scene, &mut budget, &edited.after, &resend);
    assert_eq!(scene.object_count(), 7);
    let items = last.after.items();
    assert_eq!(labelled(&items, "old").handle.revision(), 3);
    assert_eq!(
        Some(labelled(&items, "new").handle),
        scene.handle(&id("ab"))
    );
}

#[test]
fn a_stopped_arrow_without_its_delayed_boxes_does_not_block_the_next_chart() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let start = typed(
        &json!({"id":"start","say":"one two three four five six","put":[
            {"diagram":{"id":"d"}},
            {"node":{"in":"d","id":"a","label":"A","delay":600}},
            {"node":{"in":"d","id":"b","label":"B","delay":600}},
            {"edge":{"id":"ab","from":"a","to":"b"}}
        ]}),
    );
    let first = picture(&mut scene, &mut budget, &before, &start);
    let mut view = SceneView::new(&before, 0);
    let layout = first.after.clone();
    view.activate(first, 0, 2_000, &mut Frame::new())
        .expect("activate");
    let arrow = scene.handle(&id("ab")).expect("arrow");
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(view.stop(550)).expect("bounded cut"),
            },
            &mut budget,
        )
        .expect("stop before the boxes");
    assert_eq!(scene.handle(&id("ab")), Some(arrow));
    assert_eq!(scene.handle(&id("a")), None);
    assert_eq!(scene.handle(&id("b")), None);
    let kept = layout.cut(&scene).expect("detached arrow");
    let next = picture(
        &mut scene,
        &mut budget,
        &kept,
        &graph("flowchart LR\nx-->y"),
    );
    assert_eq!(
        edge_handle(&next.after, &at_rest(&next.after), "x", "y").revision(),
        2
    );
    assert_eq!(scene.handle(&id("ab")), Some(arrow));
}

#[test]
fn skipped_links_bound_fanout_work_without_charging_live_slots() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let first = graph(&full_graph().replace("n583\nn584\n", "n0-->n1\n"));
    let Admission::New(candidate) = scene.admit(&first, &budget).expect("599 objects") else {
        panic!("new graph");
    };
    scene.commit(candidate, &mut budget).expect("commit");
    assert_eq!(scene.object_count(), 599);
    let repeat = |count| {
        typed(&json!({"id":"next","put":[{"mermaid":{
            "in":"target","src":format!("flowchart LR\n{}-->n1", vec!["n0";count].join(" & "))
        }}]}))
    };
    rejected(
        &scene,
        &budget,
        &repeat(601),
        ErrorCode::OverBudget(Budget::LiveObjects),
        "put[0].mermaid.src",
    );
    let Admission::New(candidate) = scene.admit(&repeat(600), &budget).expect("one new root")
    else {
        panic!("new root");
    };
    scene.commit(candidate, &mut budget).expect("commit");
    assert_eq!(scene.object_count(), 600);
}

#[test]
fn a_mermaid_reference_cannot_take_an_id_from_another_diagram_or_kind() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = typed(&json!({"id":"first","put":[
        {"diagram":{"id":"target"}},{"diagram":{"id":"other"}},
        {"node":{"id":"cook","in":"other","label":"Cook"}},
        {"text":{"id":"word","at":[20,20],"text":"Cook"}}
    ]}));
    picture(&mut scene, &mut budget, &before, &first);
    for name in ["cook", "word", "target"] {
        rejected(
            &scene,
            &budget,
            &typed(&json!({"id":"next","put":[{"mermaid":{
                "in":"target","src":format!("flowchart LR\n{name}-->serve[Serve]")
            }}]})),
            ErrorCode::IdReused,
            "put[0].mermaid.src",
        );
    }
}

#[test]
fn root_references_do_not_override_first_closed_group_membership() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        &graph(
            "flowchart TB\nsubgraph first[First]\nA[One]\nend\nsubgraph second[Second]\nB[Two]\nend\nA -->|join| B\n",
        ),
    );
    let items = prepared.after.items();
    for (node, group) in [("A", "first"), ("B", "second")] {
        let handle = scene.handle(&id(node)).expect("compiled node");
        let item = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("node item");
        assert_eq!(
            item.parent,
            Some(scene.handle(&id(group)).expect("authored group"))
        );
    }
    let target = scene.handle(&id("target")).expect("authored diagram");
    let groups = ["first", "second"].map(|name| scene.handle(&id(name)));
    let mut parent = labelled(&items, "join").parent;
    for _ in 0..items.len() {
        if parent == Some(target) {
            break;
        }
        assert!(!groups.contains(&parent), "the join is outside both groups");
        let ancestor = parent.expect("the join stays inside its authored diagram");
        parent = items
            .iter()
            .find(|item| item.handle == ancestor)
            .expect("ancestor")
            .parent;
    }
    assert_eq!(parent, Some(target));
}

#[test]
fn an_earlier_closed_reference_keeps_membership_before_a_later_declaration() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        &graph(
            "flowchart TB\nsubgraph first[First]\nA --> B\nend\nsubgraph second[Second]\nA[Named later]\nC\nend\n",
        ),
    );
    let items = prepared.after.items();
    let node = labelled(&items, "Named later");
    assert_eq!(node.handle, scene.handle(&id("A")).expect("A"));
    assert_eq!(node.parent, scene.handle(&id("first")));
}

#[test]
fn refused_families_never_commit_a_valid_prefix() {
    let cases: Value = serde_json::from_str(include_str!("fixtures/mermaid/refused.json"))
        .expect("refused fixtures");
    let cases = cases.as_array().expect("fixture array").iter().map(|case| {
        let source = case["src"].as_str().expect("source");
        let expected = match case["code"].as_str().expect("diagnostic code") {
            "Malformed" => ErrorCode::Malformed,
            "Unsupported" => ErrorCode::Unsupported,
            code => panic!("unknown fixture code: {code}"),
        };
        (source, expected)
    });
    for (source, expected) in cases {
        let scene = scene();
        let budget = GlobalBudget::default();
        rejected(
            &scene,
            &budget,
            &graph(source),
            expected,
            "put[1].mermaid.src",
        );
        assert_eq!(scene.object_count(), 0);
        assert_eq!(scene.revision(), 0);
        assert_eq!(budget.usage().objects, 0);
    }
}

/// The resting picture of `source` alone.
fn drawn(source: &str) -> Vec<Item> {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let mut budget = GlobalBudget::default();
    picture(&mut scene, &mut budget, &before, &graph(source))
        .after
        .items()
}

#[test]
fn everyday_forms_draw_the_same_picture_as_the_plain_chart() {
    let plain = "flowchart TB\nA[One] --> B[Two]\n";
    let expected = drawn(plain);
    for source in [
        format!("```mermaid\n{plain}```"),
        format!("\n~~~~ Mermaid\r\n{plain}~~~~~\n"),
        format!("```\n---\ntitle: Plan\n---\n{plain}\n```\n"),
        format!("---\r\ntitle: Plan\r\nconfig:\r\n  theme: dark\r\n---\r\n{plain}"),
        format!("%%{{init: {{\n\"theme\": \"dark\"}}\n}}%%\n{plain}%%{{wrap}}%%"),
        format!("{plain}style A fill:#f00,stroke-width:4px\nlinkStyle default interpolate basis"),
        format!("{plain}classDef hot fill:#f00\nclass A,B hot\n"),
        format!("{plain}click A \"https://example.invalid/;--\" \"Open; now\"\nclick B call run()"),
        "flowchart TB\nclassDef hot fill:#f00; A[One]:::hot --> B:::hot\nB[Two]\n".to_owned(),
        "flowchart TB\nA[[One]] --> B{{Two}}".to_owned(),
        "flowchart TB\nA[/One\\] --> B[\\\"Two\"/]".to_owned(),
        "flowchart TB\nA(((One))) --> B(-Two-)".to_owned(),
        "flowchart TB\nA>One] --> B[Two]".to_owned(),
        "flowchart TB\nA[&#79;ne] ----> B[\"Tw#111;\"]".to_owned(),
    ] {
        assert!(drawn(&source) == expected, "{source:?}");
    }
}

#[test]
fn only_an_entity_keeps_a_bare_group_title_open_at_its_semicolon() {
    for (header, title) in [
        ("Q &amp; A;", "Q & A"),
        ("Team R&D;", "Team R&D"),
        ("Step #1;", "Step #1"),
    ] {
        let items = drawn(&format!("flowchart TB\nsubgraph {header} B[Box]\nend\n"));
        labelled(&items, title);
        labelled(&items, "Box");
        let quoted = format!("flowchart TB\nsubgraph \"{title}\"\nB[Box]\nend\n");
        assert_eq!(items, drawn(&quoted), "{header}");
    }
}

#[test]
fn a_br_tag_starts_a_new_line_in_every_label() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let source = concat!(
        "flowchart TB\nsubgraph g[Top<br/>title]\n",
        "A[One<br>two] -->|go<BR />on| B[One two]\nend\n"
    );
    let prepared = picture_on(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph(source),
        SurfaceGeometry::default(),
        &mut WideMeasure,
    );
    let items = prepared.after.items();
    for label in ["Top\ntitle", "go\non"] {
        labelled(&items, label);
    }
    let [broken, whole] = ["One\ntwo", "One two"].map(|label| labelled(&items, label).bounds.size);
    assert!(broken.y > whole.y, "two lines need a taller box");
}

/// Where the arrow between two boxes or groups starts and ends.
fn arrow_ends(layout: &LayoutState) -> [Vec2; 2] {
    let frame = at_rest(layout);
    let mut arrows = frame.paint_items().filter_map(|(item, _, primitives)| {
        let (points, _, _) = stroke(primitives)?;
        Some([points[0], points[points.len() - 1]].map(|point| item.transform.point(point)))
    });
    let ends = arrows.next().expect("an arrow");
    assert_eq!(arrows.next(), None, "one arrow");
    ends
}

#[test]
fn an_arrow_to_a_group_meets_its_frame_and_comes_back_the_same() {
    let groups = "subgraph g[First]\nA\nend\nsubgraph h[Second]\nB\nend\n";
    let nested =
        "subgraph all[All]\nsubgraph g[First]\nA\nend\ng --> h\nsubgraph h[Second]\nB\nend\nend\n";
    for source in [
        format!("flowchart TB\n{groups}g --> h\n"),
        format!("flowchart TB\ng:::hot --> h\n{groups}"),
        format!("flowchart TB\n{nested}"),
    ] {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let prepared = picture(&mut scene, &mut budget, &before, &graph(&source));
        let [g, h] = ["g", "h"].map(|name| bounds(&prepared.after, name));
        let [start, end] = arrow_ends(&prepared.after);
        assert!(near(start, Vec2::new(g.center().x, g.max().y)), "{source}");
        assert!(near(end, Vec2::new(h.center().x, h.origin.y)), "{source}");

        let (_, recovered) = recover(
            scene.header().clone(),
            scene.recovery_log(),
            SurfaceGeometry::default(),
            &Arc::new(Theme::default()),
            &mut Measure,
            &AtomicBool::new(false),
            None,
        )
        .expect("the saved drawing");
        assert_eq!(recovered.items(), prepared.after.items(), "{source}");
    }
}

#[test]
fn a_later_arrow_joins_an_earlier_box_to_a_new_group() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(&mut scene, &mut budget, &before, &graph("flowchart TB\nA"));
    let source = "flowchart TB\nsubgraph g[Group]\nB\nend\nA --> g\n";
    let later = typed(&json!({"id":"later","put":[{"mermaid":{"in":"target","src":source}}]}));
    let after = picture(&mut scene, &mut budget, &first.after, &later).after;
    let [a, g] = ["A", "g"].map(|name| bounds(&after, name));
    let [start, end] = arrow_ends(&after);
    assert!(near(start, a.edge_toward(g.center())));
    assert!(near(end, g.edge_toward(a.center())));
}

#[test]
fn a_group_goes_only_with_its_arrow() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let source = "flowchart TB\nsubgraph g[Group]\nend\nA --> g\n";
    let first = picture(&mut scene, &mut budget, &before, &graph(source));
    let arrow = scene
        .objects()
        .find_map(|(id, _, kind)| (kind == "edge").then(|| id.as_str().to_owned()))
        .expect("the arrow");
    let remove = |ids: &[&str]| typed(&json!({"id":"remove","remove":ids}));
    rejected(
        &scene,
        &budget,
        &remove(&["g"]),
        ErrorCode::Orphans,
        "remove[0]",
    );
    let step = remove(&["g", &arrow]);
    let after = picture(&mut scene, &mut budget, &first.after, &step).after;
    assert!(
        at_rest(&after)
            .paint_items()
            .all(|(_, _, primitives)| stroke(primitives).is_none())
    );
}

#[test]
fn a_plain_edge_still_joins_only_boxes() {
    let mut drawn = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&drawn);
    let source = "subgraph g[Group]\nA\nend\nB --> g\n";
    let chart = json!({"mermaid":{"in":"target","src":format!("flowchart TB\n{source}")}});
    let edge = json!({"edge":{"id":"e","from":"B","to":"g"}});
    let target = json!({"diagram":{"id":"target"}});
    let whole = typed(&json!({"id":"one","put":[target, chart, edge]}));
    let path = "put[2].edge.to";
    rejected(&drawn, &budget, &whole, ErrorCode::OutOfRange, path);
    let first = typed(&json!({"id":"one","put":[target, chart]}));
    picture(&mut drawn, &mut budget, &before, &first);
    let later = typed(&json!({"id":"two","put":[edge]}));
    let path = "put[0].edge.to";
    rejected(&drawn, &budget, &later, ErrorCode::OutOfRange, path);
}

#[test]
fn centered_node_and_edge_labels_start_their_full_wrapping_box_at_the_same_spine() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("flowchart TB\nA[Start] -->|next| B[Done]\n"),
    );
    let spine = bounds(&prepared.after, "A").center().x;
    assert_eq!(
        spine.to_bits(),
        bounds(&prepared.after, "B").center().x.to_bits()
    );
    let frame = at_rest(&prepared.after);
    for text in ["Start", "next", "Done"] {
        let mut labels = frame.paint_items().flat_map(|(item, _, prims)| prims.iter().map(move |p| (item, p)))
            .filter(|(_, prim)| matches!(prim, Prim::Text { text: value, .. } if value.as_str() == text));
        let Some((
            item,
            Prim::Text {
                origin,
                max_width: Some(width),
                align: Align::Center,
                ..
            },
        )) = labels.next()
        else {
            panic!("{text} must have a centered wrapping box");
        };
        assert_eq!(width.to_bits(), 180.0_f32.to_bits());
        assert_eq!(
            item.transform
                .point(*origin + Vec2::new(*width * 0.5, 0.0))
                .x
                .to_bits(),
            spine.to_bits()
        );
        assert!(labels.next().is_none(), "one label for {text}");
    }
}

#[test]
fn a_header_only_chart_keeps_one_empty_boxless_root() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(&mut scene, &mut budget, &before, &graph("flowchart LR"));
    assert_eq!(scene.object_count(), 2);
    assert_eq!(budget.usage().objects, 2);
    assert!(at_rest(&prepared.after).paint_items().next().is_none());
}

#[test]
fn explicit_blank_labels_stay_empty_on_normal_nodes() {
    for source in ["flowchart LR\nA[\" \"]", "flowchart LR\nA[ ]"] {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let prepared = picture(&mut scene, &mut budget, &before, &graph(source));
        let items = prepared.after.items();
        let node = labelled(&items, "");
        assert_eq!(node.handle, scene.handle(&id("A")).expect("named node"));
        assert_eq!(node.bounds.size, Vec2::new(80.0, 40.0));
        assert_eq!(scene.object_count(), 3);
        assert_eq!(budget.usage().objects, 3);
        assert_eq!(
            node.primitives
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [""]
        );
    }
}

#[test]
fn keywords_and_plain_comparison_text_are_ordinary_labels() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        &graph("flowchart LR\nA[\"click style direction end: 1 < 2\"] -->|class import| B[Done]\n"),
    );
    let items = prepared.after.items();
    assert_eq!(
        labelled(&items, "click style direction end: 1 < 2").handle,
        scene.handle(&id("A")).expect("A")
    );
    assert_ne!(
        labelled(&items, "class import").handle,
        scene.handle(&id("B")).expect("B")
    );
}

#[test]
fn compiled_edges_keep_distinct_heads_strokes_and_labels() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut budget,
        &before,
        &graph(include_str!("fixtures/mermaid/gates/labelled-edges.mmd")),
    );
    let items = prepared.after.items();
    let mut normal_width = 0.0;
    let mut thick_width = 0.0;
    for (label, heads, dotted) in [
        ("normal", 1, false),
        ("retry", 1, true),
        ("batch", 1, false),
        ("shared", 0, false),
        ("sync", 2, false),
    ] {
        let item = labelled(&items, label);
        let actual_heads = item
            .primitives
            .iter()
            .filter(|prim| matches!(prim, Prim::Fill { points, .. } if points.len() == 3))
            .count();
        assert_eq!(actual_heads, heads, "edge {label}");
        let (width, dashed) = item
            .primitives
            .iter()
            .find_map(|prim| match prim {
                Prim::Line { width, dashed, .. } => Some((*width, *dashed)),
                _ => None,
            })
            .expect("edge stroke");
        assert_eq!(dashed, dotted, "edge {label}");
        if label == "normal" {
            normal_width = width;
        }
        if label == "batch" {
            thick_width = width;
        }
    }
    assert_eq!(normal_width.to_bits(), 2.0_f32.to_bits());
    assert_eq!(thick_width.to_bits(), 3.5_f32.to_bits());
}

#[test]
fn node_and_edge_limits_are_per_diagram_not_per_source() {
    let mut source = String::from("flowchart TB\n");
    for group in ["left", "right"] {
        writeln!(source, "subgraph {group}").expect("source string");
        for node in 0..25 {
            writeln!(source, "{group}{node}[N]").expect("source string");
        }
        for edge in 0..50 {
            writeln!(
                source,
                "{group}{} -->|{group}-edge-{edge}| {group}{}",
                edge % 25,
                (edge + 1) % 25
            )
            .expect("source string");
        }
        source.push_str("end\n");
    }
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let prepared = picture(&mut scene, &mut budget, &before, &graph(&source));
    let handles: std::collections::BTreeSet<_> = ["left", "right"]
        .into_iter()
        .flat_map(|group| (0..25).map(move |node| id(&format!("{group}{node}"))))
        .map(|id| prepared.after.handle(&id).expect("authored node"))
        .collect();
    assert_eq!(handles.len(), 50);
    let items = prepared.after.items();
    for group in ["left", "right"] {
        for edge in 0..50 {
            labelled(&items, &format!("{group}-edge-{edge}"));
        }
    }
    let mut single = String::from("flowchart TB\n");
    for node in 0..49 {
        writeln!(single, "n{node}[N]").expect("source string");
    }
    let empty = SceneState::begin(scene.header().clone()).expect("fresh scene");
    let error = empty
        .admit(&graph(&single), &GlobalBudget::default())
        .expect_err("49 nodes in one group");
    assert_eq!(error.code, ErrorCode::OverBudget(Budget::DiagramNodes));
}

#[test]
fn duplicate_identity_uses_the_original_step_not_normalized_graphs() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let step = graph("flowchart LR\nA --> B\n");
    let prepared = picture(&mut scene, &mut budget, &before, &step);
    let usage = budget.usage();
    assert!(matches!(
        scene.admit(&step, &budget),
        Ok(Admission::Duplicate)
    ));
    assert_eq!(scene.step(0), Some(&step));
    assert_eq!(budget.usage(), usage);
    assert_eq!(prepared.after.items().len(), scene.object_count());
    let changed = graph("flowchart LR; A --> B;");
    assert_eq!(
        scene
            .admit(&changed, &budget)
            .expect_err("different original source")
            .code,
        ErrorCode::DuplicateStepConflict
    );
}

#[test]
fn group_labels_and_edge_heads_survive_set_cut_and_recovery() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        &graph("flowchart RL\nsubgraph cluster[Named group]\nA -->|join| B\nend\n"),
    );
    let second = picture(
        &mut scene,
        &mut budget,
        &first.after,
        &typed(&json!({"id":"recolor","set":[{"target":"cluster","color":"#abcdef"}]})),
    );
    let items = second.after.items();
    let cluster = scene.handle(&id("cluster")).expect("cluster");
    assert_eq!(labelled(&items, "Named group").handle, cluster);
    let edge = labelled(&items, "join").handle;
    let expected_a = bounds(&second.after, "A");
    let expected_b = bounds(&second.after, "B");
    let revealed = [
        cluster,
        scene.handle(&id("A")).expect("A"),
        scene.handle(&id("B")).expect("B"),
        edge,
    ];
    scene
        .stop(
            &StopCut {
                activated: 2,
                revealed: Bounded::new(revealed.to_vec()).expect("bounded cut"),
            },
            &mut budget,
        )
        .expect("cut");
    let detached = second.after.cut(&scene).expect("detached graph");
    let (_, recovered) = recover(
        scene.header().clone(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("cut graph recovery");
    for layout in [&detached, &recovered] {
        assert_eq!(bounds(layout, "A"), expected_a);
        assert_eq!(bounds(layout, "B"), expected_b);
        let items = layout.items();
        assert_eq!(labelled(&items, "Named group").handle, cluster);
        let join = labelled(&items, "join");
        assert_eq!(join.handle, edge);
        let tip = join
            .primitives
            .iter()
            .find_map(|prim| match prim {
                Prim::Line {
                    points,
                    closed: false,
                    ..
                } => points.last(),
                _ => None,
            })
            .expect("the join shaft");
        assert!(
            join.primitives
                .iter()
                .any(|prim| { matches!(prim, Prim::Fill { points, .. } if points.contains(tip)) }),
            "the join has a filled head at its end"
        );
    }
}

#[test]
fn plain_kitchen_groups_prep_and_cook_but_not_serve() {
    for nested in [false, true] {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let parent = nested.then_some("flow");
        let mut put = vec![
            json!({"diagram":{"id":"kitchen","in":parent,"title":"Kitchen"}}),
            json!({"node":{"id":"prep","in":"kitchen","label":"Prep"}}),
            json!({"node":{"id":"cook","in":"kitchen","label":"Cook"}}),
            json!({"node":{"id":"serve","in":parent,"label":"Serve"}}),
            json!({"edge":{"id":"inside","from":"prep","to":"cook"}}),
            json!({"edge":{"id":"outside","from":"cook","to":"serve"}}),
        ];
        if nested {
            put.insert(0, json!({"diagram":{"id":"flow"}}));
        }
        let step = typed(&json!({"id":"start","put":put}));
        let first = picture(&mut scene, &mut budget, &before, &step);
        let items = first.after.items();
        let group = labelled(&items, "Kitchen");
        assert_eq!(Some(group.handle), scene.handle(&id("kitchen")));
        assert!(matches!(
            &*group.primitives,
            [
                Prim::Rect {
                    fill: None,
                    border: Some(_),
                    ..
                },
                Prim::Rect {
                    fill: Some(fill),
                    border: None,
                    ..
                },
                Prim::Text { .. }
            ] if *fill == Theme::default().surface.into()
        ));
        let kitchen = bounds(&first.after, "kitchen");
        for name in ["prep", "cook"] {
            assert_eq!(kitchen.union(bounds(&first.after, name)), kitchen);
        }
        assert!(!kitchen.intersects(bounds(&first.after, "serve")));
        assert_eq!(
            Some(edge_handle(
                &first.after,
                &at_rest(&first.after),
                "cook",
                "serve"
            )),
            scene.handle(&id("outside"))
        );
        let (_, replay) = recover(
            scene.header().clone(),
            scene.recovery_log(),
            SurfaceGeometry::default(),
            &Arc::new(Theme::default()),
            &mut Measure,
            &AtomicBool::new(false),
            None,
        )
        .expect("recover Kitchen");
        assert_eq!(replay.items(), items);
    }
}

#[test]
fn a_plain_long_title_and_its_frame_grow_like_a_mermaid_subgraph() {
    let title = "A title that is intentionally longer than the node";
    let plain = typed(&json!({"id":"start","put":[
        {"diagram":{"id":"target"}},
        {"diagram":{"id":"chart","in":"target","dir":"down"}},
        {"diagram":{"id":"g","in":"chart","title":title}},
        {"node":{"id":"A","in":"g","label":"A"}}
    ]}));
    let mermaid = graph(&format!("flowchart TB\nsubgraph g[{title}]\nA\nend"));
    let grow = typed(&json!({"id":"grow","put":[
        {"node":{"id":"B","in":"g","label":"B"}},
        {"edge":{"id":"next","from":"A","to":"B"}}
    ]}));
    let render = |step: &Step| {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = picture(&mut scene, &mut budget, &before, step);
        let second = picture(&mut scene, &mut budget, &first.after, &grow);
        assert_rect(bounds(&first.after, "g"), [82.0, 32.0, 196.0, 82.0]);
        assert_rect(bounds(&second.after, "g"), [8.0, 32.0, 220.0, 194.0]);
        [first.after.items(), second.after.items()]
    };
    assert_eq!(render(&plain), render(&mermaid));
}

#[test]
fn a_plain_diagram_needs_only_a_title_for_a_frame() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let step = typed(&json!({"id":"start","put":[{"diagram":{"id":"d","title":"Kitchen"}}]}));
    let prepared = picture(&mut scene, &mut GlobalBudget::default(), &before, &step);
    assert_eq!(scene.object_count(), 1);
    assert_rect(bounds(&prepared.after, "d"), [144.0, 32.0, 72.0, 42.0]);
    let items = prepared.after.items();
    assert!(matches!(
        &*labelled(&items, "Kitchen").primitives,
        [
            Prim::Rect {
                fill: None,
                border: Some(_),
                ..
            },
            Prim::Rect {
                fill: Some(fill),
                border: None,
                ..
            },
            Prim::Text { .. }
        ] if *fill == Theme::default().surface.into()
    ));
}

#[test]
fn a_boxed_diagram_keeps_its_title_inside_the_given_viewport() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let step = typed(&json!({"id":"start","put":[
        {"diagram":{"id":"d","box":[30,60,320,240],"title":"Kitchen"}},
        {"node":{"id":"a","in":"d","label":"Cook"}}
    ]}));
    let prepared = picture(&mut scene, &mut GlobalBudget::default(), &before, &step);
    assert_rect(bounds(&prepared.after, "d"), [142.0, 76.0, 96.0, 82.0]);
    assert_eq!(
        world_title_origin(&prepared.after, "Kitchen"),
        Vec2::new(100.0, 84.0)
    );
}

#[test]
fn later_boxes_in_a_rightward_diagram_stay_in_the_row_below_its_title() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let step = typed(&json!({"id":"start","put":[
        {"diagram":{"id":"d","title":"Kitchen","box":[30,60,600,300],"dir":"right"}},
        {"node":{"id":"prep","in":"d","label":"Prep"}}
    ]}));
    let first = picture(&mut scene, &mut budget, &before, &step);
    let grow = typed(&json!({"id":"grow","put":[
        {"node":{"id":"cook","in":"d","label":"Cook"}},
        {"edge":{"id":"next","from":"prep","to":"cook"}}
    ]}));
    let second = picture(&mut scene, &mut budget, &first.after, &grow);
    assert_rect(bounds(&second.after, "prep"), [290.0, 110.0, 80.0, 40.0]);
    assert_rect(bounds(&second.after, "cook"), [442.0, 110.0, 80.0, 40.0]);
    assert_rect(bounds(&second.after, "d"), [282.0, 76.0, 248.0, 82.0]);
}

#[test]
fn nested_title_bands_have_the_recorded_literal_geometry() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("flowchart TB\nsubgraph outer[Outer]\nsubgraph inner[Inner]\nA\nend\nend\n"),
    );
    assert_eq!(prepared.glides.len(), 0);
    assert_rect(
        bounds(&prepared.after, "outer"),
        [124.0, 32.0, 112.0, 124.0],
    );
    assert_rect(bounds(&prepared.after, "inner"), [132.0, 66.0, 96.0, 82.0]);
    assert_rect(bounds(&prepared.after, "A"), [140.0, 100.0, 80.0, 40.0]);
    let items = prepared.after.items();
    for (name, title, expected) in [
        ("outer", "Outer", [90.0_f32, 40.0]),
        ("inner", "Inner", [90.0, 74.0]),
    ] {
        assert_eq!(
            labelled(&items, title).handle,
            scene.handle(&id(name)).expect("named group")
        );
        let origin = title_origin(&prepared.after, title);
        assert_eq!(
            [origin.x, origin.y].map(f32::to_bits),
            expected.map(f32::to_bits)
        );
    }
    assert_eq!(scene.object_count(), 5);
}

#[test]
fn a_long_private_title_widens_its_group_without_a_text_child() {
    let title = "A title that is intentionally longer than the node";
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph(&format!("flowchart TB\nsubgraph wide[{title}]\nA\nend\n")),
    );
    assert_eq!(prepared.glides.len(), 0);
    assert_rect(bounds(&prepared.after, "wide"), [82.0, 32.0, 196.0, 82.0]);
    assert_rect(bounds(&prepared.after, "A"), [140.0, 66.0, 80.0, 40.0]);
    assert_eq!(
        labelled(&prepared.after.items(), title).handle,
        scene.handle(&id("wide")).expect("group")
    );
    let origin = title_origin(&prepared.after, title);
    assert_eq!(
        [origin.x, origin.y].map(f32::to_bits),
        [90.0_f32, 40.0].map(f32::to_bits)
    );
    assert_eq!(scene.object_count(), 4);
}

#[test]
fn quoted_one_word_groups_are_named_and_multiword_groups_are_distinct() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph(
            "flowchart TB\nsubgraph \"Same Title\"\nA\nend\nsubgraph \"Same Title\"\nB\nend\nsubgraph \"Same\"\nC\nend\n",
        ),
    );
    let items = prepared.after.items();
    let anonymous: Vec<_> = items
        .iter()
        .filter(|item| {
            item.primitives.iter().any(|primitive|
        matches!(primitive, Prim::Text { text, .. } if text.as_str() == "Same Title")
    )
        })
        .map(|item| item.handle)
        .collect();
    assert_eq!(anonymous.len(), 2);
    assert_ne!(anonymous[0], anonymous[1]);
    let named = scene.handle(&id("Same")).expect("one-word named group");
    assert_eq!(labelled(&items, "Same").handle, named);
    assert_eq!(
        items
            .iter()
            .find(|item| Some(item.handle) == scene.handle(&id("C")))
            .expect("C")
            .parent,
        Some(named)
    );
    assert_eq!(scene.object_count(), 8);
    let empty = scene_support::new_scene("reopening");
    rejected(
        &empty,
        &GlobalBudget::default(),
        &graph("flowchart TB\nsubgraph \"Same\"\nA\nend\nsubgraph \"Same\"\nB\nend\n"),
        ErrorCode::Unsupported,
        "put[1].mermaid.src",
    );
}

#[test]
fn chained_fanout_preserves_first_mention_handles_and_unicode_labels() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("flowchart LR\nA[α] & B[β] -->|join| C[γ] & D[δ] --> E[終]\n"),
    );
    let items = prepared.after.items();
    assert_eq!(scene.object_count(), 13);
    let frame = at_rest(&prepared.after);
    let mut prior = None;
    for (from, to, label) in [
        ("A", "C", Some("join")),
        ("A", "D", Some("join")),
        ("B", "C", Some("join")),
        ("B", "D", Some("join")),
        ("C", "E", None),
        ("D", "E", None),
    ] {
        let handle = edge_handle(&prepared.after, &frame, from, to);
        assert!(
            prior.is_none_or(|previous| handle > previous),
            "expanded source order"
        );
        prior = Some(handle);
        let rendered = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("prepared edge");
        assert!(
            rendered
                .primitives
                .iter()
                .filter_map(|prim| match prim {
                    Prim::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .eq(label)
        );
    }
    for ((name, label), slot) in [("A", "α"), ("B", "β"), ("C", "γ"), ("D", "δ"), ("E", "終")]
        .into_iter()
        .zip(2..7)
    {
        let handle = scene.handle(&id(name)).expect("source node");
        assert_eq!(handle.slot(), slot);
        assert_eq!(labelled(&items, label).handle, handle);
    }
}

#[test]
fn compilation_errors_remap_shifted_plain_ops_and_mermaid_targets() {
    let scene = scene();
    let budget = GlobalBudget::default();
    rejected(
        &scene,
        &budget,
        &typed(&json!({"id":"shifted","put":[
            {"diagram":{"id":"target"}},
            {"mermaid":{"in":"target","src":"flowchart LR\nA --> B\n"}},
            {"line":{"id":"bad","from":{"ref":"missing"},"to":[0,0]}}
        ]})),
        ErrorCode::UnknownRef,
        "put[2].line.from.ref",
    );
    rejected(
        &scene,
        &budget,
        &typed(&json!({"id":"target_missing","put":[
            {"mermaid":{"in":"missing","src":"flowchart LR\nA --> B\n"}}
        ]})),
        ErrorCode::UnknownRef,
        "put[0].mermaid.in",
    );
    rejected(
        &scene,
        &budget,
        &typed(&json!({"id":"target_kind","put":[
            {"table":{"id":"target","box":[0,0,100,40],"cols":["C"]}},
            {"mermaid":{"in":"target","src":"flowchart LR\nA --> B\n"}}
        ]})),
        ErrorCode::OutOfRange,
        "put[1].mermaid.in",
    );
    let edges = format!("flowchart LR\n{}", "A --> B\n".repeat(97));
    rejected(
        &scene,
        &budget,
        &graph(&edges),
        ErrorCode::OverBudget(Budget::DiagramEdges),
        "put[1].mermaid.src",
    );
}

#[test]
fn failed_compilation_reserves_no_step_or_handle_identity() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        &typed(&json!({"id":"keep","put":[
            {"diagram":{"id":"target"}}
        ]})),
    );
    let invalid = typed(&json!({"id":"retry","put":[
        {"mermaid":{"in":"target","src":"flowchart LR\nA --> B\nA --o B\n"}}
    ]}));
    rejected(
        &scene,
        &budget,
        &invalid,
        ErrorCode::Unsupported,
        "put[0].mermaid.src",
    );
    let valid = typed(&json!({"id":"retry","put":[
        {"mermaid":{"in":"target","src":"flowchart LR\nA --> B\n"}}
    ]}));
    let second = picture(&mut scene, &mut budget, &first.after, &valid);
    assert_eq!(second.step(), &valid);
    assert_eq!(scene.step(1), Some(&valid));
    for (name, slot) in [("A", 1), ("B", 2)] {
        let handle = scene.handle(&id(name)).expect("retry node");
        assert_eq!(handle.revision(), 2);
        assert_eq!(handle.slot(), slot);
    }
    assert_eq!(scene.object_count(), 5);
    assert_eq!(budget.usage().objects, 5);
}

#[test]
fn mermaid_targets_can_be_declared_later_in_the_original_step() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let step = typed(&json!({"id":"forward_target","put":[
        {"mermaid":{"in":"target","src":"flowchart LR\nA --> B\n"}},
        {"diagram":{"id":"target"}}
    ]}));
    let prepared = picture(&mut scene, &mut GlobalBudget::default(), &before, &step);
    assert_eq!(prepared.step(), &step);
    assert_eq!(scene.object_count(), 5);
    assert_eq!(scene.handle(&id("target")).expect("target").slot(), 4);
    assert_rect(bounds(&prepared.after, "A"), [64.0, 32.0, 80.0, 40.0]);
    assert_rect(bounds(&prepared.after, "B"), [216.0, 32.0, 80.0, 40.0]);
}

fn full_graph() -> String {
    let mut source = String::from("flowchart TB\n");
    for group in 0..13 {
        writeln!(source, "subgraph g{group}").expect("source string");
        for node in 0..45 {
            writeln!(source, "n{}", group * 45 + node).expect("source string");
        }
        source.push_str("end\n");
    }
    source
}

#[test]
fn a_link_between_two_existing_boxes_charges_only_its_root_and_edge() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let first = graph(&full_graph().replace("n583\nn584\n", ""));
    let Admission::New(candidate) = scene.admit(&first, &budget).expect("598 objects") else {
        panic!("new chart");
    };
    scene.commit(candidate, &mut budget).expect("commit");
    assert_eq!(scene.object_count(), 598);
    let link = |to| {
        typed(&json!({"id":"next","put":[{"mermaid":{
            "in":"target","src":format!("flowchart LR\nn0-->{to}")
        }}]}))
    };
    rejected(
        &scene,
        &budget,
        &link("new"),
        ErrorCode::OverBudget(Budget::LiveObjects),
        "put[0].mermaid.src",
    );
    let Admission::New(candidate) = scene.admit(&link("n1"), &budget).expect("600 objects") else {
        panic!("new link");
    };
    scene.commit(candidate, &mut budget).expect("commit");
    assert_eq!(scene.object_count(), 600);
}

#[test]
fn expanded_objects_reach_600_without_double_charging_the_source_op() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let step = graph(&full_graph());
    let Admission::New(candidate) = scene.admit(&step, &budget).expect("600 expanded objects")
    else {
        panic!("new graph");
    };
    let committed = scene.commit(candidate, &mut budget).expect("commit");
    assert_eq!(committed.handles.len(), 600);
    assert_eq!(scene.object_count(), 600);
    assert_eq!(budget.usage().objects, 600);
    assert_eq!(scene.step(0), Some(&step));
    assert!(matches!(
        scene.admit(&step, &budget),
        Ok(Admission::Duplicate)
    ));
    assert_eq!(budget.usage().objects, 600);
    rejected(
        &scene,
        &budget,
        &typed(&json!({"id":"overflow","put":[
            {"text":{"id":"extra","at":[0,0],"text":"x"}}
        ]})),
        ErrorCode::OverBudget(Budget::LiveObjects),
        "$",
    );
}

#[test]
fn generated_names_do_not_alias_plain_ids_or_other_mermaid_blocks() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let step = typed(&json!({"id":"names","put":[
        {"diagram":{"id":"target"}},
        {"shape":{"id":"--1.2","kind":"rect","box":[0,0,10,10]}},
        {"mermaid":{"in":"target","src":"flowchart LR\nA --> B\n"}},
        {"shape":{"id":"--1.7","kind":"rect","box":[0,0,10,10]}},
        {"mermaid":{"in":"target","src":"flowchart LR\nC --> D\n"}}
    ]}));
    let prepared = picture(&mut scene, &mut GlobalBudget::default(), &before, &step);
    assert_eq!(prepared.step(), &step);
    assert_eq!(scene.object_count(), 11);
    for (name, slot) in [
        ("--1.2", 1),
        ("A", 3),
        ("B", 4),
        ("--1.7", 6),
        ("C", 8),
        ("D", 9),
    ] {
        assert_eq!(
            scene.handle(&id(name)).expect("verbatim source id").slot(),
            slot
        );
    }
    let (_, recovered) = recover(
        scene.header().clone(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("collision-free replay");
    assert_eq!(recovered.items(), prepared.after.items());
}

#[test]
fn quoted_group_ids_keep_valid_wire_spelling_even_in_the_generated_namespace() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("flowchart TB\nsubgraph \"--1.1\"\nA\nend\n"),
    );
    let group = scene
        .handle(&id("--1.1"))
        .expect("verbatim quoted group id");
    assert_eq!(group.slot(), 2);
    assert_eq!(scene.object_count(), 4);
    let items = prepared.after.items();
    assert_eq!(labelled(&items, "--1.1").handle, group);
    assert_eq!(labelled(&items, "A").parent, Some(group));
}

fn nested_graph(groups: usize) -> String {
    let mut source = String::from("flowchart TB\n");
    for depth in 0..groups {
        writeln!(source, "subgraph g{depth}").expect("source string");
    }
    source.push_str("A\n");
    source.push_str(&"end\n".repeat(groups));
    source
}

#[test]
fn generated_reference_depth_16_is_admitted_without_lowering_the_limit() {
    for groups in [14, 16] {
        rejected(
            &scene(),
            &GlobalBudget::default(),
            &graph(&nested_graph(groups)),
            ErrorCode::TooDeep,
            "put[1].mermaid.src",
        );
    }
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let step = graph(&nested_graph(13));
    let Admission::New(candidate) = scene.admit(&step, &budget).expect("exact graph depth 16")
    else {
        panic!("new graph");
    };
    scene.commit(candidate, &mut budget).expect("commit");
    for node in (0..13)
        .map(|depth| format!("g{depth}"))
        .chain(["A".to_owned()])
    {
        assert!(scene.handle(&id(&node)).is_some(), "retained {node}");
    }
}

#[test]
fn expanded_put_slots_accept_856_and_refuse_857_before_handles() {
    for (animations, total) in [(256, 856), (257, 857)] {
        let mut value = json!({"id":"slots","put":[
            {"diagram":{"id":"target"}},
            {"mermaid":{"in":"target","src":full_graph()}}
        ]});
        value["put"]
            .as_array_mut()
            .expect("put array")
            .extend((0..animations).map(|target| {
                json!({"anim":{"target":format!("n{target}"),"track":"opacity","keys":[[0,1]]}})
            }));
        let step = typed(&value);
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        if total == 857 {
            rejected(
                &scene,
                &budget,
                &step,
                ErrorCode::TooLong,
                "put[1].mermaid.src",
            );
            continue;
        }
        let Admission::New(candidate) = scene.admit(&step, &budget).expect("856 expanded slots")
        else {
            panic!("new step");
        };
        let committed = scene.commit(candidate, &mut budget).expect("commit");
        assert_eq!(committed.handles.len(), 600);
        assert_eq!(
            scene.handle(&id("n584")).expect("last source node").slot(),
            599
        );
        assert_eq!(budget.usage().objects, 600);
        assert_eq!(scene.step(0), Some(&step));
    }
}

#[test]
fn source_text_and_identifiers_keep_their_exact_boundaries() {
    let label = "🌱".repeat(400);
    let name = "n".repeat(40);
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph(&format!("flowchart TB\n{name}[\"{label}\"]\n")),
    );
    assert_eq!(scene.object_count(), 3);
    assert_eq!(
        labelled(&prepared.after.items(), &label).handle,
        scene.handle(&id(&name)).expect("40-character source id")
    );
    let empty = new_scene("text_limits");
    for source in [
        format!("flowchart TB\nA[\"{}\"]\n", "🌱".repeat(401)),
        format!("flowchart TB\n{}\n", "n".repeat(41)),
    ] {
        rejected(
            &empty,
            &GlobalBudget::default(),
            &graph(&source),
            ErrorCode::TooLong,
            "put[1].mermaid.src",
        );
    }
}

#[test]
fn bare_membership_mentions_do_not_redeclare_a_shaped_node() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("graph TD\nA(Christmas) -->|Get money| B[Go shopping]\nsubgraph 1test\nA\nend"),
    );
    assert_eq!(scene.object_count(), 6);
    let items = prepared.after.items();
    assert_eq!(
        labelled(&items, "Christmas").parent,
        scene.handle(&id("1test"))
    );
    assert_eq!(
        labelled(&items, "Christmas").handle,
        scene.handle(&id("A")).expect("source A")
    );
    let corner_radius = |node: &Item| {
        node.primitives
            .iter()
            .find_map(|prim| match prim {
                Prim::Rect {
                    radius,
                    border: Some(_),
                    ..
                } => Some(*radius),
                _ => None,
            })
            .expect("node outline")
    };
    assert!(
        corner_radius(labelled(&items, "Christmas"))
            > corner_radius(labelled(&items, "Go shopping"))
    );
}

#[test]
fn style_inside_an_unquoted_group_title_is_plain_text() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("graph TD;A-->B;subgraph old style that is broken;c-->d;end;"),
    );
    assert_eq!(scene.object_count(), 9);
    assert_eq!(
        labelled(&prepared.after.items(), "old style that is broken")
            .handle
            .slot(),
        2
    );
}

#[test]
fn a_bare_reference_in_a_later_group_keeps_first_closing_ownership() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("flowchart TB\nsubgraph first\nA\nend\nsubgraph second\nA\nend\n"),
    );
    assert_eq!(scene.object_count(), 5);
    let items = prepared.after.items();
    assert_eq!(labelled(&items, "A").parent, scene.handle(&id("first")));
    assert_eq!(
        labelled(&items, "second").handle,
        scene.handle(&id("second")).expect("second group")
    );
}

#[test]
fn generated_names_do_not_capture_a_dangling_plain_parent() {
    rejected(
        &scene(),
        &GlobalBudget::default(),
        &typed(&json!({"id":"graph","put":[
            {"diagram":{"id":"target"}},
            {"mermaid":{"in":"target","src":"flowchart TB\nA\n"}},
            {"text":{"id":"caption","in":"--1.0","at":[0,0],"text":"caption"}}
        ]})),
        ErrorCode::UnknownRef,
        "put[2].text.in",
    );
}

#[test]
fn a_titled_group_recomputes_its_band_after_a_later_node() {
    let mut scene = scene();
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = picture(
        &mut scene,
        &mut budget,
        &before,
        &graph("flowchart TB\nsubgraph g[Group]\nA\nend\n"),
    );
    let next = picture(
        &mut scene,
        &mut budget,
        &first.after,
        &typed(&json!({"id":"grow","put":[
            {"node":{"id":"B","in":"g","label":"B"}},
            {"edge":{"id":"next","in":"g","from":"A","to":"B"}}
        ]})),
    );
    assert_rect(bounds(&next.after, "A"), [140.0, 66.0, 80.0, 40.0]);
    assert_rect(bounds(&next.after, "B"), [16.0, 178.0, 80.0, 40.0]);
    assert_rect(bounds(&next.after, "g"), [8.0, 32.0, 220.0, 194.0]);
    assert_eq!(
        world_title_origin(&next.after, "Group"),
        Vec2::new(28.0, 40.0)
    );
    let items = next.after.items();
    let group = labelled(&items, "Group");
    let border = group
        .primitives
        .iter()
        .find_map(|prim| match prim {
            Prim::Rect {
                rect,
                border: Some(_),
                ..
            } => Some(*rect),
            _ => None,
        })
        .expect("visible group border");
    let transform = world_transform(&items, group);
    let origin = transform.point(border.origin);
    let world = Rect {
        origin,
        size: transform.point(border.max()) - origin,
    };
    assert_rect(world, [8.0, 32.0, 220.0, 194.0]);
}

#[test]
fn later_nodes_take_the_next_rank_in_reversed_groups() {
    for direction in ["RL", "BT"] {
        let mut scene = scene();
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = picture(
            &mut scene,
            &mut budget,
            &before,
            &graph(&format!(
                "flowchart {direction}\nsubgraph g[Group]\nA --> B\nend\n"
            )),
        );
        let next = picture(
            &mut scene,
            &mut budget,
            &first.after,
            &typed(&json!({"id":"grow","put":[
                {"node":{"id":"C","in":"g","label":"C"}},
                {"edge":{"id":"next","in":"g","from":"B","to":"C"}}
            ]})),
        );
        for name in ["A", "B"] {
            assert_eq!(bounds(&next.after, name), bounds(&first.after, name));
        }
        let a = bounds(&next.after, "A");
        let b = bounds(&next.after, "B");
        let c = bounds(&next.after, "C");
        if direction == "RL" {
            assert!(c.max().x < b.origin.x);
            assert_eq!(
                (b.origin.x - c.max().x).to_bits(),
                (a.origin.x - b.max().x).to_bits()
            );
        } else {
            assert!(c.max().y < b.origin.y);
            assert_eq!(
                (b.origin.y - c.max().y).to_bits(),
                (a.origin.y - b.max().y).to_bits()
            );
        }
    }
}

#[test]
fn a_title_only_subgraph_has_a_single_literal_band() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph("flowchart TB\nsubgraph g[T]\nend\n"),
    );
    assert_eq!(scene.object_count(), 3);
    assert_rect(bounds(&prepared.after, "g"), [168.0, 32.0, 24.0, 42.0]);
    assert_eq!(title_origin(&prepared.after, "T"), Vec2::new(90.0, 40.0));
}

#[test]
fn retained_prefix_residency_keeps_private_title_text() {
    let [short, long] = ["X", "Title"].map(|title| {
        let (retained, _, [allocated, freed]) = allocation::usage(|| {
            let mut scene = scene();
            let before = LayoutState::new(&scene);
            let mut budget = GlobalBudget::default();
            let retained = picture(
                &mut scene,
                &mut budget,
                &before,
                &graph(&format!("flowchart TB\nsubgraph g[{title}]\nA\nend\n")),
            )
            .after;
            assert_eq!(scene.object_count(), 4);
            let group = retained.handle(&id("g")).expect("named group");
            let next = picture(
                &mut scene,
                &mut budget,
                &retained,
                &typed(&json!({"id":"later","put":[
                    {"node":{"id":"B","in":"g","label":"B"}}
                ]})),
            );
            assert_eq!(labelled(&next.after.items(), title).handle, group);
            retained
        });
        (allocated - freed, retained.resident_bytes())
    });
    assert!(
        long.0 + short.1 <= short.0 + long.1,
        "charge covers retained title growth: {short:?} -> {long:?}"
    );
}

#[test]
fn prepared_residency_keeps_the_private_compiled_node_text() {
    let [short, long] = ["X", "Label"].map(|label| {
        let mut scene = scene();
        let before = LayoutState::new(&scene);
        let mut budget = GlobalBudget::default();
        let step = graph(&format!("flowchart TB\nA[{label}]\n"));
        let Admission::New(admission) = scene.admit(&step, &budget).expect("graph admission")
        else {
            panic!("new graph")
        };
        let ticket = scene
            .commit(admission, &mut budget)
            .expect("commit")
            .preparation;
        let theme = Arc::new(Theme::default());
        let (prepared, _, [allocated, freed]) = allocation::usage(|| {
            let input = PrepareInput::new(
                ticket,
                before.clone(),
                SurfaceGeometry::default(),
                Arc::clone(&theme),
            )
            .expect("input");
            prepare(input, &mut Measure, &AtomicBool::new(false)).expect("prepare")
        });
        assert_eq!(scene.object_count(), 3);
        let handle = scene.handle(&id("A")).expect("named node");
        let frame = at_rest(&prepared.after);
        assert!(frame.paint_items().any(|(item, _, prims)| {
            item.handle == handle
                && prims
                    .iter()
                    .any(|prim| matches!(prim, Prim::Text { text, .. } if text.as_str() == label))
        }));
        drop(frame);
        let charged = prepared.resident_bytes;
        assert!(allocated - freed <= charged);
        let ((), _, [_, held]) = allocation::usage(|| drop(prepared));
        (held, charged)
    });
    assert!(
        long.0 + short.1 <= short.0 + long.1,
        "charge covers retained label growth: {short:?} -> {long:?}"
    );
}

#[test]
fn the_connected_mermaid_measurement_really_prepares_600_objects() {
    let mut scene = scene();
    let before = LayoutState::new(&scene);
    let prepared = picture(
        &mut scene,
        &mut GlobalBudget::default(),
        &before,
        &graph(&connected_full_graph()),
    );
    assert_eq!(scene.object_count(), 600);
    assert_eq!(prepared.after.items().len(), 600);
    assert_eq!(scene.handle(&id("n298")).expect("last node").slot(), 307);
}
