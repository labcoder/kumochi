//! Incremental placement, preparation isolation and ordered-cut recovery.
use kumochi_scene::{
    Admission, Begin, Budget, ErrorCode, Frame, GlobalBudget, Handle, Record, SceneState,
    SceneView, Step, StopCut, WireId,
    display::{Item, MeasureError, PaintWork, Prim, TextMeasure, TextStyle},
    geom::{Affine, Rect, Vec2},
    layout::{
        LayoutState, PrepareError, PrepareInput, PreparedStep, SurfaceGeometry, prepare, recover,
        recover_all,
    },
    limits::MAX_GLOBAL_FILL_VERTICES,
    parse_record,
    record::Rgb,
    text::Bounded,
    theme::Theme,
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

#[path = "support/connected_stroke.rs"]
mod painted;
#[path = "support/visible_fill.rs"]
mod visible;

#[derive(Default)]
struct Measure {
    calls: Vec<String>,
}
impl TextMeasure for Measure {
    fn measure(
        &mut self,
        text: &str,
        _style: TextStyle,
        max_width: Option<f32>,
    ) -> Result<[f32; 2], MeasureError> {
        self.calls.push(text.to_owned());
        if text == "fail-measure" {
            return Err(MeasureError);
        }
        let width =
            f32::from(u16::try_from(text.chars().count()).expect("bounded fixture text")) * 8.0;
        let limit = max_width.unwrap_or(width.max(1.0));
        Ok([width.min(limit), 10.0 * (width / limit).ceil().max(1.0)])
    }
}
fn header() -> Begin {
    let Record::Begin(header) =
        parse_record(br#"{"begin":{"v":1,"scene":"layout","surface":"inline","alt":""}}"#)
            .expect("header")
    else {
        panic!("begin");
    };
    header
}
fn id(value: &str) -> WireId {
    value.to_owned().try_into().expect("fixture id")
}
fn step(value: Value) -> Step {
    let envelope = serde_json::Map::from_iter([("step".to_owned(), value)]);
    let Record::Step(step) =
        parse_record(&serde_json::to_vec(&envelope).expect("fixture JSON")).expect("typed fixture")
    else {
        panic!("step");
    };
    step
}
fn committed(
    scene: &mut SceneState,
    budget: &mut GlobalBudget,
    value: Value,
) -> kumochi_scene::Committed {
    let Admission::New(candidate) = scene.admit(&step(value), budget).expect("admitted fixture")
    else {
        panic!("new step");
    };
    scene.commit(candidate, budget).expect("fresh candidate")
}
fn picture(
    scene: &SceneState,
    committed: kumochi_scene::Committed,
    before: &LayoutState,
    measure: &mut Measure,
) -> Result<PreparedStep, PrepareError> {
    let input = PrepareInput::new(
        committed.preparation,
        before.clone(),
        SurfaceGeometry::default(),
        Arc::new(Theme::default()),
    )
    .map_err(|(error, _)| error)?;
    let result = prepare(input, measure, &AtomicBool::new(false))?;
    result.validate(scene, before)?;
    Ok(result)
}
fn cut(
    scene: &mut SceneState,
    budget: &mut GlobalBudget,
    revision: u32,
    ids: &[&str],
    layout: &LayoutState,
) {
    let revealed = ids
        .iter()
        .map(|id_value| layout.handle(&id(id_value)).expect("activated handle"))
        .collect();
    scene
        .stop(
            &StopCut {
                activated: revision,
                revealed: Bounded::new(revealed).expect("bounded cut"),
            },
            budget,
        )
        .expect("valid cut");
}
fn assert_vec2_near(actual: Vec2, expected: [f32; 2]) {
    assert!(
        (actual.x - expected[0]).abs() <= 0.001 && (actual.y - expected[1]).abs() <= 0.001,
        "expected {expected:?}, got {actual:?}"
    );
}
fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.001, "{actual} vs {expected}");
}

fn bounds(layout: &LayoutState, name: &str) -> Rect {
    layout
        .bounds(&id(name))
        .expect("valid world bounds")
        .expect("prepared bounds")
}

fn item(layout: &LayoutState, name: &str) -> Item {
    let handle = layout.handle(&id(name)).expect("prepared handle");
    layout
        .items()
        .into_iter()
        .find(|item| item.handle == handle)
        .expect("prepared item")
}

fn assert_removed(step: &PreparedStep, before: &LayoutState, names: &[&str]) {
    let mut expected = names
        .iter()
        .map(|name| before.handle(&id(name)).expect("old handle"))
        .collect::<Vec<Handle>>();
    let mut actual = step.removed.clone();
    expected.sort_unstable();
    actual.sort_unstable();
    assert_eq!(
        actual, expected,
        "exact removal handles, independent of order"
    );
}

fn frame(layout: &LayoutState) -> Frame {
    let mut frame = Frame::new();
    SceneView::new(layout, 0)
        .frame(u64::MAX, &mut frame)
        .expect("resting frame");
    frame
}

fn paint_transform(layout: &LayoutState, handle: Handle) -> Affine {
    frame(layout)
        .items()
        .iter()
        .find(|i| i.handle == handle)
        .expect("painted item")
        .transform
}

fn open_stroke_points(item: &Item) -> &[Vec2] {
    item.primitives
        .iter()
        .find_map(|p| match p {
            Prim::Line {
                points,
                closed: false,
                color,
                width,
                ..
            } if color.opacity > 0.0 && *width > 0.0 => Some(points.as_ref()),
            _ => None,
        })
        .expect("open stroke")
}

fn open_stroke(item: &Item) -> Vec<Vec2> {
    assert!(item.opacity > 0.0, "the stroke is visible");
    painted::connected_stroke(&item.primitives).expect("the painted stroke is connected")
}

fn assert_unlabelled_arrow_clears_chain(dir: &str, nodes: usize, from: usize, to: usize) {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut put = vec![json!({"diagram":{"id":"flow","dir":dir}})];
    for i in 0..nodes {
        put.push(json!({"node":{"id":format!("n{i}"),"in":"flow","label":format!("Box {i}")}}));
    }
    for i in 1..nodes {
        put.push(json!({"edge":{
            "id":format!("e{i}"),"in":"flow","from":format!("n{}",i-1),"to":format!("n{i}")
        }}));
    }
    let (from, to) = (format!("n{from}"), format!("n{to}"));
    put.push(json!({"edge":{"id":"detour","in":"flow","from":from,"to":to}}));
    let committed = committed(&mut scene, &mut budget, json!({"id":"chain","put":put}));
    let prepared = picture(&scene, committed, &before, &mut Measure::default()).expect("drawing");
    let edge = item(&prepared.after, "detour");
    let segments = open_stroke_points(&edge).windows(2).map(|p| {
        let stroke = Vec2::new(2.0, 2.0);
        Rect::centered(p[0], stroke).union(Rect::centered(p[1], stroke))
    });
    for i in 1..nodes - 1 {
        let box_item = item(&prepared.after, &format!("n{i}"));
        assert_eq!(edge.parent, box_item.parent, "compare in the same group");
        assert!(
            segments
                .clone()
                .all(|segment| !segment.intersects(box_item.bounds)),
            "{from} -> {to} crosses box {i}"
        );
    }
}

#[test]
fn unlabelled_three_node_return_clears_the_middle_box() {
    assert_unlabelled_arrow_clears_chain("right", 3, 2, 0);
}

#[test]
fn unlabelled_four_node_return_clears_both_middle_boxes() {
    assert_unlabelled_arrow_clears_chain("right", 4, 3, 0);
}

#[test]
fn unlabelled_forward_skip_clears_the_middle_box() {
    assert_unlabelled_arrow_clears_chain("right", 3, 0, 2);
}

#[test]
fn unlabelled_downward_return_clears_the_middle_box() {
    assert_unlabelled_arrow_clears_chain("down", 3, 2, 0);
}

#[test]
fn unlabelled_downward_forward_skip_clears_the_middle_box() {
    assert_unlabelled_arrow_clears_chain("down", 3, 0, 2);
}

#[test]
fn an_unrelated_box_over_a_port_keeps_the_existing_arrow() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let empty = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"flow"}},
            {"node":{"id":"a","in":"flow","label":"Start"}},
            {"node":{"id":"b","in":"flow","label":"End"}},
            {"edge":{"id":"route","in":"flow","from":"a","to":"b"}}
        ]}),
    );
    let first = picture(&scene, first, &empty, &mut measure).expect("original arrow");
    let original = item(&first.after, "route");
    let arrow = open_stroke_points(&original);
    let start = paint_transform(&first.after, original.handle).point(arrow[0]);
    let one_more = committed(
        &mut scene,
        &mut budget,
        json!({"id":"second","put":[{"node":{"id":"wall","in":"flow","label":"Wall"}}]}),
    );
    let one_more = picture(&scene, one_more, &first.after, &mut measure).expect("place wall");
    let offset = start - bounds(&one_more.after, "wall").center();
    let blocked = committed(
        &mut scene,
        &mut budget,
        json!({"id":"third","put":[{"anim":{"target":"wall","track":"pos",
            "keys":[[0,[offset.x,offset.y]]]}}]}),
    );
    let blocked = picture(&scene, blocked, &one_more.after, &mut measure).expect("keep arrow");
    assert!(bounds(&blocked.after, "wall").intersects(Rect::centered(start, Vec2::new(2.0, 2.0))));
    let kept = item(&blocked.after, "route");
    assert_eq!(
        kept.primitives, original.primitives,
        "no detour can leave the covered port"
    );
}

#[test]
fn a_cross_group_arrow_keeps_its_stroke_when_a_detour_would_exceed_the_routing_limit() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let empty = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"flow","dir":"right"}},
            {"diagram":{"id":"left","in":"flow"}},
            {"diagram":{"id":"right","in":"flow"}},
            {"node":{"id":"a","in":"left","label":"Start"}},
            {"node":{"id":"b","in":"right","label":"End"}},
            {"edge":{"id":"route","in":"flow","from":"a","to":"b"}},
            {"node":{"id":"wall","in":"flow","label":"Wall"}}
        ]}),
    );
    let first = picture(&scene, first, &empty, &mut measure).expect("original arrow");
    let original = item(&first.after, "route");
    let transform = paint_transform(&first.after, original.handle);
    let path = open_stroke_points(&original);
    let start = transform.point(path[0]);
    let end = transform.point(path[path.len() - 1]);
    let wall = bounds(&first.after, "wall");
    let offset = start + Vec2::new(wall.size.x * 0.5 + 4.0, 0.0) - wall.center();
    let blocked = committed(
        &mut scene,
        &mut budget,
        json!({"id":"second","put":[{"anim":{"target":"wall","track":"pos",
            "keys":[[0,[offset.x,offset.y]]]}}]}),
    );
    let blocked = picture(&scene, blocked, &first.after, &mut measure).expect("keep arrow");
    let wall = bounds(&blocked.after, "wall");
    assert!(start.x < wall.origin.x && wall.max().x < end.x);
    assert!(wall.origin.y < start.y && start.y < wall.max().y);
    assert_eq!(
        item(&blocked.after, "route").primitives,
        original.primitives
    );
}

fn horizontal_ends(path: &[Vec2]) -> [Vec2; 2] {
    let mut ends = [*path.first().expect("start"), *path.last().expect("end")];
    ends.sort_by(|a, b| a.x.total_cmp(&b.x));
    ends
}

fn text<'a>(item: &'a Item, value: &str) -> &'a Prim {
    item.primitives.iter().find(|p| matches!(p, Prim::Text { text, color, .. } if text.as_str() == value && color.opacity > 0.0)).expect("painted text")
}

fn polygon_covers(points: &[Vec2], p: Vec2) -> bool {
    let perimeter = points.iter().zip(points.iter().cycle().skip(1));
    let area = perimeter
        .clone()
        .map(|(a, b)| a.x * b.y - a.y * b.x)
        .sum::<f32>();
    if area.abs() <= f32::EPSILON {
        return false;
    }
    let mut inside = false;
    for (&a, &b) in perimeter {
        let d = b - a;
        let q = p - a;
        if d != Vec2::default()
            && (d.x * q.y - d.y * q.x).abs() < 0.001
            && (a.x.min(b.x)..=a.x.max(b.x)).contains(&p.x)
            && (a.y.min(b.y)..=a.y.max(b.y)).contains(&p.y)
        {
            return true;
        }
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * d.x / d.y {
            inside = !inside;
        }
    }
    inside
}

fn covers_rect(rect: Rect, radius: f32, p: Vec2) -> bool {
    let max = rect.max();
    if rect.size.x <= 0.0
        || rect.size.y <= 0.0
        || !(rect.origin.x..=max.x).contains(&p.x)
        || !(rect.origin.y..=max.y).contains(&p.y)
    {
        return false;
    }
    let r = radius.min(rect.size.x.min(rect.size.y) * 0.5).max(0.0);
    let x = p.x.clamp(rect.origin.x + r, max.x - r);
    let y = p.y.clamp(rect.origin.y + r, max.y - r);
    (p.x - x).hypot(p.y - y) <= r
}

fn fill_at(item: &Item, rgb: Option<Rgb>, p: Vec2) -> bool {
    item.opacity > 0.0
        && item.primitives.iter().any(|primitive| match primitive {
            Prim::Rect {
                rect,
                radius,
                fill: Some(paint),
                ..
            } if paint.opacity > 0.0 && rgb.is_none_or(|rgb| paint.rgb == rgb) => {
                covers_rect(*rect, *radius, p)
            }
            Prim::Fill { points, color }
                if color.opacity > 0.0 && rgb.is_none_or(|rgb| color.rgb == rgb) =>
            {
                polygon_covers(points, p)
            }
            _ => false,
        })
}

fn filled_regions(item: &Item, rgb: Option<Rgb>) -> Vec<Rect> {
    let mut regions: Vec<Rect> = Vec::new();
    for mut region in item
        .primitives
        .iter()
        .filter_map(visible::visible_fill)
        .filter(|(paint, _)| rgb.is_none_or(|rgb| *paint == rgb))
        .map(|(_, rect)| rect)
    {
        while let Some(i) = regions.iter().position(|other| {
            region.origin.x <= other.max().x
                && other.origin.x <= region.max().x
                && region.origin.y <= other.max().y
                && other.origin.y <= region.max().y
        }) {
            region = region.union(regions.swap_remove(i));
        }
        regions.push(region);
    }
    regions
}

fn ink(primitive: &Prim) -> Rect {
    use kumochi_scene::record::Align;
    let Prim::Text {
        origin,
        text,
        style,
        max_width,
        align,
        ..
    } = primitive
    else {
        panic!("text primitive");
    };
    let [w, h] = Measure::default()
        .measure(text.as_str(), *style, *max_width)
        .expect("ink bounds");
    let spare = max_width.unwrap_or(w) - w;
    let x = match align {
        Align::Left => 0.0,
        Align::Center => spare * 0.5,
        Align::Right => spare,
    };
    Rect {
        origin: *origin + Vec2::new(x, 0.0),
        size: Vec2::new(w, h),
    }
}

fn chart_lines(chart: &Item, rgb: Rgb) -> Vec<[Vec2; 2]> {
    assert!(chart.opacity > 0.0, "the chart is visible");
    let mut lines = Vec::new();
    for primitive in &*chart.primitives {
        if let Prim::Line {
            points,
            color,
            width,
            closed: false,
            ..
        } = primitive
            && color.rgb == rgb
            && color.opacity > 0.0
            && *width > 0.0
        {
            for pair in points.windows(2) {
                let (mut a, mut b) = (pair[0], pair[1]);
                assert!((a.y - b.y).abs() < 0.001, "the grid line is horizontal");
                if a.x > b.x {
                    std::mem::swap(&mut a, &mut b);
                }
                if a.x < b.x {
                    lines.push([a, b]);
                }
            }
        }
    }
    lines.sort_by(|[a, _], [b, _]| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    let mut runs: Vec<[Vec2; 2]> = Vec::new();
    for [a, b] in lines {
        if let Some([left, right]) = runs.last_mut()
            && (left.y - a.y).abs() < 0.001
            && a.x <= right.x
        {
            right.x = right.x.max(b.x);
        } else {
            runs.push([a, b]);
        }
    }
    runs
}

fn zero_axis(chart: &Item) -> [Vec2; 2] {
    let [baseline]: [[Vec2; 2]; 1] = chart_lines(chart, Theme::default().accent)
        .try_into()
        .expect("one connected painted zero baseline");
    baseline
}

fn reviewed_row_style_updates(cut_revision: Option<u32>) {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"table":{"id":"t","cols":["Value"]}},
            {"row":{"id":"r","in":"t","cells":[1],"emphasis":true,"color":"blue"}}
        ]}),
    );
    let mut layout = picture(&scene, first, &before, &mut Measure::default())
        .expect("table")
        .after;
    if let Some(revision) = cut_revision {
        cut(&mut scene, &mut budget, revision, &["r"], &layout);
        layout = layout.cut(&scene).expect("detached row");
    }
    let red = kumochi_scene::display::Paint::from(
        kumochi_scene::record::Rgb::try_from(0x00ff_6b7d).expect("RGB"),
    );
    for (index, emphasis) in [true, false, true].into_iter().enumerate() {
        let next = committed(
            &mut scene,
            &mut budget,
            json!({"id":format!("style{index}"),"set":[{"target":"r","emphasis":emphasis,"color":"red"}]}),
        );
        layout = picture(&scene, next, &layout, &mut Measure::default())
            .expect("style update")
            .after;
        let row = item(&layout, "r");
        let Prim::Text { style, color, .. } = text(&row, "1") else {
            unreachable!()
        };
        assert_eq!(
            (style.bold, *color),
            (emphasis, red),
            "the cell follows the row style"
        );
        let fills = row
            .primitives
            .iter()
            .filter_map(|p| match p {
                Prim::Rect {
                    rect,
                    fill: Some(paint),
                    ..
                } if paint.opacity > 0.0 => Some((*rect, *paint)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            !fills.is_empty(),
            emphasis,
            "only emphasized rows paint a band"
        );
        for (band, paint) in fills {
            assert!(
                band.size.x > 0.0 && band.size.y > 0.0,
                "the band has visible area"
            );
            assert_eq!(paint.rgb, red.rgb, "the band follows the authored color");
            assert!(paint.opacity < 1.0, "the band is translucent");
        }
    }
}

fn chart_picture(put: &Value) -> PreparedStep {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let commit = committed(&mut scene, &mut budget, json!({"id":"chart","put":put}));
    picture(&scene, commit, &before, &mut Measure::default()).expect("chart picture")
}
fn titled_bar_fixture() -> Value {
    json!([
        {"chart":{"id":"c","kind":"bar","box":[0,0,400,300],"title":"T","categories":["Q","R"],
            "x":{"min":-0.5,"max":1.5,"label":"X"},"y":{"min":-10,"max":10,"label":"Y"}}},
        {"series":{"id":"a","in":"c","name":"A","data":[2,-2]}},
        {"series":{"id":"b","in":"c","name":"B","data":[3,-3]}}
    ])
}

#[test]
fn future_nodes_and_removals_leave_the_previous_picture_unchanged() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"diagram":{"id":"d","box":[0,0,600,300]}},{"node":{"id":"a","in":"d","label":"A"}}]}),
    );
    let second = committed(
        &mut scene,
        &mut budget,
        json!({"id":"second","put":[{"node":{"id":"b","in":"d","label":"B"}},{"edge":{"id":"e","in":"d","from":"a","to":"b"}}]}),
    );
    let removal = committed(
        &mut scene,
        &mut budget,
        json!({"id":"third","remove":["e","b"]}),
    );
    assert!(
        scene.handle(&id("b")).is_none(),
        "semantic tip already removed b"
    );
    let first = picture(&scene, first, &before, &mut measure).expect("first picture");
    assert_eq!(first.after.items().len(), 2);
    assert!(first.after.handle(&id("b")).is_none());
    let unchanged = first.after.items();
    let bounds = first.after.bounds(&id("a")).expect("safe").expect("a");
    let second = picture(&scene, second, &first.after, &mut measure).expect("second picture");
    assert_eq!(second.after.bounds(&id("a")).expect("safe"), Some(bounds));
    assert!(!bounds.intersects(second.after.bounds(&id("b")).expect("safe").expect("b")));
    let second_items = second.after.items();
    let third = picture(&scene, removal, &second.after, &mut measure).expect("removal picture");
    assert_eq!(
        second.after.items(),
        second_items,
        "the earlier output still has both nodes and the edge"
    );
    assert_eq!(third.after.handle(&id("b")), None);
    assert_eq!(third.after.handle(&id("e")), None);
    assert_removed(&third, &second.after, &["e", "b"]);
    assert_eq!(first.after.items(), unchanged);
    assert!(first.after.handle(&id("b")).is_none());
}

#[test]
fn a_full_rank_emits_one_group_glide_and_preserves_node_local_rectangles() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d","box":[0,0,260,300],"dir":"down"}},
            {"node":{"id":"root","in":"d","label":"Root"}},
            {"node":{"id":"a","in":"d","label":"A"}},{"node":{"id":"b","in":"d","label":"B"}},
            {"edge":{"id":"ra","in":"d","from":"root","to":"a"}},{"edge":{"id":"rb","in":"d","from":"root","to":"b"}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("first picture");
    assert!(first.glides.is_empty(), "initial batch fits");
    let original = first
        .after
        .items()
        .into_iter()
        .find(|item| Some(item.handle) == first.after.handle(&id("a")))
        .expect("a item");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[{"node":{"id":"c","in":"d","label":"C"}},{"edge":{"id":"rc","in":"d","from":"root","to":"c"}}]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("overflow picture");
    assert_eq!(next.glides.len(), 1);
    assert_eq!(Some(next.glides[0].target), next.after.handle(&id("d")));
    let current = next
        .after
        .items()
        .into_iter()
        .find(|item| item.handle == original.handle)
        .expect("kept a");
    assert_eq!(current.bounds, original.bounds);
    assert_eq!(current.primitives, original.primitives);
}

#[test]
fn review_empty_boxless_diagram_can_be_cut_after_a_resting_offset() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d"}},{"anim":{"target":"d","track":"y","keys":[[0,40]]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("empty diagram");
    cut(&mut scene, &mut budget, 1, &["d"], &first.after);
    let kept = first
        .after
        .cut(&scene)
        .expect("published geometry must remain safe during cut");
    assert_eq!(kept.items().len(), 1);
    assert_eq!(
        kept.bounds(&id("d")).expect("bounds"),
        Some(kumochi_scene::geom::Rect {
            origin: kumochi_scene::geom::Vec2::new(0.0, 40.0),
            size: kumochi_scene::geom::Vec2::default()
        })
    );
}

#[test]
fn review_same_step_callout_resolves_the_nodes_post_glide_position() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d","box":[0,0,360,300],"dir":"down"}},
            {"node":{"id":"a","in":"d","label":"A"}},{"node":{"id":"b","in":"d","label":"B"}},{"node":{"id":"c","in":"d","label":"C"}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("first nodes");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[
            {"node":{"id":"overflow","in":"d","label":"D"}},
            {"callout":{"id":"callout","target":{"ref":"overflow"},"at":[320,200],"text":"X"}}
        ]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("node and callout");
    assert_eq!(next.glides.len(), 1);
    assert_eq!(
        next.after
            .bounds(&id("overflow"))
            .expect("bounds")
            .expect("node")
            .center(),
        kumochi_scene::geom::Vec2::new(320.0, 36.0)
    );
    let callout = next
        .display
        .items
        .iter()
        .find(|item| Some(item.handle) == next.after.handle(&id("callout")))
        .expect("callout");
    let Prim::Line { points, .. } = &callout.primitives[0] else {
        panic!("leader");
    };
    assert_eq!(points[1], kumochi_scene::geom::Vec2::new(320.0, 56.0));
}

#[test]
fn review_same_step_highlight_uses_the_diagrams_measured_children() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d"}},{"node":{"id":"a","in":"d","label":"A"}},
            {"highlight":{"id":"h","target":{"ref":"d"},"pad":9}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default())
        .expect("same-step diagram highlight");
    let node = bounds(&first.after, "a");
    assert_eq!(bounds(&first.after, "d"), node);
    let pad = Vec2::new(9.0, 9.0);
    let highlight = bounds(&first.after, "h");
    assert_eq!(highlight.origin, node.origin - pad);
    assert_eq!(highlight.max(), node.max() + pad);
}

#[test]
fn review_reverse_put_order_places_new_predecessors_before_successors() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d","box":[0,0,360,300],"dir":"down"}},{"node":{"id":"a","in":"d","label":"A"}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("first node");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[
            {"node":{"id":"c","in":"d","label":"C"}},{"node":{"id":"b","in":"d","label":"B"}},
            {"edge":{"id":"ab","in":"d","from":"a","to":"b"}},{"edge":{"id":"bc","in":"d","from":"b","to":"c"}}
        ]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("reverse order nodes");
    let [a, b, c] = ["a", "b", "c"].map(|name| bounds(&next.after, name));
    assert!(a.max().y < b.origin.y);
    assert!(b.max().y < c.origin.y);
    near(b.center().x, c.center().x);
}

#[test]
fn glided_detachment_prunes_both_groups_and_parentless_updates_emit_no_glide() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let mut put = vec![
        json!({"diagram":{"id":"d","box":[0,0,360,300],"dir":"down"}}),
        json!({"diagram":{"id":"e","box":[0,0,360,300],"dir":"down"}}),
    ];
    for group in ["d", "e"] {
        for name in ["a", "b", "c"] {
            put.push(json!({"node":{"id":format!("{group}{name}"),"in":group,"label":"X"}}));
        }
    }
    let first = committed(&mut scene, &mut budget, json!({"id":"first","put":put}));
    let first = picture(&scene, first, &before, &mut measure).expect("two initial groups");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[{"node":{"id":"overflow","in":"d","label":"X"}},{"node":{"id":"other","in":"e","label":"X"}}]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("two overflows");
    let mut glides = next
        .glides
        .iter()
        .map(|glide| glide.target)
        .collect::<Vec<_>>();
    let mut expected = ["d", "e"].map(|name| next.after.handle(&id(name)).expect("group"));
    glides.sort_unstable();
    expected.sort_unstable();
    assert_eq!(glides, expected);
    let survivor = bounds(&next.after, "overflow");
    cut(&mut scene, &mut budget, 2, &["overflow"], &next.after);
    let tip = next.after.cut(&scene).expect("glided detachment");
    assert_eq!(tip.items().len(), 1);
    assert_eq!(tip.handle(&id("d")), None);
    assert_eq!(tip.handle(&id("e")), None);
    assert_eq!(
        tip.handle(&id("overflow")),
        next.after.handle(&id("overflow"))
    );
    assert_eq!(bounds(&tip, "overflow"), survivor);
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"label","set":[{"target":"overflow","label":"Q"}]}),
    );
    let next = picture(&scene, next, &tip, &mut measure).expect("parentless node");
    assert_eq!(next.glides.len(), 0);
    let (_, replayed) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    )
    .expect("replay");
    assert_eq!(replayed.items(), next.after.items());
}

#[test]
fn host_surface_defaults_choose_the_expected_diagram_flow_and_width() {
    use kumochi_scene::record::Surface;
    for surface in [
        SurfaceGeometry::default(),
        SurfaceGeometry::Overlay {
            default_canvas: [600.0, 400.0],
        },
    ] {
        let mut config = header();
        config.surface = match surface {
            SurfaceGeometry::Inline { .. } => Surface::Inline,
            SurfaceGeometry::Overlay { .. } => Surface::Overlay,
        };
        let mut scene = SceneState::begin(config).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = committed(
            &mut scene,
            &mut budget,
            json!({"id":"first","put":[{"diagram":{"id":"d"}},{"node":{"id":"a","in":"d","label":"A"}},{"node":{"id":"b","in":"d","label":"B"}},{"edge":{"id":"edge","in":"d","from":"a","to":"b"}}]}),
        );
        let input = PrepareInput::new(
            first.preparation,
            before,
            surface,
            Arc::new(Theme::default()),
        )
        .expect("input");
        let result =
            prepare(input, &mut Measure::default(), &AtomicBool::new(false)).expect("default flow");
        let [a, b] = ["a", "b"].map(|name| bounds(&result.after, name));
        match surface {
            SurfaceGeometry::Inline { .. } => {
                near(a.center().x, 180.0);
                near(b.center().x, 180.0);
                assert!(b.origin.y > a.max().y);
            }
            SurfaceGeometry::Overlay { .. } => {
                near(a.center().y, b.center().y);
                assert!(b.origin.x > a.max().x);
                near(a.union(b).center().x, 300.0);
            }
        }
        assert_eq!(result.glides.len(), 0);
    }
}

#[test]
fn cancellation_during_host_measurement_publishes_no_layout() {
    struct Cancelling<'a>(&'a AtomicBool);
    impl TextMeasure for Cancelling<'_> {
        fn measure(
            &mut self,
            _text: &str,
            _style: TextStyle,
            _width: Option<f32>,
        ) -> Result<[f32; 2], MeasureError> {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok([8.0, 10.0])
        }
    }
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"cancel","put":[{"text":{"id":"t","at":[100,100],"text":"X"}}]}),
    );
    let input = PrepareInput::new(
        first.preparation,
        before,
        SurfaceGeometry::default(),
        Arc::new(Theme::default()),
    )
    .expect("input");
    let cancel = AtomicBool::new(false);
    assert!(matches!(
        prepare(input, &mut Cancelling(&cancel), &cancel),
        Err(PrepareError::Cancelled)
    ));
}

#[test]
fn prepared_debug_summarizes_geometry_without_drawing_content() {
    let debug = |step_id, object_id, text, coord| {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = committed(
            &mut scene,
            &mut budget,
            json!({"id":step_id,"put":[{"text":{"id":object_id,"at":[coord,coord],"text":text}}]}),
        );
        let first = picture(&scene, first, &before, &mut Measure::default()).expect("picture");
        [
            format!("{first:?}"),
            format!("{:?}", first.display.items),
            format!("{:?}", first.display.items[0].primitives),
        ]
    };
    let observed = debug("PRIVATE_STEP", "PRIVATE_ID", "PRIVATE_TEXT", 12_345);
    assert!(
        observed == debug("ANOTHER_PART", "OTHER_NODE", "ANOTHER_NOTE", 17_890),
        "drawing content affected prepared Debug"
    );
    for value in observed {
        for sentinel in ["PRIVATE_STEP", "PRIVATE_ID", "PRIVATE_TEXT", "12345"] {
            assert!(!value.contains(sentinel));
        }
    }
}

#[test]
fn shared_recovery_steps_keep_the_existing_encoding() {
    let step = step(json!({"id":"first","put":[]}));
    let event = kumochi_scene::SceneEvent::Step {
        revision: 1,
        step: Arc::new(step.clone()),
    };
    let mut expected = vec![0, 1];
    expected.extend(postcard::to_allocvec(&step).expect("step bytes"));
    let encoded = postcard::to_allocvec(&event).expect("event bytes");
    assert_eq!(encoded, expected);
    assert_eq!(
        postcard::from_bytes::<kumochi_scene::SceneEvent>(&encoded).expect("decode"),
        event
    );
    assert_eq!(
        serde_json::to_value(&event).expect("JSON"),
        json!({"step":{"revision":1,"step":step}})
    );
}

#[test]
fn path_paint_changes_reuse_geometry_without_requesting_new_sizing_facts() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"path":{"id":"p","d":"M0 0 Q4 8 8 0","fill":"green"}}]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("path");
    assert!(std::ptr::eq(
        first.step(),
        scene.step(0).expect("stored input")
    ));
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"recolor","set":[{"target":"p","color":"red"}]}),
    );
    let next =
        picture(&scene, next, &first.after, &mut measure).expect("repaint existing geometry");
    let Prim::Line { points: old, .. } = &first.display.items[0].primitives[1] else {
        panic!("original stroke");
    };
    let Prim::Line {
        points: new, color, ..
    } = &next.display.items[0].primitives[1]
    else {
        panic!("updated stroke");
    };
    assert!(Arc::ptr_eq(old, new));
    assert_eq!(color.rgb.get(), 0x00ff_6b7d);
    let Prim::Fill { color, .. } = &next.display.items[0].primitives[0] else {
        panic!("recolored fill");
    };
    assert_eq!(
        color.rgb.get(),
        0x00ff_6b7d,
        "a set color recolors the fill too"
    );
}

#[test]
fn set_color_recolors_a_filled_shape_and_leaves_an_unfilled_one_unfilled() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"shape":{"id":"puff","kind":"circle","at":[50,50],"r":20,"color":"#ffffff","fill":"#ffffff","width":1}},
            {"shape":{"id":"ring","kind":"circle","at":[120,50],"r":20,"color":"#ffffff"}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("shapes");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"red","set":[{"target":"puff","color":"#ff0000"},{"target":"ring","color":"#ff0000"}]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("recolored");
    let items = next.after.items();
    let [
        Prim::Fill { color: fill, .. },
        Prim::Line { color: outline, .. },
    ] = &*items[0].primitives
    else {
        panic!("a filled circle keeps its fill and outline");
    };
    assert_eq!(
        (fill.rgb.get(), outline.rgb.get()),
        (0x00ff_0000, 0x00ff_0000)
    );
    let [Prim::Line { color: ring, .. }] = &*items[1].primitives else {
        panic!("an unfilled circle gains no fill");
    };
    assert_eq!(ring.rgb.get(), 0x00ff_0000);
}

#[test]
fn commit_tessellation_facts_do_not_read_later_tracks_and_rebuild_changed_paths() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"diagram":{"id":"d"}},{"path":{"id":"p","in":"d","d":"M0 0 Q0 4 4 4"}}]}),
    );
    let second = committed(
        &mut scene,
        &mut budget,
        json!({"id":"second","put":[{"anim":{"target":"d","track":"scale","keys":[[0,4]]}}]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("old ticket");
    let points = |picture: &PreparedStep| {
        picture
            .display
            .items
            .iter()
            .flat_map(|item| item.primitives.iter())
            .filter_map(|primitive| match primitive {
                Prim::Line { points, .. } => Some(points.len()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(points(&first), vec![5]);
    let second =
        picture(&scene, second, &first.after, &mut measure).expect("new path tessellation");
    assert_eq!(points(&second), vec![9]);
    assert_eq!(points(&first), vec![5]);
}

#[test]
fn recovery_skips_failed_dropped_preparations_and_restores_removed_targets() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"text":{"id":"x","at":[100,100],"text":"X"}}]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("activated picture");
    scene.retire(0, &mut budget).expect("shown");
    let failed = committed(
        &mut scene,
        &mut budget,
        json!({"id":"failed","remove":["x"],"put":[{"text":{"id":"bad","at":[100,100],"text":"fail-measure"}}]}),
    );
    assert!(matches!(
        picture(&scene, failed, &first.after, &mut measure),
        Err(PrepareError::TextMeasure)
    ));
    cut(&mut scene, &mut budget, 1, &["x"], &first.after);
    let tip = first
        .after
        .cut(&scene)
        .expect("cut retains activated state");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[{"callout":{"id":"c","target":{"ref":"x"},"text":"ok"}}]}),
    );
    let live = picture(&scene, next, &tip, &mut measure).expect("later call");
    let mut replay_measure = Measure::default();
    let (restored, recovered) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut replay_measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("failed step is not prepared again");
    assert_eq!(restored.usage(), scene.usage());
    assert_eq!(recovered.items(), live.after.items());
    assert!(
        !replay_measure
            .calls
            .iter()
            .any(|text| text == "fail-measure"),
        "dropped failure is skipped"
    );
}

#[test]
fn detached_fast_nodes_absorb_the_ancestors_resting_transform() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d","box":[0,0,240,200],"enter":"fade","dur":1000}},
            {"node":{"id":"a","in":"d","label":"A","enter":"fade","dur":10}},
            {"anim":{"target":"d","track":"pos","keys":[[0,[40,20]]]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("group picture");
    let expected = first.after.bounds(&id("a")).expect("bounds");
    cut(&mut scene, &mut budget, 1, &["a"], &first.after);
    let live = first.after.cut(&scene).expect("detach node");
    assert_eq!(live.bounds(&id("a")).expect("frozen bounds"), expected);
    assert_eq!(live.items().len(), 1);
    assert_eq!(
        live.items()[0].handle,
        first.after.handle(&id("a")).expect("a")
    );
    assert_eq!(live.items()[0].parent, None);
    let (_, recovered) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    )
    .expect("detached replay");
    assert_eq!(recovered.items(), live.items());
    assert_eq!(
        recovered.bounds(&id("a")).expect("recovered bounds"),
        expected
    );
}

#[test]
fn a_cut_invalidates_kept_results_and_their_old_layout_base() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"text":{"id":"x","at":[100,100],"text":"X"}},{"text":{"id":"y","at":[200,100],"text":"Y"}}]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("first picture");
    cut(&mut scene, &mut budget, 1, &["x"], &first.after);
    assert!(
        scene.step(0).is_some(),
        "step stays kept while one object is dropped"
    );
    assert!(matches!(
        first.validate(&scene, &before),
        Err(PrepareError::Stale)
    ));
    let next = committed(&mut scene, &mut budget, json!({"id":"next","put":[]}));
    assert!(matches!(
        PrepareInput::new(
            next.preparation,
            first.after,
            SurfaceGeometry::default(),
            Arc::new(Theme::default())
        ),
        Err((PrepareError::Stale, _))
    ));
}

#[test]
fn kept_recovery_failures_report_the_revision_and_layout_checks_full_envelopes() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"text":{"id":"x","at":[100,100],"text":"X"}}]}),
    );
    committed(
        &mut scene,
        &mut budget,
        json!({"id":"failed","put":[{"text":{"id":"bad","at":[100,100],"text":"fail-measure"}}]}),
    );
    let error = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    )
    .expect_err("kept failure must be reported");
    assert_eq!(error.revision, 2);
    assert!(matches!(error.error, PrepareError::TextMeasure));
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let scaled = committed(
        &mut scene,
        &mut budget,
        json!({"id":"scaled","put":[{"text":{"id":"t","at":[0,0],"text":"x".repeat(100)}},{"anim":{"target":"t","track":"scale","keys":[[0,64],[100,1]]}}]}),
    );
    let error = picture(&scene, scaled, &before, &mut Measure::default())
        .expect_err("intermediate scale exceeds measured cap even though resting scale is one");
    assert!(
        matches!(error,PrepareError::Layout(error) if error.code==kumochi_scene::ErrorCode::OutOfRange)
    );
    // A shrinking track charges its rect at the envelope's 4, not the resting 1: 7 pieces per
    // corner, so 4 · 8 + 1 points, live and recovered, its border banded twice with its halo.
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let shrinking = committed(
        &mut scene,
        &mut budget,
        json!({"id":"shrinking","put":[
            {"shape":{"id":"r","kind":"rect","box":[0,0,16,16],"radius":8,"fill":"blue"}},
            {"anim":{"target":"r","track":"scale","keys":[[0,4],[100,1]]}}
        ]}),
    );
    let live = picture(&scene, shrinking, &before, &mut Measure::default()).expect("shrinking");
    let (_, recovered) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        Some(PaintWork::LIMITS),
    )
    .expect("recovered under the cap");
    for work in [live.after.paint_work(), recovered.paint_work()] {
        assert_eq!((work.fill_vertices, work.outline_points), (33, 2 * 33));
    }
}

#[test]
fn node_labels_and_placement_are_deterministic_and_cancellation_is_atomic() {
    let run = || {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let mut measure = Measure::default();
        let first = committed(
            &mut scene,
            &mut budget,
            json!({"id":"first","put":[{"diagram":{"id":"d"}},{"node":{"id":"z","in":"d","label":"Z"}},{"node":{"id":"a","in":"d","label":"A"}}]}),
        );
        let layout = picture(&scene, first, &before, &mut measure)
            .expect("deterministic picture")
            .after;
        let items = layout.items();
        [("z", "Z"), ("a", "A")].map(|(name, label)| {
            let id = id(name);
            let handle = layout.handle(&id).expect("prepared node");
            let item = items
                .iter()
                .find(|item| item.handle == handle)
                .expect("node item");
            assert!(
                item.primitives.iter().any(|prim| matches!(prim,
                Prim::Text { text, .. } if text.as_str() == label)),
                "node {name} keeps its authored label"
            );
            layout
                .bounds(&id)
                .expect("valid bounds")
                .expect("node bounds")
        })
    };
    let first = run();
    assert_ne!(
        first[0].origin, first[1].origin,
        "the two nodes have separate placements"
    );
    assert_eq!(
        first,
        run(),
        "repeated preparation preserves each node's position"
    );
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let next = committed(&mut scene, &mut budget, json!({"id":"cancelled","put":[]}));
    let input = PrepareInput::new(
        next.preparation,
        before.clone(),
        SurfaceGeometry::default(),
        Arc::new(Theme::default()),
    )
    .expect("input");
    assert!(matches!(
        prepare(input, &mut Measure::default(), &AtomicBool::new(true)),
        Err(PrepareError::Cancelled)
    ));
    assert_eq!(before.revision(), 0);
    assert!(
        before.items().is_empty(),
        "cancelled construction changes no prior state"
    );
}

#[test]
fn initial_fit_still_enforces_minimum_normal_composed_scale() {
    for (scale, expected) in [
        (f32::MIN_POSITIVE * 2.0, Ok(8)),
        (f32::MIN_POSITIVE, Err(ErrorCode::TransformOverflow)),
    ] {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let ticket = committed(
            &mut scene,
            &mut budget,
            json!({"id":"scaled","put":[
                {"diagram":{"id":"d","dir":"right"}},
                {"node":{"id":"a","in":"d","label":"abcdefghij","enter":"none"}},
                {"node":{"id":"b","in":"d","label":"B","enter":"none"}},
                {"node":{"id":"c","in":"d","label":"C","enter":"none"}},
                {"node":{"id":"last","in":"d","label":"D","enter":"none"}},
                {"edge":{"id":"ab","in":"d","from":"a","to":"b"}},
                {"edge":{"id":"bc","in":"d","from":"b","to":"c"}},
                {"edge":{"id":"cd","in":"d","from":"c","to":"last"}},
                {"anim":{"target":"d","track":"scale","keys":[[0,scale]]}}
            ]}),
        );
        let result = picture(&scene, ticket, &before, &mut Measure::default())
            .map(|picture| picture.after.items().len())
            .map_err(|error| match error {
                PrepareError::Layout(error) => error.code,
                other => panic!("unexpected preparation failure: {other:?}"),
            });
        assert_eq!(result, expected);
    }
}

#[test]
fn explicit_position_precedes_a_glide_and_later_glides_use_its_resting_value() {
    let run = |extra: Vec<Value>| {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let mut measure = Measure::default();
        let first = committed(
            &mut scene,
            &mut budget,
            json!({"id":"first","put":[
                {"diagram":{"id":"d","box":[0,0,360,300],"dir":"down"}},
                {"node":{"id":"root","in":"d","label":"Root"}},{"node":{"id":"a","in":"d","label":"A"}},{"node":{"id":"b","in":"d","label":"B"}},
                {"edge":{"id":"ra","in":"d","from":"root","to":"a"}},{"edge":{"id":"rb","in":"d","from":"root","to":"b"}},
                {"anim":{"target":"d","track":"pos","keys":[[0,[10,0]]]}}
            ]}),
        );
        let first = picture(&scene, first, &before, &mut measure).expect("first picture");
        let mut ops = vec![
            json!({"node":{"id":"c","in":"d","label":"C"}}),
            json!({"edge":{"id":"rc","in":"d","from":"root","to":"c"}}),
        ];
        ops.extend(extra);
        let next = committed(&mut scene, &mut budget, json!({"id":"next","put":ops}));
        picture(&scene, next, &first.after, &mut measure).expect("next picture")
    };
    let generated = run(vec![]);
    assert_eq!(generated.glides.len(), 1);
    assert_eq!(
        generated.glides[0].to,
        kumochi_scene::geom::Vec2::new(-25.0, 0.0)
    );
    let explicit = run(vec![
        json!({"anim":{"target":"d","track":"pos","keys":[[0,[20,0]]]}}),
    ]);
    assert!(
        explicit.glides.is_empty(),
        "same-step explicit pos owns the property"
    );
}

#[test]
fn detached_edges_can_be_updated_without_resurrecting_their_endpoints() {
    let stroke_head_chip = |item: &Item| {
        let mut parts = [None, None, None];
        for primitive in item.primitives.iter() {
            let slot = match primitive {
                Prim::Line { .. } => 0,
                Prim::Fill { .. } => 1,
                Prim::Rect { .. } => 2,
                Prim::Text { .. } => continue,
            };
            parts[slot] = Some(primitive.clone());
        }
        parts.map(|part| part.expect("visible stroke, arrowhead and chip"))
    };
    for bowed in [false, true] {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let mut measure = Measure::default();
        let (from, to, label, updated) = if bowed {
            ("b", "a", "y", "z")
        } else {
            ("a", "b", "old", "new")
        };
        let mut put = vec![
            json!({"diagram":{"id":"d","dir":"right","box":[0,0,400,300]}}),
            json!({"node":{"id":"a","in":"d","label":"A"}}),
            json!({"node":{"id":"b","in":"d","label":"B"}}),
            json!({"edge":{"id":"e","in":"d","from":from,"to":to,"label":label}}),
        ];
        if bowed {
            put.push(json!({"edge":{"id":"back","in":"d","from":"a","to":"b","label":"x"}}));
        } else {
            put.push(json!({"anim":{"target":"d","track":"pos","keys":[[0,[20,30]]]}}));
        }
        let first = committed(&mut scene, &mut budget, json!({"id":"first","put":put}));
        let first = picture(&scene, first, &before, &mut measure).expect("edge picture");
        cut(&mut scene, &mut budget, 1, &["e"], &first.after);
        let tip = first.after.cut(&scene).expect("keep detached edge");
        let update = committed(
            &mut scene,
            &mut budget,
            json!({"id":"update","set":[{"target":"e","label":updated}]}),
        );
        let next = picture(&scene, update, &tip, &mut measure).expect("update frozen edge");
        assert_eq!(
            scene.object_count(),
            1,
            "the semantic scene still has only the edge"
        );
        let [old]: [Item; 1] = tip.items().try_into().expect("only the cut edge");
        let [new]: [Item; 1] = next
            .after
            .items()
            .try_into()
            .expect("only the updated edge");
        assert_eq!(next.after.handle(&id("e")), Some(new.handle));
        assert_eq!(
            next.after.bounds(&id("e")).expect("detached world bounds"),
            first.after.bounds(&id("e")).expect("attached world bounds"),
            "the edge keeps its painted bounds when its parents disappear"
        );
        let paint = stroke_head_chip(&new);
        let Prim::Line { points, .. } = &paint[0] else {
            panic!("visible stroke");
        };
        let start = points.first().expect("stroke start");
        let last = points.last().expect("stroke end");
        let has_bow = points
            .iter()
            .any(|p| p.y < start.y.min(last.y) - 0.001 || p.y > start.y.max(last.y) + 0.001);
        assert_eq!(has_bow, bowed, "a bowed stroke stays bowed");
        assert_eq!(
            paint,
            stroke_head_chip(&old),
            "the label-only edit keeps the edge geometry"
        );
        assert!(
            new.primitives
                .iter()
                .any(|prim| matches!(prim, Prim::Text { text, .. } if text.as_str() == updated)),
            "the edge displays the updated label"
        );
        let (_, recovered) = recover(
            header(),
            scene.recovery_log(),
            SurfaceGeometry::default(),
            &Arc::new(Theme::default()),
            &mut Measure::default(),
            &AtomicBool::new(false),
            None,
        )
        .expect("updated detached replay");
        assert_eq!(recovered.items(), [new]);
    }
}

#[test]
fn a_zero_width_dashed_shape_reserves_no_dash_and_draws_no_outline() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    // Its 8,000-long dashed outline needs 513 pieces, one past the global cap.
    let outlined = step(json!({"id":"big","put":[
        {"shape":{"id":"big","kind":"rect","box":[0,0,2000,2000],"fill":"blue","dash":true}}
    ]}));
    assert!(matches!(
        scene.admit(&outlined, &budget),
        Err(error) if error.code == ErrorCode::OverBudget(Budget::DashPieces)
    ));
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"big","put":[
            {"shape":{"id":"big","kind":"rect","box":[0,0,2000,2000],"fill":"blue","width":0,"dash":true}},
            {"shape":{"id":"skybg","kind":"rect","box":[0,0,480,300],"fill":"#BFE8FF","color":"#BFE8FF","width":0}},
            {"shape":{"id":"sun","kind":"circle","at":[400,60],"r":30,"fill":"#FFD700","width":0}}
        ]}),
    );
    assert_eq!(budget.usage().dash_pieces, 0);
    let prepared =
        picture(&scene, first, &before, &mut Measure::default()).expect("no dashed outline");
    assert_eq!(prepared.after.paint_work().dash_pieces, 0);
    let primitives = |name| {
        let handle = prepared.after.handle(&id(name)).expect("shape handle");
        prepared
            .display
            .items
            .iter()
            .find(|item| item.handle == handle)
            .expect("prepared shape")
            .primitives
            .as_ref()
    };
    for name in ["big", "skybg", "sun"] {
        let shape = primitives(name);
        assert!(
            shape.iter().any(|prim| match prim {
                Prim::Rect {
                    fill: Some(color), ..
                }
                | Prim::Fill { color, .. } => color.opacity > 0.0,
                _ => false,
            }),
            "{name} keeps its fill"
        );
        assert!(
            !shape.iter().any(|prim| match prim {
                Prim::Rect {
                    border: Some((color, width)),
                    ..
                }
                | Prim::Line { color, width, .. } => color.opacity > 0.0 && *width > 0.0,
                _ => false,
            }),
            "{name} has no outline"
        );
    }
}

#[test]
fn a_zero_radius_rect_prepares_as_a_plain_square_cornered_rect() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"rects","put":[
            {"shape":{"id":"square","kind":"rect","box":[20,20,100,60],"radius":0}},
            {"shape":{"id":"plain","kind":"rect","box":[20,20,100,60]}}
        ]}),
    );
    let prepared = picture(&scene, first, &before, &mut Measure::default()).expect("zero radius");
    let primitives = |name: &'static str| {
        let handle = prepared.after.handle(&id(name));
        let item = prepared
            .display
            .items
            .iter()
            .find(|item| Some(item.handle) == handle)
            .expect("prepared item");
        Arc::clone(&item.primitives)
    };
    let square = primitives("square");
    assert!(matches!(
        &*square,
        [Prim::Rect { radius, border: Some(_), .. }] if radius.to_bits() == 0.0_f32.to_bits()
    ));
    assert_eq!(square, primitives("plain"));
}

#[test]
fn procedural_outputs_fit_the_admission_reservations_and_share_stroked_vertices() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"primitives","put":[
            {"shape":{"id":"rect","kind":"rect","box":[20,20,100,60],"radius":10,"dash":true}},
            {"shape":{"id":"circle","kind":"circle","at":[180,80],"r":20}},
            {"shape":{"id":"polygon","kind":"polygon","points":[[220,20],[260,20],[240,60]],"fill":"blue"}},
            {"arrow":{"id":"arrow","from":[20,150],"to":[140,150],"bend":0.5,"head":"both"}},
            {"path":{"id":"path","at":[300,20],"d":"M0 0 C0 4 4 4 4 0","fill":"green"}},
            {"diagram":{"id":"d","box":[0,200,600,400]}},
            {"node":{"id":"diamond","in":"d","label":"D","shape":"diamond"}},
            {"node":{"id":"cylinder","in":"d","label":"C","shape":"cylinder"}},
            {"node":{"id":"note","in":"d","label":"N","shape":"note"}},
            {"edge":{"id":"edge","in":"d","from":"diamond","to":"cylinder"}},
            {"highlight":{"id":"ring","target":{"ref":"rect"},"style":"ring"}},
            {"highlight":{"id":"box","target":{"ref":"rect"},"style":"box"}},
            {"highlight":{"id":"spotlight","target":{"ref":"rect"},"style":"spotlight"}},
            {"highlight":{"id":"marker","target":{"ref":"rect"},"style":"marker"}},
            {"highlight":{"id":"underline","target":{"ref":"rect"},"style":"underline"}},
            {"callout":{"id":"callout","target":{"ref":"circle"},"text":"caption"}}
        ]}),
    );
    let input = PrepareInput::new(
        first.preparation,
        before,
        SurfaceGeometry::Overlay {
            default_canvas: [800.0, 600.0],
        },
        Arc::new(Theme::default()),
    )
    .expect("input");
    let first = prepare(input, &mut measure, &AtomicBool::new(false)).expect("procedural geometry");
    // 261 reserved, and again for the lines halos stroke: the dashed rect's 29, the circle's 48,
    // the polygon's 3, the arrow's 22, the path's 8, the edge's 19, the underline's and the
    // callout's 1. Box and ring highlights band their borders, so their 29 each count once.
    assert_eq!(scene.usage().segments, 261 + 131);
    for (name, expected, halo) in [
        ("rect", 28, true),
        ("circle", 48, true),
        ("polygon", 3, true),
        ("arrow", 22, true),
        ("path", 8, true),
        ("diamond", 4, false),
        ("cylinder", 32, false),
        ("note", 7, false),
        ("edge", 19, true),
        ("underline", 1, true),
        ("callout", 1, true),
    ] {
        let item = first
            .display
            .items
            .iter()
            .find(|item| Some(item.handle) == first.after.handle(&id(name)))
            .expect("prepared item");
        assert_eq!(item.halo, halo, "{name}'s halo");
        let stroked: std::collections::HashSet<_> = item
            .primitives
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Line { points, .. } => Some(points.as_ptr()),
                _ => None,
            })
            .collect();
        let segments: usize = item
            .primitives
            .iter()
            .map(|primitive| match primitive {
                Prim::Line { points, closed, .. } => points.len() - 1 + usize::from(*closed),
                Prim::Fill { points, .. } if !stroked.contains(&points.as_ptr()) => points.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(
            segments, expected,
            "actual centerline/contour segments for {name}"
        );
    }
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"no_geometry","put":[]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("unchanged geometry");
    assert!(
        next.display.items.is_empty(),
        "unchanged shared geometry is not emitted again"
    );
    let empty = committed(&mut scene, &mut budget, json!({"id":"another_empty"}));
    let empty =
        picture(&scene, empty, &next.after, &mut measure).expect("same index without new payload");
    assert_eq!(next.resident_bytes, empty.resident_bytes);
}

#[test]
fn primitive_connectors_attach_to_shape_outlines() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let step = committed(
        &mut scene,
        &mut budget,
        json!({"id":"shapes","put":[
            {"shape":{"id":"home","kind":"rect","box":[40,60,120,80],"label":"Home"}},
            {"shape":{"id":"away","kind":"circle","box":[250,70,110,60],"label":"Away"}},
            {"shape":{"id":"next","kind":"polygon","points":[[420,60],[500,100],[420,140]]}},
            {"arrow":{"id":"arrow","from":{"ref":"home"},"to":{"ref":"away"}}},
            {"line":{"id":"line","from":{"ref":"away"},"to":{"ref":"next"}}},
            {"text":{"id":"text","at":{"ref":"home"},"text":"Center"}},
            {"callout":{"id":"callout","target":{"ref":"home"},"at":[100,200],"text":"Leader"}}
        ]}),
    );
    let after = picture(&scene, step, &before, &mut Measure::default())
        .expect("picture")
        .after;
    let arrow = item(&after, "arrow");
    assert_eq!(
        open_stroke_points(&arrow),
        [Vec2::new(160.0, 100.0), Vec2::new(275.0, 100.0)]
    );
    let Prim::Fill { points, .. } = &arrow.primitives[0] else {
        panic!("arrowhead");
    };
    assert_eq!(points[0], Vec2::new(275.0, 100.0));
    assert_eq!(
        open_stroke_points(&item(&after, "line")),
        [Vec2::new(335.0, 100.0), Vec2::new(420.0, 100.0)]
    );
    assert_eq!(bounds(&after, "text").center(), Vec2::new(100.0, 100.0));
    assert_eq!(
        open_stroke_points(&item(&after, "callout")),
        [Vec2::new(100.0, 186.0), Vec2::new(100.0, 140.0)]
    );
}

#[test]
fn primitive_connectors_trim_only_the_endpoint_legs() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let step = committed(
        &mut scene,
        &mut budget,
        json!({"id":"paths","put":[
            {"shape":{"id":"a","kind":"rect","box":[76,70,48,60]}},
            {"shape":{"id":"b","kind":"rect","box":[268,70,48,60]}},
            {"shape":{"id":"rounded","kind":"rect","box":[40,60,80,80],"radius":20}},
            {"shape":{"id":"oval","kind":"ellipse","box":[300,80,100,40],
                "label":"A label long enough to wrap outside the ellipse and touch neither end of the vertical stroke"}},
            {"arrow":{"id":"bend","from":{"ref":"a"},"to":{"ref":"b"},"bend":1}},
            {"line":{"id":"via","from":{"ref":"a"},"via":[[105,100],[142,100],[142,185]],"to":[200,185]}},
            {"line":{"id":"corner","from":{"ref":"rounded"},"to":[0,20]}},
            {"line":{"id":"label","from":[350,20],"to":{"ref":"oval"}}}
        ]}),
    );
    let after = picture(&scene, step, &before, &mut Measure::default())
        .expect("picture")
        .after;
    let bend = item(&after, "bend");
    let stroke = open_stroke_points(&bend);
    assert_eq!(stroke.len(), 13);
    assert_eq!(stroke[0], Vec2::new(124.0, 121.0));
    assert_eq!(stroke[6], Vec2::new(196.0, 148.0));
    assert_eq!(stroke[12], Vec2::new(268.0, 121.0));
    let Prim::Fill { points, .. } = &bend.primitives[0] else {
        panic!("arrowhead");
    };
    assert_eq!(points[0], stroke[12]);
    assert_vec2_near((points[1] + points[2]) * 0.5, [260.583, 126.099]);
    assert_eq!(
        open_stroke_points(&item(&after, "via")),
        [
            Vec2::new(124.0, 100.0),
            Vec2::new(142.0, 100.0),
            Vec2::new(142.0, 185.0),
            Vec2::new(200.0, 185.0)
        ]
    );
    assert_vec2_near(
        open_stroke_points(&item(&after, "corner"))[0],
        [45.857_864, 65.857_864],
    );
    assert_eq!(
        open_stroke_points(&item(&after, "label")),
        [Vec2::new(350.0, 20.0), Vec2::new(350.0, 80.0)]
    );
    assert!(bounds(&after, "oval").origin.y < 80.0);
}

#[test]
fn primitive_connectors_keep_the_old_path_without_a_visible_gap() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let step = committed(
        &mut scene,
        &mut budget,
        json!({"id":"no_gap","put":[
            {"shape":{"id":"a","kind":"rect","box":[76,70,48,60]}},
            {"shape":{"id":"touch","kind":"rect","box":[124,70,48,60]}},
            {"shape":{"id":"overlap","kind":"rect","box":[115,70,48,60]}},
            {"shape":{"id":"near","kind":"rect","box":[126,70,48,60]}},
            {"shape":{"id":"flat","kind":"polygon","points":[[190,90],[200,100],[210,110]]}},
            {"shape":{"id":"notch","kind":"polygon",
                "points":[[240,20],[320,20],[320,100],[300,100],[300,40],[260,40],[260,100],[240,100]]}},
            {"arrow":{"id":"touching","from":{"ref":"a"},"to":{"ref":"touch"}}},
            {"arrow":{"id":"overlapping","from":{"ref":"a"},"to":{"ref":"overlap"}}},
            {"line":{"id":"near_line","from":{"ref":"a"},"to":{"ref":"near"}}},
            {"arrow":{"id":"near_arrow","from":{"ref":"a"},"to":{"ref":"near"}}},
            {"arrow":{"id":"degenerate","from":{"ref":"a"},"to":{"ref":"flat"}}},
            {"arrow":{"id":"concave","from":{"ref":"notch"},"to":[360,60]}}
        ]}),
    );
    let after = picture(&scene, step, &before, &mut Measure::default())
        .expect("picture")
        .after;
    for (name, x) in [("touching", 148.0), ("overlapping", 139.0)] {
        let arrow = item(&after, name);
        assert_eq!(
            open_stroke_points(&arrow),
            [Vec2::new(100.0, 100.0), Vec2::new(x, 100.0)]
        );
        let Prim::Fill { points, .. } = &arrow.primitives[0] else {
            panic!("arrowhead");
        };
        assert_eq!(points[0], Vec2::new(x, 100.0));
    }
    assert_eq!(
        open_stroke_points(&item(&after, "near_line")),
        [Vec2::new(100.0, 100.0), Vec2::new(150.0, 100.0)]
    );
    assert_eq!(
        open_stroke_points(&item(&after, "near_arrow")),
        [Vec2::new(124.0, 100.0), Vec2::new(126.0, 100.0)]
    );
    assert_eq!(
        open_stroke_points(&item(&after, "degenerate")),
        [Vec2::new(124.0, 100.0), Vec2::new(200.0, 100.0)]
    );
    assert_eq!(
        open_stroke_points(&item(&after, "concave")),
        [Vec2::new(320.0, 60.0), Vec2::new(360.0, 60.0)]
    );
}

#[test]
fn a_concave_shape_anchor_does_not_skip_authored_waypoints() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let step = committed(
        &mut scene,
        &mut budget,
        json!({"id":"corner","put":[
            {"shape":{"id":"l","kind":"polygon",
                "points":[[110,112],[155,112],[155,217],[260,217],[260,262],[110,262]]}},
            {"arrow":{"id":"arrow","from":{"ref":"l"},
                "via":[[300,100],[60,100],[60,240]],"to":[320,240]}}
        ]}),
    );
    let after = picture(&scene, step, &before, &mut Measure::default())
        .expect("picture")
        .after;
    assert_eq!(
        open_stroke_points(&item(&after, "arrow")),
        [
            Vec2::new(185.0, 187.0),
            Vec2::new(300.0, 100.0),
            Vec2::new(60.0, 100.0),
            Vec2::new(60.0, 240.0),
            Vec2::new(320.0, 240.0)
        ]
    );
}

#[test]
fn primitive_connectors_resolve_rotated_shapes_once_and_replay_the_attachment() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let before = LayoutState::new(&scene);
    let shapes = committed(
        &mut scene,
        &mut budget,
        json!({"id":"shapes","put":[
            {"diagram":{"id":"group","box":[0,0,200,180]}},
            {"shape":{"id":"shape","in":"group","kind":"rect","box":[60,70,80,40]}},
            {"anim":{"target":"group","track":"pos","keys":[[0,[180,40]]]}},
            {"anim":{"target":"shape","track":"rotate","keys":[[0,45]]}}
        ]}),
    );
    let shapes = picture(&scene, shapes, &before, &mut measure).expect("rotated shape");
    let place = committed(
        &mut scene,
        &mut budget,
        json!({"id":"connect","put":[
            {"arrow":{"id":"arrow","from":{"ref":"shape"},"to":[400,170]}}
        ]}),
    );
    let placed = picture(&scene, place, &shapes.after, &mut measure).expect("connected shape");
    let arrow = item(&placed.after, "arrow");
    let start = open_stroke_points(&arrow)[0];
    let shape = item(&placed.after, "shape");
    let local = paint_transform(&placed.after, shape.handle)
        .inverse()
        .expect("invertible")
        .point(start);
    near(local.y, 70.0);
    assert!((60.0..140.0).contains(&local.x));
    assert_eq!(open_stroke_points(&arrow)[1], Vec2::new(400.0, 170.0));
    let update = committed(
        &mut scene,
        &mut budget,
        json!({"id":"move","set":[{"target":"arrow","color":"#ff0033"}],"put":[
            {"anim":{"target":"shape","track":"pos","keys":[[0,[20,10]]]}}
        ]}),
    );
    let live = picture(&scene, update, &placed.after, &mut measure).expect("repaint after motion");
    assert_eq!(
        open_stroke_points(&item(&live.after, "arrow")),
        open_stroke_points(&arrow)
    );
    let (_, replay) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    )
    .expect("replayed connector");
    assert_eq!(replay.items(), live.after.items());
}

#[test]
fn reference_anchors_use_the_referencing_parents_basis() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d","box":[0,0,300,240]}},{"node":{"id":"a","in":"d","label":"A"}},
            {"anim":{"target":"d","track":"pos","keys":[[0,[20,30]]]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("parent picture");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[{"line":{"id":"l","in":"d","from":{"ref":"a"},"to":[250,100]}}]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("reference picture");
    let line = item(&next.after, "l");
    let stroke = open_stroke(&line);
    let parent = next.after.handle(&id("d"));
    assert_eq!(line.parent, parent);
    let transform = paint_transform(&next.after, line.handle);
    let [a, b] = horizontal_ends(&stroke);
    let source = bounds(&next.after, "a").center();
    let destination = Vec2::new(250.0, 100.0);
    assert!(
        (transform.point(a) == source && b == destination)
            || (transform.point(b) == source && a == destination),
        "the referencing line resolves both authored ends"
    );
}

#[test]
fn invalid_host_measurements_fail_before_publication() {
    struct Invalid;
    impl TextMeasure for Invalid {
        fn measure(
            &mut self,
            _text: &str,
            _style: TextStyle,
            _width: Option<f32>,
        ) -> Result<[f32; 2], MeasureError> {
            Ok([f32::NAN, 10.0])
        }
    }
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"text":{"id":"t","at":[100,100],"text":"hello"}}]}),
    );
    let input = PrepareInput::new(
        first.preparation,
        before.clone(),
        SurfaceGeometry::default(),
        Arc::new(Theme::default()),
    )
    .expect("input");
    assert!(
        matches!(prepare(input,&mut Invalid,&AtomicBool::new(false)),Err(PrepareError::Layout(error)) if error.code==kumochi_scene::ErrorCode::OutOfRange)
    );
    assert!(
        before.items().is_empty(),
        "failed measurement changes no previous output"
    );
}

#[test]
#[ignore = "release CPU timing on a quiet machine with no concurrent builds"]
fn measure_prepare_six_hundred_text_updates() {
    let mut samples = Vec::new();
    for iteration in 0..69 {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let mut layout = LayoutState::new(&scene);
        let mut measure = Measure::default();
        for batch in 0..2 {
            let put: Vec<_> = (batch * 300..(batch + 1) * 300)
                .map(|index| json!({"text":{"id":format!("t{index}"),"at":[100,100],"text":"X"}}))
                .collect();
            let commit = committed(
                &mut scene,
                &mut budget,
                json!({"id":format!("batch{batch}"),"put":put}),
            );
            layout = picture(&scene, commit, &layout, &mut measure)
                .expect("initial picture")
                .after;
        }
        let set: Vec<_> = (0..600)
            .map(|index| json!({"target":format!("t{index}"),"color":"blue"}))
            .collect();
        let commit = committed(&mut scene, &mut budget, json!({"id":"update","set":set}));
        let input = PrepareInput::new(
            commit.preparation,
            layout.clone(),
            SurfaceGeometry::default(),
            Arc::new(Theme::default()),
        )
        .expect("input");
        measure.calls.clear();
        let start = std::time::Instant::now();
        let result = std::hint::black_box(prepare(
            std::hint::black_box(input),
            &mut measure,
            &AtomicBool::new(false),
        ))
        .expect("updated picture");
        let elapsed = start.elapsed().as_secs_f64() * 1_000_000.0;
        result.validate(&scene, &layout).expect("current result");
        assert_eq!(result.display.items.len(), 600);
        if iteration >= 5 {
            samples.push(elapsed);
        }
    }
    println!("prepare_600_text_updates_raw_us={samples:?}");
    let mean = samples.iter().sum::<f64>() / 64.0;
    let maximum = samples.into_iter().fold(0.0_f64, f64::max);
    println!(
        "prepare_600_text_updates samples=64 warmups=5 mean_us={mean:.3} max_us={maximum:.3}; fixed deterministic text measurement; no GPUI or frame timing"
    );
}

#[test]
fn empty_recovery_does_not_charge_a_scene_before_its_first_commit() {
    let (scene, layout) = recover(
        header(),
        &[],
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    )
    .expect("empty recovery");
    assert_eq!(scene.usage(), kumochi_scene::budget::Usage::default());
    assert_eq!(layout.revision(), 0);
    assert_eq!(layout.items().len(), 0);
}

#[test]
fn generated_group_glides_cannot_push_old_nodes_beyond_the_coordinate_cap() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d","box":[-20000,0,360,300],"dir":"down"}},
            {"node":{"id":"a","in":"d","label":"A"}},{"node":{"id":"b","in":"d","label":"B"}},{"node":{"id":"c","in":"d","label":"C"}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("initial in-range nodes");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[{"node":{"id":"overflow","in":"d","label":"D"}}]}),
    );
    assert!(
        matches!(picture(&scene,next,&first.after,&mut measure),Err(PrepareError::Layout(error)) if error.code==kumochi_scene::ErrorCode::OutOfRange)
    );
    assert_eq!(
        first
            .after
            .bounds(&id("a"))
            .expect("old bounds")
            .expect("old node")
            .origin,
        kumochi_scene::geom::Vec2::new(-19970.0, 16.0)
    );
}

#[test]
fn alignment_defaults_and_explicit_override() {
    use kumochi_scene::record::Align;
    let run = |align: Value| {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = committed(
            &mut scene,
            &mut budget,
            json!({"id":"first","put":[
                {"table":{"id":"t","box":[0,0,180,300],"cols":["Name","Value","Override"],"align":align}},
                {"row":{"id":"r","in":"t","cells":["Long text that should wrap",12,3]}}
            ]}),
        );
        picture(&scene, first, &before, &mut Measure::default())
            .expect("fitted table")
            .after
    };
    let explicit = run(json!(["center"]));
    let row = explicit
        .items()
        .into_iter()
        .find(|item| Some(item.handle) == explicit.handle(&id("r")))
        .expect("row");
    let aligns: Vec<_> = row
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Text { align, .. } => Some(*align),
            _ => None,
        })
        .collect();
    assert_eq!(aligns, [Align::Center, Align::Right, Align::Right]);
    assert_eq!(row.bounds.size, kumochi_scene::geom::Vec2::new(180.0, 84.0));
    let inferred = run(json!([]));
    let row = inferred
        .items()
        .into_iter()
        .find(|item| Some(item.handle) == inferred.handle(&id("r")))
        .expect("row");
    let aligns: Vec<_> = row
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Text { align, .. } => Some(*align),
            _ => None,
        })
        .collect();
    assert_eq!(aligns, [Align::Left, Align::Right, Align::Right]);
}

#[test]
fn tables_prepare_empty_then_keep_future_removals_out_of_the_previous_picture() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let table = committed(
        &mut scene,
        &mut budget,
        json!({"id":"table","put":[{"table":{"id":"t","cols":["Name","Value"]}}]}),
    );
    let table = picture(&scene, table, &before, &mut measure).expect("empty table");
    assert_eq!(table.after.items().len(), 1);
    let empty = table.after.items().pop().expect("table item");
    assert_eq!(
        empty.bounds.size,
        kumochi_scene::geom::Vec2::new(112.0, 31.55),
        "empty content keeps the header height"
    );
    assert!(
        matches!(
            &*empty.primitives,
            [
                Prim::Rect { .. },
                Prim::Text { .. },
                Prim::Text { .. },
                Prim::Line { .. }
            ]
        ),
        "an empty table has its background, headers and rule"
    );
    let rows = committed(
        &mut scene,
        &mut budget,
        json!({"id":"rows","put":[
            {"row":{"id":"a","in":"t","cells":["A",1000]}},{"row":{"id":"b","in":"t","cells":["B",true],"emphasis":true}}
        ]}),
    );
    let removal = committed(
        &mut scene,
        &mut budget,
        json!({"id":"remove","remove":["b"]}),
    );
    let rows =
        picture(&scene, rows, &table.after, &mut measure).expect("rows before future removal");
    let old_items = rows.after.items();
    assert!(rows.after.handle(&id("b")).is_some());
    let removed = picture(&scene, removal, &rows.after, &mut measure).expect("activation removal");
    assert_eq!(
        removed.removed,
        [rows.after.handle(&id("b")).expect("old row")]
    );
    assert!(removed.after.handle(&id("b")).is_none());
    assert_eq!(
        removed
            .after
            .bounds(&id("t"))
            .expect("table bounds")
            .expect("table")
            .size,
        kumochi_scene::geom::Vec2::new(112.0, 65.05),
        "a removal-only step rebuilds the surviving table height"
    );
    assert_eq!(rows.after.items(), old_items);
    let values: Vec<_> = rows
        .after
        .items()
        .into_iter()
        .flat_map(|item| item.primitives.to_vec())
        .filter_map(|primitive| match primitive {
            Prim::Text { text, .. } => Some(String::from(text)),
            _ => None,
        })
        .collect();
    assert_eq!(
        values,
        ["Name", "Value", "A", "1,000", "B", "true"],
        "header and row text follow handle order"
    );
}

#[test]
fn row_cell_updates_and_detached_replay_keep_the_prepared_column_geometry() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"table":{"id":"t","box":[100,100,240,200],"cols":["Value","Padded"]}},
            {"row":{"id":"r","in":"t","cells":[1]}},
            {"anim":{"target":"t","track":"pos","keys":[[0,[20,30]]]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("table");
    let expected = first.after.bounds(&id("r")).expect("bounds").expect("row");
    cut(&mut scene, &mut budget, 1, &["r"], &first.after);
    let tip = first.after.cut(&scene).expect("detached row");
    assert_eq!(tip.bounds(&id("r")).expect("bounds"), Some(expected));
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"cells","set":[{"target":"r","cells":[2,"P"],"color":"red"}]}),
    );
    let next = picture(&scene, next, &tip, &mut measure).expect("detached cells");
    assert_eq!(
        next.after.bounds(&id("r")).expect("updated bounds"),
        Some(expected),
        "a detached update keeps the absorbed ancestor transform"
    );
    let columns = |row: &Item, values: [&str; 2]| {
        values.map(|value| {
            let Prim::Text {
                origin,
                max_width,
                align,
                ..
            } = text(row, value)
            else {
                unreachable!()
            };
            (*origin, *max_width, *align)
        })
    };
    let initial = columns(&item(&first.after, "r"), ["1", ""]);
    assert!(initial[0].0.x < initial[1].0.x);
    assert_eq!(columns(&item(&tip, "r"), ["1", ""]), initial);
    assert_eq!(columns(&item(&next.after, "r"), ["2", "P"]), initial);
    let (_, replayed) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    )
    .expect("detached replay");
    assert_eq!(replayed.items(), next.after.items());
}

#[test]
fn row_only_rebuild_preserves_the_detached_tables_absorbed_opacity() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"diagram":{"id":"d","opacity":0.5}},
            {"table":{"id":"t","in":"d","cols":["Value"]}},
            {"row":{"id":"r","in":"t","cells":[1]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("table");
    let table = first.after.handle(&id("t")).expect("table handle");
    cut(&mut scene, &mut budget, 1, &["t", "r"], &first.after);
    let detached = first.after.cut(&scene).expect("detached table");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"row","set":[{"target":"r","cells":[2]}]}),
    );
    let next = picture(&scene, next, &detached, &mut Measure::default()).expect("row update");
    let mut view = kumochi_scene::motion::SceneView::new(&detached, scene.activated());
    let mut frame = kumochi_scene::motion::Frame::new();
    view.activate(next, 0, 800, &mut frame)
        .expect("row activation");
    view.frame(0, &mut frame).expect("row frame");
    let table = frame
        .items()
        .iter()
        .find(|item| item.handle == table)
        .expect("table");
    assert_eq!(
        table.opacity.to_bits(),
        0.5_f32.to_bits(),
        "editing a child must not reset an untouched detached table's inherited opacity"
    );
}

#[test]
fn measured_entrance_pivots_bound_child_motion_outside_the_resting_union() {
    let prepare_case = |offset| {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let step = committed(
            &mut scene,
            &mut budget,
            json!({"id":"pivot","put":[
                {"diagram":{"id":"parent","enter":"pop"}},
                {"shape":{"id":"child","in":"parent","kind":"rect","box":[0,0,10000,10000]}},
            {"anim":{"target":"child","track":"x","keys":[[0,offset],[100,0]]}}
            ]}),
        );
        picture(&scene, step, &before, &mut Measure::default())
    };
    // The parent pivot adds 676.6: offset 8000 bounds 19894.5, but 8100 bounds 20001.3.
    let accepted = prepare_case(8000).expect("measured envelope fits");
    assert!(
        accepted
            .after
            .bounds(&id("child"))
            .expect("valid bounds")
            .is_some(),
        "the child is placed when its measured envelope fits"
    );
    assert!(
        matches!(
            prepare_case(8100),
            Err(PrepareError::Layout(error)) if error.code == kumochi_scene::ErrorCode::OutOfRange
        ),
        "only the measured parent pivot pushes the child envelope beyond the canvas"
    );
}

#[test]
fn chart_title_admission_reserves_the_origin_but_preparation_checks_its_height() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let step = committed(
        &mut scene,
        &mut budget,
        json!({"id":"title","put":[
            {"chart":{"id":"chart","box":[0,19985,300,15],"title":"Title"}}
        ]}),
    );
    assert!(
        matches!(picture(&scene, step, &before, &mut Measure::default()),
        Err(PrepareError::Layout(error)) if error.code == kumochi_scene::ErrorCode::OutOfRange),
        "the title starts at 19997 but its measured height extends beyond 20000"
    );
}

#[test]
fn table_alignment_and_row_cell_caps_are_admission_errors_not_layout_truncation() {
    let scene = SceneState::begin(header()).expect("scene");
    let budget = GlobalBudget::default();
    let align = step(
        json!({"id":"align","put":[{"table":{"id":"t","cols":["One"],"align":["left","right"]}}]}),
    );
    let error = scene.admit(&align, &budget).expect_err("extra alignment");
    assert_eq!(
        (error.code, error.path.as_str()),
        (ErrorCode::OutOfRange, "put[0].table.align")
    );
    let cells = step(
        json!({"id":"cells","put":[{"table":{"id":"t","cols":["One"]}},{"row":{"id":"r","in":"t","cells":[1,2]}}]}),
    );
    let error = scene.admit(&cells, &budget).expect_err("extra row cell");
    assert_eq!(
        (error.code, error.path.as_str()),
        (ErrorCode::OutOfRange, "put")
    );
}

fn row_style_updates(cut_revision: Option<u32>) {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"table":{"id":"t","cols":["Value"]}},
            {"row":{"id":"r","in":"t","cells":[1],"emphasis":true,"color":"blue"}}
        ]}),
    );
    let mut layout = picture(&scene, first, &before, &mut Measure::default())
        .expect("table")
        .after;
    if let Some(revision) = cut_revision {
        cut(&mut scene, &mut budget, revision, &["r"], &layout);
        layout = layout.cut(&scene).expect("detached row");
    }
    let red = kumochi_scene::display::Paint::from(
        kumochi_scene::record::Rgb::try_from(0x00ff_6b7d).expect("RGB"),
    );
    for (index, emphasis) in [true, false, true].into_iter().enumerate() {
        let next = committed(
            &mut scene,
            &mut budget,
            json!({"id":format!("style{index}"),"set":[{"target":"r","emphasis":emphasis,"color":"red"}]}),
        );
        layout = picture(&scene, next, &layout, &mut Measure::default())
            .expect("style update")
            .after;
        let row = layout
            .items()
            .into_iter()
            .find(|item| Some(item.handle) == layout.handle(&id("r")))
            .expect("row");
        let bands: Vec<_> = row
            .primitives
            .iter()
            .filter_map(|primitive| {
                if let Prim::Rect { fill, .. } = primitive {
                    Some(*fill)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            bands,
            if emphasis {
                vec![Some(red.faded(0.1))]
            } else {
                vec![]
            },
            "background follows the updated row emphasis and color"
        );
        let styles: Vec<_> = row
            .primitives
            .iter()
            .filter_map(|primitive| {
                if let Prim::Text { style, color, .. } = primitive {
                    Some((style.bold, *color))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            styles,
            [(emphasis, red)],
            "text follows the updated row style"
        );
    }
}

#[test]
fn attached_row_style_updates_apply_emphasis_and_color() {
    row_style_updates(None);
}

#[test]
fn detached_row_style_updates_apply_emphasis_and_color() {
    reviewed_row_style_updates(Some(1));
}

#[test]
fn table_lists_accept_eight_cells_and_alignments_and_reject_nine() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let cols = vec!["Column"; 8];
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"table":{"id":"t","cols":cols,"align":vec!["center";8]}},
            {"row":{"id":"r","in":"t","cells":vec![1;8]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("eight columns");
    let row = first
        .after
        .items()
        .into_iter()
        .find(|item| Some(item.handle) == first.after.handle(&id("r")))
        .expect("row");
    assert_eq!(
        row.primitives
            .iter()
            .filter(|primitive| matches!(
                primitive,
                Prim::Text {
                    align: kumochi_scene::record::Align::Center,
                    ..
                }
            ))
            .count(),
        8
    );
    for record in [
        json!({"step":{"id":"align","put":[{"table":{"id":"bad","cols":vec!["Column";8],"align":vec!["center";9]}}]}}),
        json!({"step":{"id":"cells","put":[{"row":{"id":"bad","in":"t","cells":vec![1;9]}}]}}),
    ] {
        assert!(
            matches!(parse_record(&serde_json::to_vec(&record).expect("fixture")),Err(error) if error.code==kumochi_scene::ErrorCode::TooLong)
        );
    }
}

#[test]
fn chart_series_removal_uses_the_prepared_prefix_and_keeps_older_pictures() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"chart":{"id":"c","kind":"line","box":[0,0,400,300]}},
            {"series":{"id":"a","in":"c","data":[0,1]}}
        ]}),
    );
    let second = committed(
        &mut scene,
        &mut budget,
        json!({"id":"second","put":[
            {"series":{"id":"b","in":"c","data":[10,20]}}
        ]}),
    );
    let removed_handle = second.handles[0].1;
    let third = committed(
        &mut scene,
        &mut budget,
        json!({"id":"third","remove":["b"]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("first chart");
    let unchanged = first.after.items();
    assert!(
        first.after.handle(&id("b")).is_none(),
        "future series never enters the earlier picture"
    );
    let second =
        picture(&scene, second, &first.after, &mut Measure::default()).expect("second chart");
    assert!(
        second.after.handle(&id("b")).is_some(),
        "a future removal does not affect this picture"
    );
    let ends = |layout: &LayoutState, name| {
        let handle = layout.handle(&id(name)).expect("prepared series");
        let items = layout.items();
        let series = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("series item");
        let points = series
            .primitives
            .iter()
            .find_map(|primitive| match primitive {
                Prim::Line { points, .. } => Some(points),
                _ => None,
            })
            .expect("line series");
        [
            *points.first().expect("first sample"),
            *points.last().expect("last sample"),
        ]
    };
    let [old_zero, old_one] = ends(&first.after, "a");
    assert!(
        old_one.y < old_zero.y,
        "positive values rise in the original plot"
    );
    let [zero, one] = ends(&second.after, "a");
    let [ten, twenty] = ends(&second.after, "b");
    assert!(
        twenty.y < zero.y,
        "positive values rise in the expanded plot"
    );
    assert_vec2_near(ten, [zero.x, zero.y.midpoint(twenty.y)]);
    assert_vec2_near(one, [twenty.x, zero.y + (twenty.y - zero.y) / 20.0]);
    let third =
        picture(&scene, third, &second.after, &mut Measure::default()).expect("removed series");
    assert_eq!(
        third.removed,
        [removed_handle],
        "removal is published at its own activation"
    );
    assert_eq!(
        first.after.items(),
        unchanged,
        "later reflows never mutate an earlier picture"
    );
    assert_eq!(
        third.after.items(),
        unchanged,
        "after removal the original series again determines the ranges"
    );
}

/// A parabola with its vertex and (2, 4) labelled, then a cubic that meets it at the vertex, with
/// two labelled points of its own and a new title for the chart.
const LABELLED_CURVES: [&str; 2] = [
    r#"{"id":"first","put":[{"chart":{"id":"c","kind":"line","title":"y = x²"}},
        {"series":{"id":"square","in":"c","data":[[-3,9],[-2,4],[-1,1],[0,0],[1,1],[2,4],[3,9]],
            "marks":[[0,0,"(0, 0)"],[2,4,"(2, 4)"]]}}]}"#,
    r#"{"id":"second","put":[{"series":{"id":"cube","in":"c",
            "data":[[-3,-27],[-2,-8],[-1,-1],[0,0],[1,1],[2,8],[3,27]],
            "marks":[[0,0,"meet"],[2,8,"(2, 8)"]]}}],
        "set":[{"target":"c","title":"y = x² and y = x³"}]}"#,
];
fn labelled_curves(steps: usize, width: f32) -> LayoutState {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    for source in &LABELLED_CURVES[..steps] {
        let value = serde_json::from_str(source).expect("fixture JSON");
        committed(&mut scene, &mut budget, value);
    }
    recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::Inline { width },
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        Some(PaintWork::LIMITS),
    )
    .expect("the drawing prepares")
    .1
}
/// The centers of an item's dots of one radius, in order.
fn dots(item: &Item, size: f32) -> Vec<Vec2> {
    let dot = |prim: &Prim| match prim {
        Prim::Rect { rect, radius, .. } if (radius - size).abs() < 0.001 => Some(rect.center()),
        _ => None,
    };
    item.primitives.iter().filter_map(dot).collect()
}
fn words(item: &Item) -> Vec<(String, Rect)> {
    let ink = |prim: &Prim| match prim {
        Prim::Text {
            origin,
            text,
            style,
            max_width,
            ..
        } => {
            let size = Measure::default()
                .measure(text.as_str(), *style, *max_width)
                .expect("measured words");
            Some((
                text.as_str().to_owned(),
                Rect {
                    origin: *origin,
                    size: Vec2::new(size[0], size[1]),
                },
            ))
        }
        _ => None,
    };
    item.primitives.iter().filter_map(ink).collect()
}

#[test]
fn labelled_points_stay_on_their_curves_when_the_axes_or_the_width_change() {
    let mut seen = Vec::new();
    for (steps, width) in [(1, 600.0), (2, 600.0), (2, 360.0)] {
        let layout = labelled_curves(steps, width);
        let square = item(&layout, "square");
        // Samples 3 and 5 are the labelled ones, and the renderer draws the line through each.
        let samples = dots(&square, 3.0);
        let marks = dots(&square, 5.0);
        assert_eq!(marks, [samples[3], samples[5]], "{steps} at {width}");
        assert_eq!(
            words(&square).len(),
            2,
            "{steps} at {width}: both have words"
        );
        for ((name, ink), at) in words(&square).iter().zip(&marks) {
            let near = Rect::centered(*at, Vec2::new(60.0, 60.0));
            assert!(
                near.intersects(*ink),
                "{name} is beside its dot: {ink:?} {at:?}"
            );
        }
        seen.push(marks[1]);
    }
    assert!(
        (seen[0].y - seen[1].y).abs() > 1.0 && (seen[1].x - seen[2].x).abs() > 1.0,
        "the cubic's range and the new width both move (2, 4): {seen:?}"
    );
}

#[test]
fn words_keep_clear_of_every_curve_dot_and_other_words() {
    for width in [360.0, 600.0, 900.0] {
        let layout = labelled_curves(2, width);
        let items = ["square", "cube"].map(|name| item(&layout, name));
        let all: Vec<_> = items.iter().flat_map(words).collect();
        assert!(all.len() >= 3, "{width}: {all:?}");
        let chart = item(&layout, "c");
        let level = |prim: &Prim| match prim {
            Prim::Line { points, .. } => Some(points[0].y),
            _ => None,
        };
        let grid: Vec<f32> = chart.primitives.iter().filter_map(level).collect();
        assert!(!grid.is_empty(), "{width}: the chart draws its grid");
        for (index, (name, ink)) in all.iter().enumerate() {
            let crossed = grid
                .iter()
                .find(|y| (ink.origin.y..ink.max().y).contains(y));
            assert_eq!(crossed, None, "{width}: {name} over a grid line");
            for (other, taken) in &all[index + 1..] {
                assert!(!ink.intersects(*taken), "{width}: {name} over {other}");
            }
            for item in &items {
                for at in dots(item, 3.0).into_iter().chain(dots(item, 5.0)) {
                    let dot = Rect::centered(at, Vec2::new(6.0, 6.0));
                    assert!(!ink.intersects(dot), "{width}: {name} over a dot");
                }
                for prim in &*item.primitives {
                    let Prim::Line { points, .. } = prim else {
                        continue;
                    };
                    for ends in points.windows(2) {
                        for share in 0..=200_u8 {
                            let at = ends[0] + (ends[1] - ends[0]) * (f32::from(share) / 200.0);
                            let dot = Rect::centered(at, Vec2::new(2.0, 2.0));
                            assert!(!ink.intersects(dot), "{width}: {name} over a curve");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_title_that_leaves_no_plot_leaves_no_labelled_points() {
    let put = |title: Value| {
        json!([
            {"chart":{"id":"c","kind":"line","box":[0,0,400,60],"title":title}},
            {"series":{"id":"s","in":"c","data":[0,1],"marks":[[0,0,"low"],[1,1,"high"]]}}
        ])
    };
    let untitled = chart_picture(&put(Value::Null)).after;
    assert_eq!(dots(&item(&untitled, "s"), 5.0).len(), 2);
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":put(json!("T"))}),
    );
    let before = LayoutState::new(&scene);
    let titled = picture(&scene, first, &before, &mut Measure::default()).expect("titled chart");
    assert!(item(&titled.after, "s").primitives.is_empty());
    cut(&mut scene, &mut budget, 1, &["s"], &titled.after);
    let detached = titled.after.cut(&scene).expect("detached series");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","set":[{"target":"s","data":[1,0]}]}),
    );
    let next = picture(&scene, next, &detached, &mut Measure::default()).expect("new data");
    assert!(item(&next.after, "s").primitives.is_empty(), "detached");
}

/// Each later area fills over the ones before it.
#[test]
fn labelled_points_of_an_area_paint_over_the_areas_added_after_it() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    for step in [
        json!({"id":"first","put":[{"chart":{"id":"c","kind":"area","box":[0,0,400,300]}},
            {"series":{"id":"low","in":"c","data":[1,1,1],"marks":[[1,1,"low"]]}}]}),
        json!({"id":"second","put":[{"series":{"id":"high","in":"c","data":[8,8,8]}}]}),
    ] {
        committed(&mut scene, &mut budget, step);
    }
    let (_, layout) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        Some(PaintWork::LIMITS),
    )
    .expect("the areas prepare");
    let frame = frame(&layout);
    let painted: Vec<&Prim> = frame
        .paint_items()
        .flat_map(|(_, _, prims)| prims)
        .collect();
    let fill = painted
        .iter()
        .rposition(|prim| matches!(prim, Prim::Fill { .. }))
        .expect("the later area's fill");
    let low = item(&layout, "low");
    let (_, ink) = &words(&low)[0];
    let plated = |prim: &Prim| {
        matches!(prim, Prim::Rect { rect, fill: Some(fill), .. }
            if *fill == Theme::default().surface.into() && rect.union(*ink) == *rect)
    };
    let dotted = |prim: &Prim| matches!(prim, Prim::Rect { radius, .. } if *radius > 4.5);
    let at = |found: &dyn Fn(&Prim) -> bool| painted[fill..].iter().position(|prim| found(prim));
    let dot = at(&dotted).expect("the dot is over the fill");
    let plate = at(&plated).expect("the words' plate is over the fill");
    let text = at(&|prim| matches!(prim, Prim::Text { text, .. } if text.as_str() == "low"));
    assert!(dot < plate && Some(plate) < text, "{dot} {plate} {text:?}");
}

#[test]
fn a_point_just_past_an_end_of_its_axis_is_left_out() {
    let next = 0.3_f64.next_up();
    for (axis, end, past) in [
        (json!({"min":-1,"max":0.3}), 0.3, next),
        (json!({"min":-1e20,"max":1}), 1.0, 10.0),
        (json!({"min":0.1,"max":0.3,"scale":"log"}), 0.3, next),
        (json!({"min":5e-324,"max":1,"scale":"log"}), 5e-324, -1.0),
    ] {
        let after = chart_picture(&json!([
            {"chart":{"id":"c","kind":"line","box":[0,0,400,300],"y":axis}},
            {"series":{"id":"s","in":"c","data":[end,end],"marks":[[0,end,"on"],[1,past,"past"]]}}
        ]))
        .after;
        let words: Vec<_> = words(&item(&after, "s"))
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert_eq!(words, ["on"], "{past} on an axis ending at {end}");
    }
}

/// Past another curve, words read as that curve's. The nearest spots here cross the upper line, the
/// point's own line or the grid line under it, and the next ones are past each of the two.
#[test]
fn words_stay_on_their_dots_side_of_another_curve() {
    let after = chart_picture(&json!([
        {"chart":{"id":"c","kind":"line","box":[0,0,400,300],"y":{"min":0,"max":20}}},
        {"series":{"id":"upper","in":"c","data":[[0,12.7],[10,12.7]]}},
        {"series":{"id":"s","in":"c","data":[[0,11.5],[10,11.5]],"marks":[[5,11.5,"lower"]]}}
    ]))
    .after;
    let series = item(&after, "s");
    let (_, ink) = &words(&series)[0];
    assert!(ink.origin.y > dots(&series, 5.0)[0].y, "{ink:?}");
}

#[test]
fn a_point_past_the_range_is_left_out_and_words_without_room_leave_their_dot() {
    let long = "w".repeat(400);
    let marks = json!([[1, 1, "in"], [3, 9, "above"], [-1, 1, "left"], [0, 0, long]]);
    let after = chart_picture(&json!([
        {"chart":{"id":"c","kind":"line","box":[0,0,400,200],"x":{"min":0},"y":{"max":4}}},
        {"series":{"id":"s","in":"c","data":[[-1,1],[0,0],[1,1],[2,4],[3,9]],"marks":marks}}
    ]))
    .after;
    let series = item(&after, "s");
    assert_eq!(
        dots(&series, 5.0).len(),
        2,
        "(1, 1) and (0, 0) are in range"
    );
    let words: Vec<_> = words(&series).into_iter().map(|(text, _)| text).collect();
    assert_eq!(words, ["in"]);
}

#[test]
fn a_chart_takes_a_new_title_in_the_step_that_adds_a_curve() {
    let titles = |steps| {
        let chart = item(&labelled_curves(steps, 600.0), "c");
        let titled = words(&chart).into_iter().map(|(text, _)| text);
        titled.filter(|text| text.contains('y')).collect::<Vec<_>>()
    };
    assert_eq!(titles(1), ["y = x²"]);
    assert_eq!(titles(2), ["y = x² and y = x³"]);
}

/// Only the crossings of a cut area and the turns between them are corners of its fill.
#[test]
fn areas_cut_at_every_other_sample_replay_under_the_paint_limit() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut put =
        vec![json!({"chart":{"id":"c","kind":"area","box":[0,0,400,300],"y":{"min":1,"max":3}}})];
    put.extend(
        (0..3)
            .map(|n| json!({"series":{"id":format!("s{n}"),"in":"c","data":([2, 4].repeat(200))}})),
    );
    committed(&mut scene, &mut budget, json!({"id":"areas","put":put}));
    let (_, replayed) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        Some(PaintWork::LIMITS),
    )
    .expect("the drawing comes back");
    assert_eq!(replayed.items().len(), 4);
}

#[test]
fn detached_series_updates_keep_the_frozen_scale_and_absorbed_transform() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"chart":{"id":"c","kind":"line","box":[100,100,300,200],"x":{"min":0,"max":2},"y":{"min":0,"max":10}}},
            {"series":{"id":"s","in":"c","data":[[0,0],[1,5],[2,10]]}},
            {"anim":{"target":"c","track":"pos","keys":[[0,[20,30]]]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("chart");
    cut(&mut scene, &mut budget, 1, &["s"], &first.after);
    let detached = first.after.cut(&scene).expect("detached series");
    let expected = detached.items().pop().expect("survivor");
    let expected_bounds = detached.bounds(&id("s")).expect("bounds");
    let original_points = expected
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Line { points, .. } => Some(points.as_ref()),
            _ => None,
        })
        .expect("original line");
    assert_eq!(original_points.len(), 3);
    assert_vec2_near(original_points[1], [260.0, 192.2]);
    assert_eq!(
        expected.transform,
        kumochi_scene::geom::Affine([1.0, 0.0, 0.0, 1.0, 20.0, 30.0]),
        "the cut absorbs the chart translation"
    );
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"data","set":[
            {"target":"s","data":[[0,0],[1,2.5],[2,1000]]}
        ]}),
    );
    let next =
        picture(&scene, next, &detached, &mut Measure::default()).expect("frozen data update");
    // The last sample left the plot, and its dot no longer reaches 3 px past the top right corner.
    let expected_bounds = expected_bounds.map(|bounds| Rect {
        origin: bounds.origin + Vec2::new(0.0, 3.0),
        size: bounds.size - Vec2::new(3.0, 3.0),
    });
    assert_eq!(
        next.after.bounds(&id("s")).expect("updated bounds"),
        expected_bounds,
        "the update keeps the pre-update world placement and scale"
    );
    let updated = next.after.items().pop().expect("updated survivor");
    assert_eq!(
        updated.transform, expected.transform,
        "the update retains the absorbed translation"
    );
    let points = updated
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Line { points, .. } => Some(points.as_ref()),
            _ => None,
        })
        .expect("updated line");
    assert_eq!(points.len(), 3);
    assert_vec2_near(points[0], [138.0, 268.4]);
    assert_vec2_near(points[1], [260.0, 230.3]);
    // From 2.5 toward 1000, the line meets the frozen top, 10, 7.5 / 997.5 of the way.
    assert_vec2_near(points[2], [260.0 + 122.0 * 7.5 / 997.5, 116.0]);
    let (_, replayed) = recover(
        header(),
        scene.recovery_log(),
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    )
    .expect("recovery");
    assert_eq!(
        replayed.items(),
        next.after.items(),
        "recovery reconstructs the frozen basis before replaying the data update"
    );
}

/// Mutations: ink picked for the slice at full opacity, or without its chart's, where both fade.
#[test]
fn a_faded_pie_slice_gets_the_ink_that_reads_on_its_faded_color() {
    let theme = Theme::default();
    let ink = |layout: &LayoutState| {
        let series = item(layout, "s");
        let Prim::Text { color, .. } = text(&series, "100%") else {
            unreachable!()
        };
        color.rgb
    };
    for (chart, series, expected) in [
        (1.0, 1.0, theme.surface),
        (1.0, 0.5, theme.fg),
        (0.5, 1.0, theme.fg),
        (0.7, 0.7, theme.fg),
    ] {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let first = committed(
            &mut scene,
            &mut budget,
            json!({"id":"first","put":[
                {"chart":{"id":"c","kind":"pie","box":[0,0,300,300],"opacity":chart}},
                {"series":{"id":"s","in":"c","data":[1],"opacity":series}}
            ]}),
        );
        let first = picture(&scene, first, &before, &mut Measure::default()).expect("pie");
        assert_eq!(
            ink(&first.after),
            expected,
            "chart {chart}, series {series}"
        );
        cut(&mut scene, &mut budget, 1, &["s"], &first.after);
        let detached = first.after.cut(&scene).expect("detached series");
        let next = committed(
            &mut scene,
            &mut budget,
            json!({"id":"data","set":[{"target":"s","data":[2]}]}),
        );
        let next = picture(&scene, next, &detached, &mut Measure::default()).expect("update");
        assert_eq!(ink(&next.after), expected, "detached: {chart}, {series}");
    }
}

/// Mutation: a pie that shrinks only when that gives every label room.
#[test]
fn a_pie_label_that_never_fits_leaves_the_others_the_room_they_need() {
    let after = chart_picture(&json!([
        {"chart":{"id":"c","kind":"pie","box":[0,0,300,220],
            "categories":["Products","Infrastructure","Support","Travel","Other"]}},
        {"series":{"id":"s","in":"c","data":[60,5,15,8,12]}}
    ]))
    .after;
    let mut labels: Vec<_> = after
        .items()
        .iter()
        .flat_map(|item| item.primitives.to_vec())
        .filter_map(|primitive| match primitive {
            Prim::Text { text, .. } => Some(text.as_str().to_owned()),
            _ => None,
        })
        .collect();
    labels.sort_unstable();
    labels.retain(|label| label.contains(' '));
    assert_eq!(
        labels,
        ["Other 12%", "Products 60%", "Support 15%", "Travel 8%"]
    );
}

/// Mutation: a label dropped whole when only its name has no room.
#[test]
fn a_pie_label_without_room_for_its_name_keeps_its_percentage() {
    let after = chart_picture(&json!([
        {"chart":{"id":"c","kind":"pie","box":[0,0,160,120],"categories":["Administration"]}},
        {"series":{"id":"s","in":"c","data":[1]}}
    ]))
    .after;
    text(&item(&after, "s"), "100%");
}

/// Mutation: a detached series that chooses its pie's radius again, apart from its siblings.
#[test]
fn a_detached_pie_series_keeps_the_radius_its_labels_left() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"chart":{"id":"c","kind":"pie","box":[0,0,360,300],
                "categories":["Southeast Asia","Latin America","Northern Europe"]}},
            {"series":{"id":"a","in":"c","data":[7,7,7]}},
            {"series":{"id":"b","in":"c","data":[79]}}
        ]}),
    );
    let radius = |layout: &LayoutState, name: &str| {
        let series = item(layout, name);
        let Prim::Fill { points, .. } = &series.primitives[0] else {
            panic!("a slice");
        };
        let spoke = points[1] - points[0];
        spoke.x.hypot(spoke.y)
    };
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("pie");
    let shared = radius(&first.after, "a");
    assert!(shared < 120.0, "the labels need room: {shared}");
    near(radius(&first.after, "b"), shared);
    cut(&mut scene, &mut budget, 1, &["a", "b"], &first.after);
    let detached = first.after.cut(&scene).expect("detached series");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"data","set":[{"target":"b","data":[1]}]}),
    );
    let next = picture(&scene, next, &detached, &mut Measure::default()).expect("update");
    near(radius(&next.after, "b"), shared);
}

#[test]
fn narrow_chart_labels_do_not_invert_their_rounded_clamp_bounds() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let commit = committed(
        &mut scene,
        &mut budget,
        json!({"id":"narrow","put":[
            {"chart":{"id":"c","kind":"line","box":[0,0,64,300]}},
            {"series":{"id":"s","in":"c","data":[0,1,2]}}
        ]}),
    );
    let result = picture(&scene, commit, &before, &mut Measure::default()).expect("narrow chart");
    let chart = item(&result.after, "c");
    let series = item(&result.after, "s");
    let plot_bottom = open_stroke_points(&series)
        .iter()
        .map(|p| p.y)
        .fold(f32::NEG_INFINITY, f32::max);
    let labels: Vec<_> = chart
        .primitives
        .iter()
        .filter_map(|p| match p {
            Prim::Text {
                origin,
                text,
                max_width,
                color,
                ..
            } if origin.y > plot_bottom => {
                assert!(max_width.is_some_and(|width| width.is_finite() && width > 0.0));
                assert!(color.opacity > 0.0);
                let label = ink(p);
                assert_eq!(chart.bounds.union(label), chart.bounds);
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["0"]);
}

#[test]
fn chart_color_sets_repaint_the_zero_baseline() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"chart":{"id":"c","kind":"line","box":[0,0,400,300]}},
            {"series":{"id":"s","in":"c","data":[0,1]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("chart");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"color","set":[{"target":"c","color":"#ff6b7d"}]}),
    );
    let next = picture(&scene, next, &first.after, &mut Measure::default()).expect("colored chart");
    let items = next.after.items();
    let item = |name| {
        let handle = next.after.handle(&id(name)).expect("prepared handle");
        items
            .iter()
            .find(|item| item.handle == handle)
            .expect("prepared item")
    };
    let zero = item("s")
        .primitives
        .iter()
        .find_map(|primitive| match primitive {
            Prim::Line { points, .. } => points.first().map(|point| point.y),
            _ => None,
        })
        .expect("zero sample");
    assert!(
        item("c")
            .primitives
            .iter()
            .any(|primitive| match primitive {
                Prim::Line { points, color, .. } => {
                    points.len() >= 2
                        && points.iter().all(|point| (point.y - zero).abs() < 0.001)
                        && color.rgb.get() == 0x00ff_6b7d
                        && color.opacity > 0.0
                }
                _ => false,
            }),
        "the accepted chart color reaches its visible zero baseline"
    );
}

#[test]
fn chart_axes_area_and_all_pie_series_stay_within_their_reservations() {
    for (kind, data, expected_series_segments, expected_charge) in [
        ("area", json!([0, 1, 2]), 7, 71),
        ("pie", json!([1, 1]), 64, 488),
    ] {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let mut put = vec![
            json!({"chart":{"id":"c","kind":kind,"box":[0,0,400,300]}}),
            json!({"series":{"id":"a","in":"c","data":data}}),
        ];
        if kind == "pie" {
            put.push(json!({"series":{"id":"b","in":"c","data":[1,1]}}));
        }
        let commit = committed(&mut scene, &mut budget, json!({"id":"first","put":put}));
        let result =
            picture(&scene, commit, &before, &mut Measure::default()).expect("chart primitives");
        for item in result.after.items() {
            let segments: usize = item
                .primitives
                .iter()
                .map(|primitive| match primitive {
                    Prim::Line { points, closed, .. } => {
                        points.len().saturating_sub(1) + usize::from(*closed)
                    }
                    Prim::Fill { points, .. } => points.len(),
                    _ => 0,
                })
                .sum();
            let expected = if Some(item.handle) == result.after.handle(&id("c")) {
                if kind == "pie" { 0 } else { 6 }
            } else {
                expected_series_segments
            };
            assert_eq!(segments, expected, "exact generated topology for {kind}");
        }
        assert_eq!(
            scene.usage().segments,
            expected_charge,
            "admission reserves both area primitives and every pie series"
        );
    }

    let pie = |last_series_slices| {
        let mut put = vec![json!({"chart":{"id":"c","kind":"pie","box":[0,0,800,300]}})];
        put.extend((0..8).map(|series| {
            let slices = if series == 7 { last_series_slices } else { 20 };
            json!({"series":{"id":format!("s{series}"),"in":"c","data":vec![1;slices]}})
        }));
        json!({"id":"pie","put":put})
    };
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let overflow = scene
        .admit(&step(pie(24)), &budget)
        .expect_err("164 slices");
    assert_eq!(overflow.code, ErrorCode::OverBudget(Budget::PathSegments));
    let before = LayoutState::new(&scene);
    let commit = committed(&mut scene, &mut budget, pie(23));
    let result = picture(&scene, commit, &before, &mut Measure::default()).expect("163 slices");
    assert_eq!(budget.usage().segments, 19_886);
    for series in 0..8 {
        assert!(
            result
                .after
                .bounds(&id(&format!("s{series}")))
                .expect("valid bounds")
                .is_some(),
            "series {series} prepares under the pie cap"
        );
    }
}

#[test]
fn a_pie_with_a_slice_for_every_category_fits_the_paint_limit() {
    let mut lopsided = vec![1; 40];
    lopsided[0] = 1_000;
    for series in [vec![vec![1; 40]], vec![lopsided], vec![vec![1; 20]; 2]] {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let mut put = vec![json!({"chart":{"id":"c","kind":"pie","box":[0,0,300,300]}})];
        put.extend(series.iter().enumerate().map(
            |(index, data)| json!({"series":{"id":format!("s{index}"),"in":"c","data":data}}),
        ));
        let commit = committed(&mut scene, &mut budget, json!({"id":"pie","put":put}));
        let input = PrepareInput::new(
            commit.preparation,
            before,
            SurfaceGeometry::default(),
            Arc::new(Theme::default()),
        )
        .expect("input")
        .with_paint_cap(Some(PaintWork::LIMITS));
        let pie = prepare(input, &mut Measure::default(), &AtomicBool::new(false))
            .expect("40 slices are within the paint limit");
        let items = pie.after.items();
        let slices: Vec<_> = items
            .iter()
            .flat_map(|item| item.primitives.iter())
            .filter_map(|prim| match prim {
                Prim::Fill { points, .. } => Some(points),
                _ => None,
            })
            .collect();
        assert_eq!(slices.len(), 40);
        let spoke = slices[0][1] - slices[0][0];
        let radius = spoke.x.hypot(spoke.y);
        let area: f32 = slices
            .iter()
            .flat_map(|points| {
                (0..points.len()).map(|i| (points[i], points[(i + 1) % points.len()]))
            })
            .map(|(a, b)| (a.x * b.y - b.x * a.y) * 0.5)
            .sum();
        let disc = std::f32::consts::PI * radius * radius;
        assert!(
            (area / disc - 1.0).abs() < 0.001,
            "the slices fill the disc: {area} of {disc}"
        );
    }
}

#[test]
fn pie_series_continue_the_slice_palette() {
    let result = chart_picture(&json!([
        {"chart":{"id":"c","kind":"pie","box":[0,0,400,300]}},
        {"series":{"id":"a","in":"c","data":[1,1]}},
        {"series":{"id":"b","in":"c","data":[1,1]}}
    ]));
    let items = result.after.items();
    let theme = Theme::default();
    for (name, slots, diagonals) in [
        ("a", [0, 1], [[1.0, -1.0], [1.0, 1.0]]),
        ("b", [2, 3], [[-1.0, 1.0], [-1.0, -1.0]]),
    ] {
        let handle = result.after.handle(&id(name)).expect("series handle");
        let item = items
            .iter()
            .find(|item| item.handle == handle)
            .expect("prepared series");
        let fills: Vec<_> = item
            .primitives
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Fill { points, color } if color.opacity > 0.0 => {
                    Some((points.as_ref(), color.rgb.get()))
                }
                _ => None,
            })
            .collect();
        let center = item.bounds.center();
        let inset = item.bounds.size.x.min(item.bounds.size.y) * 0.125;
        for (slot, [dx, dy]) in slots.into_iter().zip(diagonals) {
            let probe = center + Vec2::new(dx, dy) * inset;
            let colors: std::collections::BTreeSet<_> = fills
                .iter()
                .filter_map(|&(points, color)| {
                    let crossings = points
                        .iter()
                        .zip(points.iter().cycle().skip(1))
                        .filter(|&(a, b)| {
                            (a.y > probe.y) != (b.y > probe.y)
                                && probe.x < a.x + (probe.y - a.y) * (b.x - a.x) / (b.y - a.y)
                        })
                        .count();
                    (!crossings.is_multiple_of(2)).then_some(color)
                })
                .collect();
            assert_eq!(
                colors,
                std::collections::BTreeSet::from([theme.series(slot).get()]),
                "series {name} has its palette slot {slot} at {probe:?}"
            );
        }
    }
}

const SLICE_NAMES: [&str; 5] = [
    "Products",
    "Services",
    "Southeast Asia",
    "Latin America",
    "Other",
];

/// Whether `line` runs from the rim of `slice` to a side of the label at `bounds`.
fn joins(line: &[Vec2], slice: &[Vec2], bounds: Rect) -> bool {
    let near = |a: Vec2, b: Vec2| (a.x - b.x).hypot(a.y - b.y) < 3.0;
    let side = Rect::centered(bounds.center(), Vec2::new(bounds.size.x, 0.0));
    slice[1..].iter().any(|at| near(*at, line[0]))
        && (near(side.origin, line[1]) || near(side.max(), line[1]))
}

/// Mutations: a label kept in a slice too thin for it, where a neighbour or a later series covers
/// it; labels beside the pie on each other; ink that ignores the slice; a line to another slice, or
/// in the chart's item, where a color track on the frame hides it.
#[test]
fn a_pie_label_lies_in_its_own_slice_or_clear_of_the_pie_and_every_other_label() {
    let theme = Theme::default();
    let near_black = Rgb::try_from(0x0010_1010).expect("RGB");
    for (size, series, some_beside) in [
        ([300, 220], vec![vec![45, 5], vec![30, 20]], true),
        (
            [300, 220],
            vec![vec![20, 5], vec![30, 5], vec![35, 5]],
            true,
        ),
        ([400, 300], vec![vec![60, 5, 15, 8, 12]], true),
        ([400, 300], vec![vec![5; 5]; 4], true),
        ([300, 300], vec![vec![50, 50]], false),
        ([300, 300], vec![vec![100]], false),
    ] {
        let mut put = vec![
            json!({"chart":{"id":"c","kind":"pie","categories":SLICE_NAMES,
            "box":[8,8,size[0],size[1]]}}),
        ];
        put.extend(series.iter().enumerate().map(|(index, data)| {
            json!({"series":{"id":format!("s{index}"),"in":"c","data":data,"color":"#101010"}})
        }));
        let after = chart_picture(&json!(put)).after;
        let chart = item(&after, "c");
        let frame = filled_regions(&chart, None)[0];
        let mut slices = Vec::new();
        let mut lines = Vec::new();
        let mut labels = Vec::new();
        for item in after.items() {
            for primitive in item.primitives.iter() {
                match primitive {
                    Prim::Fill { points, color } => slices.push((Arc::clone(points), color.rgb)),
                    Prim::Line { points, .. } => {
                        assert_ne!(item.handle, chart.handle, "a color track hides this line");
                        lines.push(Arc::clone(points));
                    }
                    Prim::Text { text, color, .. } => {
                        labels.push((item.handle, text.clone(), color.rgb, ink(primitive)));
                    }
                    Prim::Rect { .. } => {}
                }
            }
        }
        let shares = series.iter().flat_map(|data| data.iter().zip(SLICE_NAMES));
        assert_eq!(labels.len(), slices.len(), "{series:?}: a label a slice");
        let mut beside = 0;
        for ((slice, fill), (share, name)) in slices.iter().zip(shares) {
            let text = format!("{name} {share}%");
            let at = labels
                .iter()
                .position(|(_, label, _, bounds)| {
                    label.as_str() == text
                        && (polygon_covers(slice, bounds.center())
                            || lines.iter().any(|line| joins(line, slice, *bounds)))
                })
                .unwrap_or_else(|| panic!("{series:?}: no {text} in its slice or joined to it"));
            let (owner, _, color, bounds) = labels.swap_remove(at);
            let samples: Vec<_> = (0..=8_u8)
                .flat_map(|x| (0..=4_u8).map(move |y| [f32::from(x) / 8.0, f32::from(y) / 4.0]))
                .map(|[x, y]| bounds.origin + Vec2::new(bounds.size.x * x, bounds.size.y * y))
                .collect();
            if samples.iter().all(|at| polygon_covers(slice, *at)) {
                let readable = if *fill == near_black {
                    theme.fg
                } else {
                    theme.surface
                };
                assert_eq!(color, readable, "{series:?}: {text} on {fill:?}");
            } else {
                beside += 1;
                assert_eq!(
                    (owner, color),
                    (chart.handle, theme.fg),
                    "{series:?}: {text}"
                );
                assert!(
                    chart.grounded,
                    "a color track on the chart leaves {text} readable"
                );
                assert!(
                    samples
                        .iter()
                        .all(|at| slices.iter().all(|(slice, _)| !polygon_covers(slice, *at))),
                    "{series:?}: {text} touches the pie"
                );
                assert_eq!(bounds.union(frame), frame, "{series:?}: {text} leaves it");
            }
            for (_, other, _, area) in &labels {
                assert!(
                    !bounds.intersects(*area),
                    "{series:?}: {text} and {other:?}"
                );
            }
        }
        assert_eq!(beside > 0, some_beside, "{series:?}");
        assert_eq!(
            lines.len(),
            beside,
            "{series:?}: a line a label beside the pie"
        );
    }
}

#[test]
fn titled_bar_header_places_the_legend_axes_and_category_labels() {
    let result = chart_picture(&titled_bar_fixture());
    let items = result.after.items();
    let handle = result.after.handle(&id("c")).expect("chart handle");
    let chart = items
        .iter()
        .find(|item| item.handle == handle)
        .expect("chart");
    let labels: Vec<_> = chart
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Text { origin, text, .. } => Some((text.as_str(), *origin)),
            _ => None,
        })
        .collect();
    let expected_labels = [
        ("T", [12.0, 12.0]),
        ("A", [26.0, 30.0]),
        ("B", [62.0, 30.0]),
        ("Y", [12.0, 53.6]),
        ("-10", [6.0, 244.6]),
        ("-5", [6.0, 199.9]),
        ("0", [6.0, 155.2]),
        ("5", [6.0, 110.5]),
        ("10", [6.0, 65.8]),
        ("Q", [126.0, 259.4]),
        ("R", [294.0, 259.4]),
        ("X", [46.0, 282.0]),
    ];
    assert_eq!(labels.len(), expected_labels.len());
    for ((label, origin), (expected_label, expected_origin)) in
        labels.into_iter().zip(expected_labels)
    {
        assert_eq!(label, expected_label);
        assert_vec2_near(origin, expected_origin);
    }
    let rectangles: Vec<_> = chart
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(rectangles.len(), 3);
    assert_vec2_near(rectangles[0].origin, [0.0, 0.0]);
    assert_vec2_near(rectangles[0].size, [400.0, 300.0]);
    for (rect, origin) in rectangles[1..].iter().zip([[12.0, 33.0], [48.0, 33.0]]) {
        assert_vec2_near(rect.origin, origin);
        assert_vec2_near(rect.size, [9.0, 9.0]);
    }
    let lines: Vec<_> = chart
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Line { points, .. } => Some(points),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 6);
    for (points, y) in lines
        .into_iter()
        .zip([252.4, 207.7, 163.0, 118.3, 73.6, 163.0])
    {
        assert_eq!(points.len(), 2);
        assert_vec2_near(points[0], [46.0, y]);
        assert_vec2_near(points[1], [382.0, y]);
    }
}

#[test]
fn grouped_and_stacked_bars_use_series_slots_and_signed_baselines() {
    for stacked in [false, true] {
        let mut put = titled_bar_fixture();
        put[0]["chart"]["stacked"] = json!(stacked);
        let result = chart_picture(&put);
        let chart = item(&result.after, "c");
        let [start, end] = zero_axis(&chart);
        let [a, b] = ["a", "b"].map(|name| {
            let series = item(&result.after, name);
            let mut rects = filled_regions(&series, None);
            rects.sort_by(|a, b| a.center().x.total_cmp(&b.center().x));
            let rects: [Rect; 2] = rects.try_into().expect("one bar per category");
            for rect in rects {
                assert!(
                    fill_at(&series, None, rect.center()),
                    "bar center is painted"
                );
            }
            rects
        });
        let grid = chart_lines(&chart, Theme::default().line);
        let bottom = grid
            .iter()
            .map(|line| line[0].y)
            .fold(f32::NEG_INFINITY, f32::max);
        for (index, (a, b)) in a.into_iter().zip(b).enumerate() {
            let positive = index == 0;
            let baseline = |bar: Rect| if positive { bar.max().y } else { bar.origin.y };
            let end_y = |bar: Rect| if positive { bar.origin.y } else { bar.max().y };
            let slot = if positive { 0.25 } else { 0.75 };
            assert!((baseline(a) - start.y).abs() < 0.001);
            assert!((a.union(b).center().x - (start.x + (end.x - start.x) * slot)).abs() < 0.75);
            assert!((a.size.x - b.size.x).abs() < 0.001);
            assert!((a.size.y - (bottom - start.y) * 0.2).abs() < 0.001);
            assert!((a.size.y * 1.5 - b.size.y).abs() < 0.001);
            if stacked {
                assert_eq!((a.origin.x, a.size.x), (b.origin.x, b.size.x));
                assert!((baseline(b) - end_y(a)).abs() < 0.001);
            } else {
                assert!(a.max().x < b.origin.x);
                assert!((baseline(b) - start.y).abs() < 0.001);
            }
        }
    }
}

#[test]
fn sampled_sine_maps_one_period_with_positive_y_upward() {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};

    let result = chart_picture(&json!([
        {"chart":{"id":"c","kind":"line","box":[0,0,400,300],
            "x":{"min":0,"max":TAU},"y":{"min":-1,"max":1}}},
        {"series":{"id":"s","in":"c","data":[
            [0,0],[FRAC_PI_2,1],[PI,0],[3.0 * FRAC_PI_2,-1],[TAU,0]
        ]}}
    ]));
    let items = result.after.items();
    let handle = result.after.handle(&id("s")).expect("sine handle");
    let series = items
        .iter()
        .find(|item| item.handle == handle)
        .expect("sine series");
    let lines: Vec<_> = series
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Line { points, closed, .. } => Some((points, closed)),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 1);
    let (points, closed) = lines[0];
    assert!(!closed, "a sine period is an open curve");
    let expected = [
        [54.0, 142.2],
        [136.0, 16.0],
        [218.0, 142.2],
        [300.0, 268.4],
        [382.0, 142.2],
    ];
    assert_eq!(points.len(), expected.len());
    for (actual, expected) in points.iter().zip(expected) {
        assert_vec2_near(*actual, expected);
    }
}

#[test]
fn pair_x_scatter_uses_uneven_numeric_spacing_and_log_y_midpoints() {
    let result = chart_picture(&json!([
        {"chart":{"id":"c","kind":"scatter","box":[0,0,400,300],"y":{"min":1,"max":100,"scale":"log"}}},
        {"series":{"id":"s","in":"c","data":[[10,1],[15,10],[30,100]]}}
    ]));
    let items = result.after.items();
    let handle = result.after.handle(&id("s")).expect("series handle");
    let series = items
        .iter()
        .find(|item| item.handle == handle)
        .expect("series");
    let rectangles: Vec<_> = series
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(rectangles.len(), 3);
    for (rect, center) in rectangles
        .into_iter()
        .zip([[46.0, 268.4], [130.0, 142.2], [382.0, 16.0]])
    {
        assert_vec2_near(rect.center(), center);
        assert_vec2_near(rect.size, [8.0, 8.0]);
    }
}

#[test]
fn removing_a_chart_and_all_its_series_publishes_no_rebuilt_items() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[
            {"chart":{"id":"c","kind":"line","box":[0,0,400,300]}},
            {"series":{"id":"a","in":"c","data":[0,1]}},
            {"series":{"id":"b","in":"c","data":[1,2]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut Measure::default()).expect("first chart");
    let unchanged = first.after.items();
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"remove","remove":["a","c","b"]}),
    );
    let next =
        picture(&scene, next, &first.after, &mut Measure::default()).expect("whole chart removal");
    assert_removed(&next, &first.after, &["a", "c", "b"]);
    assert!(
        next.display.items.is_empty(),
        "no removed parent is rebuilt"
    );
    assert!(
        next.after.items().is_empty(),
        "the chart and both series are gone"
    );
    assert_eq!(
        first.after.items(),
        unchanged,
        "removal leaves the earlier picture intact"
    );
}

#[test]
fn attached_zero_total_pie_keeps_its_series_without_generating_slices() {
    let result = chart_picture(&json!([
        {"chart":{"id":"c","kind":"pie","box":[0,0,400,300]}},
        {"series":{"id":"s","in":"c","data":[0,0]}}
    ]));
    let items = result.after.items();
    assert_eq!(items.len(), 2);
    let chart = result.after.handle(&id("c")).expect("chart handle");
    let handle = result
        .after
        .handle(&id("s"))
        .expect("zero-total series handle");
    let series = items
        .iter()
        .find(|item| item.handle == handle)
        .expect("attached series");
    assert_eq!(series.parent, Some(chart));
    assert!(
        series.primitives.is_empty(),
        "zero values produce neither slices nor labels"
    );
    let chart = items
        .iter()
        .find(|item| item.handle == chart)
        .expect("chart background");
    assert_eq!(chart.primitives.len(), 1);
    assert!(
        matches!(chart.primitives[0], Prim::Rect { .. }),
        "the empty pie still has its frame"
    );
}

#[test]
fn an_admitted_over_tall_table_fails_preparation_with_out_of_range() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut put = vec![json!({"table":{"id":"t","box":[0,0,48,1000],"cols":["V"]}})];
    put.extend(
        (0..40)
            .map(|row| json!({"row":{"id":format!("r{row}"),"in":"t","cells":["x".repeat(400)]}})),
    );
    let commit = committed(&mut scene, &mut budget, json!({"id":"tall","put":put}));
    let result = picture(&scene, commit, &before, &mut Measure::default());
    assert!(
        matches!(result, Err(PrepareError::Layout(error)) if error.code == kumochi_scene::ErrorCode::OutOfRange),
        "the admitted table's wrapped height exceeds the preparation coordinate bound"
    );
}

#[test]
fn narrow_table_measures_its_wrapped_title_and_header() {
    use kumochi_scene::{geom::Vec2, record::Align};
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"title","put":[
            {"table":{"id":"t","box":[10,20,80,300],"title":"Title wraps here","cols":["Long header"],"align":["center"]}}
        ]}),
    );
    let result = picture(&scene, first, &before, &mut Measure::default()).expect("wrapped table");
    let item = result.after.items().pop().expect("table");
    assert_eq!(
        item.bounds.size,
        Vec2::new(80.0, 78.0),
        "title and header contribute their wrapped heights"
    );
    let [
        Prim::Rect { .. },
        Prim::Text {
            origin: title_at,
            text: title,
            style: title_style,
            ..
        },
        Prim::Text {
            origin: header_at,
            text: label,
            style: header_style,
            max_width,
            align,
            ..
        },
        Prim::Line { points, .. },
    ] = &*item.primitives
    else {
        panic!("background, title, header and rule");
    };
    assert_eq!(
        (title.as_str(), label.as_str()),
        ("Title wraps here", "Long header"),
        "the title and column label are preserved"
    );
    assert_eq!(
        (*title_at, *header_at),
        (Vec2::new(20.0, 27.0), Vec2::new(20.0, 71.0)),
        "wrapped blocks are vertically separated"
    );
    assert_eq!(
        (*title_style, *header_style),
        (
            TextStyle {
                size: 15.0,
                bold: true
            },
            TextStyle {
                size: 13.5,
                bold: true
            }
        ),
        "title and header use their distinct styles"
    );
    assert_eq!(
        (*max_width, *align),
        (Some(60.0), Align::Center),
        "the header uses the fitted cell width and explicit alignment"
    );
    assert_eq!(
        &**points,
        &[Vec2::new(10.0, 98.0), Vec2::new(90.0, 98.0)],
        "the rule follows the wrapped header"
    );
}

#[test]
fn a_four_hundred_character_cell_prepares_without_truncation() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let value = "x".repeat(400);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"cap","put":[
            {"table":{"id":"t","box":[0,0,1600,1000],"cols":["Value"]}},
            {"row":{"id":"r","in":"t","cells":[value]}}
        ]}),
    );
    let result = picture(&scene, first, &before, &mut Measure::default()).expect("cell at cap");
    let row = result
        .after
        .items()
        .into_iter()
        .find(|item| Some(item.handle) == result.after.handle(&id("r")))
        .expect("row");
    let Prim::Text {
        text, max_width, ..
    } = &row.primitives[0]
    else {
        panic!("cell text");
    };
    assert_eq!(
        text.as_str(),
        value,
        "all four hundred characters remain in the prepared cell"
    );
    assert_eq!(
        *max_width,
        Some(1580.0),
        "padding leaves the expected wrapped width"
    );
    assert_eq!(
        row.bounds.size,
        kumochi_scene::geom::Vec2::new(1600.0, 44.0),
        "wrapped text determines the row height"
    );
}

#[test]
fn row_order_cell_sets_and_whole_table_removal_keep_their_boundaries() {
    use kumochi_scene::{ErrorCode, geom::Vec2};
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut layout = LayoutState::new(&scene);
    for value in [
        json!({"id":"first","put":[{"table":{"id":"t","cols":["V"]}},{"row":{"id":"z","in":"t","cells":["old"]}}]}),
        json!({"id":"second","put":[{"row":{"id":"a","in":"t","cells":["new"]}}]}),
        json!({"id":"update","set":[{"target":"z","cells":["longer"]}]}),
    ] {
        let commit = committed(&mut scene, &mut budget, value);
        layout = picture(&scene, commit, &layout, &mut Measure::default())
            .expect("row step")
            .after;
    }
    let origins = ["z", "a"].map(|name| {
        layout
            .bounds(&id(name))
            .expect("bounds")
            .expect("row")
            .origin
    });
    assert_eq!(
        origins,
        [Vec2::new(0.0, 31.55), Vec2::new(0.0, 65.05)],
        "updating an older row does not reorder it"
    );
    assert_eq!(
        layout
            .bounds(&id("t"))
            .expect("bounds")
            .expect("table")
            .size,
        Vec2::new(68.0, 98.55),
        "an attached cell update refits the column"
    );
    let excess = step(json!({"id":"excess","set":[{"target":"z","cells":[1,2]}]}));
    assert!(
        matches!(scene.admit(&excess, &budget), Err(error) if error.code == ErrorCode::OutOfRange),
        "a set cannot exceed the owning column count"
    );
    for value in [
        json!({"id":"remove","remove":["z"]}),
        json!({"id":"append","put":[{"row":{"id":"m","in":"t","cells":["last"]}}]}),
    ] {
        let commit = committed(&mut scene, &mut budget, value);
        layout = picture(&scene, commit, &layout, &mut Measure::default())
            .expect("row step")
            .after;
    }
    let origins = ["a", "m"].map(|name| {
        layout
            .bounds(&id(name))
            .expect("bounds")
            .expect("row")
            .origin
    });
    assert_eq!(
        origins,
        [Vec2::new(0.0, 31.55), Vec2::new(0.0, 65.05)],
        "new handles append after surviving rows"
    );
    let handles = ["m", "a", "t"].map(|name| layout.handle(&id(name)).expect("handle"));
    let commit = committed(
        &mut scene,
        &mut budget,
        json!({"id":"clear","remove":["m","a","t"]}),
    );
    let removed =
        picture(&scene, commit, &layout, &mut Measure::default()).expect("remove table and rows");
    assert_eq!(
        removed.removed, handles,
        "whole-table removals retain their exact activation handles"
    );
    assert!(
        removed.after.items().is_empty(),
        "no removed parent is rebuilt"
    );
}

#[test]
#[ignore = "release CPU timing on a quiet machine with no concurrent builds"]
fn measure_prepare_table_at_column_and_row_caps() {
    let mut samples = Vec::new();
    for iteration in 0..69 {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let mut layout = LayoutState::new(&scene);
        let mut measure = Measure::default();
        let table = committed(
            &mut scene,
            &mut budget,
            json!({"id":"table","put":[{"table":{"id":"t","box":[0,0,1600,1000],"cols":["A","B","C","D","E","F","G","H"]}}]}),
        );
        layout = picture(&scene, table, &layout, &mut measure)
            .expect("table")
            .after;
        for row in 0..40 {
            let cells: Vec<_> = (0..8).map(|_| Value::String("x".repeat(400))).collect();
            let commit = committed(
                &mut scene,
                &mut budget,
                json!({"id":format!("step{row}"),"put":[{"row":{"id":format!("r{row}"),"in":"t","cells":cells}}]}),
            );
            layout = picture(&scene, commit, &layout, &mut measure)
                .expect("row at cap")
                .after;
        }
        assert_eq!(scene.usage().cells, 320);
        let commit = committed(
            &mut scene,
            &mut budget,
            json!({"id":"update","set":[{"target":"r0","color":"red"}]}),
        );
        let input = PrepareInput::new(
            commit.preparation,
            layout.clone(),
            SurfaceGeometry::default(),
            Arc::new(Theme::default()),
        )
        .expect("input");
        measure.calls.clear();
        let start = std::time::Instant::now();
        let result = std::hint::black_box(prepare(
            std::hint::black_box(input),
            &mut measure,
            &AtomicBool::new(false),
        ))
        .expect("table at caps");
        let elapsed = start.elapsed().as_secs_f64() * 1_000_000.0;
        result.validate(&scene, &layout).expect("current result");
        assert_eq!(result.display.items.len(), 41);
        if iteration >= 5 {
            samples.push(elapsed);
        }
    }
    println!("prepare_table_cap_raw_us={samples:?}");
    let mean = samples.iter().sum::<f64>() / 64.0;
    let maximum = samples.into_iter().fold(0.0_f64, f64::max);
    println!(
        "prepare_table_8x40_400chars samples=64 warmups=5 mean_us={mean:.3} max_us={maximum:.3}; deterministic measurement; no painter or frame timing"
    );
}

#[test]
#[ignore = "release CPU timing on a quiet machine with no concurrent builds"]
fn measure_prepare_charts_at_mark_and_pie_segment_caps() {
    for (kind, charts, marks, segments) in [("scatter", 5, 20_000, 320), ("pie", 1, 163, 19_886)] {
        let mut samples = Vec::new();
        for iteration in 0..69 {
            let mut scene = SceneState::begin(header()).expect("scene");
            let mut budget = GlobalBudget::default();
            let mut layout = LayoutState::new(&scene);
            let mut measure = Measure::default();
            for chart in 0..charts {
                let mut put = vec![
                    json!({"chart":{"id":format!("c{chart}"),"kind":kind,"box":[0,chart*350,800,300]}}),
                ];
                put.extend((0..8).map(|series| {
                    let points = if kind == "scatter" { 500 } else if series == 7 { 23 } else { 20 };
                    json!({"series":{"id":format!("s{chart}_{series}"),"in":format!("c{chart}"),"data":vec![1;points]}})
                }));
                let commit = committed(
                    &mut scene,
                    &mut budget,
                    json!({"id":format!("chart{chart}"),"put":put}),
                );
                layout = picture(&scene, commit, &layout, &mut measure)
                    .expect("capped charts")
                    .after;
            }
            assert_eq!(
                scene.usage().marks,
                marks,
                "scatter fills the scene mark cap; pie is segment-limited"
            );
            assert_eq!(
                scene.usage().segments,
                segments,
                "one additional pie slice would exceed 20,000 segments"
            );
            let set: Vec<_> = (0..charts)
                .flat_map(|chart| {
                    (0..8).map(
                        move |series| json!({"target":format!("s{chart}_{series}"),"color":"red"}),
                    )
                })
                .collect();
            let commit = committed(&mut scene, &mut budget, json!({"id":"update","set":set}));
            let input = PrepareInput::new(
                commit.preparation,
                layout.clone(),
                SurfaceGeometry::default(),
                Arc::new(Theme::default()),
            )
            .expect("input");
            measure.calls.clear();
            let start = std::time::Instant::now();
            let result = std::hint::black_box(prepare(
                std::hint::black_box(input),
                &mut measure,
                &AtomicBool::new(false),
            ))
            .expect("chart update");
            let elapsed = start.elapsed().as_secs_f64() * 1_000_000.0;
            result.validate(&scene, &layout).expect("current result");
            assert_eq!(
                result.display.items.len(),
                charts * 9,
                "every chart and its eight series are replaced"
            );
            if iteration >= 5 {
                samples.push(elapsed);
            }
        }
        println!("prepare_{kind}_cap_raw_us={samples:?}");
        let mean = samples.iter().sum::<f64>() / 64.0;
        let maximum = samples.into_iter().fold(0.0_f64, f64::max);
        println!(
            "prepare_{kind}_cap samples=64 warmups=5 marks={marks} segments={segments} mean_us={mean:.3} max_us={maximum:.3}; deterministic measurement; no painter or frame timing"
        );
    }
}

fn recorded(put: &[Value]) -> SceneState {
    let mut scene = SceneState::begin(header()).expect("scene");
    committed(
        &mut scene,
        &mut GlobalBudget::default(),
        json!({"id":"only","put":put}),
    );
    scene
}

#[test]
fn batch_recovery_keeps_input_order_and_charges_only_what_it_returns() {
    let label = |id: &str, text: &str| json!({"text":{"id":id,"at":[100,100],"text":text}});
    let scenes = [
        recorded(&[label("a", "A")]),
        recorded(&[label("b", "fail-measure")]),
        recorded(&[label("c", "C"), label("d", "D")]),
        recorded(&[label("e", "E")]),
        recorded(&[label("f", "F")]),
        recorded(&[label("g", "G")]),
    ];
    let header = header();
    let sources: Vec<_> = scenes
        .iter()
        .map(|scene| (&header, scene.recovery_log()))
        .collect();
    let (results, mut global) = recover_all(
        &sources,
        SurfaceGeometry::default(),
        &Arc::new(Theme::default()),
        &mut Measure::default(),
        &AtomicBool::new(false),
        None,
    );
    let counts: Vec<_> = results
        .iter()
        .map(|result| {
            result
                .as_ref()
                .ok()
                .map(|(scene, layout)| (scene.object_count(), layout.items().len()))
        })
        .collect();
    assert_eq!(
        counts,
        [
            Some((1, 1)),
            None,
            Some((2, 2)),
            Some((1, 1)),
            Some((1, 1)),
            None
        ]
    );
    let Err(failed) = &results[1] else {
        panic!("a failed measurement fails its scene");
    };
    assert_eq!(failed.revision, 1);
    assert!(matches!(failed.error, PrepareError::TextMeasure));
    let Err(over) = &results[5] else {
        panic!("a fifth recovered scene exceeds the visible cap");
    };
    assert_eq!(over.revision, 0);
    assert!(matches!(
        &over.error,
        PrepareError::Layout(error) if error.code == ErrorCode::OverBudget(Budget::VisibleScenes)
    ));
    assert_eq!(
        (global.usage().objects, global.usage().scenes),
        (5, 4),
        "neither the failed nor the rejected scene is charged"
    );
    let (mut first, _) = results
        .into_iter()
        .next()
        .expect("first result")
        .expect("first scene");
    assert_eq!(
        first
            .clear(&mut GlobalBudget::default())
            .expect_err("a foreign budget")
            .code,
        ErrorCode::BudgetContext
    );
    first.clear(&mut global).expect("the batch budget");
    assert_eq!((global.usage().objects, global.usage().scenes), (4, 3));
}

#[test]
fn a_cut_rejects_a_layout_prepared_past_its_kept_prefix() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let before = LayoutState::new(&scene);
    let commit = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"text":{"id":"x","at":[100,100],"text":"X"}}]}),
    );
    let first = picture(&scene, commit, &before, &mut measure).expect("first picture");
    let commit = committed(
        &mut scene,
        &mut budget,
        json!({"id":"edit","set":[{"target":"x","text":"Longer"}]}),
    );
    let edited = picture(&scene, commit, &first.after, &mut measure).expect("edited picture");
    cut(&mut scene, &mut budget, 1, &["x"], &first.after);
    assert!(
        matches!(
            edited.after.cut(&scene),
            Err(PrepareError::Layout(error)) if error.code == ErrorCode::OutOfRange
        ),
        "the dropped edit must not survive the cut"
    );
    let kept = first.after.cut(&scene).expect("activated prefix");
    assert_eq!(
        kept.bounds(&id("x")).expect("kept bounds"),
        first.after.bounds(&id("x")).expect("first bounds")
    );
}

#[test]
fn a_stale_join_hands_the_ticket_back_for_its_predecessor() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let before = LayoutState::new(&scene);
    let commit = committed(
        &mut scene,
        &mut budget,
        json!({"id":"first","put":[{"text":{"id":"x","at":[100,100],"text":"X"}}]}),
    );
    let first = picture(&scene, commit, &before, &mut measure).expect("first picture");
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"next","put":[{"text":{"id":"y","at":[200,100],"text":"Y"}}]}),
    );
    let Err((PrepareError::Stale, ticket)) = PrepareInput::new(
        next.preparation,
        before,
        SurfaceGeometry::default(),
        Arc::new(Theme::default()),
    ) else {
        panic!("a skipped predecessor is stale");
    };
    let input = PrepareInput::new(
        ticket,
        first.after.clone(),
        SurfaceGeometry::default(),
        Arc::new(Theme::default()),
    )
    .expect("the returned ticket joins its predecessor");
    let prepared = prepare(input, &mut measure, &AtomicBool::new(false)).expect("picture");
    prepared
        .validate(&scene, &first.after)
        .expect("current picture");
    assert_eq!(prepared.after.items().len(), 2);
}

/// The regular star polygon {n/k} as path data: n points, each edge crossing 2(k − 1) others.
fn star_path(n: u32, k: u32) -> String {
    use std::fmt::Write as _;
    let mut d = String::new();
    for i in 0..n {
        let angle = std::f64::consts::TAU * f64::from(i * k % n) / f64::from(n);
        let command = if i == 0 { 'M' } else { 'L' };
        write!(
            d,
            "{command}{:.2} {:.2} ",
            1000.0 * angle.cos(),
            1000.0 * angle.sin()
        )
        .expect("a String accepts formatted text");
    }
    d.push('Z');
    d
}

#[test]
fn preparation_counts_paint_work_once_and_refuses_an_unbuildable_fill() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"work","put":[
            {"path":{"id":"dash","d":"M0 0 L100 0","dash":true}},
            {"shape":{"id":"rect","kind":"rect","box":[0,0,100,60],"radius":10,"fill":"blue"}},
            {"path":{"id":"star","at":[1000,1000],"d":star_path(5, 2),"fill":"blue"}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("buildable paint work");
    // The dash: floor(100 / 10) + 2. The rect: radius 10 at the inline scale needs 4 pieces per
    // corner, so 4 · 5 + 1 points, filled and bordered, its border banded again by its halo.
    // The pentagram: 5 points and 5 crossings.
    assert_eq!(
        first.after.paint_work(),
        kumochi_scene::display::PaintWork {
            dash_pieces: 12,
            fill_vertices: 21 + 10,
            largest_fill: 21,
            outline_points: 2 * 21,
            largest_outline: 21,
        }
    );
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"over","put":[{"path":{"id":"over","at":[1000,1000],"d":star_path(331, 66),"fill":"blue"}}]}),
    );
    // 331 points and 331 · 65 crossings emit at least one vertex past a single build.
    assert!(matches!(
        picture(&scene, next, &first.after, &mut measure),
        Err(PrepareError::OverPaintWork)
    ));
}

#[test]
fn generated_fill_points_refuse_before_crossing_count_above_the_global_cap() {
    for curves in [255, 256] {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let d = format!("M0 0 {}Z", "q5 20 10 0 ".repeat(curves));
        let commit = committed(
            &mut scene,
            &mut budget,
            json!({"id":"curves","put":[{"path":{"id":"fill","d":d,"fill":"blue"}}]}),
        );
        let prepared = picture(&scene, commit, &before, &mut Measure::default());
        if curves == 255 {
            let prepared = prepared.expect("2,041 generated points fit the counting bound");
            let Prim::Fill { points, .. } = &prepared.display.items[0].primitives[0] else {
                panic!("prepared fill");
            };
            assert_eq!(points.len(), 2_041);
        } else {
            assert!(matches!(prepared, Err(PrepareError::OverPaintWork)));
        }
    }
}

#[test]
fn a_replaced_item_is_recounted_and_an_unchanged_one_keeps_its_count() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"three","put":[
            {"path":{"id":"kept","d":"M0 0 L100 0","dash":true}},
            {"chart":{"id":"c","kind":"scatter","box":[0,0,400,300]}},
            {"series":{"id":"s","in":"c","data":[1,2,3]}}
        ]}),
    );
    let first = picture(&scene, first, &before, &mut measure).expect("three markers");
    let three = first.after.paint_work();
    let next = committed(
        &mut scene,
        &mut budget,
        json!({"id":"two","set":[{"target":"s","data":[3,1]}]}),
    );
    let next = picture(&scene, next, &first.after, &mut measure).expect("two markers");
    let two = next.after.paint_work();
    let chart = json!({"chart":{"id":"c","kind":"scatter","box":[0,0,400,300]}});
    let bare = chart_picture(&json!([chart])).after.paint_work();
    let marked = chart_picture(&json!([chart, {"series":{"id":"s","in":"c","data":[1]}}]))
        .after
        .paint_work();
    let one_marker_charge = marked.fill_vertices - bare.fill_vertices;
    assert!(one_marker_charge > 0);
    assert_eq!(three.fill_vertices, two.fill_vertices + one_marker_charge);
    assert_eq!((three.dash_pieces, two.dash_pieces), (12, 12));
    assert_eq!(
        first.after.paint_work(),
        three,
        "the earlier layout keeps its own counts"
    );
}

#[test]
fn a_later_ancestor_track_recharges_shared_rects_and_refuses_growth_past_the_cap() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let mut measure = Measure::default();
    let before = LayoutState::new(&scene);
    let capped =
        |committed: kumochi_scene::Committed, before: &LayoutState, measure: &mut Measure| {
            let input = PrepareInput::new(
                committed.preparation,
                before.clone(),
                SurfaceGeometry::default(),
                Arc::new(Theme::default()),
            )
            .map_err(|(error, _)| error)
            .expect("the step follows its base")
            .with_paint_cap(Some(PaintWork::LIMITS));
            prepare(input, measure, &AtomicBool::new(false))
        };
    let scaled = |scale: u32| json!({"id":format!("scale{scale}"),"put":[{"anim":{"target":"d","track":"scale","keys":[[0,scale]]}}]});
    let mut put = vec![json!({"diagram":{"id":"d"}})];
    put.extend((0..8).map(|index| {
        json!({"shape":{"id":format!("r{index}"),"in":"d","kind":"rect","box":[index * 20,0,16,16],"radius":8,"fill":"blue"}})
    }));
    let first = committed(&mut scene, &mut budget, json!({"id":"rects","put":put}));
    let first = capped(first, &before, &mut measure).expect("eight rects");
    let next = committed(&mut scene, &mut budget, scaled(4));
    let next = capped(next, &first.after, &mut measure).expect("a scaled ancestor");
    let rect = |layout: &LayoutState| {
        layout
            .items()
            .into_iter()
            .find(|item| !item.primitives.is_empty())
            .expect("a rect")
    };
    assert!(Arc::ptr_eq(
        &rect(&first.after).primitives,
        &rect(&next.after).primitives
    ));
    let mut frame = Frame::new();
    SceneView::new(&next.after, 0)
        .frame(0, &mut frame)
        .expect("a fresh frame");
    let charges: Vec<u32> = frame
        .items()
        .iter()
        .filter(|item| !item.primitives.is_empty())
        .map(|item| item.paint_scale.to_bits())
        .collect();
    // The envelope's 4 at the inline limit of 1, with the 2⁻¹⁶ allowance.
    assert_eq!(charges, vec![(4.0_f32 + 1.0 / 16_384.0).to_bits(); 8]);
    // Radius 8 needs 4 pieces per corner at 1 and 7 at 4: 4 · 5 + 1 and 4 · 8 + 1 points, filled
    // and bordered, each border banded again by its halo. At 64 it needs 26, so eight rects of
    // 109 points pass the outline cap.
    let work = |points: usize| PaintWork {
        dash_pieces: 0,
        fill_vertices: 8 * points,
        largest_fill: points,
        outline_points: 2 * 8 * points,
        largest_outline: points,
    };
    assert_eq!(first.after.paint_work(), work(21));
    assert_eq!(next.after.paint_work(), work(33));
    let over = committed(&mut scene, &mut budget, scaled(64));
    assert!(matches!(
        capped(over, &next.after, &mut measure),
        Err(PrepareError::OverPaintWork)
    ));
    assert_eq!(
        first.after.paint_work(),
        work(21),
        "the earlier prefix keeps its own work"
    );
    assert_eq!(next.after.paint_work(), work(33));
}

/// A convex polygon of `count` points on a circle: no crossings, so it charges its points. Whole
/// coordinates keep a scene of fills at the global cap within one record.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "rounded coordinates within 100 to 1,900"
)]
fn convex(id: &str, count: u32) -> Value {
    let points: Vec<[i32; 2]> = (0..count)
        .map(|index| {
            let angle = std::f64::consts::TAU * f64::from(index) / f64::from(count);
            [angle.cos(), angle.sin()].map(|axis| (1_000.0 + 900.0 * axis).round() as i32)
        })
        .collect();
    json!({"shape":{"id":id,"kind":"polygon","points":points,"fill":"blue"}})
}

/// Convex polygons with `base` points in all, at most 512 each (one shape's limit), then one more
/// polygon of `last` points.
fn fills(base: usize, last: u32) -> Vec<Value> {
    let mut put: Vec<Value> = (0..base.div_ceil(512))
        .map(|index| {
            let count = (base - index * 512).min(512);
            convex(
                &format!("f{index}"),
                u32::try_from(count).expect("at most 512"),
            )
        })
        .collect();
    put.push(convex("last", last));
    put
}

fn fill_scene(put: &[Value]) -> (SceneState, kumochi_scene::Committed) {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let commit = committed(&mut scene, &mut budget, json!({"id":"fills","put":put}));
    (scene, commit)
}

#[test]
fn bounded_preparation_refuses_once_the_scene_s_own_work_passes_the_cap() {
    let cap = Some(kumochi_scene::display::PaintWork::LIMITS);
    for (put, bounded) in [
        (
            fills(MAX_GLOBAL_FILL_VERTICES - 512, 512),
            Some(MAX_GLOBAL_FILL_VERTICES),
        ),
        (
            fills(MAX_GLOBAL_FILL_VERTICES - 212, 212),
            Some(MAX_GLOBAL_FILL_VERTICES),
        ),
        (fills(MAX_GLOBAL_FILL_VERTICES - 212, 213), None),
    ] {
        let (scene, commit) = fill_scene(&put);
        let before = LayoutState::new(&scene);
        let input = PrepareInput::new(
            commit.preparation,
            before,
            SurfaceGeometry::default(),
            Arc::new(Theme::default()),
        )
        .map_err(|(error, _)| error)
        .expect("the first step follows the empty layout")
        .with_paint_cap(cap);
        let prepared = prepare(input, &mut Measure::default(), &AtomicBool::new(false));
        match bounded {
            Some(fill) => assert_eq!(
                prepared
                    .expect("within the cap")
                    .after
                    .paint_work()
                    .fill_vertices,
                fill
            ),
            None => assert!(matches!(prepared, Err(PrepareError::OverPaintWork))),
        }
    }
    let (scene, commit) = fill_scene(&fills(MAX_GLOBAL_FILL_VERTICES - 212, 213));
    let exact = picture(
        &scene,
        commit,
        &LayoutState::new(&scene),
        &mut Measure::default(),
    )
    .expect("unbounded preparation stays exact");
    assert_eq!(
        exact.after.paint_work().fill_vertices,
        MAX_GLOBAL_FILL_VERTICES + 1
    );
}

#[test]
fn bounded_recovery_refuses_a_scene_over_the_cap() {
    let (scene, _) = fill_scene(&fills(MAX_GLOBAL_FILL_VERTICES - 212, 213));
    let log = scene.recovery_log();
    for (cap, refused) in [
        (Some(kumochi_scene::display::PaintWork::LIMITS), true),
        (None, false),
    ] {
        let (results, _) = recover_all(
            &[(&header(), log)],
            SurfaceGeometry::default(),
            &Arc::new(Theme::default()),
            &mut Measure::default(),
            &AtomicBool::new(false),
            cap,
        );
        let [result] = results.as_slice() else {
            panic!("one result per scene");
        };
        if refused {
            assert!(matches!(
                result,
                Err(kumochi_scene::layout::RecoveryError {
                    revision: 1,
                    error: PrepareError::OverPaintWork,
                })
            ));
        } else {
            let (_, layout) = result.as_ref().expect("unbounded recovery stays exact");
            assert_eq!(
                layout.paint_work().fill_vertices,
                MAX_GLOBAL_FILL_VERTICES + 1
            );
        }
    }
}

#[test]
fn bounded_second_step_counts_reused_fill_work_before_new_objects() {
    for (count, accepted) in [(212, true), (213, false)] {
        let mut scene = SceneState::begin(header()).expect("scene");
        let mut budget = GlobalBudget::default();
        let before = LayoutState::new(&scene);
        let mut measure = Measure::default();
        let first = committed(
            &mut scene,
            &mut budget,
            json!({"id":"first","put":fills(MAX_GLOBAL_FILL_VERTICES - 512, 300)}),
        );
        let first = picture(&scene, first, &before, &mut measure).expect("first fills");
        assert_eq!(
            first.after.paint_work().fill_vertices,
            MAX_GLOBAL_FILL_VERTICES - 212
        );
        let next = committed(
            &mut scene,
            &mut budget,
            json!({"id":"next","put":[convex("b", count)]}),
        );
        let input = PrepareInput::new(
            next.preparation,
            first.after.clone(),
            SurfaceGeometry::default(),
            Arc::new(Theme::default()),
        )
        .expect("next step follows the first layout")
        .with_paint_cap(Some(kumochi_scene::display::PaintWork::LIMITS));
        let result = prepare(input, &mut measure, &AtomicBool::new(false));
        if accepted {
            let next = result.expect("the reused points plus 212 new points fit");
            next.validate(&scene, &first.after)
                .expect("current picture");
            assert_eq!(
                next.after.paint_work().fill_vertices,
                MAX_GLOBAL_FILL_VERTICES
            );
            let Prim::Fill { points: old, .. } = &first.after.items()[0].primitives[0] else {
                panic!("original fill");
            };
            let Prim::Fill { points: reused, .. } = &next.after.items()[0].primitives[0] else {
                panic!("reused fill");
            };
            assert!(Arc::ptr_eq(old, reused));
        } else {
            assert!(matches!(result, Err(PrepareError::OverPaintWork)));
        }
        assert_eq!(
            first.after.paint_work().fill_vertices,
            MAX_GLOBAL_FILL_VERTICES - 212
        );
    }
}

/// A board's arrow highlight is a tail and a head in the highlight's colour, aimed from the side
/// with the most room at its padded target. Mutation: drop the board arrow's head.
#[test]
fn a_board_arrow_highlight_draws_a_tail_and_a_head() {
    let mut scene = SceneState::begin(header()).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let mut measure = Measure::default();
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"pointed","put":[
            {"shape":{"id":"rect","kind":"rect","box":[20,20,100,60]}},
            {"highlight":{"id":"arrow","target":{"ref":"rect"},"style":"arrow"}}
        ]}),
    );
    let result = picture(&scene, first, &before, &mut measure).expect("prepared");
    let drawn: Vec<(&str, Vec<[f32; 2]>)> = item(&result.after, "arrow")
        .primitives
        .iter()
        .map(|primitive| match primitive {
            Prim::Fill { points, .. } => ("head", points.iter().map(|p| [p.x, p.y]).collect()),
            Prim::Line { points, .. } => ("tail", points.iter().map(|p| [p.x, p.y]).collect()),
            _ => panic!("an arrow draws only its head and tail"),
        })
        .collect();
    // An inline board is 360 wide and runs on down, so the bottom has the most room. The rect
    // padded by 6 ends at y 86 under its middle, x 70: the tip touches it, 9 behind it the head
    // is 4 each side, and the tail runs 48 down.
    assert_eq!(
        drawn,
        [
            ("head", vec![[70.0, 86.0], [74.0, 95.0], [66.0, 95.0]]),
            ("tail", vec![[70.0, 134.0], [70.0, 86.0]]),
        ]
    );
}

/// A board's arrow highlight with no side left fails with `NoRoom` at its path. Mutation: drop the
/// path.
#[test]
fn a_board_arrow_with_no_room_names_its_path() {
    let Record::Begin(begin) = parse_record(
        br#"{"begin":{"v":1,"scene":"layout","surface":"inline","alt":"","size":[120,80]}}"#,
    )
    .expect("header") else {
        panic!("begin");
    };
    let mut scene = SceneState::begin(begin).expect("scene");
    let mut budget = GlobalBudget::default();
    let before = LayoutState::new(&scene);
    let first = committed(
        &mut scene,
        &mut budget,
        json!({"id":"pointed","put":[
            {"shape":{"id":"rect","kind":"rect","box":[10,10,100,60]}},
            {"highlight":{"id":"arrow","target":{"ref":"rect"},"style":"arrow"}}
        ]}),
    );
    let error = picture(&scene, first, &before, &mut Measure::default()).expect_err("no room");
    let PrepareError::Layout(refusal) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(
        (refusal.path.as_str(), refusal.code),
        ("put[1].highlight", ErrorCode::NoRoom)
    );
}
