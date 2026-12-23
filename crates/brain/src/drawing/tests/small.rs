use super::*;
use crate::{
    context::ConnectionTag,
    drawing::{RedrawPolicy, small::SmallError},
};

const LOCAL: ConnectionTag = ConnectionTag(7);
const PARK: &str =
    r#"{"alt":"Park map","links":[{"from":"Park","to":"Zoo"},{"from":"Park","to":"Lake"}]}"#;
const TEA: &str = r#"{"alt":"Making tea","links":[{"from":"Water","to":"Kettle"}]}"#;
const RAIN: &str = r#"{"alt":"How rain forms","links":[{"from":"Cloud","to":"Drops"}]}"#;
const REDRAW_PARK: &str =
    r#"{"alt":"Park without Zoo","redraw":true,"links":[{"from":"Park","to":"Lake"}]}"#;

#[test]
fn small_call_carriers_do_not_format_arguments() {
    let marker = "zqxlocaldrawprivacysentinel";
    let bytes = marker.as_bytes().to_vec();
    for shown in [
        format!("{:?}", crate::dispatch::CallInput::SmallDraw(&bytes)),
        format!("{:?}", crate::dispatch::DrawAction::Small(bytes.clone())),
        format!("{:?}", local(1, marker, Vec::new(), marker)),
    ] {
        crate::test_support::assert_no_preview(&shown, marker);
        assert!(!shown.contains(format!("{bytes:?}").trim_matches(['[', ']'])));
    }
}

fn local(run: u64, id: &str, targets: Vec<super::super::PrivateScene>, args: &str) -> Input {
    Input::SmallCall {
        thread: THREAD,
        build: build(run),
        call: CallId::new(id).expect("short fixture id"),
        targets,
        args: args.as_bytes().to_vec(),
    }
}

fn build(run: u64) -> crate::coordinator::BuildKey {
    crate::coordinator::BuildKey {
        run: RunId(run),
        round: 1,
        attempt: run,
    }
}

#[test]
fn a_compact_write_cannot_release_an_unpainted_cloud_redraw() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    store.run(
        &mut drawing,
        call(1, "old", args("old", &[text("old", "Old")])),
    );
    let begin = r#"{"begin":{"v":1,"scene":"new","surface":"overlay","alt":""}}"#;
    let step =
        r#"{"step":{"id":"new","put":[{"shape":{"id":"new","kind":"rect","box":[0,0,9,9]}}]}}"#;
    for (index, record) in [(0, begin), (1, step), (2, r#"{"end":{}}"#)] {
        let out = drawing
            .handle_with(streamed("new", index, record), RedrawPolicy::AfterPaint)
            .expect("cloud redraw record");
        store.settle(&mut drawing, out);
    }
    store.run(&mut drawing, closed(1));
    let visible = |store: &Store| {
        store
            .visible()
            .into_iter()
            .map(|scene| scene.scene)
            .collect::<Vec<_>>()
    };
    assert_eq!(visible(&store), [SceneId(1), SceneId(2)]);

    drawing.local_author(RunId(2), LOCAL);
    let draw = store.run(&mut drawing, local(2, "compact", vec![], TEA));
    assert_eq!(draw.calls[0].drawn, [wire("small-4")]);
    assert_eq!(visible(&store), [SceneId(1), SceneId(2), SceneId(3)]);
    assert_eq!(store.cleared, []);

    store.run(
        &mut drawing,
        Input::StepShown {
            run: RunId(1),
            scene: SceneId(2),
            index: 0,
        },
    );
    assert_eq!(visible(&store), [SceneId(2), SceneId(3)]);
    assert_eq!(store.cleared, [SceneId(1)]);
}

#[test]
fn only_the_compact_successors_first_paint_retires_the_original() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    store.run(&mut drawing, local(1, "park", vec![], PARK));
    let targets = drawing.small_targets(THREAD, LOCAL);
    let redraw = store.run(&mut drawing, local(1, "redraw", targets, REDRAW_PARK));
    assert_eq!(redraw.calls[0].drawn, [wire("small-4")]);
    assert_eq!(store.visible().len(), 2);
    assert_eq!(store.cleared, []);
    store.run(
        &mut drawing,
        Input::StepReady {
            run: RunId(1),
            scene: SceneId(2),
            index: 0,
        },
    );
    store.run(&mut drawing, closed(1));
    drawing.local_author(RunId(2), LOCAL);
    let targets = drawing.small_targets(THREAD, LOCAL);
    store.run(&mut drawing, local(2, "tea", targets, TEA));
    assert_eq!(store.visible().len(), 3);
    assert_eq!(store.cleared, []);

    store.run(
        &mut drawing,
        Input::StepShown {
            run: RunId(2),
            scene: SceneId(3),
            index: 0,
        },
    );
    assert_eq!(store.cleared, []);
    store.run(
        &mut drawing,
        Input::StepShown {
            run: RunId(1),
            scene: SceneId(2),
            index: 0,
        },
    );
    assert_eq!(store.cleared, [SceneId(1)]);
    assert_eq!(
        store
            .visible()
            .into_iter()
            .map(|scene| scene.scene)
            .collect::<Vec<_>>(),
        [SceneId(2), SceneId(3)]
    );
}

fn park_and_redraw(original: &str) -> (Drawing, Store) {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    store.run(&mut drawing, local(1, "park", vec![], original));
    store.run(
        &mut drawing,
        Input::StepShown {
            run: RunId(1),
            scene: SceneId(1),
            index: 0,
        },
    );
    store.run(&mut drawing, closed(1));
    drawing.local_author(RunId(2), LOCAL);
    let targets = drawing.small_targets(THREAD, LOCAL);
    let out = store.run(&mut drawing, local(2, "redraw", targets, REDRAW_PARK));
    assert_eq!(out.calls[0].scene, Some(SceneId(2)));
    assert_eq!(store.visible().len(), 2);
    (drawing, store)
}

#[test]
fn a_later_full_write_cannot_retire_the_original_of_a_compact_redraw() {
    let (mut drawing, mut store) = park_and_redraw(PARK);
    store.run(&mut drawing, closed(2));
    let full = store.run(
        &mut drawing,
        call(3, "full", replacement_args("full", &[text("box", "next")])),
    );
    assert_eq!(full.calls[0].scene, Some(SceneId(3)), "{:?}", full.calls);
    assert_eq!(
        store
            .visible()
            .into_iter()
            .map(|scene| scene.scene)
            .collect::<Vec<_>>(),
        [SceneId(1), SceneId(3)]
    );
    assert_eq!(store.cleared, [SceneId(2)]);
}

#[test]
fn a_compact_redraw_preserves_its_original_on_stop_refusal_or_disconnect() {
    for (input, count) in [
        (
            Input::StopScenes {
                run: RunId(2),
                cuts: SceneCuts::new(Vec::new()).expect("no cut needed for the original"),
            },
            1,
        ),
        (Input::SceneFailed { scene: SceneId(2) }, 1),
        (Input::RedrawDisconnected, 2),
    ] {
        let (mut drawing, mut store) = park_and_redraw(PARK);
        store.run(&mut drawing, input);
        store.run(
            &mut drawing,
            Input::StepShown {
                run: RunId(2),
                scene: SceneId(2),
                index: 0,
            },
        );
        let visible = store.visible();
        assert_eq!(visible.len(), count);
        assert_eq!(visible[0].scene, SceneId(1));
    }
}

#[test]
fn a_compact_redraw_never_retires_an_original_that_was_edited_or_changed_authors() {
    for authorship_only in [false, true] {
        let (mut drawing, mut store) = park_and_redraw(PARK);
        if authorship_only {
            drawing.scenes[0].author = crate::drawing::Author::Kept;
        } else {
            store.run(&mut drawing, closed(2));
            drawing.local_author(RunId(3), LOCAL);
            let args = r#"{"alt":"Add a sign to Zoo","links":[{"from":"Zoo","to":"Sign"}]}"#;
            let targets = drawing.small_targets(THREAD, LOCAL);
            let addition = store.run(&mut drawing, local(3, "edit", targets, args));
            assert_eq!(addition.calls[0].scene, Some(SceneId(1)));
        }
        store.run(
            &mut drawing,
            Input::StepShown {
                run: RunId(2),
                scene: SceneId(2),
                index: 0,
            },
        );
        assert_eq!(store.cleared, []);
        assert_eq!(store.visible().len(), 2);
    }
}

#[test]
fn a_compact_redraw_never_retires_an_original_cut_after_it_was_captured() {
    let staged = r#"{"alt":"Park","links":[{"from":"Park","to":"Zoo"},{"from":"Park","to":"Lake","stage":2}]}"#;
    let (mut drawing, mut store) = park_and_redraw(staged);
    let scene = SceneId(1);
    let visible = ["small-1", "small-2", "small-3"]
        .into_iter()
        .map(|id| handle(&drawing, 1, id))
        .collect();
    store.run(
        &mut drawing,
        Input::StopScenes {
            run: RunId(3),
            cuts: SceneCuts::new(vec![SceneCut {
                scene,
                cut: cut(1, visible),
            }])
            .expect("one cut"),
        },
    );
    let original = &drawing.scenes[0].state;
    assert_eq!((original.revision(), original.cut_revision()), (2, 2));
    store.run(
        &mut drawing,
        Input::StepShown {
            run: RunId(2),
            scene: SceneId(2),
            index: 0,
        },
    );
    assert_eq!(store.cleared, []);
    assert_eq!(store.visible().len(), 2);
}

#[test]
fn compact_redraw_refuses_no_room_and_detail_loss_without_touching_the_drawing() {
    for detail in [false, true] {
        let mut drawing = Drawing::default();
        let mut store = Store::default();
        drawing.local_author(RunId(1), LOCAL);
        if detail {
            let step = r#"{"id":"s1","put":[{"node":{"id":"park","label":"Park","sub":"Open"}},{"node":{"id":"zoo","label":"Zoo"}},{"edge":{"id":"link","from":"park","to":"zoo"}}]}"#;
            store.run(
                &mut drawing,
                call(1, "detailed", args("detailed", &[step.into()])),
            );
        } else {
            store.run(&mut drawing, local(1, "park", vec![], PARK));
            for name in ["cloud-one", "cloud-two", "cloud-three"] {
                store.run(
                    &mut drawing,
                    call(2, name, args(name, &[text("box", name)])),
                );
            }
        }
        let before = store.visible();
        assert_eq!(before.len(), if detail { 1 } else { 4 });
        drawing.local_author(RunId(3), LOCAL);
        let targets = drawing.small_targets(THREAD, LOCAL);
        let out = store.run(&mut drawing, local(3, "redraw", targets, REDRAW_PARK));
        let reason = if detail {
            SmallError::Details
        } else {
            SmallError::RedrawRoom
        };
        assert_eq!(out.calls[0].error, Some(reason.call_error()));
        assert_eq!(store.visible(), before);
        assert_eq!(store.cleared, []);
    }
}

#[test]
fn a_redraw_with_all_new_names_needs_a_single_eligible_original() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    store.run(&mut drawing, local(1, "park", vec![], PARK));
    let targets = drawing.small_targets(THREAD, LOCAL);
    store.run(&mut drawing, local(1, "tea", targets, TEA));
    let redraw = r#"{"alt":"Rain","redraw":true,"links":[{"from":"Cloud","to":"Drops"}]}"#;
    let both = drawing.small_targets(THREAD, LOCAL);
    let denied = store.run(&mut drawing, local(1, "ambiguous", both, redraw));
    assert_eq!(denied.calls[0].error, Some(SmallError::Target.call_error()));
    assert_eq!(store.visible().len(), 2);
    store.run(
        &mut drawing,
        Input::ClearScenes {
            scenes: vec![SceneId(2)],
        },
    );
    let single = drawing.small_targets(THREAD, LOCAL);
    let accepted = store.run(&mut drawing, local(1, "replace", single, redraw));
    assert_eq!(accepted.calls[0].scene, Some(SceneId(3)));
    assert_eq!(store.visible().len(), 2);
    assert_eq!(store.cleared, [SceneId(2)]);
}

#[test]
fn local_create_and_add_work_but_omitting_a_box_or_edge_does_not_remove_it() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);

    let created = store.run(&mut drawing, local(1, "draw-0", Vec::new(), PARK));
    assert_eq!(
        trace(&created),
        [
            "lookup",
            "write step 1",
            "begin 1",
            "step 1#0",
            "end 1 true"
        ]
    );
    assert_eq!(created.calls[0].drawn, [wire("small-6")]);
    let zoo = handle(&drawing, 1, "small-2");
    let original = store.visible();

    for (call, arguments) in [
        (
            "arrow",
            r#"{"alt":"Park and Lake","links":[{"from":"Park","to":"Lake"},{"from":"Zoo"}]}"#,
        ),
        (
            "box",
            r#"{"alt":"Park and Lake","redraw":false,"links":[{"from":"Park","to":"Lake"}]}"#,
        ),
    ] {
        let targets = drawing.small_targets(THREAD, LOCAL);
        let out = store.run(&mut drawing, local(1, call, targets, arguments));
        assert_eq!(trace(&out), Vec::<String>::new());
        assert_eq!(
            out.calls[0].tool_text(),
            "drawn: []; Links already shown. Nothing changed."
        );
        assert_eq!(store.visible(), original);
    }

    store.run(&mut drawing, closed(1));
    drawing.local_author(RunId(2), LOCAL);
    let targets = drawing.small_targets(THREAD, LOCAL);
    let addition =
        r#"{"alt":"Add Bay","links":[{"from":"Park","to":"Lake"},{"from":"Lake","to":"Bay"}]}"#;
    let added = store.run(&mut drawing, local(2, "draw-1", targets.clone(), addition));
    assert_eq!(trace(&added), ["write step 2", "step 1#1", "end 1 true"]);
    assert_eq!(added.calls[0].drawn, [wire("small-9")]);
    assert_eq!(handle(&drawing, 1, "small-2"), zoo);
    let visible = store.visible();
    let [SceneEvent::Step { step, .. }] = &visible[0].log[1..] else {
        panic!("added step");
    };
    let [kumochi_scene::Op::Node(bay), kumochi_scene::Op::Edge(arrow)] = step.put.as_ref() else {
        panic!("one new box and arrow");
    };
    assert_eq!(
        (bay.label.as_str(), arrow.from.as_str(), arrow.to.as_str()),
        ("Bay", "small-4", "small-7")
    );
    assert_eq!(store.cleared, []);

    let stale = store.run(&mut drawing, local(2, "draw-2", targets, addition));
    assert_eq!(trace(&stale), Vec::<String>::new());
    assert_eq!(
        stale.calls[0].tool_text(),
        "drawn: []; stopped: The diagram changed while this request was running."
    );
    let current = drawing.small_targets(THREAD, LOCAL);
    let duplicate = store.run(&mut drawing, local(2, "draw-3", current, addition));
    assert_eq!(trace(&duplicate), Vec::<String>::new());
    assert_eq!(
        duplicate.calls[0].tool_text(),
        "drawn: []; Links already shown. Nothing changed."
    );
}

#[test]
fn new_links_choose_a_new_diagram_or_the_one_with_the_named_boxes() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);

    let draws = [
        ("tea", TEA, Some(SceneId(1))),
        (
            "cup",
            r#"{"alt":"A cup","links":[{"from":"Cup"}]}"#,
            Some(SceneId(1)),
        ),
        ("rain", RAIN, Some(SceneId(2))),
        (
            "rain-river",
            r#"{"alt":"Water flows","links":[{"from":"Drops","to":"River"}]}"#,
            Some(SceneId(2)),
        ),
        (
            "one-match",
            r#"{"alt":"Drink water","links":[{"from":"Water","to":"Kettle"},{"from":"Kettle","to":"Pour"}]}"#,
            Some(SceneId(1)),
        ),
    ];
    for (id, args, scene) in draws {
        let targets = drawing.small_targets(THREAD, LOCAL);
        let out = store.run(&mut drawing, local(1, id, targets, args));
        assert_eq!(out.calls[0].error, None, "{id}");
        assert_eq!(out.calls[0].scene, scene, "{id}");
    }
    let visible = store.visible();
    assert_eq!(visible.len(), 2);
    assert_eq!(visible[0].log.len(), 3);
    assert_eq!(visible[1].log.len(), 2);
    assert_eq!(store.cleared, []);
}

#[test]
fn a_link_clash_names_only_matched_boxes_from_the_same_local_server() {
    const OTHER: &str = "zqxforeignlocalname";
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    let tea = store.run(&mut drawing, local(1, "tea", Vec::new(), TEA));
    assert_eq!(tea.calls[0].scene, Some(SceneId(1)));
    let rain = br#"{"records":[{"begin":{"scene":"rain","surface":"overlay","alt":"Rain","others":"keep"}},{"step":{"id":"start","put":[{"node":{"id":"cloud","label":"Cloud"}},{"node":{"id":"water","label":"Water"}}]}},{"end":{}}]}"#;
    let rain = store.run(&mut drawing, call(1, "rain", rain.to_vec()));
    assert_eq!(rain.calls[0].scene, Some(SceneId(2)));
    store.run(&mut drawing, closed(1));
    drawing.local_author(RunId(2), ConnectionTag(8));
    let foreign = format!(r#"{{"alt":"Other server","links":[{{"from":"{OTHER}"}}]}}"#);
    let out = store.run(&mut drawing, local(2, "foreign", Vec::new(), &foreign));
    assert_eq!(out.calls[0].error, None);
    store.run(&mut drawing, closed(2));
    drawing.local_author(RunId(3), LOCAL);
    let before = store.visible();

    let split = format!(
        r#"{{"alt":"Crossed links","links":[{{"from":"Kettle","to":"Cloud"}},{{"from":"{OTHER}","to":"New"}}]}}"#
    );
    for (id, args, labels) in [
        ("split", split.as_str(), r#"["Cloud","Kettle"]"#),
        (
            "tie",
            r#"{"alt":"A tie","links":[{"from":"Water","to":"Mist"}]}"#,
            r#"["Water"]"#,
        ),
    ] {
        let targets = drawing.small_targets(THREAD, LOCAL);
        let out = store.run(&mut drawing, local(3, id, targets, args));
        assert_eq!(trace(&out), Vec::<String>::new());
        let end = &out.calls[0];
        assert_eq!(
            end.tool_text(),
            format!("drawn: []; stopped: These box names do not identify one diagram: {labels}.")
        );
        for name in ["Kettle", "Cloud", "Water", OTHER] {
            crate::test_support::assert_no_preview(&format!("{end:?}"), name);
            if let Some(error) = &end.error {
                crate::test_support::assert_no_preview(&error.to_string(), name);
            }
        }
        assert_eq!(store.visible(), before);
    }
    assert_eq!(store.cleared, []);

    let targets = drawing.small_targets(THREAD, LOCAL);
    let args = r#"{"alt":"Rain and water","links":[{"from":"Cloud","to":"Water"}]}"#;
    let unique = store.run(&mut drawing, local(3, "unique", targets, args));
    assert_eq!(unique.calls[0].error, None);
    assert_eq!(unique.calls[0].scene, Some(SceneId(2)));
}

#[test]
fn link_selection_uses_the_current_name_of_a_relabeled_box() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    let full = br#"{"records":[{"begin":{"scene":"rain","surface":"overlay","alt":"Rain","others":"keep"}},{"step":{"id":"start","put":[{"node":{"id":"cloud","label":"Mist"}}]}},{"step":{"id":"rename","set":[{"target":"cloud","label":"Cloud"}]}},{"end":{}}]}"#;
    let out = store.run(&mut drawing, call(1, "rename", full.to_vec()));
    assert_eq!(out.calls[0].error, None);
    let targets = drawing.small_targets(THREAD, LOCAL);
    let before = store.visible();

    let cloud = r#"{"alt":"Rain","links":[{"from":"Cloud","to":"Drops"}]}"#;
    let out = store.run(&mut drawing, local(1, "current", targets.clone(), cloud));
    assert_eq!(trace(&out), Vec::<String>::new());
    assert_eq!(
        out.calls[0].tool_text(),
        "drawn: []; stopped: This drawing can't take additional boxes or links."
    );
    assert_eq!(store.visible(), before);

    let mist = r#"{"alt":"Mist","links":[{"from":"Mist","to":"Ground"}]}"#;
    let out = store.run(&mut drawing, local(1, "former", targets, mist));
    assert_eq!(out.calls[0].error, None);
    assert_eq!(out.calls[0].scene, Some(SceneId(2)));
}

#[test]
fn a_compact_drawing_after_stop_waits_for_the_earlier_cut_to_be_saved() {
    let (mut drawing, mut store, pending) = compact_behind_cut();
    assert!(drawing.pending_for(RunId(2)));
    let busy = drawing
        .handle(local(2, "tea", drawing.small_targets(THREAD, LOCAL), TEA))
        .expect("later call");
    assert_eq!(busy.calls.len(), 1);
    assert!(busy.calls[0].compact_busy());
    drawing.hold_reply_text(build(2), "after the drawing");
    let settled = store.settle(&mut drawing, pending);
    assert_eq!(
        trace(&settled),
        [
            "write cut 1@2:1",
            "cut 1@2:1",
            "lookup",
            "write step 1",
            "begin 2",
            "step 2#0",
            "end 2 true"
        ]
    );
    assert_eq!(settled.calls[0].scene, Some(SceneId(2)));
    assert_eq!(settled.calls[0].error, None);
    let commit = settled.effects.iter().position(|effect| {
        matches!(
            effect,
            Effect::Data(DataToShell::SceneStepCommit {
                scene: SceneId(2),
                ..
            })
        )
    });
    let text = settled.effects.iter().position(|effect| {
        matches!(effect, Effect::DrawingReplyText { key, text, .. }
            if *key == build(2) && text.as_str() == "after the drawing")
    });
    assert!(commit.unwrap() < text.unwrap());
}

#[test]
fn closing_the_run_drops_its_waiting_compact_drawing() {
    let (mut drawing, mut store, pending) = compact_behind_cut();
    let cancelled = drawing
        .handle(Input::RunClosed {
            run: RunId(2),
            loss: Loss::Drop,
        })
        .expect("close the waiting run");
    assert_eq!(cancelled.calls[0].error, Some(CallError::Interrupted));
    assert!(!drawing.pending_for(RunId(2)));
    let settled = store.settle(&mut drawing, pending);
    assert_eq!(trace(&settled), ["write cut 1@2:1", "cut 1@2:1"]);
    assert_eq!(store.visible().len(), 1);
}

#[test]
fn a_waiting_compact_call_does_not_retarget_after_a_drawing_leaves() {
    let (mut drawing, mut store, mut pending) = compact_behind_cut();
    let removed = drawing
        .handle(Input::SceneFailed { scene: SceneId(1) })
        .expect("the old scene left");
    merge(&mut pending, removed);
    let settled = store.settle(&mut drawing, pending);
    assert_eq!(settled.calls.len(), 1);
    assert_eq!(settled.calls[0].scene, None);
    assert_eq!(
        settled.calls[0].error,
        Some(super::super::small::SmallError::StaleTarget.call_error())
    );
    assert_eq!(store.visible(), []);
}

#[test]
fn withdrawing_only_the_owning_build_drops_its_waiting_compact_drawing() {
    let (mut drawing, mut store, pending) = compact_behind_cut();
    let owning = build(2);
    let other = crate::coordinator::BuildKey {
        attempt: 3,
        ..owning
    };
    assert_eq!(drawing.withdraw_small(other), None);
    assert!(drawing.pending_for(RunId(2)));
    assert_eq!(
        drawing.withdraw_small(owning),
        Some(CallId::new("rain").unwrap())
    );
    assert!(!drawing.pending_for(RunId(2)));
    let settled = store.settle(&mut drawing, pending);
    assert_eq!(trace(&settled), ["write cut 1@2:1", "cut 1@2:1"]);
    assert_eq!(store.visible().len(), 1);
}

fn compact_behind_cut() -> (Drawing, Store, Output) {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    let staged = r#"{"alt":"Park","links":[{"from":"Park","to":"Zoo","stage":1},{"from":"Zoo","to":"Lake","stage":2}]}"#;
    let original = store.run(&mut drawing, local(1, "park", Vec::new(), staged));
    assert_eq!(original.calls[0].scene, Some(SceneId(1)));
    let shown = ["small-1", "small-2", "small-3"]
        .map(|id| handle(&drawing, 1, id))
        .to_vec();
    let pending = drawing.handle(stop(1, 1, cut(1, shown))).expect("Stop");
    assert_eq!(trace(&pending), ["write cut 1@2:1"]);
    assert!(drawing.cut_pending());

    drawing.local_author(RunId(2), LOCAL);
    let targets = drawing.small_targets(THREAD, LOCAL);
    let next = drawing
        .handle(local(2, "rain", targets, RAIN))
        .expect("next drawing");
    assert_eq!(trace(&next), Vec::<String>::new());
    assert_eq!(
        next.calls.len(),
        0,
        "the new drawing waits without refusing"
    );
    (drawing, store, pending)
}

#[test]
fn a_local_creation_at_full_capacity_does_not_evict_another_servers_diagram() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    for run in 1..=4 {
        let tag = ConnectionTag(run);
        drawing.local_author(RunId(run), tag);
        store.run(&mut drawing, local(run, "draw-0", Vec::new(), PARK));
        store.run(&mut drawing, closed(run));
    }
    let before = store.visible();
    assert_eq!(before.len(), 4);
    drawing.local_author(RunId(5), LOCAL);
    let out = store.run(&mut drawing, local(5, "draw-0", Vec::new(), PARK));
    assert_eq!(trace(&out), ["lookup"]);
    assert_eq!(out.calls[0].scene, None);
    assert!(matches!(
        &out.calls[0].error,
        Some(CallError::Step(step)) if step.code == ErrorCode::OverBudget(Budget::VisibleScenes)
    ));
    let message = out.calls[0].tool_text();
    assert!(message.contains("Ask the user to close a drawing to make room."));
    assert!(!message.contains("call draw again"));
    assert_eq!(store.visible(), before);
    assert_eq!(store.cleared, []);
}

#[test]
fn a_compact_call_cannot_select_another_threads_diagram_from_the_same_server() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let other = ThreadId(THREAD.0 + 1);
    drawing.local_author(RunId(1), LOCAL);
    let mut input = local(1, "park", Vec::new(), PARK);
    let Input::SmallCall { thread, .. } = &mut input else {
        unreachable!()
    };
    *thread = other;
    assert_eq!(
        store.run(&mut drawing, input).calls[0].scene,
        Some(SceneId(1))
    );
    assert_eq!(drawing.small_targets(other, LOCAL).len(), 1);
    assert_eq!(drawing.small_targets(THREAD, LOCAL), []);
    let before = store.visible();
    let targets = drawing.small_targets(other, LOCAL);
    drawing.local_author(RunId(2), LOCAL);
    let out = store.run(&mut drawing, local(2, "forged", targets, PARK));
    assert_eq!(out.calls.len(), 1);
    assert_eq!(out.calls[0].scene, None);
    assert_eq!(
        out.calls[0].error,
        Some(super::super::small::SmallError::StaleTarget.call_error())
    );
    assert_eq!(store.visible(), before);
}

#[test]
fn the_shared_object_limit_never_clears_hidden_drawings_for_a_compact_call() {
    let mut scenes: Vec<StoredScene> = (1..=3).map(wide).collect();
    scenes[2].log.truncate(1);
    for scene in &mut scenes {
        scene.public = false;
        scene.cloud = false;
    }
    let (mut drawing, skipped) = Drawing::recover(scenes.clone());
    assert_eq!(skipped, []);
    assert_eq!(drawing.global.usage().objects, 1_500);
    let mut store = Store {
        scenes,
        ..Store::default()
    };
    let before = store.visible();
    drawing.local_author(RunId(1), LOCAL);
    let out = store.run(&mut drawing, local(1, "park", Vec::new(), PARK));
    assert_eq!(trace(&out), ["lookup"]);
    assert!(matches!(
        &out.calls[0].error,
        Some(CallError::Step(step)) if step.code == ErrorCode::OverBudget(Budget::LiveObjects)
    ));
    assert_eq!(store.visible(), before);
    assert_eq!(store.cleared, []);
}
