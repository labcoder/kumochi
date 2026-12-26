use super::*;
use crate::{context::ConnectionTag, drawing::RedrawPolicy};

const LOCAL: ConnectionTag = ConnectionTag(7);
const PARK: &str =
    r#"{"alt":"Park map","links":[{"from":"Park","to":"Zoo"},{"from":"Park","to":"Lake"}]}"#;
const TEA: &str = r#"{"alt":"Making tea","links":[{"from":"Water","to":"Kettle"}]}"#;
const RAIN: &str = r#"{"alt":"How rain forms","links":[{"from":"Cloud","to":"Drops"}]}"#;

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
fn local_create_and_add_work_but_neither_zoo_removal_can_change_the_diagram() {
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
            r#"{"alt":"Remove the Zoo arrow","redraw":true,"links":[{"from":"Park","to":"Lake"},{"from":"Zoo"}]}"#,
        ),
        (
            "box",
            r#"{"alt":"Remove Zoo","redraw":true,"links":[{"from":"Park","to":"Lake"}]}"#,
        ),
    ] {
        let targets = drawing.small_targets(THREAD, LOCAL);
        let out = store.run(&mut drawing, local(1, call, targets, arguments));
        assert_eq!(trace(&out), Vec::<String>::new());
        assert_eq!(
            out.calls[0].tool_text(),
            "drawn: []; stopped: Redraw is not available.; This tool cannot remove existing boxes or arrows."
        );
        assert_eq!(store.visible(), original);
    }

    let targets = drawing.small_targets(THREAD, LOCAL);
    let addition =
        r#"{"alt":"Add Bay","links":[{"from":"Park","to":"Lake"},{"from":"Lake","to":"Bay"}]}"#;
    let added = store.run(&mut drawing, local(1, "draw-1", targets.clone(), addition));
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

    let stale = store.run(&mut drawing, local(1, "draw-2", targets, addition));
    assert_eq!(trace(&stale), Vec::<String>::new());
    assert_eq!(
        stale.calls[0].tool_text(),
        "drawn: []; stopped: The diagram changed while this request was running.; This tool cannot remove existing boxes or arrows."
    );
    let current = drawing.small_targets(THREAD, LOCAL);
    let duplicate = store.run(&mut drawing, local(1, "draw-3", current, addition));
    assert_eq!(trace(&duplicate), Vec::<String>::new());
    assert_eq!(
        duplicate.calls[0].tool_text(),
        "drawn: []; Links already shown. Nothing changed.; This tool cannot remove existing boxes or arrows."
    );
}

#[test]
fn a_refused_edit_counts_as_no_drawing_until_the_turn_draws_something() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    store.run(&mut drawing, local(1, "park", vec![], PARK));
    store.run(&mut drawing, closed(1));
    let original = store.visible();

    let edit = RunId(2);
    drawing.local_author(edit, LOCAL);
    let targets = drawing.small_targets(THREAD, LOCAL);
    assert_eq!(targets.len(), 1);
    let remove = r#"{"alt":"Remove the Zoo arrow","redraw":true,"links":[{"from":"Park","to":"Lake"},{"from":"Zoo"}]}"#;
    let refused = store.run(&mut drawing, local(edit.0, "edit", targets.clone(), remove));
    assert_eq!(
        refused.calls[0].tool_text(),
        "drawn: []; stopped: Redraw is not available.; This tool cannot remove existing boxes or arrows."
    );
    assert_eq!(store.visible(), original);
    assert!(drawing.drew_nothing(edit));

    let drew = store.run(&mut drawing, local(edit.0, "new", targets, TEA));
    assert_eq!(drew.calls[0].drawn, [wire("small-4")]);
    assert_eq!(store.visible().len(), 2);
    assert!(!drawing.drew_nothing(edit));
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
    drawing.local_author(RunId(2), ConnectionTag(8));
    let foreign = format!(r#"{{"alt":"Other server","links":[{{"from":"{OTHER}"}}]}}"#);
    let out = store.run(&mut drawing, local(2, "foreign", Vec::new(), &foreign));
    assert_eq!(out.calls[0].error, None);
    store.run(&mut drawing, closed(2));
    drawing.local_author(RunId(3), LOCAL);
    let tea = store.run(&mut drawing, local(3, "tea", Vec::new(), TEA));
    assert_eq!(tea.calls[0].scene, Some(SceneId(2)));
    let rain = br#"{"records":[{"begin":{"scene":"rain","surface":"overlay","alt":"Rain","others":"keep"}},{"step":{"id":"start","put":[{"node":{"id":"cloud","label":"Cloud"}},{"node":{"id":"water","label":"Water"}}]}},{"end":{}}]}"#;
    let rain = store.run(&mut drawing, call(3, "rain", rain.to_vec()));
    assert_eq!(rain.calls[0].scene, Some(SceneId(3)));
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
            format!(
                "drawn: []; stopped: These box names do not identify one diagram: {labels}.; This tool cannot remove existing boxes or arrows."
            )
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
    assert_eq!(unique.calls[0].scene, Some(SceneId(3)));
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
        "drawn: []; stopped: This drawing can't take additional boxes or links.; This tool cannot remove existing boxes or arrows."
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
    let later = drawing
        .handle(local(2, "tea", drawing.small_targets(THREAD, LOCAL), TEA))
        .expect("later call");
    assert_eq!(later.calls, []);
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
            "lookup",
            "write step 1",
            "begin 3",
            "step 3#0",
            "end 2 true",
            "end 3 true"
        ]
    );
    assert_eq!(settled.calls[0].scene, Some(SceneId(2)));
    assert_eq!(settled.calls[0].error, None);
    assert_eq!(settled.calls[1].scene, Some(SceneId(3)));
    assert_eq!(settled.calls[1].error, None);
    let commit = settled.effects.iter().position(|effect| {
        matches!(
            effect,
            Effect::Data(DataToShell::SceneStepCommit {
                scene: SceneId(3),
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

const POUR: &str = r#"{"alt":"Pouring tea","links":[{"from":"Kettle","to":"Mug","stage":2}]}"#;
const MARK: &str = r#"{"alt":"A sun","shapes":[{"kind":"circle","color":"orange"}]}"#;

/// Sends one round's calls before the store answers any of them, each with the targets the round's
/// request captured.
fn round(drawing: &mut Drawing, run: u64, calls: &[(&str, &str)]) -> Output {
    let targets = drawing.small_targets(THREAD, LOCAL);
    let mut all = Output::default();
    for (id, args) in calls {
        let out = drawing
            .handle(local(run, id, targets.clone(), args))
            .expect("a call of this round");
        merge(&mut all, out);
    }
    all
}

/// Each result's call, scene and error, in the order they went.
fn results(out: &Output) -> Vec<(&str, Option<SceneId>, Option<CallError>)> {
    out.calls
        .iter()
        .map(|end| (end.call.as_str(), end.scene, end.error.clone()))
        .collect()
}

#[test]
fn calls_of_one_round_draw_in_order_and_may_add_to_an_earlier_ones_drawing() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    let calls = [
        ("mark", MARK),
        ("tea", TEA),
        ("pour", POUR),
        ("bad", r#"{"alt":"Bad","links":[]}"#),
        ("rain", RAIN),
    ];
    let sent = round(&mut drawing, 1, &calls);
    assert_eq!(trace(&sent), ["lookup"]);
    assert_eq!(results(&sent), []);
    let settled = store.settle(&mut drawing, sent);
    let empty = super::super::small::SmallError::Empty.call_error();
    let mut ended = results(&settled);
    ended.sort_by_key(|(id, ..)| calls.iter().position(|(sent, _)| sent == id));
    assert_eq!(
        ended,
        [
            ("mark", Some(SceneId(1)), None),
            ("tea", Some(SceneId(2)), None),
            ("pour", Some(SceneId(2)), None),
            ("bad", None, Some(empty)),
            ("rain", Some(SceneId(3)), None),
        ]
    );
    let steps: Vec<_> = trace(&settled)
        .into_iter()
        .filter(|line| line.starts_with("step"))
        .collect();
    assert_eq!(steps, ["step 1#0", "step 2#0", "step 2#1", "step 3#0"]);
}

#[test]
fn a_waiting_call_is_stale_once_more_than_its_rounds_steps_changed_a_drawing() {
    let stale = || Some(super::super::small::SmallError::StaleTarget.call_error());
    for (gone, first) in [(1, None), (2, Some(CallError::Failed))] {
        let mut drawing = Drawing::default();
        let mut store = Store::default();
        drawing.local_author(RunId(1), LOCAL);
        store.run(&mut drawing, local(1, "park", Vec::new(), PARK));
        store.run(&mut drawing, closed(1));
        drawing.local_author(RunId(2), LOCAL);
        let mut out = round(&mut drawing, 2, &[("tea", TEA), ("pour", POUR)]);
        // A clear owed once the first call's step is in the store keeps the second one waiting.
        for clears in [0, 1] {
            assert_eq!(trace(&drawing.clears_pending(clears)), Vec::<String>::new());
            let (serial, write) = sent(&out).expect("the first call's write");
            let reply = Ok(store.answer(&write));
            out = drawing
                .handle(Input::Written { serial, reply })
                .expect("the pending write");
        }
        let left = drawing
            .handle(Input::SceneFailed {
                scene: SceneId(gone),
            })
            .expect("a drawing left");
        merge(&mut out, left);
        let settled = store.settle(&mut drawing, out);
        let mut ended = results(&settled);
        ended.sort_by_key(|(id, ..)| *id);
        assert_eq!(
            ended,
            [("pour", None, stale()), ("tea", Some(SceneId(2)), first)],
            "drawing {gone} left"
        );
    }
}

#[test]
fn closing_or_withdrawing_a_round_drops_every_waiting_call() {
    let calls = [("tea", TEA), ("pour", POUR), ("rain", RAIN)];
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    let mut sent = round(&mut drawing, 1, &calls);
    let stopped = drawing
        .handle(Input::RunClosed {
            run: RunId(1),
            loss: Loss::Drop,
        })
        .expect("Stop");
    merge(&mut sent, stopped);
    assert_eq!(
        results(&sent),
        calls.map(|(id, _)| (id, None, Some(CallError::Interrupted)))
    );
    let settled = store.settle(&mut drawing, sent);
    assert_eq!(trace(&settled), ["lookup"]);
    assert_eq!(store.visible(), []);

    drawing.local_author(RunId(2), LOCAL);
    let sent = round(&mut drawing, 2, &calls);
    for waiting in ["pour", "rain"] {
        assert_eq!(
            drawing.withdraw_small(build(2)),
            Some(CallId::new(waiting).unwrap())
        );
    }
    assert_eq!(drawing.withdraw_small(build(2)), None);
    let settled = store.settle(&mut drawing, sent);
    assert_eq!(results(&settled), [("tea", Some(SceneId(1)), None)]);
}

#[test]
fn a_round_holds_no_more_waiting_calls_than_the_run_may_make() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.tuning.calls = 2;
    drawing.local_author(RunId(1), LOCAL);
    let sent = round(
        &mut drawing,
        1,
        &[("tea", TEA), ("pour", POUR), ("rain", RAIN)],
    );
    assert_eq!(results(&sent), [("rain", None, Some(CallError::Exhausted))]);
    let settled = store.settle(&mut drawing, sent);
    assert_eq!(settled.calls.len(), 3);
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

#[test]
fn a_later_call_goes_on_with_the_stages_of_this_answers_drawing() {
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    store.run(&mut drawing, local(1, "one", Vec::new(), TEA));

    let mut call = |run, id: &str, args: &str| {
        let targets = drawing.small_targets(THREAD, LOCAL);
        let out = store.run(&mut drawing, local(run, id, targets, args));
        let error = out.calls[0].error.clone();
        (trace(&out), out.calls[0].scene, error)
    };
    let (steps, scene, error) = call(
        1,
        "two",
        r#"{"alt":"More","links":[{"from":"Kettle","to":"Pour","stage":2},{"from":"Pour","to":"Mug","stage":3}]}"#,
    );
    assert_eq!(error, None);
    assert_eq!(scene, Some(SceneId(1)));
    assert_eq!(
        steps,
        [
            "write step 2",
            "step 1#1",
            "write step 3",
            "step 1#2",
            "end 1 true"
        ]
    );

    let refused = Some(super::super::small::SmallError::Stage.call_error());
    for (id, args) in [
        (
            "skips",
            r#"{"alt":"Skips","links":[{"from":"Pour","to":"Cup","stage":4},{"from":"Cup","to":"Sip","stage":6}]}"#,
        ),
        (
            "falls",
            r#"{"alt":"Falls","links":[{"from":"Pour","to":"Cup","stage":4},{"from":"Cup","to":"Sip"}]}"#,
        ),
        (
            "new",
            r#"{"alt":"New","links":[{"from":"Moon","to":"Tide","stage":2}]}"#,
        ),
    ] {
        assert_eq!(
            call(1, id, args),
            (Vec::new(), None, refused.clone()),
            "{id}"
        );
    }
}

#[test]
fn marks_on_one_spot_are_refused_until_the_model_has_read_so_once_an_answer() {
    const SEAL: &str = r#"{"alt":"Seal","shapes":[{"kind":"circle"},{"kind":"circle"}]}"#;
    let mut drawing = Drawing::default();
    let mut store = Store::default();
    let mut call = |run, round, attempt, id| {
        drawing.local_author(RunId(run), LOCAL);
        let mut input = local(run, id, drawing.small_targets(THREAD, LOCAL), SEAL);
        let Input::SmallCall { build, .. } = &mut input else {
            unreachable!()
        };
        (build.round, build.attempt) = (round, attempt);
        let out = store.run(&mut drawing, input);
        (out.calls[0].drawn.len(), out.calls[0].error.clone())
    };
    let refused = (
        0,
        Some(super::super::small::SmallError::SameSpot.call_error()),
    );
    assert_eq!(call(1, 1, 1, "one"), refused);
    assert_eq!(call(1, 1, 1, "beside"), refused);
    assert_eq!(call(1, 1, 2, "rebuilt"), refused);
    assert_eq!(call(1, 2, 3, "meant"), (1, None));
    assert_eq!(call(2, 1, 4, "next"), refused);
}

#[test]
fn a_later_answer_cannot_append_an_arrow_by_matching_earlier_box_names() {
    const BEFORE: &str = r#"{"alt":"Ferry diagram","links":[{"from":"Beacon","to":"Ferry"},{"from":"Ferry","to":"Wharf"},{"from":"Wharf","to":"Raft"}]}"#;
    const REPLACE: &str = r#"{"alt":"Replace one arrow","redraw":true,"links":[{"from":"Beacon","to":"Raft"},{"from":"Ferry","to":"Wharf"},{"from":"Wharf","to":"Raft"}]}"#;
    const APPEND: &str =
        r#"{"alt":"Add the new arrow instead","links":[{"from":"Beacon","to":"Raft"}]}"#;

    let mut drawing = Drawing::default();
    let mut store = Store::default();
    drawing.local_author(RunId(1), LOCAL);
    let created = store.run(&mut drawing, local(1, "diagram", vec![], BEFORE));
    assert_eq!(created.calls[0].scene, Some(SceneId(1)));
    store.run(&mut drawing, closed(1));
    let original = store.visible();
    assert_eq!(original.len(), 1);

    drawing.local_author(RunId(2), LOCAL);
    let targets = drawing.small_targets(THREAD, LOCAL);
    let replace = store.run(&mut drawing, local(2, "replace", targets.clone(), REPLACE));
    assert_eq!(replace.calls[0].drawn, []);
    assert_eq!(store.visible(), original);

    let append = store.run(&mut drawing, local(2, "append", targets, APPEND));
    assert_eq!(trace(&append), Vec::<String>::new());
    assert_eq!(append.calls[0].scene, None);
    assert_eq!(
        append.calls[0].tool_text(),
        "drawn: []; stopped: A box name matches an earlier drawing that cannot be changed. Offer a new drawing with different names, or reuse the names after the user dismisses the earlier drawing.; This tool cannot remove existing boxes or arrows."
    );
    assert_eq!(store.visible(), original);
    assert_eq!(store.cleared, []);

    let targets = drawing.small_targets(THREAD, LOCAL);
    let fresh = r#"{"alt":"A lantern","links":[{"from":"Lantern"}]}"#;
    let fresh = store.run(&mut drawing, local(2, "fresh", targets, fresh));
    assert_eq!(fresh.calls[0].scene, Some(SceneId(2)));
    let targets = drawing.small_targets(THREAD, LOCAL);
    let addition = r#"{"alt":"Lantern fuel","links":[{"from":"Lantern","to":"Fuel"}]}"#;
    let addition = store.run(&mut drawing, local(2, "fuel", targets, addition));
    assert_eq!(trace(&addition), ["write step 2", "step 2#1", "end 2 true"]);
    assert_eq!(addition.calls[0].scene, Some(SceneId(2)));
    let targets = drawing.small_targets(THREAD, LOCAL);
    let box_only = r#"{"alt":"Add a cup","links":[{"from":"Cup"}]}"#;
    let box_only = store.run(&mut drawing, local(2, "cup", targets, box_only));
    assert_eq!(trace(&box_only), ["write step 3", "step 2#2", "end 2 true"]);
    assert_eq!(box_only.calls[0].scene, Some(SceneId(2)));
    assert_eq!(store.visible()[0], original[0]);
    assert_eq!(store.cleared, []);

    store.run(&mut drawing, closed(2));
    store.run(
        &mut drawing,
        Input::Clear {
            scenes: vec![SceneId(1)],
        },
    );
    assert_eq!(store.cleared, [SceneId(1)]);
    drawing.local_author(RunId(3), LOCAL);
    let targets = drawing.small_targets(THREAD, LOCAL);
    let reuse = store.run(&mut drawing, local(3, "reuse", targets, APPEND));
    assert_eq!(reuse.calls[0].scene, Some(SceneId(3)));
    assert_eq!(store.cleared, [SceneId(1)]);
}
