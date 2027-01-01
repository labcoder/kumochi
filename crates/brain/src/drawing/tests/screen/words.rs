use super::*;
use crate::context::Jpeg;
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
    let card = include_bytes!("../../../screen/ocr/card0.jpg").as_slice();
    let shifted = include_bytes!("../../../screen/ocr/card600.jpg").as_slice();
    let sentence = include_bytes!("../../../screen/ocr/sentence.jpg").as_slice();
    let mut geometry = Geometry::FIXTURE;
    geometry.picture = [1113, 720];
    geometry.display.size = [3456, 2234];
    geometry.display.dpi = 192;
    let mut misses = 0;
    for (bytes, wrong, [x, y, w, h]) in [
        (card, [229, 148, 62, 12], [1078., 469., 51., 17.]),
        (card, [342, 153, 20, 8], [1078., 469., 51., 17.]),
        (shifted, [532, 153, 20, 8], [1678., 469., 51., 17.]),
        (shifted, [559, 151, 29, 9], [1678., 469., 51., 17.]),
        (card, [322, 149, 16, 9], [1078., 469., 51., 17.]),
        (card, [327, 148, 41, 11], [1078., 469., 51., 17.]),
        (shifted, [558, 151, 34, 10], [1678., 469., 51., 17.]),
        (sentence, [266, 146, 21, 10], [922., 459., 79., 27.]),
    ] {
        let image = Jpeg::sealed(
            zeroize::Zeroizing::new(bytes.to_vec()),
            geometry.picture,
            None,
        );
        let mut drawing = told(Ok(geometry));
        drawing.tuning.mark_text = std::time::Duration::from_millis(1000);
        let mut store = Store::default();
        let input = mark(wrong, Some("4172"));
        let start = std::time::Instant::now();
        let out = store.run(&mut drawing, input);
        let found = job(&out).unwrap().resolve(Some(image)).await;
        let out = store.run(&mut drawing, found);
        let [left, top, width, height] = shown(&out);
        let cx = (left + width / 2.) * 3456. / 1113.;
        let cy = (top + height / 2.) * 2234. / 720.;
        let hit = (x..=x + w).contains(&cx)
            && (y..=y + h).contains(&cy)
            && width * 3456. / 1113. <= 2. * w
            && height * 2234. / 720. <= 2. * h;
        eprintln!("hit={hit} args-to-commit={:?}", start.elapsed());
        misses += usize::from(!hit);
        assert_eq!(boxes(&stored_step(&store, 0, 0)), [PLACEHOLDER_BOX]);
    }
    assert_eq!(misses, 0);
}
