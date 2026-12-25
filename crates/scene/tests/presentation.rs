//! Canvas coordinates and host-side placement, independent of screen resolution.
#[path = "support/allocation.rs"]
mod allocation;
use kumochi_scene::{
    Admission, Begin, Frame, GlobalBudget, Handle, Record, SceneState, SceneView, StopCut, WireId,
    display::{
        MeasureError, PaintWork, Prim, TextMeasure, TextStyle, WideMeasure,
        fallback_corner_segments,
    },
    geom::{Affine, Rect, Vec2},
    layout::{
        CardRect, LayoutState, Placed, PrepareInput, PreparedStep, SurfaceGeometry, place, prepare,
        recover,
    },
    parse_record,
    text::Bounded,
    theme::Theme,
};
use serde_json::json;
use std::sync::{Arc, atomic::AtomicBool};

struct Measure;
impl TextMeasure for Measure {
    fn measure(
        &mut self,
        _text: &str,
        _style: TextStyle,
        _width: Option<f32>,
    ) -> Result<[f32; 2], MeasureError> {
        Ok([40.0, 20.0])
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect {
        origin: Vec2::new(x, y),
        size: Vec2::new(w, h),
    }
}

fn header(size: Option<[f32; 2]>) -> Begin {
    let Record::Begin(header) = parse_record(
        &serde_json::to_vec(
            &json!({"begin":{"v":1,"scene":"canvas","surface":"overlay","size":size,"alt":""}}),
        )
        .expect("json"),
    )
    .expect("begin") else {
        panic!("begin")
    };
    header
}

fn picture(header: Begin, put: &serde_json::Value) -> LayoutState {
    measured(header, put, &mut Measure)
}

fn measured(header: Begin, put: &serde_json::Value, measure: &mut dyn TextMeasure) -> LayoutState {
    let mut scene = SceneState::begin(header).expect("scene");
    let before = LayoutState::new(&scene);
    let mut budget = GlobalBudget::default();
    let Record::Step(step) =
        parse_record(&serde_json::to_vec(&json!({"step":{"id":"one","put":put}})).expect("json"))
            .expect("step")
    else {
        panic!("step")
    };
    prepared(&mut scene, &mut budget, before, &step, measure).after
}

/// Commits and prepares `step` under the paint cap the shell passes.
fn prepared(
    scene: &mut SceneState,
    budget: &mut GlobalBudget,
    before: LayoutState,
    step: &kumochi_scene::Step,
    measure: &mut dyn TextMeasure,
) -> PreparedStep {
    let Admission::New(candidate) = scene.admit(step, budget).expect("admit") else {
        panic!("new")
    };
    let ticket = scene.commit(candidate, budget).expect("commit").preparation;
    let input = PrepareInput::new(
        ticket,
        before,
        SurfaceGeometry::Overlay {
            default_canvas: [960.0, 600.0],
        },
        Arc::new(Theme::default()),
    )
    .expect("input")
    .with_paint_cap(Some(PaintWork::LIMITS));
    prepare(input, measure, &AtomicBool::new(false)).expect("prepare")
}

fn id(name: &str) -> WireId {
    name.to_owned().try_into().expect("fixture ID")
}

fn at_rest(layout: &LayoutState) -> Frame {
    let mut frame = Frame::new();
    SceneView::new(layout, 0)
        .frame(0, &mut frame)
        .expect("resting frame");
    frame
}

fn assert_graph_placement(
    frame: &Frame,
    handles: &[Handle],
    expected: Affine,
) -> Vec<(Handle, Arc<[Prim]>)> {
    let mut actual: Vec<_> = frame
        .paint_items()
        .map(|(item, _, _)| {
            assert_eq!(
                item.transform, expected,
                "fitted transform for {:?}",
                item.handle
            );
            (item.handle, Arc::clone(&item.primitives))
        })
        .collect();
    actual.sort_unstable_by_key(|(handle, _)| *handle);
    assert!(
        actual.iter().map(|(handle, _)| handle).eq(handles),
        "all seven authored graph objects paint"
    );
    actual
}

#[test]
fn recorded_graph_stays_centered_through_activation_stop_recovery_and_stage_changes() {
    let mut fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/canvas-graph.json")).expect("recorded call");
    fixture["records"][0]["begin"]["v"] = json!(1);
    let Record::Begin(begin) =
        parse_record(&serde_json::to_vec(&fixture["records"][0]).expect("json")).expect("header")
    else {
        panic!("begin")
    };
    assert_eq!(begin.size, None);
    let mut scene = SceneState::begin(begin.clone()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut view = SceneView::new(&before, 0);
    let stage = rect(32.0, 180.0, 2496.0, 1188.0);
    view.set_stage(stage);
    let Record::Step(step) =
        parse_record(&serde_json::to_vec(&fixture["records"][1]).expect("json")).expect("step")
    else {
        panic!("step")
    };
    let step = prepared(&mut scene, &mut budget, before, &step, &mut Measure);
    assert_eq!(step.after.fit_extent(), rect(16.0, -14.0, 473.0, 448.0));
    let mut handles = [
        "x_axis",
        "y_axis",
        "parabola",
        "graph_label",
        "x_label",
        "y_label",
        "origin_label",
    ]
    .map(|name| scene.handle(&id(name)).expect("authored object"));
    handles.sort_unstable();
    let mut frame = Frame::new();
    view.activate(step, 0, 800, &mut frame).expect("activate");
    // Default entrances pace the recorded objects, so sample once the last has entered.
    let entered = view.entrance_end().expect("the step puts objects");
    view.frame(entered, &mut frame).expect("sample");
    let expected = Affine::pose(2.0, 0.0, Vec2::new(775.0, 354.0));
    assert_graph_placement(&frame, &handles, expected);
    let ((), activity) = allocation::activity(|| {
        for now in [0, 100, 400, 800, 1000, 60_000] {
            view.frame(now, &mut frame).expect("placed frame");
        }
    });
    assert_eq!(activity, [0, 0]);
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(view.stop(entered)).expect("cut"),
            },
            &mut budget,
        )
        .expect("stop");
    let kept = view.layout().cut(&scene).expect("cut layout");
    let mut stopped = SceneView::new(&kept, scene.activated());
    stopped.set_stage(stage);
    let mut rest_frame = Frame::new();
    stopped.frame(0, &mut rest_frame).expect("stopped frame");
    assert_graph_placement(&rest_frame, &handles, expected);
    let (replayed, recovered) = recover(
        begin,
        scene.recovery_log(),
        SurfaceGeometry::Overlay {
            default_canvas: [960.0, 600.0],
        },
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("replay");
    let mut recovered_view = SceneView::new(&recovered, replayed.activated());
    recovered_view.set_stage(stage);
    let mut recovered_frame = Frame::new();
    recovered_view
        .frame(0, &mut recovered_frame)
        .expect("recovered frame");
    let original_paint = assert_graph_placement(&recovered_frame, &handles, expected);
    let (changed, allocations) =
        allocation::count(|| recovered_view.set_stage(rect(-10.0, 0.0, 513.0, 488.0)));
    assert!(changed);
    assert_eq!(allocations, 0);
    recovered_view
        .frame(0, &mut recovered_frame)
        .expect("new stage");
    assert_eq!(
        assert_graph_placement(
            &recovered_frame,
            &handles,
            Affine::pose(1.0, 0.0, Vec2::new(-6.0, 34.0))
        ),
        original_paint,
        "changing the stage only changes where the graph paints"
    );
}

#[test]
fn placement_centers_and_caps_upscaling_but_has_no_lower_floor() {
    assert_eq!(
        place(
            rect(10.0, 20.0, 100.0, 50.0),
            rect(100.0, 200.0, 400.0, 300.0),
            2.0
        )
        .transform,
        Affine::pose(2.0, 0.0, Vec2::new(180.0, 260.0))
    );
    assert_eq!(
        place(
            rect(0.0, 0.0, 20_000.0, 10_000.0),
            rect(0.0, 0.0, 140.0, 140.0),
            2.0
        )
        .transform,
        Affine::pose(0.005, 0.0, Vec2::new(20.0, 45.0))
    );
    assert_eq!(
        place(
            rect(0.0, 0.0, 100.0, 100.0),
            rect(0.0, 0.0, 400.0, 400.0),
            1.0
        )
        .transform,
        Affine::pose(1.0, 0.0, Vec2::new(150.0, 150.0))
    );
}

#[test]
fn the_card_is_the_placed_extent_plus_its_pad_and_the_ink_insets_by_it() {
    assert_eq!(
        place(
            rect(0.0, 0.0, 100.0, 50.0),
            rect(0.0, 0.0, 240.0, 140.0),
            4.0
        ),
        Placed {
            transform: Affine::pose(2.0, 0.0, Vec2::new(20.0, 20.0)),
            card: CardRect(rect(0.0, 0.0, 240.0, 140.0)),
        },
        "a stage that binds leaves exactly the pad around the ink"
    );
    assert_eq!(
        place(
            rect(10.0, 20.0, 100.0, 50.0),
            rect(100.0, 200.0, 400.0, 300.0),
            2.0
        )
        .card,
        CardRect(rect(180.0, 280.0, 240.0, 140.0)),
        "a capped scale centres the card"
    );
}

#[test]
fn a_stage_too_narrow_for_padding_keeps_the_card_inside_and_one_pixel_of_ink() {
    let extent = rect(0.0, 0.0, 2.0, 4.0);
    assert_eq!(
        place(extent, rect(-50.0, 10.0, 40.0, 100.0), 2.0),
        Placed {
            transform: Affine::pose(0.5, 0.0, Vec2::new(-30.5, 59.0)),
            card: CardRect(rect(-50.0, 39.0, 40.0, 42.0)),
        }
    );
    assert_eq!(
        place(extent, rect(10.0, 20.0, 0.0, 0.0), 2.0),
        Placed {
            transform: Affine::pose(0.0, 0.0, Vec2::new(10.0, 20.0)),
            card: CardRect(rect(10.0, 20.0, 0.0, 0.0)),
        }
    );
}

#[test]
fn overlay_layout_uses_the_authored_canvas_instead_of_the_host_size() {
    let layout = picture(
        header(Some([320.0, 200.0])),
        &json!([{"chart":{"id":"c","kind":"bar"}}]),
    );
    let bounds = layout
        .bounds(&"c".to_owned().try_into().expect("id"))
        .expect("bounds")
        .expect("chart");
    assert_eq!(bounds, rect(0.0, 0.0, 320.0, 200.0));
    assert_eq!(layout.fit_extent(), rect(0.0, 0.0, 320.0, 200.0));
}

#[test]
fn world_extent_includes_ancestor_and_rest_transforms_with_padding() {
    let layout = picture(
        header(None),
        &json!([
            {"diagram":{"id":"d","box":[100,200,100,100]}},
            {"shape":{"id":"r","in":"d","kind":"rect","box":[10,20,20,30]}},
            {"anim":{"target":"d","track":"pos","keys":[[0,[0,0]],[100,[50,60]]]}}
        ]),
    );
    let world = layout
        .bounds(&"r".to_owned().try_into().expect("id"))
        .expect("bounds")
        .expect("rect");
    let extent = layout.fit_extent();
    assert_eq!(world, rect(60.0, 80.0, 20.0, 30.0));
    assert_eq!(extent, rect(36.0, 56.0, 68.0, 78.0));
    let mut view = SceneView::new(&layout, 1);
    view.set_stage(rect(-20.0, -20.0, 176.0, 196.0));
    let mut frame = Frame::new();
    view.frame(0, &mut frame).expect("frame");
    let handle = layout
        .handle(&"r".to_owned().try_into().expect("id"))
        .expect("child");
    let child = frame
        .items()
        .iter()
        .find(|item| item.handle == handle)
        .expect("child frame");
    assert_eq!(
        child.transform,
        Affine::pose(2.0, 0.0, Vec2::new(28.0, 8.0))
    );
}

#[test]
fn empty_content_falls_back_to_the_canvas() {
    assert_eq!(
        picture(header(None), &json!([])).fit_extent(),
        rect(0.0, 0.0, 960.0, 600.0)
    );
    assert_eq!(
        picture(
            header(None),
            &json!([{"line":{"id":"line","from":[10,20],"to":[30,20]}}])
        )
        .fit_extent(),
        rect(0.0, 0.0, 960.0, 600.0),
    );
}

#[test]
fn strokes_grow_the_declared_canvas_before_fitting() {
    for (from, to, extent, scale, translation) in [
        (
            [90, 90],
            [120, 90],
            rect(0.0, 0.0, 120.0, 100.0),
            5.0 / 6.0,
            [0.0, 25.0 / 3.0],
        ),
        (
            [90, 90],
            [90, 120],
            rect(0.0, 0.0, 100.0, 120.0),
            5.0 / 6.0,
            [25.0 / 3.0, 0.0],
        ),
        (
            [-20, 90],
            [10, 90],
            rect(-20.0, 0.0, 120.0, 100.0),
            5.0 / 6.0,
            [50.0 / 3.0, 25.0 / 3.0],
        ),
        (
            [90, -20],
            [90, 10],
            rect(0.0, -20.0, 100.0, 120.0),
            5.0 / 6.0,
            [25.0 / 3.0, 50.0 / 3.0],
        ),
        (
            [90, 90],
            [120, 150],
            rect(0.0, 0.0, 120.0, 150.0),
            2.0 / 3.0,
            [10.0, 0.0],
        ),
    ] {
        let layout = picture(
            header(Some([100.0, 100.0])),
            &json!([{"line":{"id":"line","from":from,"to":to}}]),
        );
        assert_eq!(layout.fit_extent(), extent, "stroke {from:?} to {to:?}");
        let actual = place(layout.fit_extent(), rect(-20.0, -20.0, 140.0, 140.0), 2.0);
        let expected = [scale, 0.0, 0.0, scale, translation[0], translation[1]];
        for (actual, expected) in actual.transform.0.into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 0.00001,
                "{actual} != {expected}"
            );
        }
    }
}

#[test]
fn presentation_respects_the_remaining_composed_scale_envelope() {
    for put in [
        json!([
            {"diagram":{"id":"d","box":[0,0,1,1]}},
            {"shape":{"id":"r","in":"d","kind":"rect","box":[0,0,1,1]}},
            {"anim":{"target":"d","track":"scale","keys":[[0,64]]}}
        ]),
        json!([{"path":{"id":"p","d":"M0 0 Q1 1 2 0","scale":64}}]),
    ] {
        let layout = picture(header(None), &put);
        assert_eq!(layout.presentation_scale().to_bits(), 1.0_f32.to_bits());
    }
}

#[test]
fn curve_subdivision_reserves_the_presentation_scale() {
    let layout = picture(
        header(None),
        &json!([{"path":{"id":"p","d":"M0 0 Q4 8 8 0"}}]),
    );
    let items = layout.items();
    let kumochi_scene::display::Prim::Line { points, .. } = &items[0].primitives[0] else {
        panic!("curve")
    };
    assert_eq!(points.len(), 9);
}

#[test]
fn a_small_overlay_diagram_of_rounded_nodes_fits_the_paint_budgets() {
    // The shape of a recorded call the shell refused for the paint work of its rounded rects.
    let work = picture(
        header(Some([520.0, 320.0])),
        &json!([
            {"node":{"id":"a","label":"Alpha \u{2600}\u{fe0f}","shape":"circle","color":"amber"}},
            {"node":{"id":"b","label":"Bravo","sub":"second","shape":"round","color":"blue"}},
            {"node":{"id":"c","label":"Charlie","sub":"third","shape":"round","color":"gray"}},
            {"node":{"id":"d","label":"Delta","sub":"fourth","shape":"pill","color":"teal"}},
            {"edge":{"id":"ab","from":"a","to":"b","label":"one"}},
            {"edge":{"id":"bc","from":"b","to":"c","label":"two"}},
            {"edge":{"id":"cd","from":"c","to":"d","label":"three"}},
            {"edge":{"id":"db","from":"d","to":"b","label":"four"}}
        ]),
    )
    .paint_work();
    // At the overlay's charge of 2 the radius-40 circle needs 10 pieces per corner (4 · 11 + 1
    // points), the radius-12 rounds 6 (29) and the radius-32 pill 9 (41), filled and bordered.
    // Each edge adds a 3-point arrowhead and a radius-4 label chip of 21 fill points.
    assert_eq!(
        work,
        PaintWork {
            dash_pieces: 0,
            fill_vertices: 45 + 2 * 29 + 41 + 4 * (3 + 21),
            largest_fill: 45,
            outline_points: 45 + 2 * 29 + 41,
            largest_outline: 45,
        }
    );
}

#[test]
fn four_plain_nodes_and_three_labelled_edges_fit_the_paint_budgets() {
    let work = picture(
        header(Some([520.0, 320.0])),
        &json!([
            {"node":{"id":"a","label":"Alpha"}},
            {"node":{"id":"b","label":"Bravo"}},
            {"node":{"id":"c","label":"Charlie"}},
            {"node":{"id":"d","label":"Delta"}},
            {"edge":{"id":"ab","from":"a","to":"b","label":"one"}},
            {"edge":{"id":"bc","from":"b","to":"c","label":"two"}},
            {"edge":{"id":"cd","from":"c","to":"d","label":"three"}}
        ]),
    )
    .paint_work();
    // Four radius-4 boxes at the overlay's charge of 2: 4 pieces per corner, so 4 · 5 + 1 points,
    // filled and bordered. Each edge adds a 3-point arrowhead and a label chip of 21.
    assert_eq!(
        work,
        PaintWork {
            dash_pieces: 0,
            fill_vertices: 4 * 21 + 3 * (3 + 21),
            largest_fill: 21,
            outline_points: 4 * 21,
            largest_outline: 21,
        }
    );
}

#[test]
fn the_drift_allowance_comes_before_the_64_clamp() {
    // The overlay projects g=32 at 2×, right at the clamp before the allowance.
    let mut put = vec![
        json!({"diagram":{"id":"d"}}),
        json!({"anim":{"target":"d","track":"scale","keys":[[0,32]]}}),
    ];
    // Borderless, so the fill cap alone decides: a border's halo would double its outline.
    put.extend((0..11).map(|index| {
        json!({"shape":{"id":format!("r{index}"),"in":"d","kind":"rect","box":[index * 4,0,3,3],"radius":1.267_166_f32,"fill":"blue","width":0}})
    }));
    let layout = picture(header(Some([520.0, 320.0])), &json!(put));
    let frame = at_rest(&layout);
    for index in 0..11 {
        let handle = layout
            .handle(&id(&format!("r{index}")))
            .expect("rounded rect");
        let item = frame
            .items()
            .iter()
            .find(|item| item.handle == handle)
            .expect("painted rect");
        assert_eq!(item.paint_scale.to_bits(), 64.0_f32.to_bits());
    }
}

#[test]
fn a_rotated_chain_at_the_depth_limit_stays_within_its_charge() {
    // Fifteen turned diagrams scale the rect by 16 at the 16-object depth limit, and its radius
    // puts the overlay's 32 just under the ten-piece threshold. The frame's composed matrix may
    // land on either side of it, so the allowance charges eleven.
    let radius = 2.534_332_f32;
    let mut put = vec![json!({"diagram":{"id":"g0"}})];
    put.extend(
        (1..15).map(|n| json!({"diagram":{"id":format!("g{n}"),"in":format!("g{}", n - 1)}})),
    );
    put.extend(
        (0..15).map(|n| json!({"anim":{"target":format!("g{n}"),"track":"rotate","keys":[[0,7]]}})),
    );
    put.extend(
        (0..4).map(|n| json!({"anim":{"target":format!("g{n}"),"track":"scale","keys":[[0,2]]}})),
    );
    put.push(json!({"shape":{"id":"r","in":"g14","kind":"rect","box":[0,0,8,8],"radius":radius,"fill":"blue"}}));
    let layout = picture(header(None), &json!(put));
    let mut view = SceneView::new(&layout, 0);
    view.set_stage(rect(0.0, 0.0, 2560.0, 1440.0));
    let mut frame = Frame::new();
    view.frame(0, &mut frame).expect("a fresh frame");
    let handle = layout.handle(&id("r")).expect("authored rect");
    let item = frame
        .items()
        .iter()
        .find(|item| item.handle == handle)
        .expect("the rect");
    let [a, b, c, d, ..] = item.transform.0;
    let posed = (a * d - b * c).abs().sqrt();
    assert!((posed - 32.0).abs() < 1e-3, "posed at {posed}");
    assert!(b.abs() > 1.0, "turned, so the painter takes the fallback");
    assert_eq!(
        item.paint_scale.to_bits(),
        (32.0_f32 * (1.0 + 1.0 / 65_536.0)).to_bits()
    );
    assert!(
        fallback_corner_segments(radius, posed)
            <= fallback_corner_segments(radius, item.paint_scale)
    );
}

#[test]
fn a_growing_step_replaces_the_fit_once_and_removal_does_not_shrink_it() {
    let mut scene = SceneState::begin(header(None)).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut layout = LayoutState::new(&scene);
    let mut view = SceneView::new(&layout, 0);
    view.set_stage(rect(-20.0, -20.0, 156.0, 156.0));
    let mut frame = Frame::new();
    for (source, extent, scale) in [
        (
            r#"{"step":{"id":"first","put":[{"shape":{"id":"a","kind":"rect","box":[0,0,10,10]}}]}}"#,
            rect(-24.0, -24.0, 58.0, 58.0),
            2.0_f32,
        ),
        (
            r#"{"step":{"id":"grow","put":[{"shape":{"id":"b","kind":"rect","box":[100,0,10,10]}}]}}"#,
            rect(-24.0, -24.0, 158.0, 58.0),
            116.0 / 158.0,
        ),
        (
            r#"{"step":{"id":"remove","remove":["b"]}}"#,
            rect(-24.0, -24.0, 158.0, 58.0),
            116.0 / 158.0,
        ),
    ] {
        let Record::Step(step) = parse_record(source.as_bytes()).expect("step") else {
            panic!("step")
        };
        let step = prepared(&mut scene, &mut budget, layout, &step, &mut Measure);
        assert_eq!(step.after.fit_extent(), extent);
        layout = step.after.clone();
        view.activate(step, 0, 800, &mut frame).expect("activate");
        view.frame(0, &mut frame).expect("frame");
        assert_eq!(frame.items()[0].transform.0[0].to_bits(), scale.to_bits());
    }
}

/// The shell asks this at each frame while a finished drawing's step waits.
#[test]
fn asking_where_a_waiting_step_will_show_allocates_nothing() {
    let boxes = |right: u16| {
        json!([{"shape":{"id":"a","kind":"rect","box":[0,0,100,100]}},
            {"shape":{"id":"b","kind":"rect","box":[right,0,100,100]}}])
    };
    let [shown, next] = [0, 200].map(|right| picture(header(None), &boxes(right)));
    let mut view = SceneView::new(&shown, 1);
    assert!(view.set_stage(rect(0.0, 0.0, 2000.0, 1000.0)));
    let (after, allocations) = allocation::count(|| view.after(&next, &next));
    let [_, (card, _)] = after.expect("a card");
    assert_eq!(card, CardRect(rect(832.0, 332.0, 736.0, 336.0)));
    assert_eq!(allocations, 0);
}

/// A drawing's name, its declared canvas, and each step's body with the transform and card it gives.
type Fitted = (
    &'static str,
    [f32; 2],
    Vec<(serde_json::Value, Affine, Rect)>,
);

/// Draws each step on a 2000 by 1000 stage and checks its card, then the reopened drawing's.
fn assert_cards(cases: impl IntoIterator<Item = Fitted>) {
    let stage = rect(0.0, 0.0, 2000.0, 1000.0);
    for (name, size, steps) in cases {
        let begin = header(Some(size));
        let mut scene = SceneState::begin(begin.clone()).expect("scene");
        let mut budget = GlobalBudget::default();
        let mut layout = LayoutState::new(&scene);
        let mut view = SceneView::new(&layout, 0);
        view.set_stage(stage);
        let mut frame = Frame::new();
        let mut last = None;
        for (index, (mut step, transform, card)) in steps.into_iter().enumerate() {
            step["id"] = json!(format!("s{index}"));
            let source = json!({"step":step});
            let Record::Step(step) =
                parse_record(&serde_json::to_vec(&source).expect("json")).expect("step")
            else {
                panic!("step")
            };
            let step = prepared(&mut scene, &mut budget, layout, &step, &mut Measure);
            layout = step.after.clone();
            view.activate(step, 0, 800, &mut frame).expect("activate");
            assert_eq!(view.card(), Some(CardRect(card)), "{name}, step {index}");
            assert_holds(&view, name);
            view.frame(60_000, &mut frame).expect("frame");
            for item in frame.items() {
                assert_eq!(item.transform, transform, "{name}, step {index}");
            }
            last = view.card();
        }
        assert_eq!(reopened(begin, &scene).card(), last, "{name}, reopened");
    }
}

/// Each case activates its steps on a stage that fits 600 by 360 at twice its size, so the drawing
/// keeps one scale and place while its card grows with what is drawn.
/// Mutations: give the whole fit's card; trim without the scale; trim only the near or far edges.
#[test]
fn a_card_fits_what_is_drawn_and_a_declared_canvas_still_holds_the_fit_steady() {
    let shape =
        |id: &str, area: [i32; 4]| json!({"put":[{"shape":{"id":id,"kind":"rect","box":area}}]});
    let steady = Affine::pose(2.0, 0.0, Vec2::new(400.0, 140.0));
    let cases = [
        (
            "wide and short, then a second row",
            [600.0, 360.0],
            vec![
                (
                    shape("a", [100, 20, 400, 30]),
                    steady,
                    rect(580.0, 160.0, 840.0, 100.0),
                ),
                (
                    shape("b", [100, 80, 200, 40]),
                    steady,
                    rect(580.0, 160.0, 840.0, 240.0),
                ),
            ],
        ),
        (
            "tall and narrow",
            [600.0, 360.0],
            vec![(
                shape("a", [280, 10, 40, 340]),
                steady,
                rect(940.0, 140.0, 120.0, 720.0),
            )],
        ),
        (
            "past the canvas's right edge, which moves the fit as it did",
            [200.0, 100.0],
            vec![(
                shape("a", [100, 20, 200, 40]),
                Affine::pose(2.0, 0.0, Vec2::new(700.0, 400.0)),
                rect(880.0, 420.0, 440.0, 120.0),
            )],
        ),
        (
            "the whole canvas",
            [600.0, 360.0],
            vec![(
                shape("a", [0, 0, 600, 360]),
                steady,
                rect(380.0, 120.0, 1240.0, 760.0),
            )],
        ),
    ];
    assert_cards(cases);
}

/// The drawing as its recovery log rebuilds it, on the same stage.
fn reopened(begin: Begin, scene: &SceneState) -> SceneView {
    let (replayed, recovered) = recover(
        begin,
        scene.recovery_log(),
        SurfaceGeometry::Overlay {
            default_canvas: [960.0, 600.0],
        },
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("replay");
    let mut view = SceneView::new(&recovered, replayed.activated());
    view.set_stage(rect(0.0, 0.0, 2000.0, 1000.0));
    view
}

/// Every frame of the drawing's first four seconds paints inside its card, halos included.
fn assert_holds(view: &SceneView, name: &str) {
    let card = view.card().expect("a card").0;
    let mut frame = Frame::new();
    for now in (0..4_000).step_by(20) {
        view.frame(now, &mut frame).expect("frame");
        for item in frame.items() {
            for prim in &*item.primitives {
                let (around, reach) = match prim {
                    Prim::Rect { rect, .. } => (vec![rect.origin, rect.max()], 2.0),
                    Prim::Line { points, width, .. } => (points.to_vec(), width / 2.0 + 2.0),
                    Prim::Fill { points, .. } => (points.to_vec(), 2.0),
                    Prim::Text { .. } => continue,
                };
                for point in around {
                    let ink = item.transform.bounds(rect(
                        point.x - reach,
                        point.y - reach,
                        2.0 * reach,
                        2.0 * reach,
                    ));
                    assert!(
                        ink.origin.x >= card.origin.x - 0.01
                            && ink.origin.y >= card.origin.y - 0.01
                            && ink.max().x <= card.max().x + 0.01
                            && ink.max().y <= card.max().y + 0.01,
                        "{name} at {now} ms: {ink:?} outside {card:?}"
                    );
                }
            }
        }
    }
}

/// One shape with one track, whose first and last keys rest it where it was put.
fn moving(track: &str, ease: &str, peak: f32, rest: f32) -> serde_json::Value {
    json!({"put":[
        {"shape":{"id":"a","kind":"rect","box":[200,100,100,30],"enter":"none"}},
        {"anim":{"target":"a","track":track,"ease":ease,"keys":[[0,rest],[1000,peak],[2000,rest]]}}
    ]})
}

/// Mutations: ignore a stroke's width, its halo, its joins, an entrance, an ancestor's entrance or a track;
/// count a fade as movement; forget the reach at the next step.
#[test]
fn a_card_holds_all_the_drawing_can_show() {
    let steady = Affine::pose(2.0, 0.0, Vec2::new(400.0, 140.0));
    let size = [600.0, 360.0];
    let still = json!({"remove":["a"],"put":[
        {"shape":{"id":"b","kind":"rect","box":[200,100,100,30],"enter":"none"}}
    ]});
    assert_cards([
        (
            "a stroke wider than the pad keeps its width and halo",
            size,
            vec![(
                json!({"put":[{"line":{"id":"a","from":[100,78],"to":[500,78],"width":40}}]}),
                steady,
                rect(556.0, 252.0, 888.0, 88.0),
            )],
        ),
        (
            "a sharp corner in a wide stroke keeps the longest point its join can have",
            size,
            vec![(
                json!({"put":[{"path":{"id":"a","d":"M280 100 L300 160 L320 100","width":20}}]}),
                steady,
                rect(864.0, 244.0, 272.0, 312.0),
            )],
        ),
        (
            "a pop too small to pass the pad changes nothing",
            size,
            vec![(
                json!({"put":[{"shape":{"id":"a","kind":"rect","box":[280,170,40,20],"enter":"pop"}}]}),
                steady,
                rect(940.0, 460.0, 120.0, 80.0),
            )],
        ),
        (
            "a group that flies in from below takes its box and halo with it",
            size,
            vec![(
                json!({"put":[
                    {"diagram":{"id":"d","enter":"fly"}},
                    {"shape":{"id":"a","in":"d","kind":"rect","box":[200,100,100,30],"enter":"none"}}
                ]}),
                steady,
                rect(780.0, 320.0, 240.0, 180.0),
            )],
        ),
        (
            "a slide to the right widens the card that way only, and removing it doesn't shrink it",
            size,
            vec![
                (
                    moving("x", "linear", 100.0, 0.0),
                    steady,
                    rect(780.0, 320.0, 424.0, 100.0),
                ),
                (still, steady, rect(780.0, 320.0, 424.0, 100.0)),
            ],
        ),
        (
            "a fade stays where it rests",
            size,
            vec![(
                moving("opacity", "linear", 0.0, 1.0),
                steady,
                rect(780.0, 320.0, 240.0, 100.0),
            )],
        ),
    ]);
}

/// Mutations: ignore turning, scaling, a spring's overshoot or a pop.
#[test]
fn a_moving_or_popping_thing_stays_inside_a_card_smaller_than_its_canvas() {
    let popping =
        json!({"put":[{"shape":{"id":"a","kind":"rect","box":[50,100,500,30],"enter":"pop"}}]});
    for (name, body) in [
        ("turn", moving("rotate", "linear", 20.0, 0.0)),
        ("turn back", moving("rotate", "linear", -10.0, 0.0)),
        ("scale", moving("scale", "linear", 1.5, 1.0)),
        ("spring", moving("y", "spring", 80.0, 0.0)),
        ("pop", popping),
    ] {
        let mut step = body;
        step["id"] = json!("s");
        let (_, view) = activated([600.0, 360.0], &json!({"step":step}));
        assert_holds(&view, name);
        let card = view.card().expect("a card").0;
        assert!(card.size.y < 760.0, "{name}: {card:?}");
    }
}

fn activated(size: [f32; 2], step: &serde_json::Value) -> (SceneState, SceneView) {
    let mut scene = SceneState::begin(header(Some(size))).expect("scene");
    let layout = LayoutState::new(&scene);
    let mut view = SceneView::new(&layout, 0);
    view.set_stage(rect(0.0, 0.0, 2000.0, 1000.0));
    let Record::Step(step) = parse_record(&serde_json::to_vec(step).expect("json")).expect("step")
    else {
        panic!("step")
    };
    let mut budget = GlobalBudget::default();
    let step = prepared(&mut scene, &mut budget, layout, &step, &mut Measure);
    view.activate(step, 0, 800, &mut Frame::new())
        .expect("activate");
    (scene, view)
}

/// The recording whose plate filled its canvas: four boxes in a row that pop in, four arrows.
#[test]
fn the_recorded_water_cycle_gets_a_card_round_its_row_live_and_reopened() {
    let recorded: serde_json::Value = serde_json::from_str(include_str!(
        "../../brain/fixtures/responses/draw_water_cycle.json"
    ))
    .expect("recording");
    let size = [600.0, 360.0];
    let (scene, view) = activated(size, &recorded["records"][1]);
    assert_holds(&view, "water");
    let mut frame = Frame::new();
    view.frame(60_000, &mut frame).expect("frame");
    let boxes = ["ocean", "cloud", "rain", "sun"].map(|name| {
        let bounds = view
            .layout()
            .bounds(&id(name))
            .expect("bounds")
            .expect(name);
        frame.items()[0].transform.bounds(bounds)
    });
    let row = boxes.into_iter().reduce(Rect::union).expect("four boxes");
    let card = view.card().expect("a card").0;
    assert!(
        card.size.y < 2.0 * row.size.y && card.size.y < 400.0,
        "{card:?} round {row:?}, in a canvas 760 high"
    );
    assert_eq!(reopened(header(Some(size)), &scene).card(), view.card());
}

/// Ordinary illustrations of the kind the 512-point caps refused (OSC-688) fit the paint caps.
#[test]
fn ordinary_illustrations_fit_the_paint_caps() {
    let round = |id: String, at: [f32; 4]| json!({"shape":{"id":id,"kind":"ellipse","box":at,"fill":"#d5dde9","width":0}});
    // A night sky: its background, a two-circle moon and six stars, then a cloud of eight
    // ellipses.
    let mut sky = vec![
        json!({"shape":{"id":"sky","kind":"rect","box":[0,0,960,600],"fill":"#0b1a3a","width":0}}),
    ];
    sky.extend((0..16_u16).map(|index| {
        let x = f32::from(index) * 55.0;
        round(format!("round{index}"), [x, 100.0, 40.0 + x / 4.0, 30.0])
    }));
    // A detailed cartoon mouse: 21 filled round parts and a filled, bordered radius-12 shirt.
    let mut mouse = vec![
        json!({"shape":{"id":"shirt","kind":"rect","box":[225,455,200,145],"radius":12,"fill":"red","color":"fg","width":2}}),
    ];
    mouse.extend((0..21_u16).map(|index| {
        let x = f32::from(index) * 30.0;
        round(format!("part{index}"), [x, 200.0, 24.0, 18.0])
    }));
    // A 30-step flowchart with labelled arrows fits the default and a tall authored canvas.
    let mut flow = vec![json!({"diagram":{"id":"d","dir":"down"}})];
    flow.extend(
        (0..30).map(|index| json!({"node":{"id":format!("n{index}"),"in":"d","label":"Step"}})),
    );
    flow.extend((1..30).map(|index| {
        json!({"edge":{"id":format!("e{index}"),"from":format!("n{}", index - 1),"to":format!("n{index}"),"label":"then"}})
    }));
    let flow = serde_json::Value::Array(flow);
    let check = |size, put: &serde_json::Value| {
        let layout = picture(header(size), put);
        let work = layout.paint_work();
        assert_ne!(work, PaintWork::default(), "the scene has paint work");
        assert!(work.within_limits());
        let wide = measured(header(size), put, &mut WideMeasure).paint_work();
        assert_eq!(wide.max(work), wide, "the brain's measure is conservative");
        (layout, wide)
    };
    check(None, &serde_json::Value::Array(sky));
    check(None, &serde_json::Value::Array(mouse));
    let (default, default_wide) = check(None, &flow);
    let (tall, tall_wide) = check(Some([960.0, 4000.0]), &flow);
    let node_width = |layout: &LayoutState| {
        layout
            .bounds(&id("n0"))
            .expect("valid bounds")
            .expect("authored node")
            .size
            .x
    };
    assert!(node_width(&default) < node_width(&tall));
    assert_eq!(
        (default.paint_work(), default_wide),
        (tall.paint_work(), tall_wide),
        "both measures charge the diagram unshrunk"
    );
}

/// A node a Stop keeps without its shrunk diagram takes the diagram's fit into its own transform,
/// and stays charged unshrunk in every later step and after recovery: 21 fill and 21 outline
/// points, where charging it at the 0.8 fit would give 17.
#[test]
fn a_node_cut_out_of_its_shrunk_diagram_stays_charged_unshrunk() {
    let mut put = vec![json!({"diagram":{"id":"d","dir":"down"}})];
    put.extend(
        (0..30).map(|index| json!({"node":{"id":format!("n{index}"),"in":"d","label":"Step"}})),
    );
    let step = |value: serde_json::Value| {
        let Record::Step(step) =
            parse_record(&serde_json::to_vec(&json!({ "step": value })).expect("json"))
                .expect("step")
        else {
            panic!("step")
        };
        step
    };
    let mut scene = SceneState::begin(header(None)).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = prepared(
        &mut scene,
        &mut budget,
        before,
        &step(json!({"id":"one","put":put})),
        &mut Measure,
    );
    let node = scene
        .handle(&"n0".to_owned().try_into().expect("id"))
        .expect("node");
    scene
        .stop(
            &StopCut {
                activated: 1,
                revealed: Bounded::new(vec![node]).expect("cut"),
            },
            &mut budget,
        )
        .expect("stop");
    let cut = first.after.cut(&scene).expect("a re-rooted node");
    let charge = |work: PaintWork| (work.fill_vertices, work.outline_points);
    assert_eq!(charge(cut.paint_work()), (21, 21));
    let next = prepared(
        &mut scene,
        &mut budget,
        cut,
        &step(json!({"id":"two","set":[{"target":"n0","color":"#abcdef"}]})),
        &mut Measure,
    );
    assert_eq!(charge(next.after.paint_work()), (21, 21));
    let (_, recovered) = recover(
        scene.header().clone(),
        scene.recovery_log(),
        SurfaceGeometry::Overlay {
            default_canvas: [960.0, 600.0],
        },
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        Some(PaintWork::LIMITS),
    )
    .expect("recovered");
    assert_eq!(charge(recovered.paint_work()), (21, 21));
}
