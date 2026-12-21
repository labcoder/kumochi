use std::{sync::atomic::Ordering, time::Instant};

use kumochi_protocol::message::{DataToShell, MAX_VISIBLE_SCENES, SceneId, ThreadId};
use kumochi_scene::{
    SceneEvent,
    deferred::Deferred,
    geom::{Rect, Vec2},
    limits::MAX_RESIDENT_BYTES,
    record::Surface,
};

use super::super::fixture::{self, LIVE, Shaper};
use super::super::snapshot::Source;
use super::super::tests::painted_rects;
use super::*;
use crate::threads::DrawingKey;

const STORED: SceneId = SceneId(7);
const REQUEST: u32 = 11;

fn stored() -> StoredDrawing {
    StoredDrawing {
        key: DrawingKey {
            thread: ThreadId(3),
            scene: STORED,
        },
        request: REQUEST,
        source: Deferred::new(
            Source {
                scene: STORED,
                header: fixture::header(),
                revision: 1,
                committed: 1,
                log: vec![SceneEvent::Step {
                    revision: 1,
                    step: Arc::new(fixture::rect("stored")),
                }],
            },
            0,
        ),
    }
}

/// `stored`, with a standalone diagram in it instead of one rectangle.
fn stored_diagram() -> StoredDrawing {
    let mut stored = stored();
    let mut source = (*stored.source).clone();
    source.log = vec![SceneEvent::Step {
        revision: 1,
        step: Arc::new(fixture::step(
            r#"{"step":{"id":"d","put":[{"diagram":{"id":"d"}},{"node":{"id":"a","in":"d","label":"A"}}]}}"#,
        )),
    }];
    stored.source = Deferred::new(source, 0);
    stored
}

/// A live presenter showing the stored drawing's still.
fn shown() -> (Presenter, Instant) {
    let (mut presenter, now) = fixture::live();
    let job = fixture::recovery(presenter.show_preview(stored()).expect("idle"));
    let effects = presenter
        .completed(job.run(&mut Shaper), now)
        .expect("the replay answers");
    assert!(effects.is_empty(), "nothing reaches the brain");
    assert!(presenter.preview_shown());
    (presenter, now)
}

fn visible(presenter: &mut Presenter, now: Instant) -> bool {
    let (sample, effects) = presenter.sample_at(now).expect("a sample");
    assert!(effects.is_empty());
    sample.visible
}

/// An idle host replays the stored drawing off the UI thread and paints its still, which is never
/// live membership. Mutations: leave it out of the sample; count it on screen.
#[test]
fn an_idle_host_shows_the_stored_drawing_outside_live_membership() {
    let (mut presenter, now) = shown();
    assert_eq!(presenter.preview(), Some(REQUEST));
    assert!(visible(&mut presenter, now));
    presenter.frames.borrow_mut().shown = true;
    assert_eq!(presenter.on_screen(), [None; MAX_VISIBLE_SCENES]);
    assert!(!presenter.holds_scenes());
}

/// Live work owns the host: a stored drawing is refused while a scene is up, and a live scene's
/// first frame ends one shown. Mutations: skip the idle check; keep the preview on a live frame.
#[test]
fn live_work_refuses_or_ends_a_stored_drawing() {
    let (mut presenter, now) = fixture::live();
    fixture::begin(&mut presenter, LIVE, now);
    assert_eq!(
        presenter.show_preview(stored()).err(),
        Some(PreviewRefused::Busy)
    );
    assert_eq!(presenter.preview(), None);

    let (mut presenter, now) = shown();
    let frame = DataToShell::SceneBegin {
        scene: LIVE,
        header: fixture::header(),
    };
    fixture::data(&mut presenter, frame, now).expect("a live scene");
    assert_eq!(presenter.preview(), None);
    assert_eq!(fixture::scene_ids(&presenter), [LIVE]);
}

/// Clear and the connection's end take a shown drawing down, and a replay answered after its end
/// installs nothing. Mutations: drop either end; install a stale answer.
#[test]
fn clear_disconnect_and_a_late_answer_leave_nothing_shown() {
    let (mut presenter, now) = shown();
    presenter.clear(now).expect("clear");
    assert_eq!(presenter.preview(), None);
    assert!(!visible(&mut presenter, now));

    let (mut presenter, now) = shown();
    presenter.disconnected();
    assert_eq!(presenter.preview(), None);
    assert!(!visible(&mut presenter, now));

    let (mut presenter, now) = fixture::live();
    let job = fixture::recovery(presenter.show_preview(stored()).expect("idle"));
    presenter.end_preview();
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("a late answer");
    assert_eq!(presenter.preview(), None);
    assert!(!visible(&mut presenter, now));
}

/// Only a settled overlay of this layout is replayed. Mutations: skip either check.
#[test]
fn another_layout_or_surface_is_unshowable() {
    let (mut presenter, _) = fixture::live();
    let mut old = stored();
    old.source.header.layout_version = LAYOUT_VERSION + 1;
    assert_eq!(
        presenter.show_preview(old).err(),
        Some(PreviewRefused::Unshowable)
    );
    let mut screen = stored();
    screen.source.header.begin.surface = Surface::Screen;
    assert_eq!(
        presenter.show_preview(screen).err(),
        Some(PreviewRefused::Unshowable)
    );
    assert_eq!(presenter.preview(), None);
}

/// A still whose charge would pass the residency limit is dropped: nothing installs and the ask
/// ends unavailable. Mutations: skip the charge check; keep the preview on a refused still.
#[test]
fn an_over_budget_still_is_dropped() {
    let (mut presenter, now) = fixture::live();
    let job = fixture::recovery(presenter.show_preview(stored()).expect("idle"));
    presenter
        .returned
        .store(MAX_RESIDENT_BYTES, Ordering::Relaxed);
    let effects = presenter
        .completed(job.run(&mut Shaper), now)
        .expect("the replay answers");
    assert!(effects.is_empty(), "nothing reaches the brain");
    assert_eq!(presenter.preview(), None);
    assert!(!presenter.preview_shown());
}

/// A frozen picture keeps the host busy until its retirement expires, so a stored drawing is
/// refused meanwhile. The retirement a real swap leaves is moved onto an idle host to show it
/// alone refuses. Mutations: skip the retirement check in `idle`.
#[test]
fn a_frozen_picture_refuses_a_stored_drawing() {
    let (mut presenter, now, job) = fixture::recovering(vec![(LIVE, fixture::rect("old"))]);
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("recovery");
    assert!(presenter.sample_at(now).expect("a sample").0.visible);
    presenter.frames.borrow_mut().shown = true;
    let next = SceneId(30);
    let replace = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: next,
    };
    fixture::data(&mut presenter, replace, now).expect("replacement marker");
    fixture::begin(&mut presenter, next, now);
    let steps = [
        fixture::step(r#"{"step":{"id":"empty","start":"now"}}"#),
        fixture::step(
            r#"{"step":{"id":"new","start":"now","put":[{"shape":{"id":"new","kind":"rect","box":[40,0,30,20],"enter":"none"}}]}}"#,
        ),
    ];
    for (index, step) in (0u32..).zip(steps) {
        let effects = fixture::commit_as(&mut presenter, fixture::RUN, next, index, step, now)
            .expect("admitted");
        let job = fixture::only_job(effects);
        presenter
            .completed(job.run(&mut Shaper), now)
            .expect("prepared");
    }
    presenter
        .advance(fixture::GENERATION, now)
        .expect("empty activation");
    assert!(presenter.frames.borrow().retirement_bytes() > 0, "frozen");
    let frozen = presenter.frames.borrow_mut().retirement.take();
    assert!(frozen.is_some(), "a retirement");
    let (mut presenter, _) = fixture::live();
    assert!(presenter.idle(), "the host is otherwise idle");
    presenter.frames.borrow_mut().retirement = frozen;
    assert!(!presenter.idle(), "the frozen picture alone is busy");
    assert_eq!(
        presenter.show_preview(stored()).err(),
        Some(PreviewRefused::Busy)
    );
}

fn next_stage() -> Rect {
    Rect {
        origin: Vec2::new(30.0, 40.0),
        size: Vec2::new(600.0, 400.0),
    }
}

/// The still a preview paints when its host was on `stage` before its replay ran.
fn shown_on(stage: Rect, now: Instant) -> Vec<Rect> {
    let (mut presenter, _) = fixture::live();
    assert!(presenter.set_stage(stage), "the host's first stage");
    let job = fixture::recovery(presenter.show_preview(stored()).expect("idle"));
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("the replay answers");
    presenter.frames.borrow_mut().shown = true;
    assert!(visible(&mut presenter, now));
    painted_rects(&presenter)
}

/// A shown still follows the host's stage: the moved pose repaints at once, exactly where a replay
/// shown on that stage would put it. Mutations: leave the still out of `set_stage`; forget its
/// frame's re-place.
#[test]
fn a_shown_preview_moves_onto_the_new_stage() {
    let (mut presenter, now) = shown();
    presenter.frames.borrow_mut().shown = true;
    assert!(visible(&mut presenter, now));
    let before = painted_rects(&presenter);
    assert_eq!(before.len(), 1, "one still");

    let stage = next_stage();
    assert!(presenter.set_stage(stage), "the stage changed");
    let (sample, effects) = presenter.sample_at(now).expect("a sample");
    assert!(effects.is_empty(), "nothing reaches the brain");
    assert!(sample.changed, "the moved still repaints");
    let after = painted_rects(&presenter);
    assert_ne!(after, before, "the still moved off the old stage");
    assert_eq!(after, shown_on(stage, now), "placed as shown there");
}

/// A still sampled before the host's first stage has no card to resolve; the first stage
/// resolves the one the sample could not, with the preview's palette. Mutations: keep the
/// resolved state of the sample; drop the still's re-place.
#[test]
fn the_first_stage_backs_a_preview_sampled_without_one() {
    let (mut presenter, now) = fixture::live();
    let job = fixture::recovery(presenter.show_preview(stored_diagram()).expect("idle"));
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("the replay answers");
    presenter.frames.borrow_mut().shown = true;
    assert!(visible(&mut presenter, now));
    assert_eq!(
        presenter.frames.borrow().backing(STORED),
        None,
        "a still on no stage has no card to back"
    );
    assert!(presenter.set_stage(next_stage()), "the host's first stage");
    assert!(
        presenter.frames.borrow().backing(STORED).is_some(),
        "the stage resolves the card, without a new activation"
    );
}

/// A stage change while the replay still runs lands the still on the latest stage.
#[test]
fn a_stage_change_during_recovery_places_the_still_on_the_latest_stage() {
    let (mut presenter, now) = fixture::live();
    let job = fixture::recovery(presenter.show_preview(stored()).expect("idle"));
    let stage = next_stage();
    assert!(presenter.set_stage(stage), "the stage changed");
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("the replay answers");
    presenter.frames.borrow_mut().shown = true;
    assert!(visible(&mut presenter, now));
    assert_eq!(painted_rects(&presenter), shown_on(stage, now));
}
