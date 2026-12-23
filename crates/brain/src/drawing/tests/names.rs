use super::*;
use crate::context::Geometry;
use kumochi_scene::Op;
use kumochi_scene::record::{NodeShape, Surface};

fn named(name: &str, surface: Surface) -> String {
    serde_json::json!({"begin":{"scene":name,"surface":surface,"others":"keep","alt":"test"}})
        .to_string()
}

fn mark(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","put":[{{"highlight":{{"id":"{id}","target":{{"box":[10,20,30,40]}},"style":"box"}}}}]}}"#
    )
}

#[test]
fn anonymous_changes_in_distinct_calls_are_not_retransmissions() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let node = r#"{"put":[{"diagram":{"id":"d"}},{"node":{"id":"a","in":"d","label":"A"}}]}"#;
    let first = store.run(
        &mut drawing,
        call(1, "first", args("scene", &[node.into()])),
    );
    assert!(first.calls[0].complete());

    for (id, colour, revision) in [
        ("red", "red", 2),
        ("blue", "blue", 3),
        ("red-again", "red", 4),
    ] {
        let change = serde_json::json!({"set":[{"target":"a","color":colour}]}).to_string();
        let out = store.run(&mut drawing, call(1, id, args("scene", &[change])));
        assert!(out.calls[0].complete());
        assert_eq!(
            store.scenes[0].log.len(),
            revision,
            "{id} writes a new step"
        );
    }
    let replay = r#"{"set":[{"target":"a","color":"red"}]}"#;
    assert!(
        drawing
            .handle(call(1, "red-again", args("scene", &[replay.into()])))
            .is_err()
    );
    assert_eq!(store.scenes[0].log.len(), 4);
}

#[test]
fn a_new_call_can_put_anonymous_edges_back_after_removal() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let nodes = r#"{"id":"nodes","put":[{"diagram":{"id":"d"}},{"node":{"id":"a","in":"d","label":"A"}},{"node":{"id":"b","in":"d","label":"B"}}]}"#;
    store.run(
        &mut drawing,
        call(1, "nodes", args("scene", &[nodes.into()])),
    );
    let put = r#"{"put":[{"edge":{"from":"a","to":"b"}}]}"#;
    let add = |drawing: &mut Drawing, store: &mut Store, id| {
        let out = store.run(drawing, call(1, id, args("scene", &[put.into()])));
        out.effects
            .into_iter()
            .find_map(|effect| {
                let Effect::Data(DataToShell::SceneStepCommit { step, .. }) = effect else {
                    return None;
                };
                let Some(kumochi_scene::Op::Edge(edge)) = step.put.first() else {
                    return None;
                };
                Some(edge.id.clone())
            })
            .expect("the call committed the edge")
    };
    let first = add(&mut drawing, &mut store, "first");
    let remove = serde_json::json!({"remove":[first.as_str()]}).to_string();
    let result = store.run(&mut drawing, call(1, "remove", args("scene", &[remove])));
    assert!(result.calls[0].complete());
    let second = add(&mut drawing, &mut store, "second");
    assert_ne!(
        first, second,
        "a removed generated object id stays reserved"
    );
    assert_eq!(store.scenes[0].log.len(), 4);
}

#[test]
fn the_result_names_anonymous_steps_by_position() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let first = r#"{"put":[{"diagram":{"id":"d"}},{"node":{"id":"a","in":"d","label":"A"}}]}"#;
    let second = r#"{"put":[{"edge":{"from":"a","to":"missing"}}]}"#;
    let out = store.run(
        &mut drawing,
        call(1, "draw", args("scene", &[first.into(), second.into()])),
    );
    let text = out.calls[0].tool_text();
    assert!(text.starts_with(
        "drawn: [step 1 of this call]; stopped: step 2 of this call: put[0].edge.to: scene.UnknownRef"
    ), "{text}");
    assert!(!text.contains("auto-"));
}

#[test]
fn a_screen_name_does_not_change_an_overlay_draw_live_or_cleared() {
    for cleared in [false, true] {
        for screen_name in ["unrelated", "guessed"] {
            let mut drawing = Drawing::default();
            drawing.canvas(RunId(1), Ok(Geometry::FIXTURE), None);
            let mut store = Store::default();
            let screen = envelope(&named(screen_name, Surface::Screen), &[mark("mark")]);
            let screen = store.run(&mut drawing, call(1, "screen", screen));
            assert!(screen.calls[0].complete());
            if cleared {
                store.run(
                    &mut drawing,
                    Input::Clear {
                        scenes: vec![SceneId(1)],
                    },
                );
            }

            let overlay = args("guessed", &[text("card", "label")]);
            let overlay = store.run(&mut drawing, call(1, "overlay", overlay));
            assert_eq!(
                overlay.calls[0].tool_text(),
                "drawn: [card]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked",
                "screen name {screen_name}, cleared {cleared}"
            );
            assert_eq!(
                trace(&overlay),
                [
                    "lookup",
                    "write step 1",
                    "begin 2",
                    "step 2#0",
                    "end 2 true"
                ]
            );
            assert_eq!(store.scenes[0].header.begin.surface, Surface::Screen);
            assert_eq!(store.scenes[0].log.len(), 1);
            assert_eq!(store.scenes[1].header.begin.surface, Surface::Overlay);
            assert_eq!(store.scenes[1].log.len(), 1);

            let continued = store.run(
                &mut drawing,
                call(1, "more-overlay", args("guessed", &[text("next", "extra")])),
            );
            assert_eq!(
                continued.calls[0].tool_text(),
                "drawn: [next]; complete: drawn lists step ids, not object ids; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked"
            );
            assert_eq!(
                trace(&continued),
                ["write step 2", "step 2#1", "end 2 true"]
            );
            if !cleared {
                let more = envelope(&named(screen_name, Surface::Screen), &[mark("next-mark")]);
                let continued = store.run(&mut drawing, call(1, "more-screen", more));
                assert!(continued.calls[0].complete());
                assert_eq!(
                    trace(&continued),
                    ["write step 2", "step 1#1", "end 1 true"]
                );
            }
        }
    }
}

#[test]
fn pending_names_join_only_the_same_surfaces_first_write() {
    for (winner, other) in [
        (Surface::Overlay, Surface::Screen),
        (Surface::Screen, Surface::Overlay),
    ] {
        let mut drawing = Drawing::default();
        drawing.canvas(RunId(1), Ok(Geometry::FIXTURE), None);
        let mut store = Store::default();
        let mut first = drawing
            .handle(streamed("first", 0, &named("shared", winner)))
            .expect("first begin");
        let same = drawing
            .handle(streamed("same", 0, &named("shared", winner)))
            .expect("second begin before the first lookup has returned");
        assert!(sent(&same).is_none(), "one store request at a time");
        merge(&mut first, same);
        let begins = store.settle(&mut drawing, first);
        assert_eq!(begins.calls.len(), 0);
        let other_begin = store.run(&mut drawing, streamed("other", 0, &named("shared", other)));
        assert_eq!(other_begin.calls.len(), 0);
        let record = |surface, id| {
            step(&if surface == Surface::Screen {
                mark(id)
            } else {
                text(id, id)
            })
        };

        let first = drawing
            .handle(streamed("first", 1, &record(winner, "a")))
            .expect("first step");
        let queued = drawing
            .handle(streamed("other", 1, &record(other, "b")))
            .expect("other step while the first is held");
        assert_eq!(queued.effects.len(), 0);
        let out = store.settle(&mut drawing, first);
        assert!(
            out.calls.is_empty(),
            "neither call is refused: {:?}",
            out.calls
        );
        assert_eq!(
            trace(&out),
            [
                "write step 1",
                "begin 1",
                "step 1#0",
                "write step 1",
                "begin 2",
                "step 2#0"
            ]
        );
        let same = store.run(&mut drawing, streamed("same", 1, &record(winner, "c")));
        assert_eq!(trace(&same), ["write step 2", "step 1#1"]);
        assert_eq!(store.scenes[0].header.begin.surface, winner);
        assert_eq!(store.scenes[0].log.len(), 2);
        assert_eq!(store.scenes[1].header.begin.surface, other);
        assert_eq!(store.scenes[1].log.len(), 1);
    }
}

#[test]
fn a_recorded_call_naming_a_shape_the_format_lacks_is_drawn_with_a_plain_box() {
    for recorded in [
        include_str!("../../../fixtures/responses/draw_water_cycle_cloud_1.json"),
        include_str!("../../../fixtures/responses/draw_water_cycle_cloud_2.json"),
    ] {
        let mut drawing = Drawing::default();
        let mut store = Store::default();
        let out = store.run(&mut drawing, call(1, "c", recorded.into()));
        assert!(out.calls[0].complete());
        let shape = |name: &str| {
            store.scenes[0].log.iter().find_map(|event| match event {
                SceneEvent::Step { step, .. } => step.put.iter().find_map(|op| match op {
                    Op::Node(node) if node.id.as_str() == name => Some(node.shape),
                    _ => None,
                }),
                SceneEvent::Stop(_) => None,
            })
        };
        assert_eq!(shape("cloud"), Some(NodeShape::Box));
        assert_eq!(shape("ocean"), Some(NodeShape::Cylinder));
    }
}

#[test]
fn an_animation_of_something_never_drawn_is_left_out_of_a_new_step() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let anim = |target: &str| serde_json::json!({"anim":{"target":target,"track":"x","keys":[[0,0],[400,9]]}});
    let shape = serde_json::json!({"shape":{"id":"home","kind":"rect","box":[0,0,80,40]}});
    let step = |put: serde_json::Value| serde_json::json!({"put":put}).to_string();
    let first = step(serde_json::json!([anim("ghost"), shape, anim("home")]));
    let second = step(serde_json::json!([anim("home"), anim("ghost")]));
    let out = store.run(
        &mut drawing,
        call(1, "draw", args("scene", &[first, second])),
    );
    assert!(out.calls[0].complete(), "{}", out.calls[0].tool_text());
    let kept: Vec<usize> = out
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Data(DataToShell::SceneStepCommit { step, .. }) => Some(step.put.len()),
            _ => None,
        })
        .collect();
    assert_eq!(kept, [2, 1]);

    let broken = step(serde_json::json!([
        anim("ghost"),
        {"arrow":{"id":"go","from":{"ref":"home"},"to":{"ref":"missing"}}}
    ]));
    let out = store.run(&mut drawing, call(1, "again", args("scene", &[broken])));
    let text = out.calls[0].tool_text();
    assert!(
        text.contains("put[0].anim.target: scene.UnknownRef"),
        "{text}"
    );
}

#[test]
fn a_dropped_animation_never_hides_why_a_step_is_refused() {
    let step = |put: &[serde_json::Value]| serde_json::json!({"put":put}).to_string();
    let anim = |target: &str| serde_json::json!({"anim":{"target":target,"track":"x","keys":[[0,0],[400,9]]}});
    let shape = |id: &str| serde_json::json!({"shape":{"id":id,"kind":"rect","box":[0,0,80,40]}});
    let lost = serde_json::json!({"arrow":{"id":"go","from":[0,0],"to":{"ref":"missing"}}});
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let first = [
        step(&[shape("home"), shape("gone")]),
        r#"{"remove":["gone"]}"#.to_owned(),
    ];
    let out = store.run(&mut drawing, call(1, "first", args("s1", &first)));
    assert!(out.calls[0].complete());
    let mut refused = |drawing: &mut Drawing, name: &str, input: Vec<u8>| {
        let shown = drawing.scenes.len();
        let out = store.run(drawing, call(1, name, input));
        let text = out.calls[0].tool_text();
        assert!(
            text.contains("put[0].anim.target: scene.UnknownRef"),
            "{name}: {text}"
        );
        assert_eq!(drawing.scenes.len(), shown, "{name} keeps every drawing");
    };
    refused(
        &mut drawing,
        "nothing else to draw",
        replacement_args("s2", &[step(&[anim("ghost")])]),
    );
    refused(
        &mut drawing,
        "drawn once and removed",
        args("s1", &[step(&[anim("gone"), shape("new")])]),
    );

    let mut drawing = Drawing::default();
    let mut store = Store::default();
    four(&mut store, &mut drawing);
    let mut run = |name: &str, put: &[serde_json::Value]| {
        let input = replacement_args(name, &[step(put)]);
        let out = store.run(&mut drawing, call(2, name, input));
        (out.calls[0].complete(), out.calls[0].tool_text())
    };
    let (complete, text) = run("s5", &[anim("ghost"), lost]);
    assert!(!complete);
    assert!(
        text.contains("put[0].anim.target: scene.UnknownRef"),
        "{text}"
    );
    let (complete, text) = run("s6", &[anim("ghost"), shape("home")]);
    assert!(complete, "{text}");
}
