use super::*;
use crate::drawing::LocateJob;

fn mark(bounds: [u32; 4], text: Option<&str>) -> Input {
    let mut target = json!({"box":bounds});
    if let Some(text) = text {
        target["text"] = json!(text);
    }
    let put = json!({"put":[{"highlight":{"id":"number","target":target}}]});
    screen_call(1, "one", &screen_begin("card", ""), &[put.to_string()])
}

fn job(out: &Output) -> Option<LocateJob> {
    out.effects.iter().find_map(|effect| match effect {
        Effect::LocateMarks(job) => Some(job.clone()),
        _ => None,
    })
}

fn shown(out: &Output) -> [f32; 4] {
    out.effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Data(DataToShell::SceneStepCommit { step, .. }) => Some(boxes(step)[0]),
            _ => None,
        })
        .expect("a mark reached the shell")
}

#[tokio::test]
async fn no_text_or_unavailable_recognition_preserves_the_model_box() {
    for text in [None, Some("private-marker")] {
        let mut drawing = told(Ok(Geometry::FIXTURE));
        let mut store = Store::default();
        let mut out = store.run(&mut drawing, mark([21, 34, 55, 8], text));
        assert_eq!(job(&out).is_some(), text.is_some());
        if let Some(job) = job(&out) {
            assert!(!format!("{job:?}").contains("private-marker"));
            out = store.run(&mut drawing, job.resolve(None).await);
        }
        assert_eq!(shown(&out), [21.0, 34.0, 55.0, 8.0]);
        assert_eq!(boxes(&stored_step(&store, 0, 0)), [PLACEHOLDER_BOX]);
    }
}

#[test]
fn replay_keeps_the_label_but_not_the_named_words_or_their_box() {
    let step = json!({"put":[{"callout":{"id":"note","text":"keep","target":{"box":[1,2,3,4],"text":"private-marker"}}}]});
    let stored = |begin: &str| {
        let args = String::from_utf8(envelope(begin, &[step.to_string()])).unwrap();
        let stored = arguments(&stored_item(draw_item(&args)));
        assert!(!stored.to_string().contains("private-marker"));
        stored
    };
    let named = stored(&screen_begin("card", ""));
    let label = &named["records"][1]["step"]["put"][0]["callout"];
    assert_eq!(label["text"], "keep");
    assert_eq!(label["target"], json!({"box":PLACEHOLDER_BOX}));
    assert_eq!(stored(&begin("card", "marks")), json!({"records":[]}));
}

#[test]
fn disabling_local_recognition_skips_the_wait_even_for_a_named_mark() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    drawing.tuning.mark_text = std::time::Duration::ZERO;
    let out = Store::default().run(&mut drawing, mark([12, 3, 4, 5], Some("4172")));
    assert!(job(&out).is_none());
    assert_eq!(shown(&out), [12., 3., 4., 5.]);
}

#[tokio::test]
async fn later_steps_and_the_end_of_the_reply_wait_for_a_named_mark() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    store.run(&mut drawing, streamed("one", 0, &screen_begin("card", "")));
    let first = step(
        r#"{"id":"one","put":[{"highlight":{"id":"a","target":{"box":[1,2,3,4],"text":"word"}}}]}"#,
    );
    let held = store.run(&mut drawing, streamed("one", 1, &first));
    let locate = job(&held).unwrap();
    assert!(drawing.pending_for(RunId(1)));
    let next = step(r#"{"id":"two","put":[{"highlight":{"id":"b","target":{"box":[5,6,7,8]}}}]}"#);
    let queued = store.run(&mut drawing, streamed("one", 2, &next));
    drawing.close_reply_text(held_key());
    assert!(queued.effects.is_empty() && store.scenes.is_empty());
    let out = store.run(&mut drawing, locate.resolve(None).await);
    let order: Vec<_> = out
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Data(DataToShell::SceneStepCommit { step, .. }) => Some(Some(boxes(step)[0])),
            Effect::DrawingReplyText {
                end: crate::drawing::TextEnd::Closed,
                ..
            } => Some(None),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        [Some([1., 2., 3., 4.]), Some([5., 6., 7., 8.]), None]
    );
    assert!(!drawing.pending_for(RunId(1)));
}

#[tokio::test]
async fn withdrawing_the_screen_prevents_a_late_match_from_drawing() {
    let mut drawing = told(Ok(Geometry::FIXTURE));
    let mut store = Store::default();
    let out = store.run(&mut drawing, mark([1, 2, 3, 4], Some("word")));
    let job = job(&out).unwrap();
    let ended = store.run(&mut drawing, Input::ScreenOff);
    assert_eq!(ended.calls[0].error, Some(CallError::ScreenOff));
    assert!(drawing.handle(job.resolve(None).await).is_err());
    assert!(drawing.settled() && store.scenes.is_empty());
}

#[tokio::test]
#[ignore = "needs installed system text recognition; cargo test -p kumochi-brain --lib native_named_marks -- --ignored --nocapture"]
async fn native_named_marks_land_on_the_digits_not_their_label() {
    use crate::screen::ocr::tests::synthetic;
    let card = &synthetic(include_bytes!("../../../screen/ocr/card.jpg"), 700);
    let shifted = &synthetic(include_bytes!("../../../screen/ocr/card.jpg"), 1300);
    let sentence = &synthetic(include_bytes!("../../../screen/ocr/sentence.jpg"), 700);
    let mut geometry = Geometry::FIXTURE;
    geometry.picture = [1113, 720];
    geometry.display.size = [3456, 2234];
    geometry.display.dpi = 192;
    let mut misses = 0;
    for (image, wrong, [x, y, w, h]) in [
        (card, [229, 148, 62, 12], [1078., 469., 51., 17.]),
        (card, [342, 153, 20, 8], [1078., 469., 51., 17.]),
        (shifted, [532, 153, 20, 8], [1678., 469., 51., 17.]),
        (shifted, [559, 151, 29, 9], [1678., 469., 51., 17.]),
        (card, [322, 149, 16, 9], [1078., 469., 51., 17.]),
        (card, [327, 148, 41, 11], [1078., 469., 51., 17.]),
        (shifted, [558, 151, 34, 10], [1678., 469., 51., 17.]),
        (sentence, [266, 146, 21, 10], [922., 459., 79., 27.]),
        (card, [340, 148, 26, 10], [1078., 469., 51., 17.]),
        (shifted, [545, 148, 22, 10], [1678., 469., 51., 17.]),
        (sentence, [291, 146, 27, 10], [922., 459., 79., 27.]),
        (sentence, [307, 149, 27, 10], [922., 459., 79., 27.]),
    ] {
        let input = mark(wrong, None);
        let mut drawing = told(Ok(geometry));
        let mut store = Store::default();
        let start = std::time::Instant::now();
        let original = shown(&store.run(&mut drawing, input));
        let unnamed = start.elapsed();
        let mut drawing = told(Ok(geometry));
        let mut store = Store::default();
        let input = mark(wrong, Some("4172"));
        let start = std::time::Instant::now();
        let out = store.run(&mut drawing, input);
        let found = job(&out).unwrap().resolve(Some(image.mark_image())).await;
        let out = store.run(&mut drawing, found);
        let [left, top, width, height] = shown(&out);
        let cx = (left + width / 2.) * 3456. / 1113.;
        let cy = (top + height / 2.) * 2234. / 720.;
        let hit = (x..=x + w).contains(&cx)
            && (y..=y + h).contains(&cy)
            && width * 3456. / 1113. <= 2. * w
            && height * 2234. / 720. <= 2. * h;
        eprintln!(
            "hit={hit} unnamed={unnamed:?} args-to-commit={:?}",
            start.elapsed()
        );
        misses += usize::from(!hit);
        assert_ne!(original, [left, top, width, height]);
        assert_eq!(boxes(&stored_step(&store, 0, 0)), [PLACEHOLDER_BOX]);
    }
    assert_eq!(misses, 0);
    for text in ["The", "missing"] {
        let mut drawing = told(Ok(geometry));
        let mut store = Store::default();
        let out = store.run(&mut drawing, mark([229, 148, 62, 12], Some(text)));
        let result = job(&out).unwrap().resolve(Some(card.mark_image())).await;
        assert_eq!(
            shown(&store.run(&mut drawing, result)),
            [229., 148., 62., 12.]
        );
    }
}
