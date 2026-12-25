//! Screen scenes through the presenter: what is shown, what is skipped and what clears, with
//! sources the tests script.

use std::{cell::RefCell, rc::Rc, time::Instant};

use kumochi_protocol::message::{
    ControlToBrain, DataToShell, RunId, SceneHeader, SceneId, SceneSnapshotChunk,
};
use kumochi_scene::{
    Record, SceneEvent, Step,
    geom::{Rect, Vec2},
    layout::CardRect,
    parse_screen_draw_record,
    record::ScreenDisplay,
    screen,
    text::Bounded,
};

use super::super::{AdmitJob, Broken};
use super::{
    Effect, FRAME, GENERATION, LIVE, Presenter, RUN, Shaper, arrive, begin, clear_drawing,
    commit_as, controls, credit, data, described, jobs, live, logged, ms, only_admission, only_job,
    presenter, recovery, rect, scene_ids, snapshot,
};
use crate::input::TalkHeld;
use crate::platform::screen_watch::{Changed, Sources, Unstarted};

/// The newest run named when the keys came up; [`RUN`] is the hold's.
const AFTER: RunId = RunId(4);
const OTHER: RunId = RunId(6);
const MARKS: SceneId = SceneId(30);
const SECOND: SceneId = SceneId(31);
/// The display the marks' picture was taken of, which the overlay covers.
const DISPLAY: ScreenDisplay = ScreenDisplay {
    origin: [0, 0],
    size: [2560, 1440],
    dpi: 96,
};
/// The display beside it.
const ELSEWHERE: ScreenDisplay = ScreenDisplay {
    origin: [2560, 0],
    size: [2560, 1440],
    dpi: 96,
};

#[derive(Default)]
struct Log {
    starts: u32,
    stops: u32,
    bit: Option<Changed>,
    held: Option<TalkHeld>,
}

struct Scripted {
    log: Rc<RefCell<Log>>,
    starts: bool,
}

impl Sources for Scripted {
    fn start(&mut self, changed: Changed, held: TalkHeld) -> Result<(), Unstarted> {
        let mut log = self.log.borrow_mut();
        log.starts += 1;
        log.bit = Some(changed);
        log.held = Some(held);
        if self.starts {
            Ok(())
        } else {
            Err(Unstarted::NotNow)
        }
    }

    fn stop(&mut self) {
        self.log.borrow_mut().stops += 1;
    }
}

/// A live presenter whose sources start, and their log. Its overlay covers [`DISPLAY`].
fn watched() -> (Presenter, Instant, Rc<RefCell<Log>>) {
    let (mut presenter, now) = live();
    let effects = presenter.set_display(Some(DISPLAY), now);
    assert!(effects.expect("a display").is_empty());
    let log = Rc::<RefCell<Log>>::default();
    presenter.watch_sources(Box::new(Scripted {
        log: Rc::clone(&log),
        starts: true,
    }));
    (presenter, now, log)
}

/// How often the sources were started and stopped.
fn counts(log: &RefCell<Log>) -> (u32, u32) {
    let log = log.borrow();
    (log.starts, log.stops)
}

/// A source sees one of its events.
fn set(log: &RefCell<Log>) {
    log.borrow().bit.as_ref().expect("started sources").set();
}

fn screen_header() -> SceneHeader {
    header_of(DISPLAY)
}

/// The header of a screen scene whose picture was taken of `display`.
fn header_of(display: ScreenDisplay) -> SceneHeader {
    let source = br#"{"begin":{"scene":"marks","surface":"screen","alt":""}}"#;
    let Ok(Record::Begin(mut begin)) = parse_screen_draw_record(source) else {
        panic!("a screen begin record");
    };
    screen::stamp(&mut begin, [1280, 720], display).expect("stamped");
    SceneHeader {
        begin,
        layout_version: super::super::LAYOUT_VERSION,
    }
}

fn mark() -> Step {
    let source =
        br#"{"step":{"id":"s","put":[{"highlight":{"id":"h","target":{"box":[1,2,3,4]}}}]}}"#;
    let Ok(Record::Step(step)) = parse_screen_draw_record(source) else {
        panic!("a screen step record");
    };
    step
}

fn begin_frame(scene: SceneId) -> DataToShell {
    DataToShell::SceneBegin {
        scene,
        header: screen_header(),
    }
}

/// A screen scene begins whose picture is of the display beside the overlay's.
fn begin_elsewhere(scene: SceneId) -> DataToShell {
    DataToShell::SceneBegin {
        scene,
        header: header_of(ELSEWHERE),
    }
}

fn mark_frame(run: RunId, scene: SceneId) -> DataToShell {
    DataToShell::SceneStepCommit {
        run,
        scene,
        index: 0,
        step: mark(),
        speech: None,
    }
}

/// A screen scene begins and its first mark arrives, from `run`.
fn marked(presenter: &mut Presenter, run: RunId, scene: SceneId, now: Instant) -> Vec<Effect> {
    let effects = data(presenter, begin_frame(scene), now).expect("a screen scene");
    assert_eq!(controls(&effects).len(), 0);
    let effects = commit_as(presenter, run, scene, 0, mark(), now).expect("a first mark");
    assert_eq!(credit(&effects), FRAME);
    effects
}

/// A watch with its first mark shown, and the mark's preparation.
fn shown() -> (Presenter, Instant, Rc<RefCell<Log>>, Vec<Effect>) {
    let (mut presenter, now, log) = watched();
    assert!(release(&mut presenter, AFTER, now).is_empty());
    presenter.screen_run(RUN, now);
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [MARKS]);
    (presenter, now, log, effects)
}

#[test]
fn a_terminal_watch_with_no_remaining_mark_releases_the_scene_before_expiry() {
    use super::super::DismissTarget;
    use super::super::snapshot::Source;
    use crate::threads::{DrawingKey, StoredDrawing};
    use kumochi_protocol::message::ThreadId;
    use kumochi_scene::Handle;
    use kumochi_scene::deferred::Deferred;
    use std::sync::Arc;

    let (mut presenter, now, log, effects) = shown();
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared mark");
    presenter.advance(GENERATION, now).expect("activated mark");
    let now = ms(now, 2_000);
    presenter.sample_at(now).expect("sampled mark");
    let frames = presenter.frames();
    frames.borrow_mut().shown = true;
    assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
    assert_eq!(
        presenter.take_shown(GENERATION)[0]
            .expect("mark shown")
            .index,
        0
    );
    presenter.begin_painted(now);
    presenter.run_ended(RUN, now);
    let target = DismissTarget::Mark(MARKS, Handle::new(1, 0).expect("only mark"));
    assert_eq!(presenter.dismiss_targets(), [target]);
    let effects = presenter
        .dismiss_presented(target, ms(now, 100))
        .expect("dismissal");
    assert!(
        !presenter.holds_scenes(),
        "ordinary Esc must not clear a hidden terminal scene"
    );
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);

    let stored = StoredDrawing {
        key: DrawingKey {
            thread: ThreadId(1),
            scene: LIVE,
        },
        request: 1,
        source: Deferred::new(
            Source {
                scene: LIVE,
                header: super::header(),
                revision: 1,
                committed: 1,
                log: vec![SceneEvent::Step {
                    revision: 1,
                    step: Arc::new(rect("history")),
                }],
            },
            0,
        ),
    };
    let replay = recovery(
        presenter
            .show_preview(stored)
            .expect("history can now own the host"),
    );
    presenter
        .completed(replay.run(&mut Shaper), ms(now, 101))
        .expect("replayed");
    assert!(presenter.preview_shown());
}

#[test]
fn a_callout_that_sits_out_does_not_keep_a_dismissed_terminal_watch() {
    use super::super::DismissTarget;
    use kumochi_scene::Handle;

    let (mut presenter, now, log) = watched();
    assert!(release(&mut presenter, AFTER, now).is_empty());
    presenter.screen_run(RUN, now);
    data(&mut presenter, begin_frame(MARKS), now).expect("screen scene");
    let frames = presenter.frames();
    let callout = br#"{"step":{"id":"callout","put":[
        {"callout":{"id":"c","target":{"box":[600,300,80,40]},"text":"Save","enter":"none"}}
    ]}}"#;
    let fence = br#"{"step":{"id":"fence","put":[
        {"highlight":{"id":"t","target":{"box":[550,270,180,26]},"enter":"none"}},
        {"highlight":{"id":"b","target":{"box":[550,344,180,26]},"enter":"none"}},
        {"highlight":{"id":"l","target":{"box":[560,301,36,38]},"enter":"none"}},
        {"highlight":{"id":"r","target":{"box":[684,301,36,38]},"enter":"none"}}
    ]}}"#;
    for (index, source, when) in [
        (0, callout.as_slice(), now),
        (1, fence.as_slice(), ms(now, 1_000)),
    ] {
        let Record::Step(step) = parse_screen_draw_record(source).expect("screen step") else {
            panic!("step");
        };
        let effects = commit_as(&mut presenter, RUN, MARKS, index, step, when).expect("committed");
        presenter
            .completed(only_job(effects).run(&mut Shaper), when)
            .expect("prepared");
        presenter.advance(GENERATION, when).expect("activated");
        let sample = ms(when, 500);
        presenter.sample_at(sample).expect("sampled");
        frames.borrow_mut().shown = true;
        assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
        assert_eq!(
            presenter.take_shown(GENERATION)[0].expect("painted").index,
            index
        );
        presenter.begin_painted(sample);
    }
    let hidden = Handle::new(1, 0).expect("callout");
    let view = &presenter.scenes[&MARKS].view;
    assert_eq!(
        view.paint_sources()
            .find(|(id, _)| *id == hidden)
            .map(|(_, prims)| prims.len()),
        Some(0)
    );
    let now = ms(now, 1_600);
    presenter.run_ended(RUN, now);
    let targets = presenter.dismiss_targets();
    assert_eq!(
        targets,
        [3, 2, 1, 0].map(|index| {
            DismissTarget::Mark(MARKS, Handle::new(2, index).expect("visible fence"))
        })
    );
    for target in &targets[..3] {
        let effects = presenter
            .dismiss_presented(*target, now)
            .expect("dismiss fence");
        assert_eq!(controls(&effects), Vec::<&ControlToBrain>::new());
    }
    let effects = presenter
        .dismiss_presented(targets[3], now)
        .expect("dismiss last mark");
    assert!(
        !presenter.holds_scenes(),
        "invisible callout must not own Esc or history"
    );
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
}

#[test]
fn a_later_step_in_a_dismissed_screen_scene_is_acknowledged_without_showing_ink() {
    use super::super::DismissTarget;
    use kumochi_scene::Handle;

    let (mut presenter, now, _log, effects) = shown();
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared mark");
    presenter.advance(GENERATION, now).expect("activated mark");
    let now = ms(now, 2_000);
    presenter.sample_at(now).expect("sampled mark");
    let frames = presenter.frames();
    frames.borrow_mut().shown = true;
    assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
    assert_eq!(
        presenter.take_shown(GENERATION)[0]
            .expect("mark shown")
            .index,
        0
    );
    presenter.begin_painted(now);
    let target = DismissTarget::Mark(MARKS, Handle::new(1, 0).expect("only mark"));
    assert!(
        presenter
            .dismiss_presented(target, now)
            .expect("dismissal")
            .is_empty()
    );
    let Record::Step(remove) =
        parse_screen_draw_record(br#"{"step":{"id":"remove","remove":["h"]}}"#)
            .expect("remove the hidden mark")
    else {
        panic!("expected a step")
    };
    let effects = commit_as(&mut presenter, RUN, MARKS, 1, remove, now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    let effects = presenter.advance(GENERATION, now).expect("activated");
    assert_eq!(
        controls(&effects),
        [&ControlToBrain::StepShown {
            run: RUN,
            scene: MARKS,
            index: 1
        }]
    );
    let (sample, effects) = presenter.sample_at(now).expect("sampled empty scene");
    assert!(!sample.visible);
    assert!(effects.is_empty());
    assert!(
        presenter
            .advance(GENERATION, now)
            .expect("settled")
            .is_empty()
    );
    assert!(presenter.run_ended(RUN, now), "the owner must settle now");
    let effects = presenter.advance(GENERATION, now).expect("terminal settle");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert!(!presenter.holds_scenes());
}

#[test]
fn a_cards_empty_bounds_do_not_preempt_older_screen_ink() {
    use super::super::DismissTarget;
    use kumochi_scene::Handle;

    let (mut presenter, now, _log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    data(&mut presenter, begin_frame(MARKS), now).expect("a screen scene");
    let Record::Step(mark) = parse_screen_draw_record(br#"{"step":{"id":"mark","put":[{"highlight":{"id":"wash","target":{"box":[100,50,30,15]},"style":"marker","enter":"none"}}]}}"#)
        .expect("one marker") else { panic!("expected a step") };
    let effects = commit_as(&mut presenter, RUN, MARKS, 0, mark, now).expect("marker");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared mark");
    presenter.advance(GENERATION, now).expect("activated mark");
    presenter.set_stage(Rect {
        origin: Vec2::default(),
        size: Vec2::new(400.0, 300.0),
    });
    begin(&mut presenter, SECOND, now);
    let effects = commit_as(&mut presenter, AFTER, SECOND, 0, rect("a"), now).expect("overlay");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared overlay");
    presenter
        .consume_ready(SECOND, 0, now, 0, 0)
        .expect("activated overlay");
    presenter.sample_at(now).expect("sample");
    presenter.frames.borrow_mut().shown = true;
    assert_eq!(
        presenter.pick_dismissal(Vec2::new(230.0, 115.0)),
        Some(DismissTarget::Mark(
            MARKS,
            Handle::new(1, 0).expect("marker")
        ))
    );
}

#[test]
fn a_point_dismissal_hides_one_mark_without_resetting_its_peers_or_watch() {
    use kumochi_scene::Handle;

    use super::super::DismissTarget;

    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    data(&mut presenter, begin_frame(MARKS), now).expect("a screen scene");
    let source = br#"{"step":{"id":"marks","put":[
        {"highlight":{"id":"wash","target":{"box":[100,100,100,60]},"style":"marker","enter":"none"}},
        {"highlight":{"id":"box","target":{"box":[500,100,100,60]},"style":"box","enter":"none"}}
    ]}}"#;
    let Record::Step(step) = parse_screen_draw_record(source).expect("two marks") else {
        panic!("expected the step");
    };
    let effects = commit_as(&mut presenter, RUN, MARKS, 0, step, now).expect("mark step");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    presenter.advance(GENERATION, now).expect("activated");
    presenter.sample_at(now).expect("the sampled picture");
    let frames = presenter.frames();
    frames.borrow_mut().shown = true;
    assert!(!frames.borrow().paint(|_, _| Ok::<(), ()>(())));
    presenter.begin_painted(now);
    presenter.run_ended(RUN, now);
    let wash = DismissTarget::Mark(MARKS, Handle::new(1, 0).expect("marker handle"));
    let outline = DismissTarget::Mark(MARKS, Handle::new(1, 1).expect("outline handle"));
    assert_eq!(
        presenter.pick_dismissal(Vec2::new(300.0, 260.0)),
        Some(wash)
    );
    assert_eq!(presenter.pick_dismissal(Vec2::new(1100.0, 260.0)), None);
    assert_eq!(presenter.dismiss_targets(), [outline, wash]);
    assert!(
        presenter
            .dismiss_presented(wash, ms(now, 500))
            .expect("dismissal")
            .is_empty()
    );
    assert_eq!(presenter.dismiss_targets(), [outline]);
    assert_eq!(presenter.pick_dismissal(Vec2::new(300.0, 260.0)), None);
    let (sample, _) = presenter.sample_at(ms(now, 59_999)).expect("before expiry");
    assert!(sample.visible);
    assert_eq!(presenter.dismiss_targets(), [outline]);
    assert_eq!(counts(&log), (1, 0));
    let (sample, effects) = presenter.sample_at(ms(now, 60_000)).expect("at expiry");
    assert!(!sample.visible);
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(counts(&log), (1, 1));
}

fn cleared(scenes: &[SceneId]) -> ControlToBrain {
    ControlToBrain::ClearScenes {
        scene_ids: scenes.to_vec(),
    }
}

fn skipped(scene: SceneId) -> ControlToBrain {
    ControlToBrain::SceneSkipped { scene }
}

#[test]
fn a_stop_before_deferred_judgment_cannot_give_a_mark_the_watch() {
    use crate::runs::RunDisposition;
    use kumochi_protocol::message::{SceneCut, SceneCuts};
    use kumochi_scene::deferred::Deferred;

    for stopped in [RUN, AFTER] {
        let (mut p, now, _) = watched();
        release(&mut p, AFTER, now);
        begin(&mut p, LIVE, now);
        let canvas = DataToShell::SceneStepCommit {
            run: AFTER,
            scene: LIVE,
            index: 0,
            step: rect("a"),
            speech: None,
        };
        let busy = only_admission(arrive(&mut p, canvas, now).unwrap());
        assert!(arrive(&mut p, begin_frame(MARKS), now).unwrap().is_empty());
        let mark = Deferred::new(mark_frame(RUN, MARKS), 0);
        assert!(
            p.data_with_disposition(
                GENERATION,
                mark,
                FRAME,
                crate::runs::Registration::Unknown,
                now
            )
            .unwrap()
            .is_empty()
        );
        p.screen_run(RUN, now);
        assert!(
            p.registered(GENERATION, RUN, RunDisposition::Live, now)
                .unwrap()
                .is_empty()
        );
        let cuts = p.stop(stopped, now).unwrap();
        assert_eq!(
            controls(&cuts),
            [&ControlToBrain::StopScenes {
                run: stopped,
                cuts: SceneCuts::new(
                    [LIVE, MARKS]
                        .map(|scene| SceneCut {
                            scene,
                            cut: super::zero_cut()
                        })
                        .into()
                )
                .unwrap(),
            }]
        );
        let effects = p.completed(busy.run(), now).unwrap();
        assert_eq!(p.marks_owner(), None);
        assert_eq!(credit(&effects), 2 * FRAME);
        let effects = p.completed(only_admission(effects).run(), now).unwrap();
        assert_eq!(credit(&effects), FRAME);
        assert_eq!(controls(&effects).len(), 0);
        assert_eq!(p.marks_owner(), None);
    }
}

#[test]
fn a_waiting_mark_is_judged_after_its_name_and_before_later_marks() {
    use crate::runs::RunDisposition;
    use kumochi_scene::deferred::Deferred;

    for changed in [false, true] {
        let (mut p, now, log) = watched();
        release(&mut p, AFTER, now);
        data(&mut p, begin_frame(MARKS), now).unwrap();
        let frame = Deferred::new(mark_frame(RUN, MARKS), 0);
        assert!(
            p.data_with_disposition(
                GENERATION,
                frame,
                FRAME,
                crate::runs::Registration::Unknown,
                now
            )
            .unwrap()
            .is_empty()
        );
        assert!(arrive(&mut p, begin_frame(SECOND), now).unwrap().is_empty());
        assert!(
            arrive(&mut p, mark_frame(AFTER, SECOND), now)
                .unwrap()
                .is_empty()
        );
        assert_eq!(p.marks_owner(), None);
        assert_eq!(p.marks_skipped(), None);
        if changed {
            set(&log);
        }
        p.screen_run(RUN, now);
        let effects = p
            .registered(GENERATION, RUN, RunDisposition::Live, now)
            .unwrap();
        if changed {
            assert_eq!(controls(&effects), [&skipped(MARKS), &skipped(SECOND)]);
            assert_eq!(credit(&effects), 3 * FRAME);
            assert_eq!(p.marks_owner(), None);
        } else {
            assert_eq!(controls(&effects).len(), 0);
            assert_eq!(p.marks_owner(), Some((RUN, MARKS)));
            let effects = p.completed(only_admission(effects).run(), now).unwrap();
            assert_eq!(controls(&effects), [&skipped(SECOND)]);
            assert_eq!(credit(&effects), 3 * FRAME);
            assert_eq!(only_job(effects).scene(), MARKS);
        }
    }
}

#[test]
fn a_first_mark_is_shown_while_nothing_changed_since_the_release() {
    let (presenter, _, log, effects) = shown();
    assert_eq!(only_job(effects).scene(), MARKS);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn cards_follow_the_shown_slots_without_giving_screen_marks_a_card() {
    let (mut presenter, now, _log, effects) = shown();
    presenter.set_stage(Rect {
        origin: Vec2::default(),
        size: Vec2::new(400.0, 300.0),
    });
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared mark");
    presenter.advance(GENERATION, now).expect("activate marks");
    begin(&mut presenter, SECOND, now);
    let effects = commit_as(&mut presenter, AFTER, SECOND, 0, rect("a"), now).expect("overlay");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared overlay");
    presenter
        .consume_ready(SECOND, 0, now, 0, 0)
        .expect("activate overlay");
    presenter.sample_at(now).expect("sample");
    presenter.frames.borrow_mut().shown = true;
    assert_eq!(
        presenter.on_screen(),
        [Some(MARKS), Some(SECOND), None, None]
    );
    let card = CardRect(Rect {
        origin: Vec2::new(122.0, 72.0),
        size: Vec2::new(156.0, 156.0),
    });
    let mut cards = [Some(card); 4];
    presenter.cards(&mut cards);
    assert_eq!(cards, [None, Some(card), None, None]);
    presenter.frames.borrow_mut().hide();
    presenter.cards(&mut cards);
    assert_eq!(cards, [None; 4]);
}

#[test]
fn the_stop_frontier_without_the_mark_keeps_the_other_scene_s_work() {
    let (mut presenter, now, log, _) = shown();
    begin(&mut presenter, LIVE, now);
    commit_as(&mut presenter, AFTER, LIVE, 0, rect("a"), now).expect("an ordinary step");
    assert_eq!(presenter.marks_owner(), Some((RUN, MARKS)));
    assert_eq!(presenter.stoppable_run(), Some(RUN));
    assert_eq!(presenter.stoppable_run_excluding(Some(MARKS)), Some(AFTER));

    set(&log);
    let effects = presenter.source_woke(now).expect("a wake");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(scene_ids(&presenter), [LIVE]);
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(presenter.stoppable_run(), Some(AFTER));
}

#[test]
fn a_click_invalidates_pending_capture_while_keeping_shown_marks_until_wheel() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    assert!(presenter.screen_unchanged());

    // A click while pending capture / expecting invalidates screen_unchanged immediately
    // and skips the incoming marks.
    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    assert!(!presenter.screen_unchanged());
    let effects = presenter.source_woke(now).expect("click wake");
    assert!(effects.is_empty());
    assert!(!presenter.screen_unchanged());
    assert_eq!(counts(&log), (1, 1));
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_shown(), None);

    // Once marks are activated and shown, a click keeps them up and keeps sources listening
    // for wheel/key.
    release(&mut presenter, RUN, now);
    presenter.screen_run(OTHER, now);
    let effects = marked(&mut presenter, OTHER, SECOND, now);
    assert_eq!(controls(&effects).len(), 0);
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    presenter.advance(GENERATION, now).expect("activation");
    assert_eq!(presenter.marks_shown(), Some(OTHER));
    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    assert!(presenter.source_woke(now).expect("click wake").is_empty());
    assert_eq!(presenter.marks_shown(), Some(OTHER));
    assert_eq!(counts(&log), (2, 1), "sources still listen after click");

    // A subsequent wheel / change clears the shown marks.
    assert!(changed.set());
    let effects = presenter.source_woke(now).expect("wheel wake");
    assert_eq!(controls(&effects), [&cleared(&[SECOND])]);
    assert_eq!(presenter.marks_shown(), None);
    assert_eq!(counts(&log), (2, 2));
}

#[test]
fn a_click_keeps_activated_marks_without_restoring_capture_authority() {
    let (mut presenter, now, log, effects) = shown();
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    presenter.advance(GENERATION, now).expect("activation");
    assert!(presenter.screen_unchanged());

    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    assert!(!presenter.screen_unchanged(), "before the click is read");
    assert!(presenter.source_woke(now).expect("click wake").is_empty());
    assert_eq!(presenter.marks_owner(), Some((RUN, MARKS)));
    assert_eq!(counts(&log), (1, 0), "sources stay armed for the marks");
    assert!(!presenter.screen_unchanged(), "after the click is read");

    release(&mut presenter, RUN, now);
    assert!(
        presenter.screen_unchanged(),
        "a new release has its own watch"
    );
}

#[test]
fn a_click_between_precheck_and_first_mark_judge_skips_the_mark() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    begin(&mut presenter, LIVE, now);
    let canvas = DataToShell::SceneStepCommit {
        run: AFTER,
        scene: LIVE,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    let _busy = only_admission(arrive(&mut presenter, canvas, now).unwrap());
    assert!(
        arrive(&mut presenter, begin_frame(MARKS), now)
            .unwrap()
            .is_empty()
    );
    let mark = kumochi_scene::deferred::Deferred::new(mark_frame(RUN, MARKS), 0);
    assert!(
        presenter
            .data_with_disposition(
                GENERATION,
                mark,
                FRAME,
                crate::runs::Registration::Unknown,
                now
            )
            .unwrap()
            .is_empty()
    );
    presenter.screen_run(RUN, now);

    // Run the ordinary precheck while no click has arrived yet.
    let mut out = super::super::Out::default();
    presenter.check_marks(now, &mut out).expect("precheck");
    assert!(out.finish().is_empty());

    // A click arrives after precheck and before first-mark judgment while still Expecting.
    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());

    let mut out = super::super::Out::default();
    presenter.judge(RUN, MARKS, crate::runs::RunDisposition::Live, &mut out);
    let effects = out.finish();
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert_eq!(counts(&log), (1, 1));

    // The queued click wake arrives afterwards and changes nothing.
    assert!(presenter.source_woke(now).expect("late wake").is_empty());
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_click_after_judge_before_step_0_activation_clears_unshown_mark() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    assert_eq!(
        controls(&data(&mut presenter, begin_frame(MARKS), now).expect("begin")).len(),
        0
    );
    let effects = data(
        &mut presenter,
        DataToShell::SceneStepCommit {
            run: RUN,
            scene: MARKS,
            index: 0,
            step: mark(),
            speech: None,
        },
        now,
    )
    .expect("step 0 enters admission");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(presenter.marks_owner(), Some((RUN, MARKS)));

    // Step 0 is still in admission (`activated() == 0`), so it has not been presented yet.
    // A click now must clear the unshown mark before it can ever activate.
    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    let effects = presenter.source_woke(now).expect("click while unshown");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_click_before_consumption_ready_retry_clears_unshown_mark() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let step_0 = only_job(marked(&mut presenter, RUN, MARKS, now));
    assert!(
        presenter
            .completed(step_0.run(&mut Shaper), now)
            .expect("step 0 prepared")
            .is_empty()
    );
    let step_1 = only_admission(arrive(&mut presenter, second_mark(MARKS), now).expect("step 1"));
    assert!(
        presenter
            .advance(GENERATION, now)
            .expect("busy on step 1")
            .is_empty()
    );
    assert_eq!(presenter.scenes[&MARKS].pending_consumption, Some(0));
    let effects = presenter
        .completed(step_1.run(), now)
        .expect("step 1 admitted");
    assert!(effects.iter().any(|effect| matches!(
        effect,
        super::super::Effect::ConsumptionReady {
            scene: MARKS,
            index: 0
        }
    )));

    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    let effects = presenter
        .consumption_ready(GENERATION, MARKS, 0, now)
        .expect("retry after click");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (1, 1));
    assert!(presenter.source_woke(now).expect("queued wake").is_empty());
}

#[test]
fn a_canceled_first_activation_under_residency_pressure_preserves_frozen_retirement() {
    use super::super::fixture::Charged;
    use kumochi_scene::limits::MAX_RESIDENT_BYTES;

    let (mut presenter, now, log) = watched();
    begin(&mut presenter, LIVE, now);
    let live_admission = only_admission(
        arrive(
            &mut presenter,
            DataToShell::SceneStepCommit {
                run: AFTER,
                scene: LIVE,
                index: 0,
                step: rect("live"),
                speech: None,
            },
            now,
        )
        .expect("live step"),
    );
    let live_job = only_job(
        presenter
            .completed(live_admission.run(), now)
            .expect("live admitted"),
    );
    assert!(
        presenter
            .completed(live_job.run(&mut Shaper), now)
            .expect("live prepared")
            .is_empty()
    );
    assert!(
        presenter
            .advance(GENERATION, now)
            .expect("live activated")
            .is_empty()
    );
    assert!(presenter.sample_at(now).is_ok());
    assert!(
        data(
            &mut presenter,
            DataToShell::ScenesReplaced {
                scenes: vec![LIVE],
                successor: SceneId(32),
            },
            now,
        )
        .is_ok()
    );
    let frozen = presenter.frames.borrow().retirement_bytes();
    assert_ne!(frozen, 0);
    assert!(presenter.frames.borrow().retirement.is_some());

    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let step_0 = only_job(marked(&mut presenter, RUN, MARKS, now));
    assert!(
        presenter
            .completed(step_0.run(&mut Shaper), now)
            .expect("step 0 prepared")
            .is_empty()
    );
    let step_1 = only_admission(arrive(&mut presenter, second_mark(MARKS), now).expect("step 1"));
    assert!(
        presenter
            .advance(GENERATION, now)
            .expect("busy on step 1")
            .is_empty()
    );
    assert_eq!(presenter.scenes[&MARKS].pending_consumption, Some(0));
    let effects = presenter
        .completed(step_1.run(), now)
        .expect("step 1 admitted");
    assert!(effects.iter().any(|effect| matches!(
        effect,
        super::super::Effect::ConsumptionReady {
            scene: MARKS,
            index: 0
        }
    )));

    // Charge enough so total > MAX_RESIDENT_BYTES while total - frozen <= MAX_RESIDENT_BYTES.
    let head_charge = presenter.residency() + 1;
    presenter.stage = Box::new(Charged(MAX_RESIDENT_BYTES - head_charge + frozen / 2));

    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    let effects = presenter
        .consumption_ready(GENERATION, MARKS, 0, now)
        .expect("canceled by click");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(
        presenter.frames.borrow().retirement_bytes(),
        frozen,
        "canceled first activation must not drop unrelated frozen retirement"
    );
    assert!(presenter.frames.borrow().retirement.is_some());
}

#[test]
fn a_click_after_never_activated_scene_replacement_skips_successor() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let _step_0 = only_job(marked(&mut presenter, RUN, MARKS, now));
    let effects =
        data(&mut presenter, replaced_by(SECOND), now).expect("replace before activation");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(counts(&log), (1, 0));

    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    assert!(presenter.source_woke(now).expect("click wake").is_empty());
    assert_eq!(counts(&log), (1, 1));

    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(scene_ids(&presenter), []);
}

#[test]
fn a_click_after_activated_scene_replacement_keeps_successor() {
    let (mut presenter, now, log, effects) = shown();
    assert!(
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("step 0 prepared")
            .is_empty()
    );
    assert!(
        presenter
            .advance(GENERATION, now)
            .expect("activate step 0")
            .is_empty()
    );
    let effects = data(&mut presenter, replaced_by(SECOND), now).expect("replace after activation");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(counts(&log), (1, 0));

    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());
    assert!(presenter.source_woke(now).expect("click wake").is_empty());
    assert_eq!(counts(&log), (1, 0));

    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(presenter.marks_owner(), Some((RUN, SECOND)));
    assert_eq!(scene_ids(&presenter), [SECOND]);
}

#[test]
fn an_over_budget_first_activation_with_pending_click_clears_without_residency_failure() {
    use super::super::fixture::Charged;
    use kumochi_protocol::message::SceneFailure;
    use kumochi_scene::limits::MAX_RESIDENT_BYTES;

    for click in [true, false] {
        let (mut presenter, now, log, effects) = shown();
        assert!(
            presenter
                .completed(only_job(effects).run(&mut Shaper), now)
                .expect("step 0 prepared")
                .is_empty()
        );
        let step_1 =
            only_admission(arrive(&mut presenter, second_mark(MARKS), now).expect("step 1"));
        assert!(
            presenter
                .advance(GENERATION, now)
                .expect("busy on step 1")
                .is_empty()
        );
        assert!(
            presenter
                .completed(step_1.run(), now)
                .expect("step 1 admitted")
                .iter()
                .any(|effect| matches!(
                    effect,
                    super::super::Effect::ConsumptionReady {
                        scene: MARKS,
                        index: 0
                    }
                ))
        );
        presenter.stage = Box::new(Charged(MAX_RESIDENT_BYTES));

        let changed = log.borrow().bit.clone().expect("watch bit");
        if click {
            assert!(changed.set_click());
            let effects = presenter
                .consumption_ready(GENERATION, MARKS, 0, now)
                .expect("retry with pending click");
            assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
            assert_eq!(presenter.marks_owner(), None);
            assert_eq!(counts(&log), (1, 1));
        } else {
            assert!(changed.set());
            let effects = presenter
                .consumption_ready(GENERATION, MARKS, 0, now)
                .expect("retry with ordinary change keeps baseline residency failure");
            assert_eq!(
                controls(&effects),
                [&ControlToBrain::StepFailed {
                    run: RUN,
                    scene: MARKS,
                    index: 0,
                    reason: SceneFailure::Residency,
                    cut: kumochi_scene::StopCut {
                        activated: 0,
                        revealed: kumochi_scene::text::Bounded::default(),
                    },
                }]
            );
            let effects = presenter.source_woke(now).expect("ordinary wake");
            assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
            assert_eq!(counts(&log), (1, 1));
        }
    }
}

#[test]
fn a_click_during_judge_skips_second_mark_without_reentering_drain() {
    let (mut presenter, now, log, _) = shown();
    assert_eq!(presenter.marks_owner(), Some((RUN, MARKS)));
    assert_eq!(
        controls(&data(&mut presenter, begin_frame(SECOND), now).expect("begin second")).len(),
        0
    );
    let mark = kumochi_scene::deferred::Deferred::new(mark_frame(RUN, SECOND), 0);
    assert!(
        presenter
            .data_with_disposition(
                GENERATION,
                mark,
                FRAME,
                crate::runs::Registration::Unknown,
                now
            )
            .unwrap()
            .is_empty()
    );

    // Precheck sees no change; then CLICKED_BIT is set right before judge(SECOND) while M1 is unactivated.
    let mut out = super::super::Out::default();
    presenter.check_marks(now, &mut out).expect("precheck");
    assert!(out.finish().is_empty());
    let changed = log.borrow().bit.clone().expect("watch bit");
    assert!(changed.set_click());

    let mut out = super::super::Out::default();
    presenter.judge(RUN, SECOND, crate::runs::RunDisposition::Live, &mut out);
    let effects = out.finish();
    assert_eq!(
        controls(&effects),
        [&skipped(SECOND), &cleared(&[MARKS])],
        "unsettled M2 must emit SceneSkipped, not ClearScene, while unactivated M1 clears"
    );
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn an_ordinary_change_during_judge_preserves_baseline_clear_drawing_on_wake() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    assert_eq!(
        controls(&data(&mut presenter, begin_frame(MARKS), now).expect("begin")).len(),
        0
    );
    let mark = kumochi_scene::deferred::Deferred::new(mark_frame(RUN, MARKS), 0);
    assert!(
        presenter
            .data_with_disposition(
                GENERATION,
                mark,
                FRAME,
                crate::runs::Registration::Unknown,
                now
            )
            .unwrap()
            .is_empty()
    );
    presenter.screen_run(RUN, now);

    // Precheck sees no change; then ordinary CHANGED_BIT is set before judge(MARKS).
    let mut out = super::super::Out::default();
    presenter.check_marks(now, &mut out).expect("precheck");
    assert!(out.finish().is_empty());
    set(&log);

    let mut out = super::super::Out::default();
    presenter.judge(RUN, MARKS, crate::runs::RunDisposition::Live, &mut out);
    assert_eq!(controls(&out.finish()).len(), 0);
    assert_eq!(presenter.marks_owner(), Some((RUN, MARKS)));

    let effects = presenter.source_woke(now).expect("queued wake");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(presenter.marks_owner(), None);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_change_before_the_first_mark_skips_the_scene_and_names_its_run() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    set(&log);
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert!(jobs(effects).is_empty());
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert_eq!(counts(&log), (1, 1));
    // The change stays: the run's next screen scene is skipped as well.
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    assert_eq!(scene_ids(&presenter), []);
    // The next release starts over.
    assert!(release(&mut presenter, RUN, now).is_empty());
    presenter.screen_run(OTHER, now);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(counts(&log), (2, 1));
    let effects = marked(&mut presenter, OTHER, SceneId(32), now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [SceneId(32)]);

    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    set(&log);
    assert!(
        presenter
            .source_woke(now)
            .expect("change before name")
            .is_empty()
    );
    assert_eq!(counts(&log), (1, 1), "unnamed change retires the source");
    assert_eq!(presenter.marks_skipped(), None);
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    presenter.screen_run(RUN, now);
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    assert_eq!(scene_ids(&presenter), []);

    release(&mut presenter, RUN, now);
    presenter.screen_run(OTHER, now);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(
        controls(&marked(&mut presenter, OTHER, SceneId(32), now)).len(),
        0
    );
    assert_eq!(scene_ids(&presenter), [SceneId(32)]);
}

#[test]
fn a_first_mark_is_judged_as_it_arrives_while_its_frames_are_held() {
    let (mut presenter, now, log) = watched();
    begin(&mut presenter, LIVE, now);
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let frame = DataToShell::SceneStepCommit {
        run: RUN,
        scene: LIVE,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    let admission = only_admission(arrive(&mut presenter, frame, now).expect("a step"));
    assert!(
        arrive(&mut presenter, begin_frame(MARKS), now)
            .expect("held")
            .is_empty()
    );
    set(&log);
    let effects = arrive(&mut presenter, mark_frame(RUN, MARKS), now).expect("held");
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    let effects = presenter.completed(admission.run(), now).expect("admitted");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(credit(&effects), 3 * FRAME);
    assert_eq!(scene_ids(&presenter), [LIVE]);
}

#[test]
fn a_change_clears_a_shown_scene_whose_frames_are_still_held() {
    let (mut presenter, now, log) = watched();
    begin(&mut presenter, LIVE, now);
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let frame = DataToShell::SceneStepCommit {
        run: RUN,
        scene: LIVE,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    let admission = only_admission(arrive(&mut presenter, frame, now).expect("a step"));
    assert!(
        arrive(&mut presenter, begin_frame(MARKS), now)
            .expect("held")
            .is_empty()
    );
    assert!(
        arrive(&mut presenter, mark_frame(RUN, MARKS), now)
            .expect("held")
            .is_empty()
    );
    assert_eq!(counts(&log), (1, 0));
    let effects = presenter.screen_changed(now).expect("a change");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(presenter.marks_skipped(), None);
    let effects = presenter.completed(admission.run(), now).expect("admitted");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [LIVE]);
}

#[test]
fn a_set_bit_clears_the_shown_scene_at_the_next_tick_or_frame() {
    let (mut presenter, now, log, _) = shown();
    let bit = log.borrow().bit.clone().expect("started source");
    assert!(bit.set());
    assert!(!bit.set(), "repeated events coalesce before the wake");
    let effects = presenter.tick(now).expect("a tick");
    assert!(!bit.take(), "the tick consumed the pending wake");
    assert!(bit.set(), "a future event can signal again");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(presenter.marks_skipped(), None);
    assert!(presenter.screen_changed(now).expect("a change").is_empty());

    let (mut presenter, now, log, _) = shown();
    begin(&mut presenter, LIVE, now);
    set(&log);
    let effects = commit_as(&mut presenter, RUN, LIVE, 0, rect("a"), now).expect("a step");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(scene_ids(&presenter), [LIVE]);
    assert_eq!(counts(&log), (1, 1));
    // The run's next screen scene isn't shown: the screen it marks has changed.
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    assert_eq!(presenter.marks_skipped(), None);
}

#[test]
fn one_screen_scene_is_up_at_a_time() {
    let (mut presenter, now, log, _) = shown();
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(scene_ids(&presenter), [SECOND]);
    let effects = marked(&mut presenter, OTHER, SceneId(32), now);
    assert_eq!(controls(&effects), [&skipped(SceneId(32))]);
    assert_eq!(scene_ids(&presenter), [SECOND]);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn the_marks_go_sixty_seconds_after_their_run_ends() {
    let (mut presenter, now, log, effects) = shown();
    let effects = presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    assert_eq!(controls(&effects).len(), 0);
    presenter.run_ended(OTHER, now);
    assert_eq!(presenter.deadline(), None);
    presenter.run_ended(RUN, now);
    presenter.run_ended(RUN, ms(now, 10_000));
    assert_eq!(presenter.deadline(), Some(ms(now, 60_000)));
    assert!(presenter.tick(ms(now, 59_999)).expect("a tick").is_empty());
    assert_eq!(scene_ids(&presenter), [MARKS]);
    assert_eq!(counts(&log), (1, 0));
    let effects = presenter.tick(ms(now, 60_000)).expect("a tick");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(presenter.deadline(), None);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_hold_that_ends_without_a_screen_scene_stops_the_watch() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    presenter.run_ended(OTHER, now);
    assert_eq!(counts(&log), (1, 0));
    presenter.run_ended(RUN, now);
    assert_eq!(counts(&log), (1, 1));
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), None);

    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_dropped();
    assert_eq!(counts(&log), (1, 1));
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn no_mark_is_shown_without_a_release_or_without_running_sources() {
    let (mut presenter, now, log) = watched();
    assert!(
        presenter
            .screen_changed(now)
            .expect("idle change")
            .is_empty()
    );
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(counts(&log), (0, 0));
    assert_eq!(presenter.deadline(), None);

    // No sources installed: what the product does until the shell supplies them.
    let (mut presenter, now) = live();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(presenter.marks_skipped(), Some(RUN));

    let (mut presenter, now) = live();
    let log = Rc::<RefCell<Log>>::default();
    presenter.watch_sources(Box::new(Scripted {
        log: Rc::clone(&log),
        starts: false,
    }));
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn a_release_clears_the_marks_of_the_hold_before_it() {
    let (mut presenter, now, log, _) = shown();
    let effects = release(&mut presenter, RUN, now);
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (2, 1));
    // A bit set before the release doesn't count against the new hold.
    set(&log);
    release(&mut presenter, RUN, now);
    presenter.screen_run(OTHER, now);
    assert_eq!(counts(&log), (3, 2));
    let effects = marked(&mut presenter, OTHER, SECOND, now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [SECOND]);
}

#[test]
fn the_setting_going_off_clears_the_marks_and_shows_none_after() {
    let (mut presenter, now, log, _) = shown();
    begin(&mut presenter, LIVE, now);
    let effects = presenter.screen_off(now).expect("the setting");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(scene_ids(&presenter), [LIVE]);
    assert_eq!(counts(&log), (1, 1));
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    assert_eq!(presenter.marks_skipped(), None);

    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    assert!(presenter.screen_off(now).expect("the setting").is_empty());
    assert_eq!(counts(&log), (1, 1));
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), None);
    // A run skipped for a change is forgotten with the setting.
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    set(&log);
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert!(presenter.screen_off(now).expect("the setting").is_empty());
    assert_eq!(presenter.marks_skipped(), None);
}

#[test]
fn any_other_clear_of_the_shown_scene_stops_the_sources() {
    let (mut presenter, now, log, _) = shown();
    let effects = presenter.clear(now).expect("the user's clear");
    assert_eq!(controls(&effects), [&clear_drawing(vec![MARKS])]);
    assert_eq!(counts(&log), (1, 1));

    let (mut presenter, now, log, _) = shown();
    let frame = DataToShell::ScenesRemoved {
        scenes: vec![MARKS],
    };
    let effects = data(&mut presenter, frame, now).expect("the brain's removal");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_lost_session_drops_the_marks_and_ends_the_watch() {
    let (mut presenter, now, log, _) = shown();
    presenter.disconnected();
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(presenter.deadline(), None);
    presenter.connected(GENERATION);
    assert!(described(&mut presenter, &[], now).is_empty());
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(counts(&log), (1, 1));
}

fn screen_snapshot(scene: SceneId) -> DataToShell {
    let events = vec![SceneEvent::Step {
        revision: 1,
        step: std::sync::Arc::new(mark()),
    }];
    DataToShell::SceneSnapshotV1 {
        chunk: SceneSnapshotChunk {
            scene,
            revision: 1,
            ordinal: 0,
            header: Some(screen_header()),
            events: Bounded::new(events).expect("one event"),
            last: true,
        },
    }
}

#[test]
fn recovery_forgets_a_screen_scene_and_restores_the_rest() {
    let mut presenter = presenter();
    let now = Instant::now();
    assert!(described(&mut presenter, &[LIVE, MARKS], now).is_empty());
    let effects = data(&mut presenter, snapshot(LIVE, rect("a")), now).expect("a chunk");
    assert_eq!(controls(&effects).len(), 0);
    let effects = data(&mut presenter, screen_snapshot(MARKS), now).expect("a chunk");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    let job = recovery(effects);
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("recovery");
    assert_eq!(scene_ids(&presenter), [LIVE]);

    let mut presenter = super::presenter();
    assert!(described(&mut presenter, &[MARKS], now).is_empty());
    let effects = data(&mut presenter, screen_snapshot(MARKS), now).expect("a chunk");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(effects.len(), 2);
    assert_eq!(scene_ids(&presenter), []);
    assert!(presenter.membership_ready());
}

#[test]
fn a_replaced_screen_scene_leaves_no_picture_for_the_bridge() {
    let (mut presenter, now, log, effects) = shown();
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    presenter.advance(GENERATION, now).expect("activation");
    assert!(presenter.sample_at(now).expect("a sample").0.visible);
    presenter.frames.borrow_mut().shown = true;
    let frame = DataToShell::ScenesReplaced {
        scenes: vec![MARKS],
        successor: SECOND,
    };
    let effects = data(&mut presenter, frame, now).expect("replacement marker");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(presenter.frames.borrow().retirement_bytes(), 0);
    assert!(
        !presenter
            .sample_at(ms(now, 10))
            .expect("a sample")
            .0
            .visible
    );
    // The run goes on, so its watch waits for the successor's first mark.
    assert_eq!(counts(&log), (1, 0));
}

/// The keys of the next screen hold come up.
fn release(presenter: &mut Presenter, after: RunId, now: Instant) -> Vec<Effect> {
    presenter
        .screen_released(after, TalkHeld::default(), now)
        .expect("a release")
}

fn replaced_by(successor: SceneId) -> DataToShell {
    DataToShell::ScenesReplaced {
        scenes: vec![MARKS],
        successor,
    }
}

/// A second step for a screen scene.
fn second_mark(scene: SceneId) -> DataToShell {
    let source =
        br#"{"step":{"id":"t","put":[{"highlight":{"id":"g","target":{"box":[5,6,7,8]}}}]}}"#;
    let Ok(Record::Step(step)) = parse_screen_draw_record(source) else {
        panic!("a screen step record");
    };
    DataToShell::SceneStepCommit {
        run: RUN,
        scene,
        index: 1,
        step,
        speech: None,
    }
}

/// A mark keeps pointing at the same pixels as the next one shows, already prepared or arriving
/// after it: the picture's size places them, never what is drawn. Mutation: place a screen scene
/// by what it draws.
#[test]
fn a_shown_mark_points_at_the_same_pixels_when_the_next_one_shows() {
    let second = || {
        let DataToShell::SceneStepCommit { step, .. } = second_mark(MARKS) else {
            panic!("a second mark");
        };
        step
    };
    let prepare = |presenter: &mut Presenter, effects, now| {
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("prepared");
    };
    for early in [true, false] {
        let (mut presenter, now, _log, effects) = shown();
        prepare(&mut presenter, effects, now);
        for index in 0..2 {
            if early == (index == 0) {
                let effects = commit_as(&mut presenter, RUN, MARKS, 1, second(), now);
                prepare(&mut presenter, effects.expect("the second mark"), now);
            }
            presenter
                .consume_ready(MARKS, index, now, 0, 0)
                .expect("activate");
            let mut frame = kumochi_scene::Frame::new();
            let view = &presenter.scenes[&MARKS].view;
            view.frame(60_000, &mut frame).expect("frame");
            assert_eq!(frame.screen_scale(), Some(2.0), "early={early} {index}");
            let at = frame.items()[0].transform.0;
            assert_eq!(at, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0], "early={early} {index}");
        }
    }
}

/// An ordinary scene's step held behind the first mark's own admission, which is still out.
fn admitting() -> (Presenter, Instant, Rc<RefCell<Log>>, AdmitJob) {
    let (mut presenter, now, log) = watched();
    begin(&mut presenter, LIVE, now);
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let effects = arrive(&mut presenter, begin_frame(MARKS), now).expect("a screen scene");
    assert_eq!(credit(&effects), FRAME);
    let effects = arrive(&mut presenter, mark_frame(RUN, MARKS), now).expect("a first mark");
    assert_eq!(credit(&effects), 0, "the mark's credit is withheld");
    let admission = only_admission(effects);
    let frame = DataToShell::SceneStepCommit {
        run: RUN,
        scene: LIVE,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    assert!(arrive(&mut presenter, frame, now).expect("held").is_empty());
    (presenter, now, log, admission)
}

#[test]
fn a_clear_cancels_the_marks_own_admission_and_drops_its_late_answer() {
    type Clear = fn(&mut Presenter, Instant) -> Vec<Effect>;
    let clears: [(Clear, (u32, u32)); 4] = [
        (|p, now| p.screen_changed(now).expect("a change"), (1, 1)),
        (
            |p, now| {
                p.changed.set();
                p.source_woke(now).expect("a wake")
            },
            (1, 1),
        ),
        (|p, now| p.screen_off(now).expect("the setting"), (1, 1)),
        (|p, now| release(p, RUN, now), (2, 1)),
    ];
    for (clear, sources) in clears {
        let (mut presenter, now, log, admission) = admitting();
        let effects = clear(&mut presenter, now);
        assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
        assert_eq!(credit(&effects), FRAME, "the cancelled mark's credit, once");
        assert_eq!(counts(&log), sources);
        // The ordinary step held behind it goes on.
        let live = only_admission(effects);
        assert_eq!(scene_ids(&presenter), [LIVE]);
        // The cleared mark's answer comes back in time: it is dropped, not a broken stream.
        let late = presenter
            .completed(admission.run(), now)
            .expect("a late answer");
        assert!(late.is_empty());
        let effects = presenter.completed(live.run(), now).expect("admitted");
        assert_eq!(controls(&effects).len(), 0);
        assert_eq!(credit(&effects), FRAME);
        assert_eq!(only_job(effects).scene(), LIVE);
        assert_eq!(scene_ids(&presenter), [LIVE]);
    }
}

#[test]
fn an_app_switch_clears_the_overlays_with_their_admission_and_keeps_the_marks() {
    let (mut presenter, now, log, marks) = shown();
    presenter
        .completed(only_job(marks).run(&mut Shaper), now)
        .expect("marks prepared");
    presenter.advance(GENERATION, now).expect("activate");
    presenter.sample_at(now).expect("sample");
    super::paint_shown(&mut presenter, now);
    assert_eq!(presenter.on_screen(), [Some(MARKS), None, None, None]);
    assert!(!presenter.overlays());
    let other = SceneId(21);
    for scene in [LIVE, other] {
        begin(&mut presenter, scene, now);
        let effects = commit_as(&mut presenter, RUN, scene, 0, rect("a"), now).expect("step");
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("overlay prepared");
    }
    presenter.advance(GENERATION, now).expect("activate");
    presenter.sample_at(now).expect("sample");
    super::paint_shown(&mut presenter, now);
    assert_eq!(
        presenter.on_screen(),
        [Some(LIVE), Some(other), Some(MARKS), None]
    );
    let step = DataToShell::SceneStepCommit {
        run: RUN,
        scene: LIVE,
        index: 1,
        step: rect("b"),
        speech: None,
    };
    let effects = arrive(&mut presenter, step, now).expect("a step");
    let admission = only_admission(effects);
    assert!(presenter.overlays());
    let effects = presenter
        .app_switched(Instant::now(), now)
        .expect("a switch");
    let [Effect::Credit(40), Effect::Control(message)] = effects.as_slice() else {
        panic!("the step's withheld credit and one clear: {effects:?}");
    };
    assert_eq!(*message, cleared(&[SceneId(20), SceneId(21)]));
    assert_eq!(scene_ids(&presenter), [MARKS]);
    assert_eq!(presenter.on_screen(), [Some(MARKS), None, None, None]);
    assert!(!presenter.overlays());
    assert_eq!(counts(&log), (1, 0), "the watch goes on");
    let late = presenter
        .completed(admission.run(), now)
        .expect("a late answer");
    assert!(late.is_empty());
    let effects = presenter
        .app_switched(Instant::now(), now)
        .expect("a second switch");
    assert!(effects.is_empty(), "the marks are no overlay drawing");
}

#[test]
fn a_switch_leaves_a_held_overlay_to_show_and_a_later_one_takes_it_but_no_screen_or_recovery() {
    let (mut presenter, now, job) = super::recovering(vec![(LIVE, rect("a"))]);
    assert!(!presenter.overlays());
    let stale = presenter
        .app_switched(Instant::now(), now)
        .expect("stale switch");
    assert!(stale.is_empty());
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("rest");
    presenter.sample_at(now).expect("sample");
    super::paint_shown(&mut presenter, now);
    let pending = super::commit_frame(LIVE, 1, rect("b"));
    let admission = only_admission(arrive(&mut presenter, pending, now).expect("admit"));
    let held = DataToShell::SceneBegin {
        scene: SECOND,
        header: super::header(),
    };
    let replacement = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: SECOND,
    };
    for frame in [
        replacement,
        held,
        super::commit_frame(SECOND, 0, rect("new")),
        begin_frame(MARKS),
    ] {
        assert!(arrive(&mut presenter, frame, now).expect("held").is_empty());
    }
    let effects = presenter.app_switched(Instant::now(), now).expect("switch");
    assert_eq!(controls(&effects), [&cleared(&[LIVE])]);
    let late = presenter.completed(admission.run(), now).expect("late");
    assert!(late.is_empty());
    // The held drawing goes on, and shows over the new app.
    assert_eq!(scene_ids(&presenter), [SECOND]);
    let admission = only_admission(effects);
    let effects = presenter.completed(admission.run(), now).expect("admitted");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    assert_eq!(scene_ids(&presenter), [MARKS, SECOND]);
    presenter.advance(GENERATION, now).expect("activate");
    presenter.sample_at(now).expect("sample");
    super::paint_shown(&mut presenter, now);
    let effects = presenter
        .app_switched(Instant::now(), now)
        .expect("a second switch");
    assert_eq!(controls(&effects), [&cleared(&[SECOND])]);
    assert_eq!(scene_ids(&presenter), [MARKS]);
    assert!(!presenter.live_work(now));
    assert_eq!(presenter.stoppable_run(), None);
    assert_eq!(
        presenter.escape_scenes(),
        Some([Some(MARKS), None, None, None])
    );
    assert_eq!(presenter.deadline(), None);

    presenter.connected(GENERATION);
    let effects = described(&mut presenter, &[LIVE, SECOND, SceneId(32)], now);
    assert_eq!(controls(&effects), [&cleared(&[SceneId(20), SceneId(31)])]);
    let frame = snapshot(SceneId(32), rect("fresh"));
    let job = recovery(data(&mut presenter, frame, now).expect("fresh snapshot"));
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("rest");
    assert_eq!(scene_ids(&presenter), [SceneId(32)]);
}

#[test]
fn a_switch_takes_a_frozen_picture_and_its_unshown_successor_shows_over_the_new_app() {
    // The successor is prepared, or already sampled with its first paint still to come.
    for sampled in [false, true] {
        let (mut presenter, now) = live();
        let draw = |presenter: &mut Presenter, scene| {
            begin(presenter, scene, now);
            let effects = commit_as(presenter, RUN, scene, 0, rect("a"), now).expect("step");
            presenter
                .completed(only_job(effects).run(&mut Shaper), now)
                .expect("prepared");
        };
        let sample = |presenter: &mut Presenter| {
            presenter.advance(GENERATION, now).expect("activate");
            presenter.sample_at(now).expect("sample");
        };
        draw(&mut presenter, LIVE);
        sample(&mut presenter);
        super::paint_shown(&mut presenter, now);
        let marker = DataToShell::ScenesReplaced {
            scenes: vec![LIVE],
            successor: SECOND,
        };
        data(&mut presenter, marker, now).expect("replacement");
        draw(&mut presenter, SECOND);
        if sampled {
            sample(&mut presenter);
        }
        assert!(presenter.overlays(), "the old picture is still up");
        let effects = presenter.app_switched(Instant::now(), now).expect("switch");
        assert!(effects.is_empty(), "sampled: {sampled}");
        assert_eq!(scene_ids(&presenter), [SECOND]);
        assert!(!presenter.overlays(), "nothing of the last app's is left");
        sample(&mut presenter);
        super::paint_shown(&mut presenter, now);
        assert_eq!(presenter.on_screen(), [Some(SECOND), None, None, None]);
        let effects = presenter
            .app_switched(Instant::now(), now)
            .expect("a second switch");
        assert_eq!(controls(&effects), [&cleared(&[SECOND])]);
    }
}

#[test]
fn a_switch_drops_the_retained_overlay_but_not_the_screen_successors_first_paint_guard() {
    use crate::app_switch::{AppSwitch, Hook};
    use kumochi_scene::record::Start;

    let survivor = SceneId(21);
    // Both event orders: the switch before the successor paints, and the successor painting first.
    for (peers, paint_first) in [
        (&[LIVE][..], false),
        (&[LIVE, survivor][..], false),
        (&[LIVE][..], true),
    ] {
        let (mut presenter, now, log) = watched();
        for &scene in peers {
            begin(&mut presenter, scene, now);
            let effects = commit_as(&mut presenter, RUN, scene, 0, rect("a"), now).expect("step");
            presenter
                .completed(only_job(effects).run(&mut Shaper), now)
                .expect("overlay prepared");
        }
        presenter.advance(GENERATION, now).expect("activate");
        presenter.sample_at(now).expect("sample");
        super::paint_shown(&mut presenter, now);
        release(&mut presenter, AFTER, now);
        presenter.screen_run(RUN, now);
        let marker = DataToShell::ScenesReplaced {
            scenes: vec![LIVE],
            successor: MARKS,
        };
        data(&mut presenter, marker, now).expect("replacement");
        let effects = marked(&mut presenter, RUN, MARKS, now);
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("first mark");
        let mut second = second_mark(MARKS);
        let DataToShell::SceneStepCommit { step, .. } = &mut second else {
            unreachable!();
        };
        step.start = Start::Now;
        let effects = data(&mut presenter, second, now).expect("second mark");
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("second prepared");
        presenter.advance(GENERATION, now).expect("first mark");
        presenter.sample_at(now).expect("handoff");
        let frames = presenter.frames();
        let mut deferred = None;
        assert!(!frames.borrow().paint_with(|ticket, _, _| {
            if ticket.scene == MARKS {
                deferred = Some(ticket);
            }
            Ok::<_, ()>(super::super::Drawn::Later)
        }));
        assert_eq!(
            frames.borrow().swap().unwrap().replaced,
            [Some(LIVE), None, None, None]
        );
        assert!(
            presenter.overlays(),
            "the stage can still retain the overlay"
        );
        let mut switch = AppSwitch::new(40);
        assert_eq!(switch.update(&presenter), Some(Hook::Start));
        let first = deferred.expect("first epoch");
        if paint_first {
            assert!(frames.borrow().presented(first));
            let next = ms(now, 1);
            presenter.begin_painted(next);
            presenter.advance(GENERATION, next).expect("second mark");
            presenter.sample_at(next).expect("second sample");
            assert_eq!(super::activated(&presenter, MARKS), 2);
            assert_eq!(frames.borrow().swap(), None);
            assert_eq!(switch.update(&presenter), Some(Hook::Stop));
            begin(&mut presenter, SECOND, next);
            let late = presenter
                .app_switched(Instant::now(), next)
                .expect("late switch");
            assert!(late.is_empty());
            assert_eq!(scene_ids(&presenter), [MARKS, SECOND]);
            continue;
        }
        let effects = presenter.app_switched(Instant::now(), now).expect("switch");
        if peers.contains(&survivor) {
            assert_eq!(effects.len(), 1);
            assert_eq!(controls(&effects), [&cleared(&[survivor])]);
        } else {
            assert!(effects.is_empty());
        }
        assert_eq!(frames.borrow().swap(), None);
        assert_eq!(frames.borrow().on_screen(), [Some(MARKS), None, None, None]);
        assert!(!presenter.overlays());
        presenter.advance(GENERATION, ms(now, 1)).expect("redraw");
        assert_eq!(super::activated(&presenter, MARKS), 1);
        assert!(frames.borrow().presented(first));
        presenter.advance(GENERATION, ms(now, 2)).expect("painted");
        assert_eq!(super::activated(&presenter, MARKS), 2);
        assert_eq!(counts(&log), (1, 0));
    }
}

#[test]
fn a_switch_between_the_marker_and_the_screen_begin_keeps_the_first_paint_guard() {
    use kumochi_scene::record::Start;

    let (mut presenter, now, _log) = watched();
    // One shown overlay, which the replacement will freeze.
    begin(&mut presenter, LIVE, now);
    let effects = commit_as(&mut presenter, RUN, LIVE, 0, rect("a"), now).expect("a step");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("overlay prepared");
    presenter.advance(GENERATION, now).expect("activate");
    presenter.sample_at(now).expect("sample");
    super::paint_shown(&mut presenter, now);
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    let marker = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: MARKS,
    };
    data(&mut presenter, marker, now).expect("replacement");
    // The switch lands in the gap: the frozen overlay goes, the successor record stays.
    let effects = presenter.app_switched(Instant::now(), now).expect("switch");
    assert!(effects.is_empty(), "no live ID to clear");
    // The successor begins only now, with two ready steps.
    let effects = marked(&mut presenter, RUN, MARKS, now);
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("first mark");
    let mut second = second_mark(MARKS);
    let DataToShell::SceneStepCommit { step, .. } = &mut second else {
        unreachable!();
    };
    step.start = Start::Now;
    let effects = data(&mut presenter, second, now).expect("second mark");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("second prepared");
    presenter
        .advance(GENERATION, now)
        .expect("first activation");
    presenter.sample_at(now).expect("handoff");
    let frames = presenter.frames();
    let mut deferred = None;
    assert!(!frames.borrow().paint_with(|ticket, _, _| {
        if ticket.scene == MARKS {
            deferred = Some(ticket);
        }
        Ok::<_, ()>(super::super::Drawn::Later)
    }));
    presenter.advance(GENERATION, ms(now, 1)).expect("waits");
    assert_eq!(
        super::activated(&presenter, MARKS),
        1,
        "the second step waits for the first paint"
    );
    let first = deferred.expect("a mark ticket");
    assert!(frames.borrow().presented(first));
    presenter.advance(GENERATION, ms(now, 2)).expect("painted");
    assert_eq!(super::activated(&presenter, MARKS), 2);
}

#[test]
fn a_switch_keeps_the_inline_picture_in_a_mixed_replacement() {
    use kumochi_scene::record::Surface;

    let (mut presenter, now) = live();
    for (scene, surface) in [(LIVE, Surface::Overlay), (SECOND, Surface::Inline)] {
        let mut header = super::header();
        header.begin.surface = surface;
        let frame = DataToShell::SceneBegin { scene, header };
        data(&mut presenter, frame, now).expect("begin");
        let effects = commit_as(&mut presenter, RUN, scene, 0, rect("a"), now).expect("step");
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("prepared");
    }
    presenter.advance(GENERATION, now).expect("activate");
    presenter.sample_at(now).expect("sample");
    super::paint_shown(&mut presenter, now);
    let replacement = DataToShell::ScenesReplaced {
        scenes: vec![LIVE, SECOND],
        successor: SceneId(32),
    };
    data(&mut presenter, replacement, now).expect("replacement");
    assert_eq!(
        presenter.on_screen(),
        [Some(LIVE), Some(SECOND), None, None]
    );
    assert!(
        presenter
            .app_switched(Instant::now(), now)
            .expect("switch")
            .is_empty()
    );
    assert_eq!(presenter.on_screen(), [Some(SECOND), None, None, None]);
    let swap = presenter.frames.borrow().swap().expect("inline handoff");
    assert_eq!(swap.replaced, [None, Some(SECOND), None, None]);
    assert!(!presenter.overlays());
}

#[test]
fn a_clear_drops_the_marks_admission_that_still_waits_for_a_worker_slot() {
    let (mut presenter, now, mut zombies) = super::exhausted();
    presenter.watch_sources(Box::new(Scripted {
        log: Rc::default(),
        starts: true,
    }));
    presenter
        .set_display(Some(DISPLAY), now)
        .expect("a display");
    let marks = SceneId(40);
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    arrive(&mut presenter, begin_frame(marks), now).expect("a screen scene");
    let effects = arrive(&mut presenter, mark_frame(RUN, marks), now).expect("a first mark");
    assert!(effects.is_empty(), "no slot and no credit yet");
    assert_eq!(presenter.deadline(), Some(ms(now, 250)));
    let effects = presenter.screen_changed(now).expect("a change");
    assert_eq!(controls(&effects), [&cleared(&[marks])]);
    assert_eq!(credit(&effects), FRAME);
    assert_eq!(presenter.deadline(), None);
    // A slot frees: no lane is left to send for a scene that is gone.
    let zombie = zombies.pop().expect("a held slot");
    let effects = presenter
        .completed(zombie.run(&mut Shaper), now)
        .expect("a stale answer");
    assert!(effects.is_empty());
    assert!(!presenter.holds_scenes());
}

#[test]
fn the_brain_s_replacement_passes_the_watch_to_the_run_s_next_screen_scene() {
    let (mut presenter, now, log, _) = shown();
    let unrelated = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: SceneId(32),
    };
    data(&mut presenter, unrelated, now).expect("unrelated marker");
    assert_eq!(scene_ids(&presenter), [MARKS]);
    let effects = data(&mut presenter, replaced_by(SECOND), now).expect("the marker");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (1, 0), "the run's watch goes on");
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(only_job(effects).scene(), SECOND);
    assert_eq!(scene_ids(&presenter), [SECOND]);
    assert_eq!(presenter.frames.borrow().retirement_bytes(), 0);
    assert_eq!(counts(&log), (1, 0));
    // The successor is watched as the first scene was, with the same bit.
    set(&log);
    let effects = presenter.source_woke(now).expect("a wake");
    assert_eq!(controls(&effects), [&cleared(&[SECOND])]);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_replacement_held_behind_the_marks_own_admission_still_passes_the_watch() {
    let (mut presenter, now, log, _) = shown();
    let admission =
        only_admission(arrive(&mut presenter, second_mark(MARKS), now).expect("a second step"));
    for held in [replaced_by(SECOND), begin_frame(SECOND)] {
        assert!(arrive(&mut presenter, held, now).expect("held").is_empty());
    }
    let effects = arrive(&mut presenter, mark_frame(RUN, SECOND), now).expect("a first mark");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(
        credit(&effects),
        3 * FRAME,
        "the cancelled step, the marker and the begin"
    );
    let successor = only_admission(effects);
    assert_eq!(scene_ids(&presenter), [SECOND]);
    assert_eq!(counts(&log), (1, 0));
    let late = presenter
        .completed(admission.run(), now)
        .expect("a late answer");
    assert!(late.is_empty());
    let effects = presenter.completed(successor.run(), now).expect("admitted");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(credit(&effects), FRAME);
    assert_eq!(only_job(effects).scene(), SECOND);
    assert_eq!(presenter.frames.borrow().retirement_bytes(), 0);
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn a_handoff_that_fails_or_never_comes_ends_the_watch() {
    /// The shown scene replaced, its successor not yet begun.
    fn passing() -> (Presenter, Instant, Rc<RefCell<Log>>) {
        let (mut presenter, now, log, _) = shown();
        data(&mut presenter, replaced_by(SECOND), now).expect("the marker");
        assert_eq!(counts(&log), (1, 0));
        (presenter, now, log)
    }
    // The successor's first mark is another run's.
    let (mut presenter, now, log) = passing();
    let effects = marked(&mut presenter, OTHER, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    assert_eq!(counts(&log), (1, 1));
    // The successor is no screen scene.
    let (mut presenter, now, log) = passing();
    begin(&mut presenter, SECOND, now);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(scene_ids(&presenter), [SECOND]);
    // The run ends with no successor shown; a late one is skipped.
    let (mut presenter, now, log) = passing();
    presenter.run_ended(OTHER, now);
    assert_eq!(counts(&log), (1, 0));
    presenter.run_ended(RUN, now);
    assert_eq!(counts(&log), (1, 1));
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
    // The user clears before the successor begins.
    let (mut presenter, now, log) = passing();
    let effects = presenter.clear(now).expect("the user's clear");
    assert_eq!(controls(&effects), [&clear_drawing(vec![SECOND])]);
    assert_eq!(counts(&log), (1, 1));
    // Another screen scene of the run is not the declared successor.
    let (mut presenter, now, log) = passing();
    let effects = marked(&mut presenter, RUN, SceneId(32), now);
    assert_eq!(controls(&effects), [&skipped(SceneId(32))]);
    assert_eq!(counts(&log), (1, 0));
    // A scene whose run has ended passes nothing on.
    let (mut presenter, now, log, _) = shown();
    presenter.run_ended(RUN, now);
    data(&mut presenter, replaced_by(SECOND), now).expect("the marker");
    assert_eq!(counts(&log), (1, 1));
    let effects = marked(&mut presenter, RUN, SECOND, now);
    assert_eq!(controls(&effects), [&skipped(SECOND)]);
}

#[test]
fn a_first_mark_or_a_name_at_the_unnamed_limit_is_late_before_the_watchdog_runs() {
    // Before the limit an unnamed release skips a first mark and goes on listening.
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    let effects = marked(&mut presenter, RUN, MARKS, ms(now, 29_999));
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert_eq!(counts(&log), (1, 0));

    // No tick comes first: the frame itself finds the limit passed.
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    let effects = marked(&mut presenter, RUN, MARKS, ms(now, 30_000));
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(presenter.marks_skipped(), None);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(presenter.deadline(), None);

    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, ms(now, 30_000));
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(presenter.deadline(), None);
    let effects = marked(&mut presenter, RUN, MARKS, ms(now, 30_000));
    assert_eq!(controls(&effects), [&skipped(MARKS)]);

    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, ms(now, 29_999));
    assert_eq!(presenter.deadline(), None);
    assert!(
        presenter
            .tick(ms(now, 30_000))
            .expect("named watch")
            .is_empty()
    );
    assert_eq!(counts(&log), (1, 0));
    let far_after_release = ms(now, 3_600_000);
    assert!(
        presenter
            .tick(far_after_release)
            .expect("named watch stays armed")
            .is_empty()
    );
    let effects = marked(&mut presenter, RUN, MARKS, far_after_release);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn a_first_mark_before_the_run_is_named_is_skipped_and_the_named_run_s_still_shows() {
    // An earlier hold's scene, queued before either hold's first state, comes under the new
    // release: its run is newer than the release and is not the hold's.
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    for (old, scene) in [(AFTER, SceneId(32)), (RunId(3), SceneId(33))] {
        let effects = marked(&mut presenter, old, scene, now);
        assert_eq!(controls(&effects), [&skipped(scene)]);
        assert_eq!(presenter.marks_skipped(), None);
    }
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(
        counts(&log),
        (1, 0),
        "the watch still expects the hold's own"
    );
    presenter.screen_run(OTHER, now);
    let effects = marked(&mut presenter, OTHER, SECOND, now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [SECOND]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn a_frame_at_the_time_limit_clears_the_marks_before_the_watchdog_runs() {
    let (mut presenter, now, log, _) = shown();
    presenter.run_ended(RUN, now);
    let effects = data(&mut presenter, begin_frame(SECOND), ms(now, 59_999)).expect("a begin");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [MARKS, SECOND]);
    // The run's next first mark comes at the limit: the shown marks go and it isn't shown.
    let effects =
        commit_as(&mut presenter, RUN, SECOND, 0, mark(), ms(now, 60_000)).expect("a first mark");
    assert_eq!(controls(&effects), [&cleared(&[MARKS, SECOND])]);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_run_s_end_before_any_name_leaves_the_unnamed_watch_to_its_own_limit() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    assert_eq!(presenter.deadline(), Some(ms(now, 30_000)));
    for run in [AFTER, RUN] {
        presenter.run_ended(run, ms(now, 10_000));
        assert_eq!(counts(&log), (1, 0));
        assert_eq!(presenter.deadline(), Some(ms(now, 30_000)));
    }
    // With no name the release's own limit ends the watch, not one counted from that end.
    assert!(presenter.tick(ms(now, 29_999)).expect("a tick").is_empty());
    assert_eq!(counts(&log), (1, 0));
    assert!(presenter.tick(ms(now, 30_000)).expect("a tick").is_empty());
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(presenter.deadline(), None);
    // A late name brings nothing back.
    presenter.screen_run(RUN, ms(now, 30_000));
    assert_eq!(presenter.deadline(), None);
    let effects = marked(&mut presenter, RUN, MARKS, ms(now, 30_000));
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(counts(&log), (1, 1));
    assert_eq!(presenter.marks_skipped(), None);
}

#[test]
fn a_wake_queued_before_a_release_changes_nothing_after_it() {
    let (mut presenter, now, log, _) = shown();
    // A source sets the bit and queues its wake; the next hold's release comes first.
    set(&log);
    let effects = release(&mut presenter, RUN, now);
    presenter.screen_run(OTHER, now);
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert!(presenter.source_woke(now).expect("the old wake").is_empty());
    let effects = marked(&mut presenter, OTHER, SECOND, now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [SECOND]);

    // A frame consumed the bit before its wake was handled; then the next hold was released.
    set(&log);
    let effects = presenter.tick(now).expect("a tick");
    assert_eq!(controls(&effects), [&cleared(&[SECOND])]);
    let old = log.borrow().bit.clone().expect("old source");
    release(&mut presenter, OTHER, now);
    presenter.screen_run(RunId(7), now);
    assert!(presenter.source_woke(now).expect("the old wake").is_empty());
    let effects = marked(&mut presenter, RunId(7), SceneId(32), now);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [SceneId(32)]);

    assert!(old.set(), "the retired listener can still fire");
    assert!(
        presenter
            .source_woke(now)
            .expect("retired source wake")
            .is_empty()
    );
    assert_eq!(scene_ids(&presenter), [SceneId(32)]);
    set(&log);
    let effects = presenter.source_woke(now).expect("current source wake");
    assert_eq!(controls(&effects), [&cleared(&[SceneId(32)])]);
}

/// The reason words of the "screen marks cleared" lines `road` logs after its marks are shown.
fn reasons(road: impl FnOnce(&mut Presenter, Instant)) -> Vec<String> {
    let (mut presenter, now, _, _) = shown();
    let log = logged(|| road(&mut presenter, now));
    log.lines()
        .filter_map(|line| line.split_once("screen marks cleared reason="))
        .map(|(_, reason)| reason.trim().trim_matches('"').to_owned())
        .collect()
}

#[test]
fn every_road_that_takes_shown_marks_down_logs_one_fixed_word() {
    type Road = fn(&mut Presenter, Instant);
    let roads: [(Road, &str); 11] = [
        (|p, now| drop(p.screen_changed(now)), "changed"),
        (|p, now| drop(p.set_display(None, now)), "display"),
        (|p, now| drop(p.screen_off(now)), "off"),
        (|p, now| drop(release(p, RUN, now)), "release"),
        (
            |p, now| {
                p.run_ended(RUN, now);
                drop(p.tick(ms(now, 60_000)));
            },
            "limit",
        ),
        (|p, now| drop(marked(p, RUN, SECOND, now)), "left"),
        (|p, now| drop(data(p, replaced_by(SECOND), now)), "left"),
        (
            |p, now| {
                p.run_ended(RUN, now);
                drop(data(p, replaced_by(SECOND), now));
            },
            "left",
        ),
        (|p, now| drop(p.clear(now)), "left"),
        (
            |p, now| {
                let scenes = vec![MARKS];
                drop(data(p, DataToShell::ScenesRemoved { scenes }, now));
            },
            "left",
        ),
        (|p, _| p.disconnected(), "left"),
    ];
    for (at, (road, word)) in roads.into_iter().enumerate() {
        assert_eq!(reasons(road), [word], "road {at}");
    }
    // Marks that were never shown leave no line.
    let (mut presenter, now, _) = watched();
    release(&mut presenter, AFTER, now);
    data(&mut presenter, begin_frame(MARKS), now).expect("a screen scene");
    presenter.disconnected();
}

#[test]
fn each_release_hands_the_sources_the_talk_keys_still_down() {
    let (mut presenter, now, log) = watched();
    for (after, held) in [
        (
            AFTER,
            TalkHeld([crate::input::PhysicalKey::new(0x1D), None, None, None]),
        ),
        (
            RUN,
            TalkHeld([None, crate::input::PhysicalKey::new(0x38), None, None]),
        ),
        (OTHER, TalkHeld::default()),
    ] {
        presenter
            .screen_released(after, held, now)
            .expect("a release");
        assert_eq!(log.borrow().held, Some(held));
    }
    assert_eq!(counts(&log), (3, 2));
}

/// A watch with its first mark shown and that mark prepared, ready to be activated.
fn prepared() -> (Presenter, Instant, Rc<RefCell<Log>>) {
    let (mut presenter, now, log, effects) = shown();
    let effects = presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    assert!(effects.is_empty());
    (presenter, now, log)
}

/// The frame after a clear: nothing is activated and nothing is visible.
fn nothing_shows(presenter: &mut Presenter, now: Instant) {
    assert!(
        presenter
            .advance(GENERATION, now)
            .expect("a frame")
            .is_empty()
    );
    let (sample, effects) = presenter.sample_at(now).expect("a sample");
    assert!(!sample.visible);
    assert!(effects.is_empty());
    assert_eq!(scene_ids(presenter), []);
}

#[test]
fn a_due_activation_finds_the_marks_cleared_by_a_pending_wake_or_a_due_limit() {
    // Unchanged and inside the limit, the prepared mark is activated and seen.
    let (mut presenter, now, log) = prepared();
    presenter.run_ended(RUN, now);
    let at = ms(now, 59_999);
    assert!(
        presenter
            .advance(GENERATION, at)
            .expect("a frame")
            .is_empty()
    );
    assert!(presenter.sample_at(at).expect("a sample").0.visible);
    assert_eq!(counts(&log), (1, 0));

    // A source set the bit and its wake is still queued behind the frame.
    let (mut presenter, now, log) = prepared();
    set(&log);
    let effects = presenter.advance(GENERATION, now).expect("a frame");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(effects.len(), 1);
    assert_eq!(counts(&log), (1, 1));
    nothing_shows(&mut presenter, now);
    assert!(presenter.source_woke(now).expect("the wake").is_empty());

    // The limit is due and the watchdog hasn't run.
    let (mut presenter, now, log) = prepared();
    presenter.run_ended(RUN, now);
    let at = ms(now, 60_000);
    let effects = presenter.advance(GENERATION, at).expect("a frame");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(effects.len(), 1);
    assert_eq!(counts(&log), (1, 1));
    nothing_shows(&mut presenter, at);
    assert!(presenter.tick(at).expect("the watchdog").is_empty());
}

#[test]
fn a_frame_is_not_sampled_with_marks_a_pending_wake_or_a_due_limit_takes() {
    let (mut presenter, now, log) = prepared();
    presenter.advance(GENERATION, now).expect("activation");
    assert!(presenter.sample_at(now).expect("a sample").0.visible);
    set(&log);
    let (sample, effects) = presenter.sample_at(now).expect("a sample");
    assert!(!sample.visible);
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(effects.len(), 1);
    assert_eq!(counts(&log), (1, 1));
    nothing_shows(&mut presenter, now);

    let (mut presenter, now, log) = prepared();
    presenter.advance(GENERATION, now).expect("activation");
    presenter.run_ended(RUN, now);
    assert!(
        presenter
            .sample_at(ms(now, 59_999))
            .expect("a sample")
            .0
            .visible
    );
    let at = ms(now, 60_000);
    let (sample, effects) = presenter.sample_at(at).expect("a sample");
    assert!(!sample.visible);
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(effects.len(), 1);
    assert_eq!(counts(&log), (1, 1));
    nothing_shows(&mut presenter, at);
}

#[test]
fn a_queued_answer_cannot_publish_marks_a_pending_wake_or_a_due_limit_takes() {
    // The mark's preparation is out when a source sets the bit; its answer comes first.
    let (mut presenter, now, log, effects) = shown();
    let job = only_job(effects);
    set(&log);
    let effects = presenter
        .completed(job.run(&mut Shaper), now)
        .expect("a stale answer");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(effects.len(), 1);
    assert_eq!(counts(&log), (1, 1));
    nothing_shows(&mut presenter, now);
    assert!(presenter.source_woke(now).expect("the wake").is_empty());

    // The same answer at the due limit, before the watchdog.
    let (mut presenter, now, log, effects) = shown();
    let job = only_job(effects);
    presenter.run_ended(RUN, now);
    let at = ms(now, 60_000);
    let effects = presenter
        .completed(job.run(&mut Shaper), at)
        .expect("a stale answer");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(effects.len(), 1);
    assert_eq!(counts(&log), (1, 1));
    nothing_shows(&mut presenter, at);

    // The marks' own admission is out, with an ordinary step held behind it.
    let (mut presenter, now, log, admission) = admitting();
    set(&log);
    let effects = presenter
        .completed(admission.run(), now)
        .expect("a stale answer");
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(credit(&effects), FRAME, "the cancelled mark's credit, once");
    assert_eq!(counts(&log), (1, 1));
    // The held step goes on, and the marks' answer admitted nothing.
    let live = only_admission(effects);
    assert_eq!(scene_ids(&presenter), [LIVE]);
    let effects = presenter.completed(live.run(), now).expect("admitted");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(only_job(effects).scene(), LIVE);
}

#[test]
fn a_newer_run_that_is_not_the_hold_s_ending_before_the_name_leaves_the_watch_to_the_hold() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    // Another run, newer than the release, marks and ends before the hold's run is named.
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    let later = ms(now, 10_000);
    presenter.run_ended(RUN, later);
    assert_eq!(counts(&log), (1, 0), "the sources listen on, started once");
    assert_eq!(presenter.deadline(), Some(ms(now, 30_000)));
    nothing_shows(&mut presenter, later);
    // The hold's run is named before the release's limit, and its mark shows.
    presenter.screen_run(OTHER, later);
    let effects = marked(&mut presenter, OTHER, SECOND, later);
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [SECOND]);
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn a_begun_screen_scene_with_no_mark_shows_nothing() {
    let (mut presenter, now, _) = watched();
    release(&mut presenter, AFTER, now);
    let effects = data(&mut presenter, begin_frame(MARKS), now).expect("a screen scene");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [MARKS]);
    assert!(
        presenter
            .advance(GENERATION, now)
            .expect("a frame")
            .is_empty()
    );
    let (sample, effects) = presenter.sample_at(ms(now, 500)).expect("a sample");
    assert!(!sample.visible);
    assert!(effects.is_empty());
}

#[test]
fn a_sample_that_clears_the_marks_reports_a_held_frame_the_mirror_rejects() {
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    arrive(&mut presenter, begin_frame(MARKS), now).expect("a screen scene");
    let effects = arrive(&mut presenter, mark_frame(RUN, MARKS), now).expect("a first mark");
    let _admission = only_admission(effects);
    // A step of a scene that never began waits behind the marks' admission.
    let orphan = DataToShell::SceneStepCommit {
        run: RUN,
        scene: SECOND,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    assert!(
        arrive(&mut presenter, orphan, now)
            .expect("held")
            .is_empty()
    );
    set(&log);
    assert_eq!(presenter.sample_at(now).err(), Some(Broken::Order));
}

#[test]
fn a_first_mark_whose_view_cannot_be_placed_is_skipped_once_and_shows_nothing() {
    for display in [None, Some(ELSEWHERE)] {
        let (mut presenter, now, log) = watched();
        assert!(
            presenter
                .set_display(display, now)
                .expect("a display")
                .is_empty()
        );
        release(&mut presenter, AFTER, now);
        let mut effects = Vec::new();
        let lines = logged(|| effects = marked(&mut presenter, RUN, MARKS, now));
        assert_eq!(controls(&effects), [&skipped(MARKS)]);
        assert_eq!(
            lines
                .matches("screen marks skipped reason=\"display\"")
                .count(),
            1
        );
        assert_eq!(lines.matches("screen marks").count(), 1);
        assert_eq!(presenter.marks_skipped(), Some(RUN));
        assert_eq!(counts(&log), (1, 1));
        nothing_shows(&mut presenter, now);
        // The display coming back undoes nothing: the run's next screen scene isn't shown.
        assert!(
            presenter
                .set_display(Some(DISPLAY), now)
                .expect("a display")
                .is_empty()
        );
        let effects = marked(&mut presenter, RUN, SECOND, now);
        assert_eq!(controls(&effects), [&skipped(SECOND)]);
    }

    // The same while the scene's begin is still held behind another scene's admission.
    let (mut presenter, now, log) = watched();
    presenter
        .set_display(Some(ELSEWHERE), now)
        .expect("a display");
    begin(&mut presenter, LIVE, now);
    release(&mut presenter, AFTER, now);
    let frame = DataToShell::SceneStepCommit {
        run: RUN,
        scene: LIVE,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    let admission = only_admission(arrive(&mut presenter, frame, now).expect("a step"));
    assert!(
        arrive(&mut presenter, begin_frame(MARKS), now)
            .expect("held")
            .is_empty()
    );
    let effects = arrive(&mut presenter, mark_frame(RUN, MARKS), now).expect("held");
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert_eq!(counts(&log), (1, 1));
    let effects = presenter.completed(admission.run(), now).expect("admitted");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [LIVE]);
}

#[test]
fn an_unplaceable_first_mark_is_skipped_while_the_marks_that_were_up_are_cleared() {
    // The older scene is up; the next one's picture is of the display beside the overlay's.
    let (mut presenter, now, log, _) = shown();
    let effects = data(&mut presenter, begin_elsewhere(SECOND), now).expect("a screen scene");
    assert_eq!(controls(&effects).len(), 0);
    let mut effects = Vec::new();
    let lines = logged(|| {
        effects = commit_as(&mut presenter, RUN, SECOND, 0, mark(), now).expect("a first mark");
    });
    // The brain hears a skip for the scene that never showed, and a clear only for the other.
    assert_eq!(controls(&effects), [&skipped(SECOND), &cleared(&[MARKS])]);
    assert_eq!(
        lines
            .matches("screen marks skipped reason=\"display\"")
            .count(),
        1
    );
    assert_eq!(
        lines
            .matches("screen marks cleared reason=\"display\"")
            .count(),
        1
    );
    assert_eq!(lines.matches("screen marks").count(), 2);
    assert_eq!(counts(&log), (1, 1));
    nothing_shows(&mut presenter, now);

    // The same while the scene's begin is still held behind another scene's admission.
    let (mut presenter, now, log, _) = shown();
    begin(&mut presenter, LIVE, now);
    let frame = DataToShell::SceneStepCommit {
        run: RUN,
        scene: LIVE,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    let admission = only_admission(arrive(&mut presenter, frame, now).expect("a step"));
    assert!(
        arrive(&mut presenter, begin_elsewhere(SECOND), now)
            .expect("held")
            .is_empty()
    );
    let effects = arrive(&mut presenter, mark_frame(RUN, SECOND), now).expect("held");
    assert_eq!(controls(&effects), [&skipped(SECOND), &cleared(&[MARKS])]);
    assert_eq!(counts(&log), (1, 1));
    let effects = presenter.completed(admission.run(), now).expect("admitted");
    assert_eq!(controls(&effects).len(), 0);
    assert_eq!(scene_ids(&presenter), [LIVE]);
}

#[test]
fn another_app_in_front_clears_shown_marks_under_its_own_word_and_skips_expected_ones() {
    let (mut presenter, now, log, _) = shown();
    let bit = log.borrow().bit.clone().expect("started sources");
    assert!(bit.set_foreground());
    let mut effects = Vec::new();
    let lines = logged(|| effects = presenter.source_woke(now).expect("a wake"));
    assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
    assert_eq!(
        lines
            .matches("screen marks cleared reason=\"foreground\"")
            .count(),
        1
    );
    assert_eq!(lines.matches("screen marks").count(), 1);
    assert_eq!(scene_ids(&presenter), []);
    assert_eq!(counts(&log), (1, 1));
    assert!(!bit.is_set(), "the wake read the bit");

    // Before the first mark the switch is kept, and the mark it would have stood on is skipped.
    let (mut presenter, now, log) = watched();
    release(&mut presenter, AFTER, now);
    presenter.screen_run(RUN, now);
    log.borrow()
        .bit
        .as_ref()
        .expect("started sources")
        .set_foreground();
    assert!(
        !presenter.screen_unchanged(),
        "a pending capture is invalidated"
    );
    let effects = marked(&mut presenter, RUN, MARKS, now);
    assert_eq!(controls(&effects), [&skipped(MARKS)]);
    assert_eq!(presenter.marks_skipped(), Some(RUN));
    assert_eq!(counts(&log), (1, 1));
}

#[test]
fn a_shown_scene_whose_display_changes_is_cleared_under_the_word_display() {
    for display in [None, Some(ELSEWHERE)] {
        let (mut presenter, now, log, _) = shown();
        let mut effects = Vec::new();
        let lines = logged(|| effects = presenter.set_display(display, now).expect("a display"));
        assert_eq!(controls(&effects), [&cleared(&[MARKS])]);
        assert_eq!(effects.len(), 1);
        assert_eq!(
            lines
                .matches("screen marks cleared reason=\"display\"")
                .count(),
            1
        );
        assert_eq!(lines.matches("screen marks").count(), 1);
        assert_eq!(counts(&log), (1, 1));
        assert!(
            presenter
                .set_display(display, now)
                .expect("the same display")
                .is_empty()
        );
        nothing_shows(&mut presenter, now);
    }

    // The display the marks were placed on, given again, changes nothing.
    let (mut presenter, now, log, _) = shown();
    assert!(
        presenter
            .set_display(Some(DISPLAY), now)
            .expect("the same display")
            .is_empty()
    );
    assert_eq!(scene_ids(&presenter), [MARKS]);
    assert_eq!(counts(&log), (1, 0));
}

#[test]
fn a_display_known_after_the_begin_places_the_scene_before_its_first_mark() {
    for discover_late in [false, true] {
        let (mut presenter, now, _) = watched();
        if discover_late {
            presenter.set_display(None, now).expect("no display");
        }
        release(&mut presenter, AFTER, now);
        presenter.screen_run(RUN, now);
        data(&mut presenter, begin_frame(MARKS), now).expect("a screen scene");
        if discover_late {
            presenter
                .set_display(Some(DISPLAY), now)
                .expect("a display");
        }
        let effects = commit_as(&mut presenter, RUN, MARKS, 0, mark(), now).expect("a first mark");
        assert_eq!(controls(&effects).len(), 0);
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("prepared");
        presenter.advance(GENERATION, now).expect("activation");
        assert!(presenter.sample_at(now).expect("a sample").0.visible);
        let mut marks = Vec::new();
        let mut painted = 0;
        assert!(!presenter.frames().borrow().paint(|frame, _| {
            painted += 1;
            marks.extend(
                frame
                    .items()
                    .iter()
                    .map(|item| [item.transform.0[0].to_bits(), item.transform.0[3].to_bits()]),
            );
            Ok::<_, ()>(())
        }));
        assert_eq!(painted, 1);
        assert_eq!(marks, [TWICE], "late display discovery: {discover_late}");
    }
}

/// 1,280 picture pixels across a 2,560-pixel display at 100%: two logical pixels each.
const TWICE: [u32; 2] = [2.0_f32.to_bits(); 2];

#[test]
fn the_frame_checks_allocate_nothing_while_nothing_changed() {
    let (mut presenter, now, _) = prepared();
    presenter.advance(GENERATION, now).expect("activation");
    assert!(presenter.sample_at(now).expect("a sample").0.visible);
    assert!(presenter.listening);
    let at = ms(now, 7);
    let (shown, [allocations, _], _) = crate::allocation::usage(|| {
        let effects = presenter.advance(GENERATION, at).expect("a frame");
        let (sample, sampled) = presenter.sample_at(at).expect("a sample");
        effects.is_empty() && sampled.is_empty() && sample.visible
    });
    assert!(shown);
    assert_eq!(allocations, 0);
}
