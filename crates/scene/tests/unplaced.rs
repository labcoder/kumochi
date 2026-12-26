//! Things the model gave no position are kept off everything else, and nothing drawn moves.
use kumochi_scene::{
    Admission, GlobalBudget, Preparation, Record, SceneState, StopCut,
    display::{Item, MeasureError, Prim, TextMeasure, TextStyle, WideMeasure},
    geom::{Rect, Vec2},
    layout::{
        LayoutState, PrepareError, PrepareInput, SurfaceGeometry, prepare, recover, recover_all,
    },
    parse_record,
    text::Bounded,
    theme::Theme,
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

#[path = "support/scene.rs"]
mod scene_support;
use scene_support::{Measure, id, new_scene, prepared, prepared_on, prepared_with};

const OVERLAY: SurfaceGeometry = SurfaceGeometry::Overlay {
    default_canvas: [960.0, 600.0],
};

const INLINE: SurfaceGeometry = SurfaceGeometry::Inline { width: 360.0 };

fn scene(surface: SurfaceGeometry) -> SceneState {
    let mut header = new_scene("unplaced").header().clone();
    if matches!(surface, SurfaceGeometry::Overlay { .. }) {
        header.surface = kumochi_scene::record::Surface::Overlay;
    }
    SceneState::begin(header).expect("scene")
}

/// Accepts a step without preparing it.
fn commit(
    scene: &mut SceneState,
    budget: &mut GlobalBudget,
    name: &str,
    put: &[Value],
) -> Preparation {
    let bytes = serde_json::to_vec(&json!({"step":{"id":name,"put":put}})).expect("step");
    let Ok(Record::Step(step)) = parse_record(&bytes) else {
        panic!("step fixture");
    };
    let Admission::New(candidate) = scene.admit(&step, budget).expect("admitted") else {
        panic!("new step");
    };
    scene
        .commit(candidate, budget)
        .expect("committed")
        .preparation
}

fn reopen(scene: &SceneState, surface: SurfaceGeometry) -> LayoutState {
    recover(
        scene.header().clone(),
        scene.recovery_log(),
        surface,
        &Arc::new(Theme::default()),
        &mut Measure,
        &AtomicBool::new(false),
        None,
    )
    .expect("reopened")
    .1
}

fn draw(surface: SurfaceGeometry, steps: &[Vec<Value>]) -> Vec<LayoutState> {
    let steps = steps.iter().enumerate();
    draw_steps(
        surface,
        steps.map(|(index, put)| json!({"id":format!("s{index}"),"put":put})),
    )
}

/// Draws the steps in turn, and checks the drawing reopened after each one is the same.
fn draw_steps(
    surface: SurfaceGeometry,
    steps: impl IntoIterator<Item = Value>,
) -> Vec<LayoutState> {
    let mut scene = scene(surface);
    let mut budget = GlobalBudget::default();
    let mut before = LayoutState::new(&scene);
    let mut drawn = Vec::new();
    for (index, value) in steps.into_iter().enumerate() {
        before = prepared_on(&mut scene, &mut budget, &before, value, surface).after;
        let reopened = reopen(&scene, surface);
        assert_eq!(reopened.items(), before.items(), "reopened after {index}");
        drawn.push(before.clone());
    }
    drawn
}

fn bounds(layout: &LayoutState, name: &str) -> Rect {
    layout
        .bounds(&id(name))
        .expect("safe bounds")
        .unwrap_or_else(|| panic!("{name} is drawn"))
}

fn node(name: &str, parent: Option<&str>) -> Value {
    match parent {
        Some(parent) => json!({"node":{"id":name,"in":parent,"label":"Box"}}),
        None => json!({"node":{"id":name,"label":"Box"}}),
    }
}

const KINDS: [&str; 8] = [
    "diagram",
    "loose",
    "group",
    "chart",
    "table",
    "text",
    "boxed chart",
    "boxed diagram",
];

fn has_position(kind: &str) -> bool {
    kind == "text" || kind.starts_with("boxed")
}

/// One thing of `kind`, and the ids whose rectangles nothing else may cover.
fn thing(kind: &str, n: usize) -> (Vec<Value>, Vec<String>) {
    let own = format!("t{n}");
    let [a, b] = ["a", "b"].map(|part| format!("t{n}{part}"));
    let members = || [node(&a, Some(&own)), node(&b, Some(&own))];
    let series = json!({"series":{"id":a,"in":own,"data":[1,2,3]}});
    match kind {
        "diagram" => {
            let mut put = vec![json!({"diagram":{"id":own}})];
            put.extend(members());
            (put, vec![a, b])
        }
        "boxed diagram" => {
            let mut put = vec![json!({"diagram":{"id":own,"box":[0,0,300,200]}})];
            put.extend(members());
            (put, vec![a, b])
        }
        "loose" => (vec![node(&a, None), node(&b, None)], vec![a, b]),
        "group" => {
            let mut put = vec![json!({"diagram":{"id":own,"title":"Group"}})];
            put.extend(members());
            (put, vec![own])
        }
        "chart" => (
            vec![json!({"chart":{"id":own,"kind":"bar"}}), series],
            vec![own],
        ),
        "boxed chart" => (
            vec![
                json!({"chart":{"id":own,"kind":"bar","box":[10,10,250,150]}}),
                series,
            ],
            vec![own],
        ),
        "table" => (
            vec![
                json!({"table":{"id":own,"cols":["One","Two"]}}),
                json!({"row":{"id":a,"in":own,"cells":["x",1]}}),
            ],
            vec![own],
        ),
        "text" => (
            vec![json!({"text":{"id":own,"at":[150,30],"text":"By hand, in the way"}})],
            vec![own],
        ),
        _ => unreachable!("a listed kind"),
    }
}

#[test]
fn every_pair_is_kept_apart_and_what_was_drawn_stays_put() {
    let mut covered = Vec::new();
    for surface in [OVERLAY, SurfaceGeometry::default()] {
        let wide = matches!(surface, SurfaceGeometry::Overlay { .. });
        for first in KINDS {
            for second in KINDS {
                if has_position(first) && has_position(second) {
                    continue;
                }
                let (one, one_ids) = thing(first, 1);
                let (two, two_ids) = thing(second, 2);
                for steps in [vec![[one.clone(), two.clone()].concat()], vec![one, two]] {
                    let case = format!("{first}, {second}, wide {wide}, {} steps", steps.len());
                    let drawn = draw(surface, &steps);
                    let last = drawn.last().expect("a step");
                    if steps.len() == 2 {
                        for name in &one_ids {
                            assert_eq!(
                                bounds(&drawn[0], name),
                                bounds(last, name),
                                "{case}: {name} moved"
                            );
                        }
                        // The model put this one there itself, over what was drawn.
                        if has_position(second) {
                            continue;
                        }
                    }
                    for a in &one_ids {
                        for b in &two_ids {
                            let (a, b) = (bounds(last, a), bounds(last, b));
                            if a.intersects(b) {
                                covered.push(case.clone());
                            }
                        }
                    }
                    for (kind, ids, n) in [(first, &one_ids, 1), (second, &two_ids, 2)] {
                        if has_position(kind) {
                            let alone = draw(surface, &[thing(kind, n).0]);
                            for name in ids {
                                assert_eq!(bounds(&alone[0], name), bounds(last, name), "{case}");
                            }
                        }
                    }
                }
            }
        }
    }
    covered.dedup();
    assert!(
        covered.is_empty(),
        "{}:\n{}",
        covered.len(),
        covered.join("\n")
    );
}

#[test]
fn a_moved_thing_goes_beside_the_one_it_would_cover_or_below_it() {
    let put = [thing("diagram", 1).0, thing("diagram", 2).0].concat();
    let drawn = draw(OVERLAY, std::slice::from_ref(&put));
    let (first, second) = (bounds(&drawn[0], "t1"), bounds(&drawn[0], "t2"));
    assert_eq!(
        second.origin,
        Vec2::new(first.max().x + 72.0, first.origin.y)
    );
    let drawn = draw(SurfaceGeometry::default(), &[put]);
    let (first, second) = (bounds(&drawn[0], "t1"), bounds(&drawn[0], "t2"));
    assert_eq!(
        second.origin,
        Vec2::new(first.origin.x, first.max().y + 72.0)
    );
}

#[test]
fn a_full_row_starts_another_below_it() {
    let put: Vec<_> = (1..=4).flat_map(|n| thing("diagram", n).0).collect();
    let drawn = draw(OVERLAY, &[put]);
    let [first, .., third, fourth] = ["t1", "t2", "t3", "t4"].map(|name| bounds(&drawn[0], name));
    assert_eq!(third.origin.y, first.origin.y);
    assert!(third.max().x <= 960.0);
    assert_eq!(
        fourth.origin,
        Vec2::new(first.origin.x, first.max().y + 72.0)
    );
}

#[test]
fn a_thing_that_covers_nothing_keeps_its_place() {
    let far = json!({"text":{"id":"far","at":[700,500],"text":"Far"}});
    for kind in ["diagram", "loose", "group", "table"] {
        let (put, ids) = thing(kind, 1);
        let alone = draw(OVERLAY, std::slice::from_ref(&put));
        let beside = draw(OVERLAY, &[[vec![far.clone()], put].concat()]);
        for name in ids {
            assert_eq!(
                bounds(&alone[0], &name),
                bounds(&beside[0], &name),
                "{kind}"
            );
        }
    }
}

#[test]
fn arrows_and_callouts_follow_what_moved() {
    let mut put = [thing("diagram", 1).0, thing("diagram", 2).0].concat();
    put.push(json!({"callout":{"id":"note","target":{"ref":"t2b"},"text":"Here"}}));
    put.push(json!({"highlight":{"id":"ring","target":{"ref":"t2a"}}}));
    let after = &draw(OVERLAY, &[put])[0];
    let near = bounds(after, "ring");
    let target = bounds(after, "t2a");
    assert!(near.origin.x < target.origin.x && near.max().x > target.max().x);
    let gap = bounds(after, "note").origin - bounds(after, "t2b").origin;
    assert!(gap.x.abs() < 200.0 && gap.y.abs() < 200.0, "{gap:?}");
}

#[test]
fn a_growing_group_takes_a_free_side_and_moves_nothing() {
    for wide in [true, false] {
        let surface = if wide {
            OVERLAY
        } else {
            SurfaceGeometry::default()
        };
        let group = json!({"diagram":{"id":"g"}});
        let steps = [
            vec![group, node("a", Some("g"))],
            thing("diagram", 2).0,
            vec![
                node("b", Some("g")),
                json!({"edge":{"id":"ab","from":"a","to":"b"}}),
                json!({"highlight":{"id":"ring","in":"g","target":{"ref":"b"},"pad":4}}),
            ],
            vec![
                node("c", Some("g")),
                json!({"edge":{"id":"bc","from":"b","to":"c"}}),
            ],
        ];
        let case = format!("wide {wide}");
        let drawn = draw(surface, &steps);
        for (index, pair) in drawn.windows(2).enumerate() {
            for name in ["a", "b", "t2a", "t2b"] {
                if pair[0].handle(&id(name)).is_some() {
                    assert_eq!(
                        bounds(&pair[0], name),
                        bounds(&pair[1], name),
                        "{case}: {name} moved in step {}",
                        index + 1
                    );
                }
            }
            for name in ["a", "b", "c"] {
                if pair[1].handle(&id(name)).is_none() {
                    continue;
                }
                for other in ["t2a", "t2b"] {
                    assert!(
                        !bounds(&pair[1], name).intersects(bounds(&pair[1], other)),
                        "{case}: {name} covers {other} in step {}",
                        index + 1
                    );
                }
            }
        }
        let last = drawn.last().expect("drawn");
        let (edge, a, b) = (bounds(last, "ab"), bounds(last, "a"), bounds(last, "b"));
        assert!(
            edge.intersects(a.union(b)),
            "{case}: the arrow joins its boxes"
        );
        let ring = bounds(last, "ring");
        assert!(
            (ring.center().x - b.center().x).abs() < 1.0
                && (ring.center().y - b.center().y).abs() < 1.0,
            "{case}: the ring is around its box"
        );
    }
}

#[test]
fn boxes_added_to_a_titled_group_stay_where_its_layout_puts_them() {
    let first = vec![
        json!({"diagram":{"id":"g","title":"Group"}}),
        node("a", Some("g")),
    ];
    let more = vec![node("b", Some("g"))];
    let free = draw(OVERLAY, &[first.clone(), more.clone()]);
    let at = bounds(&free[1], "b");
    let wall = json!({"shape":{"id":"w","kind":"rect","box":[at.origin.x, at.origin.y, 40, 20]}});
    let drawn = draw(OVERLAY, &[first, vec![wall], more]);
    assert_eq!(bounds(&drawn[2], "b"), at);
}

#[test]
fn a_thing_with_no_room_before_the_coordinate_limit_stays() {
    let wall = json!({"shape":{"id":"wall","kind":"rect","box":[0,0,360,19990]}});
    let [alone, walled] = [vec![], vec![wall]].map(|first| {
        let mut scene = new_scene("limit");
        let put = [first, thing("diagram", 1).0].concat();
        let empty = LayoutState::new(&scene);
        let step = json!({"id":"s","put":put});
        prepared(&mut scene, &mut GlobalBudget::default(), &empty, step).after
    });
    assert_eq!(bounds(&alone, "t1a"), bounds(&walled, "t1a"));
}

/// A loose box that has to move off a wall, and an animation.
fn walled(track: &Value) -> Vec<Value> {
    let wall = json!({"shape":{"id":"wall","kind":"rect","box":[0,0,360,2000]}});
    vec![node("n", None), wall, track.clone()]
}

fn far(target: &str) -> Value {
    json!({"anim":{"target":target,"track":"y","ease":"linear","keys":[[0,0],[100,19000],[200,0]]}})
}

#[test]
fn a_thing_whose_animation_would_pass_the_limit_stays_and_the_rest_moves() {
    let others = [thing("diagram", 1).0, thing("diagram", 2).0].concat();
    let alone = draw(INLINE, &[vec![node("n", None)]]);
    let drawn = draw(INLINE, &[[walled(&far("n")), others].concat()]);
    assert_eq!(bounds(&drawn[0], "n"), bounds(&alone[0], "n"));
    assert!(!bounds(&drawn[0], "t1a").intersects(bounds(&drawn[0], "t2a")));
    assert!(!bounds(&drawn[0], "t1a").intersects(bounds(&drawn[0], "wall")));
}

#[test]
fn a_step_that_only_fits_unmoved_is_drawn_unmoved() {
    let inside = json!({"line":{"id":"l","in":"t1","from":[0,0],"to":[9,9]}});
    let put = [walled(&far("l")), thing("diagram", 1).0, vec![inside]].concat();
    let alone = draw(INLINE, &[thing("diagram", 1).0]);
    let drawn = draw(INLINE, &[put]);
    assert_eq!(bounds(&drawn[0], "t1a"), bounds(&alone[0], "t1a"));
}

#[test]
fn a_saved_drawing_that_only_fits_unmoved_still_opens() {
    let mut scene = scene(INLINE);
    let mut budget = GlobalBudget::default();
    let still = json!({"anim":{"target":"n","track":"y","keys":[[0,0]]}});
    commit(&mut scene, &mut budget, "a", &walled(&still));
    commit(&mut scene, &mut budget, "b", &[far("n")]);
    let theme = Arc::new(Theme::default());
    let source = (scene.header(), scene.recovery_log());
    let cancel = AtomicBool::new(false);
    let (mut opened, mut budget) =
        recover_all(&[source], INLINE, &theme, &mut Measure, &cancel, None);
    let (mut scene, opened) = opened.remove(0).expect("reopened");
    let alone = draw(INLINE, &[vec![node("n", None)]]);
    assert_eq!(bounds(&opened, "n"), bounds(&alone[0], "n"));

    let more = json!({"id":"c","put":thing("diagram", 1).0});
    let live = prepared_on(&mut scene, &mut budget, &opened, more, INLINE).after;
    assert_eq!(reopen(&scene, INLINE).items(), live.items());

    let cut = StopCut {
        activated: 3,
        revealed: Bounded::new(live.revealed_at_rest()).expect("bounded cut"),
    };
    scene.stop(&cut, &mut budget).expect("stopped");
    let kept = live.cut(&scene).expect("cut");
    let last = json!({"id":"d","put":thing("diagram", 2).0});
    let live = prepared_on(&mut scene, &mut budget, &kept, last, INLINE).after;
    assert_eq!(reopen(&scene, INLINE).items(), live.items());
}

#[test]
fn a_step_whose_text_cannot_be_measured_is_not_drawn_unmoved() {
    struct Once(bool);
    impl TextMeasure for Once {
        fn measure(
            &mut self,
            text: &str,
            style: TextStyle,
            width: Option<f32>,
        ) -> Result<[f32; 2], MeasureError> {
            if std::mem::replace(&mut self.0, true) {
                Measure.measure(text, style, width)
            } else {
                Err(MeasureError)
            }
        }
    }
    let mut scene = scene(INLINE);
    let before = LayoutState::new(&scene);
    let mut budget = GlobalBudget::default();
    let ticket = commit(&mut scene, &mut budget, "a", &[node("n", None)]);
    let theme = Arc::new(Theme::default());
    let input = PrepareInput::new(ticket, before, INLINE, theme).expect("consecutive");
    let result = prepare(input, &mut Once(false), &AtomicBool::new(false));
    assert!(matches!(result, Err(PrepareError::TextMeasure)));
}

#[test]
fn a_hand_placed_shape_inside_a_boxed_diagram_is_in_the_way() {
    let boxed = json!({"diagram":{"id":"g","box":[0,0,360,200]}});
    let shape = json!({"shape":{"id":"s","in":"g","kind":"rect","box":[0,0,360,100]}});
    for put in [
        vec![node("n", None), boxed.clone(), shape.clone()],
        vec![boxed, shape, node("n", None)],
    ] {
        let drawn = draw(INLINE, &[put]);
        assert!(!bounds(&drawn[0], "n").intersects(bounds(&drawn[0], "s")));
    }
}

#[test]
fn a_step_full_of_diagrams_is_still_drawn() {
    for surface in [OVERLAY, SurfaceGeometry::Inline { width: 640.0 }] {
        let put = (0..250)
            .flat_map(|n| {
                let name = format!("d{n}");
                let mut inside = node(&format!("n{n}"), Some(&name));
                inside["node"]["enter"] = json!("pop");
                [json!({"diagram":{"id":name}}), inside]
            })
            .collect();
        let drawn = draw(surface, &[put]);
        assert!(!bounds(&drawn[0], "n0").intersects(bounds(&drawn[0], "n1")));
    }
}

#[test]
fn a_growing_diagram_never_slides_over_its_neighbor() {
    let surface = OVERLAY;
    let mut grow = Vec::new();
    for (from, to) in [("t2a", "c"), ("c", "d"), ("d", "e"), ("e", "f")] {
        grow.push(node(to, Some("t2")));
        grow.push(json!({"edge":{"id":format!("to-{to}"),"from":from,"to":to}}));
    }
    let drawn = draw(
        surface,
        &[thing("diagram", 1).0, thing("diagram", 2).0, grow.clone()],
    );
    for name in ["t1a", "t1b", "t2a", "t2b"] {
        assert_eq!(bounds(&drawn[1], name), bounds(&drawn[2], name), "{name}");
    }
    let alone = draw(surface, &[thing("diagram", 2).0, grow]);
    assert!(
        bounds(&alone[1], "t2a").origin.x < bounds(&alone[0], "t2a").origin.x,
        "with no neighbor it still slides, so this drawing is one that would"
    );
}

#[test]
fn a_moved_diagram_grows_where_it_is_after_a_stop_and_when_reopened() {
    for stop in [false, true] {
        let mut scene = scene(OVERLAY);
        let mut budget = GlobalBudget::default();
        let empty = LayoutState::new(&scene);
        let put = [thing("chart", 1).0, thing("diagram", 2).0].concat();
        let value = json!({"id":"first","put":put});
        let mut before = prepared_on(&mut scene, &mut budget, &empty, value, OVERLAY).after;
        let first = before.clone();
        if stop {
            let late = json!({"id":"late","put":[node("late", Some("t2"))]});
            let shown = before.revealed_at_rest();
            prepared_on(&mut scene, &mut budget, &before, late, OVERLAY);
            let cut = StopCut {
                activated: 1,
                revealed: Bounded::new(shown).expect("bounded cut"),
            };
            scene.stop(&cut, &mut budget).expect("stopped");
            before = first.cut(&scene).expect("what was shown");
        }
        let value = json!({"id":"grow","put":[node("c", Some("t2"))]});
        let grown = prepared_on(&mut scene, &mut budget, &before, value, OVERLAY).after;
        for name in ["t1", "t2a", "t2b"] {
            assert_eq!(bounds(&first, name), bounds(&grown, name), "{name} moved");
        }
        let (above, new) = (bounds(&grown, "t2b"), bounds(&grown, "c"));
        assert_eq!(
            new.origin,
            Vec2::new(above.origin.x, above.max().y + 30.0),
            "the next box of a rank goes under the others, stop {stop}"
        );
        let (_, reopened) = recover(
            scene.header().clone(),
            scene.recovery_log(),
            OVERLAY,
            &Arc::new(Theme::default()),
            &mut Measure,
            &AtomicBool::new(false),
            None,
        )
        .expect("reopened");
        assert_eq!(reopened.items(), grown.items(), "stop {stop}");
    }
}

const LONG: &str = "after the invoice is paid";

fn arrow(from: &str, to: &str, label: &str) -> Value {
    json!({"edge":{"id":format!("{from}{to}"),"from":from,"to":to,"label":label}})
}

fn callout(name: &str, target: &str, side: Option<&str>) -> Value {
    json!({"callout":{"id":name,"target":{"ref":target},"text":"Look here","side":side}})
}

fn item(layout: &LayoutState, name: &str) -> Item {
    let handle = layout.handle(&id(name)).expect("drawn");
    let mut items = layout.items().into_iter();
    items.find(|item| item.handle == handle).expect("item")
}

/// The rectangle behind an arrow's label or a callout's words, in a diagram at rest.
fn words(layout: &LayoutState, name: &str) -> Rect {
    let item = item(layout, name);
    let mut rects = item.primitives.iter().rev().filter_map(|prim| match prim {
        Prim::Rect { rect, .. } => Some(*rect),
        _ => None,
    });
    rects.next().expect("words")
}

/// Fails if any of `labels` lies on one of `boxes` or on another label.
fn assert_apart(layout: &LayoutState, labels: &[&str], boxes: &[&str], case: &str) {
    for (index, label) in labels.iter().enumerate() {
        let rect = words(layout, label);
        for name in boxes {
            assert!(
                !rect.intersects(bounds(layout, name)),
                "{case}: {label} on {name}"
            );
        }
        for other in &labels[..index] {
            assert!(
                !rect.intersects(words(layout, other)),
                "{case}: {label} on {other}"
            );
        }
    }
}

#[test]
fn long_labels_on_arrows_from_one_box_keep_apart() {
    for surface in [OVERLAY, INLINE] {
        for title in [None, Some("Billing")] {
            let put = json!([
                {"diagram":{"id":"d","box":[0,0,900,500],"title":title}},
                node("a", Some("d")),
                node("b", Some("d")),
                node("c", Some("d")),
                arrow("a", "b", LONG),
                arrow("a", "c", LONG),
            ]);
            let mut scene = scene(surface);
            let before = LayoutState::new(&scene);
            let after = prepared_with(
                &mut scene,
                &mut GlobalBudget::default(),
                &before,
                json!({"id":"fan","put":put}),
                surface,
                &mut WideMeasure,
            )
            .after;
            let case = format!("{surface:?} {title:?}");
            assert_apart(&after, &["ab", "ac"], &["a", "b", "c"], &case);
        }
    }
}

#[test]
fn a_label_that_would_hide_its_short_arrow_goes_beside_it() {
    let put = vec![
        node("a", None),
        node("b", None),
        arrow("a", "b", "precipitation"),
    ];
    let after = &draw(OVERLAY, &[put])[0];
    let label = words(after, "ab");
    let Prim::Line { points, .. } = &item(after, "ab").primitives[0] else {
        panic!("line");
    };
    let middle = points[8];
    assert!(!label.intersects(Rect::centered(middle, Vec2::new(2.0, 2.0))));
    assert!(
        (label.center() - middle).y.abs() < 24.0,
        "{label:?} is far from {middle:?}"
    );
}

#[test]
fn a_label_added_later_finds_a_free_place_and_moves_nothing_drawn() {
    for surface in [OVERLAY, INLINE] {
        let boxes = ["a", "b", "c"];
        let mut first: Vec<_> = boxes.iter().map(|name| node(name, None)).collect();
        first.push(arrow("a", "b", "when paid"));
        let steps = [
            first,
            vec![arrow("a", "c", LONG)],
            vec![arrow("c", "b", LONG)],
        ];
        let drawn = draw(surface, &steps);
        let case = format!("{surface:?}");
        assert_apart(&drawn[2], &["ab", "ac", "cb"], &boxes, &case);
        for pair in drawn.windows(2) {
            assert_eq!(words(&pair[0], "ab"), words(&pair[1], "ab"), "{case}");
            for name in boxes {
                assert_eq!(
                    bounds(&pair[0], name),
                    bounds(&pair[1], name),
                    "{case}: {name}"
                );
            }
        }
        assert_eq!(words(&drawn[1], "ac"), words(&drawn[2], "ac"), "{case}");
    }
}

#[test]
fn callouts_take_a_free_side_and_stay_when_another_comes() {
    for side in [None, Some("right"), Some("bottom")] {
        let boxes = ["a", "b"];
        let mut first: Vec<_> = boxes.iter().map(|name| node(name, None)).collect();
        first.extend([callout("one", "a", side), arrow("a", "b", "when paid")]);
        let steps = [
            first,
            vec![callout("two", "a", side), callout("three", "b", side)],
        ];
        let drawn = draw(OVERLAY, &steps);
        let case = format!("{side:?}");
        assert_apart(&drawn[1], &["ab", "one", "two", "three"], &boxes, &case);
        assert_eq!(words(&drawn[0], "one"), words(&drawn[1], "one"), "{case}");
    }
}

#[test]
fn a_callout_that_only_fits_on_its_named_side_is_still_drawn() {
    let put = vec![
        json!({"callout":{"id":"c","target":[40,60],"side":"left","text":"X"}}),
        json!({"anim":{"target":"c","track":"x","ease":"linear","keys":[[0,0],[100,19920],[200,0]]}}),
    ];
    let left = words(&draw(OVERLAY, &[put])[0], "c");
    assert_eq!(left.origin.x, 0.0, "pushed inside the canvas");
}

#[test]
fn an_arrow_added_later_never_moves_the_label_of_one_that_goes_around_a_box() {
    let places = [
        ("a", "A", [-152, 144]),
        ("b", "B", [152, 74]),
        ("m", "123456789012345", [0, 4]),
        ("c", "C", [-280, -117]),
        ("d", "D", [280, -187]),
    ];
    let mut boxes = Vec::new();
    for (name, label, _) in places {
        boxes.push(json!({"node":{"id":name,"label":label}}));
    }
    for (name, _, by) in places {
        boxes.push(json!({"anim":{"target":name,"track":"pos","keys":[[0,by]]}}));
    }
    let steps = [
        boxes,
        vec![arrow("a", "b", "x")],
        vec![arrow("c", "d", "y")],
    ];
    let drawn = draw(OVERLAY, &steps);
    assert_eq!(words(&drawn[1], "ab"), words(&drawn[2], "ab"));
    assert_apart(
        &drawn[2],
        &["ab", "cd"],
        &["a", "b", "m", "c", "d"],
        "later",
    );
}

#[test]
fn a_callout_in_a_group_keeps_off_a_shape_of_its_step_in_either_order() {
    let group = json!({"diagram":{"id":"g","title":"Group"}});
    let note = json!({"callout":{"id":"c","in":"g","target":[100,100],"text":"X"}});
    let shape = json!({"shape":{"id":"s","in":"g","kind":"rect","box":[130,50,65,50]}});
    for put in [
        vec![group.clone(), note.clone(), shape.clone()],
        vec![group, shape, note],
    ] {
        let after = &draw(OVERLAY, &[put])[0];
        assert!(!words(after, "c").intersects(item(after, "s").bounds));
    }
}

#[test]
fn a_step_that_only_fits_with_its_callout_beside_the_old_target_is_still_drawn() {
    let steps = [
        json!({"id":"one","put":[{"text":{"id":"t","at":[20,80],"align":"left","text":"X"}}]}),
        json!({
            "id":"two",
            "put":[
                {"callout":{"id":"c","target":{"ref":"t"},"side":"right","text":"X"}},
                {"anim":{"target":"c","track":"x","ease":"linear","keys":[[0,0],[100,19800],[200,0]]}},
            ],
            "set":[{"target":"t","text":"abcdefghijklmnopqrstuvwxy"}],
        }),
    ];
    let drawn = draw_steps(OVERLAY, steps);
    assert_eq!(words(&drawn[1], "c").max().x, 100.0);
}

#[test]
fn a_step_whose_arrow_only_fits_once_it_goes_around_a_box_is_still_drawn() {
    let at =
        |name: &str, by: [i32; 2]| json!({"anim":{"target":name,"track":"pos","keys":[[0,by]]}});
    let steps = [
        vec![
            node("a", None),
            node("b", None),
            at("a", [-400, 364]),
            at("b", [-192, 294]),
            json!({"diagram":{"id":"g","box":[84,19942,200,58]}}),
            node("m", Some("g")),
        ],
        vec![
            arrow("a", "b", "x"),
            json!({"edge":{"id":"zz","from":"a","to":"b"}}),
            json!({"anim":{"target":"zz","track":"y","keys":[[0,19580]]}}),
        ],
    ];
    draw(OVERLAY, &steps);
}
