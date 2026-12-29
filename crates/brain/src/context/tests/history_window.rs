use super::*;

#[test]
fn twenty_short_exchanges_stay_in_the_question_before_a_summary_is_due() {
    let mut world = world("short-history");
    let run = snapshot(Origin::Kumo, None);
    let main = world.main;
    for n in 0..20 {
        world.run(Some(main), &format!("{n:040}"), Some(&"b".repeat(120)));
    }
    assert!(world.compact(&run, main, compact::COMPACT_AT).is_none());
    let turn = world.run(Some(main), "what was the first number?", None);
    let built = world.build(&run, turn, Supplied::default(), BOUND).unwrap();
    assert_eq!(built.request.input[0], message(Role::User, &"0".repeat(40)));
    assert_eq!(built.request.input.len(), 41);
    assert!(!built.left_out);
}

#[test]
fn a_native_round_fills_only_its_own_connections_window_and_never_enters_the_summary() {
    let mut world = world("native-history");
    let (main, first) = first_round(&mut world);
    world.store.end_run(main, first, &[], RunEnd::Done).unwrap();
    world.runs(main, 7, 4);
    let mut run = snapshot(Origin::Kumo, None);
    let job = world.compact(&run, main, 100).unwrap();
    assert_eq!(
        job.built.request.input,
        [
            message(Role::User, "ask"),
            message(Role::Assistant, "Looking."),
            message(Role::Developer, WRITE_NOW),
        ]
    );
    run.connection = ConnectionTag(8);
    assert!(world.compact(&run, main, 100).is_none());
}

#[test]
fn summary_sizing_counts_the_replayed_draw_result_without_its_live_screen_hint() {
    let mut world = world("history-screen");
    let main = world.main;
    let first = world.start("mark");
    let route = Route::chatgpt(7);
    let draw = json!({
        "type": "function_call", "id": "fc_d", "call_id": "d", "name": "draw",
        "arguments": r#"{"records":[]}"#,
    });
    let changed = crate::drawing::tests::screen::CHANGED;
    let result = crate::dispatch::ToolOutput::Text(format!("drawn: []; stopped: {changed}"));
    world
        .store
        .append_round(
            (main, first),
            route,
            None,
            &[Opaque::new(draw.to_string().into_bytes()).unwrap()],
            &[(call("d"), result)],
        )
        .unwrap();
    world.store.end_run(main, first, &[], RunEnd::Done).unwrap();
    let (_, next) = world.run(Some(main), "next", None);
    let run = snapshot(Origin::Kumo, None);
    let picture = PictureRecipient {
        route,
        model: run.choice.as_ref().unwrap().model.clone(),
    };
    let reader = Connection::open(world.scratch.db()).unwrap();
    let built = build(
        Snapshot::begin(&reader).unwrap(),
        &run,
        Turn {
            thread: main,
            run: next,
            local_time: TIME,
            picture: Some(&picture),
            key_results: &[],
        },
        Supplied::default(),
        BOUND,
    )
    .unwrap();
    let (_, replay) = built.request.input.split_last().unwrap();
    assert!(
        matches!(replay.last(), Some(InputItem::FunctionOutput { output, .. })
        if output == "drawn: []; stopped: surface: drawing.ScreenChanged")
    );
    let tokens = u64::try_from(replay.iter().map(item_bytes).sum::<usize>().div_ceil(4)).unwrap();
    world.runs(main, 6, 4);
    let read = Snapshot::begin(&reader).unwrap();
    let job = |limit| compaction(&read, &run, main, limit, Some(&picture)).unwrap();
    assert!(job(tokens).is_none());
    assert!(job(tokens - 1).is_some());
}

#[test]
fn replay_and_summary_meet_at_the_same_escaped_byte() {
    for (extra, over) in [("", false), ("x", true)] {
        let mut world = world("history-cut");
        let main = world.main;
        let run = snapshot(Origin::Kumo, None);
        let first = format!("{}{extra}", "\"".repeat(47_967));
        world.run(Some(main), &first, None);
        world.runs(main, 7, 10_000);
        let job = world.compact(&run, main, compact::COMPACT_AT);
        assert_eq!(job.is_some(), over);
        let turn = world.run(Some(main), "next", None);
        let built = world.build(&run, turn, Supplied::default(), BOUND).unwrap();
        assert_eq!(built.left_out, over);
        assert_eq!(built.request.input.len(), if over { 15 } else { 16 });
        assert_eq!(
            built.request.input.contains(&message(Role::User, &first)),
            !over
        );
        if let Some(job) = job {
            assert_eq!(job.built.request.input[0], message(Role::User, &first));
            let supplied = Supplied {
                summary: Some(Summary {
                    first: job.covers.0,
                    last: job.covers.1,
                    text: "saved".into(),
                }),
                ..Supplied::default()
            };
            let covered = world.build(&run, turn, supplied, BOUND).unwrap();
            assert!(!covered.left_out);
            assert_eq!(covered.request.input[1..], built.request.input);
        }
    }
}

#[test]
fn long_exchanges_are_summarized_in_batches_not_after_every_answer() {
    assert_eq!(summaries(40_000), [10, 12, 14, 16, 18, 20]);
    assert_eq!(summaries(50_000), (9..=20).collect::<Vec<_>>());
}

fn summaries(bytes: usize) -> Vec<usize> {
    let mut world = world("long-history");
    let main = world.main;
    let run = snapshot(Origin::Kumo, None);
    let mut requests = Vec::new();
    for n in 1..=20 {
        world.runs(main, 1, bytes / 2);
        if let Some(job) = world.compact(&run, main, compact::COMPACT_AT) {
            requests.push(n);
            assert!(
                world
                    .store
                    .store_summary(main, job.generation, job.covers, "previous", None)
                    .unwrap()
            );
        }
    }
    requests
}
