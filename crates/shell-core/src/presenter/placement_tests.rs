//! Placement follows the presenter's real install, cut, recovery and resample paths.
use super::{
    GENERATION, LIVE, Presenter, RUN, Shaper, Witness, acknowledge, arrive, begin,
    bound_everywhere, commit, commit_as, commit_frame, controls, data, described, header, kept,
    live, ms, only_job, painted_rects, presenter, recovering, recovery, rect, settle, snapshot,
    step,
};
use crate::presenter::{BACKING_RADIUS, Effect};
use kumochi_protocol::message::{ControlToBrain, DataToShell, MAX_VISIBLE_SCENES, RunId, SceneId};
use kumochi_scene::{
    Frame, WireId,
    geom::{Affine, Rect, Vec2},
    layout::CardRect,
    record::Others,
    theme::Theme,
};

fn stage() -> Rect {
    Rect {
        origin: Vec2::new(100.0, 200.0),
        size: Vec2::new(400.0, 300.0),
    }
}

const WIDE: Rect = Rect {
    origin: Vec2::new(32.0, 177.0),
    size: Vec2::new(2600.0, 1191.0),
};

fn transform(presenter: &Presenter) -> Affine {
    let mut frame = Frame::new();
    presenter.scenes[&LIVE]
        .view
        .frame(60_000, &mut frame)
        .expect("frame");
    assert_eq!(frame.items().len(), 1, "the fixture keeps its only shape");
    frame.items()[0].transform
}

/// The transform and opacity of each item the shown frames paint.
fn painted(presenter: &Presenter) -> Vec<(Affine, f32)> {
    let mut painted = Vec::new();
    assert!(!presenter.frames().borrow().paint(|frame, _| {
        painted.extend(
            frame
                .items()
                .iter()
                .map(|item| (item.transform, item.opacity)),
        );
        Ok::<_, ()>(())
    }));
    painted
}

fn painted_pair(presenter: &Presenter) -> [Rect; 2] {
    painted_rects(presenter)
        .try_into()
        .expect("two drawings paint")
}

fn activate_step(
    presenter: &mut Presenter,
    id: SceneId,
    index: u32,
    picture: kumochi_scene::Step,
    now: std::time::Instant,
) {
    let effects = commit(presenter, id, index, picture, now).expect("commit");
    show(presenter, id, index, effects, now);
}

/// Prepares and activates one committed step.
fn show(
    presenter: &mut Presenter,
    id: SceneId,
    index: u32,
    effects: Vec<Effect>,
    now: std::time::Instant,
) {
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepare");
    presenter
        .consume_ready(id, index, now, 0, 0)
        .expect("activate");
}

#[test]
fn a_new_kept_drawing_fits_beside_a_recovered_one_without_moving_it() {
    let (mut presenter, now, job) = recovering(vec![(LIVE, rect("old"))]);
    let wide = at(60.0, 200.0, 480.0, 300.0);
    presenter.set_stage(wide);
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("recovered");
    presenter.sample(60_000);
    let first = painted_rects(&presenter)[0];

    let next = SceneId(LIVE.0 + 1);
    let mut header = header();
    header.begin.others = Others::Keep;
    header.begin.scene = WireId::try_from("new".to_owned()).expect("scene name");
    data(
        &mut presenter,
        DataToShell::SceneBegin {
            scene: next,
            header,
        },
        now,
    )
    .expect("begin the independent drawing");
    let effects = commit(&mut presenter, next, 0, rect("new"), now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepare");
    presenter.advance(GENERATION, now).expect("activate");
    presenter.sample(60_000);
    let [kept, new] = painted_pair(&presenter);
    assert_eq!(kept, first);
    assert_eq!(
        new.size, first.size,
        "making room doesn't shrink the new drawing"
    );
    assert!(!new.intersects(first), "both drawings fit without overlap");
    assert_eq!(new.union(wide), wide, "the new drawing stays on stage");

    let small = Rect {
        origin: Vec2::new(20.0, 30.0),
        size: Vec2::new(98.0, 98.0),
    };
    presenter.set_stage(small);
    presenter.sample(60_000);
    let centered = Rect::centered(small.center(), Vec2::new(10.0, 10.0));
    assert_eq!(painted_rects(&presenter), [centered, centered]);

    let tall = Rect {
        origin: Vec2::new(-200.0, 400.0),
        size: Vec2::new(160.0, 480.0),
    };
    presenter.set_stage(tall);
    presenter.sample(60_000);
    let [kept, new] = painted_pair(&presenter);
    assert_eq!(kept, Rect::centered(tall.center(), first.size));
    assert_eq!(new.size, first.size);
    assert_eq!(
        new.union(tall),
        tall,
        "the new drawing follows the current stage"
    );
    assert!(
        !new.intersects(kept),
        "a vertical band fits on the new stage"
    );
}

#[test]
fn two_kept_drawings_recover_separately_and_continuing_one_keeps_its_place() {
    let mut presenter = presenter();
    let now = std::time::Instant::now();
    let next = SceneId(LIVE.0 + 1);
    presenter.set_stage(WIDE);
    described(&mut presenter, &[next, LIVE], now);
    let mut effects = Vec::new();
    for (id, name, others) in [(next, "new", Others::Keep), (LIVE, "old", Others::Clear)] {
        let picture = step(
            r#"{"step":{"id":"draw","put":[{"shape":{"id":"r","kind":"rect","box":[0,0,360,260]}}]}}"#,
        );
        let mut frame = snapshot(id, picture);
        let DataToShell::SceneSnapshotV1 { chunk } = &mut frame else {
            panic!("a snapshot chunk");
        };
        let begin = &mut chunk.header.as_mut().expect("first chunk header").begin;
        begin.scene = WireId::try_from(name.to_owned()).expect("scene name");
        begin.others = others;
        begin.size = Some([360.0, 260.0].map(|axis| axis.try_into().expect("canvas dimension")));
        effects.extend(data(&mut presenter, frame, now).expect("a snapshot chunk"));
    }
    presenter
        .completed(recovery(effects).run(&mut Shaper), now)
        .expect("recovered both");
    presenter.sample(60_000);
    let [old, new] = painted_pair(&presenter);
    let size = Vec2::new(720.0, 520.0);
    assert_eq!(old, Rect::centered(WIDE.center(), size));
    assert_eq!(new.size, size);
    assert!(!new.intersects(old));

    let extend = step(
        r#"{"step":{"id":"extend","put":[{"shape":{"id":"extra","kind":"rect","box":[360,0,160,260]}}]}}"#,
    );
    activate_step(&mut presenter, LIVE, 1, extend, now);
    presenter.sample(60_000);
    let [left, right, moved] = painted_rects(&presenter)[..] else {
        panic!("the earlier drawing gained a rectangle");
    };
    let grown = left.union(right);
    assert_eq!(
        grown,
        Rect::centered(WIDE.center(), Vec2::new(1040.0, 520.0))
    );
    assert_eq!(moved.size, size);
    assert!(
        !moved.intersects(grown),
        "a continuation doesn't cover the other drawing"
    );

    let delayed = step(
        r#"{"step":{"id":"delayed","put":[{"shape":{"id":"extra","kind":"rect","box":[0,0,10,10],"delay":800}}]}}"#,
    );
    activate_step(&mut presenter, next, 1, delayed, now);
    presenter.sample(0);
    assert_eq!(painted_rects(&presenter), [left, right, moved]);
    let effects = presenter.stop(RUN, now).expect("stop");
    let cut = controls(&effects)
        .into_iter()
        .find_map(|control| match control {
            ControlToBrain::StopScenes { cuts, .. } => cuts.iter().find(|cut| cut.scene == next),
            _ => None,
        })
        .expect("the newer drawing's cut");
    acknowledge(&mut presenter, next, 2, cut.cut.clone(), now).expect("cut the delayed rectangle");
    presenter.sample(60_000);
    assert_eq!(painted_rects(&presenter), [left, right, moved]);
}

fn assert_disjoint(drawn: &[Rect]) {
    for (index, one) in drawn.iter().enumerate() {
        for other in &drawn[index + 1..] {
            assert!(!one.intersects(*other), "{one:?} and {other:?} overlap");
        }
    }
}

/// Begins one kept 2D drawing and activates its first step.
fn begin_kept(presenter: &mut Presenter, id: SceneId, name: &str, now: std::time::Instant) {
    let mut header = header();
    header.begin.others = Others::Keep;
    header.begin.scene = WireId::try_from(name.to_owned()).expect("scene name");
    data(
        presenter,
        DataToShell::SceneBegin { scene: id, header },
        now,
    )
    .expect("begin the independent drawing");
    activate_step(presenter, id, 0, rect(name), now);
}

#[test]
fn a_third_kept_drawing_stays_clear_of_two_older_ones() {
    let (mut presenter, now, job) = recovering(vec![(LIVE, rect("old"))]);
    presenter.set_stage(WIDE);
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("recovered");
    presenter.sample(60_000);
    let first = painted_rects(&presenter)[0];

    begin_kept(&mut presenter, SceneId(LIVE.0 + 1), "second", now);
    presenter.sample(60_000);
    let second = painted_rects(&presenter)[1];
    begin_kept(&mut presenter, SceneId(LIVE.0 + 2), "third", now);
    presenter.sample(60_000);
    let drawn = painted_rects(&presenter);
    assert_eq!(drawn.len(), 3);
    assert_eq!(drawn[0], first, "the oldest drawing never moved");
    assert_eq!(
        drawn[1], second,
        "the second, still clear, kept its exact box"
    );
    assert_disjoint(&drawn);

    presenter.set_stage(Rect {
        origin: Vec2::new(-40.0, 120.0),
        size: Vec2::new(2600.0, 1100.0),
    });
    presenter.sample(60_000);
    let resized = painted_rects(&presenter);
    assert_eq!(resized.len(), 3);
    assert_disjoint(&resized);
}

#[test]
fn an_older_kept_drawing_growing_moves_every_younger_drawing() {
    let mut presenter = presenter();
    let now = std::time::Instant::now();
    let middle = SceneId(LIVE.0 + 1);
    let youngest = SceneId(LIVE.0 + 2);
    presenter.set_stage(WIDE);
    described(&mut presenter, &[youngest, middle, LIVE], now);
    let mut effects = Vec::new();
    for (id, name, others) in [
        (youngest, "youngest", Others::Keep),
        (middle, "middle", Others::Keep),
        (LIVE, "old", Others::Clear),
    ] {
        let picture = step(
            r#"{"step":{"id":"draw","put":[{"shape":{"id":"r","kind":"rect","box":[0,0,360,260]}}]}}"#,
        );
        let mut frame = snapshot(id, picture);
        let DataToShell::SceneSnapshotV1 { chunk } = &mut frame else {
            panic!("a snapshot chunk");
        };
        let begin = &mut chunk.header.as_mut().expect("first chunk header").begin;
        begin.scene = WireId::try_from(name.to_owned()).expect("scene name");
        begin.others = others;
        begin.size = Some([360.0, 260.0].map(|axis| axis.try_into().expect("canvas dimension")));
        effects.extend(data(&mut presenter, frame, now).expect("a snapshot chunk"));
    }
    presenter
        .completed(recovery(effects).run(&mut Shaper), now)
        .expect("recovered all");
    presenter.sample(60_000);
    assert_disjoint(&painted_rects(&presenter));

    let extend = step(
        r#"{"step":{"id":"extend","put":[{"shape":{"id":"extra","kind":"rect","box":[360,0,160,260]}}]}}"#,
    );
    activate_step(&mut presenter, LIVE, 1, extend, now);
    presenter.sample(60_000);
    let drawn = painted_rects(&presenter);
    assert_eq!(drawn.len(), 4, "the oldest gained a rectangle");
    let grown = drawn[0].union(drawn[1]);
    for younger in &drawn[2..] {
        assert!(
            !grown.intersects(*younger),
            "a grown older drawing doesn't cover a younger one"
        );
    }
    assert!(!drawn[2].intersects(drawn[3]), "the younger two stay apart");
}

#[test]
fn a_full_width_kept_drawing_fits_at_its_normal_scale_in_a_vertical_band() {
    let (mut presenter, now) = live();
    let wide = at(32.0, 177.0, 2536.0, 1191.0);
    presenter.set_stage(wide);
    for (id, name, others, size, picture) in [
        (
            LIVE,
            "old",
            Others::Clear,
            Some([360.0, 100.0]),
            r#"{"step":{"id":"r","put":[{"shape":{"id":"r","kind":"rect","box":[0,0,360,100]}}]}}"#,
        ),
        (
            SceneId(LIVE.0 + 1),
            "new",
            Others::Keep,
            None,
            r#"{"step":{"id":"r","put":[{"shape":{"id":"r","kind":"rect","box":[500,0,1232,100]}}]}}"#,
        ),
    ] {
        let mut header = header();
        header.begin.scene = WireId::try_from(name.to_owned()).expect("scene name");
        header.begin.others = others;
        header.begin.size = size.map(|size| size.map(|axis| axis.try_into().expect("canvas axis")));
        data(
            &mut presenter,
            DataToShell::SceneBegin { scene: id, header },
            now,
        )
        .expect("begin");
        activate_step(&mut presenter, id, 0, step(picture), now);
    }
    presenter.sample(60_000);
    let [old, new] = painted_pair(&presenter);
    assert!(
        !old.intersects(new),
        "the full-width drawing fits above or below"
    );
    assert!(
        (new.size.x - 2402.4).abs() < 0.01,
        "the new drawing didn't shrink"
    );
    assert_eq!(new.union(wide), wide);
}

#[test]
fn placement_is_installed_for_live_steps_and_kept_after_stop() {
    let (mut presenter, now) = live();
    assert!(presenter.set_stage(stage()));
    begin(&mut presenter, LIVE, now);
    let effects = commit(&mut presenter, LIVE, 0, rect("r"), now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
    assert!(presenter.placement_due(now));
    presenter.advance(GENERATION, now).expect("activate");
    assert!(!presenter.placement_due(now));
    let expected = Affine::pose(2.0, 0.0, Vec2::new(290.0, 340.0));
    assert_eq!(transform(&presenter), expected);
    presenter.sample(60_000);
    presenter.stop(RUN, now).expect("stop");
    let revision = presenter.scenes[&LIVE].state.view().revision();
    acknowledge(&mut presenter, LIVE, revision, kept(LIVE).cut, now).expect("cut");
    assert_eq!(transform(&presenter), expected);
}

/// Receives and prepares step `index` of the live drawing: one 100 by 100 box at `x`.
fn receive_box(presenter: &mut Presenter, index: u32, x: u16, now: std::time::Instant) {
    let object = format!(
        r#"{{"shape":{{"id":"b{index}","kind":"rect","box":[{x},0,100,100],"enter":"none"}}}}"#
    );
    receive_object(presenter, index, &object, now);
}

/// Receives and prepares step `index` of the live drawing, which draws `object`.
fn receive_object(presenter: &mut Presenter, index: u32, object: &str, now: std::time::Instant) {
    let source = format!(r#"{{"step":{{"id":"s{index}","put":[{object}]}}}}"#);
    let effects = commit(presenter, LIVE, index, step(&source), now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepared");
}

/// Shows step `index`: the first box's place then, and the drawing's card.
fn show_box(presenter: &mut Presenter, index: u32, now: std::time::Instant) -> (Affine, Rect) {
    presenter
        .consume_ready(LIVE, index, now, 0, 0)
        .expect("activate");
    presenter.sample(60_000);
    let card = presenter.scenes[&LIVE].view.card().expect("a card");
    (painted(presenter)[0].0, card.0)
}

/// Twice its size, at `x` on the 2000 by 1000 stage.
const fn doubled(x: f32) -> Affine {
    Affine([2.0, 0.0, 0.0, 2.0, x, 400.0])
}

/// A drawing that states no size is placed by every step already prepared: the first keeps its
/// scale and place as each later one shows, inside a card that grows only with what is drawn, and
/// a Stop between two steps doesn't move it either. Mutations: place by the steps shown; give the
/// waiting places the card; forget them at a Stop.
#[test]
fn a_shown_step_keeps_its_place_while_prepared_ones_show() {
    for stop_after in [None, Some(0), Some(1)] {
        let (mut presenter, now) = live();
        assert!(presenter.set_stage(at(0.0, 0.0, 2000.0, 1000.0)));
        begin(&mut presenter, LIVE, now);
        for (index, x) in (0..).zip([0, 200, 400]) {
            receive_box(&mut presenter, index, x, now);
        }
        // 500 by 100 with 24 round it fits at twice its size: 1096 by 296 round the stage's middle.
        for (index, width) in (0..).zip([336.0, 736.0, 1136.0]) {
            let shown = show_box(&mut presenter, index, now);
            let card = at(432.0, 332.0, width, 336.0);
            assert_eq!(shown, (doubled(500.0), card), "step {index}");
            if stop_after == Some(index) {
                presenter.stop(RUN, now).expect("stop");
                let scene = &presenter.scenes[&LIVE];
                let (revision, cut) = (scene.state.view().revision(), scene.cut_now());
                acknowledge(&mut presenter, LIVE, revision, cut, now).expect("cut");
                presenter.sample(60_000);
                let kept = painted(&presenter)[0].0;
                assert_eq!(kept, doubled(500.0), "stopped after step {index}");
                break;
            }
        }
    }
}

/// A step that arrives with the drawing on screen moves nothing while it fits at that scale. One
/// that doesn't moves the drawing once, to the middle of every step received by then, and later
/// ones leave it there. Mutations: center again at each step; center on the step shown alone.
#[test]
fn a_late_step_moves_the_drawing_only_when_it_does_not_fit_and_then_once() {
    let (mut presenter, now) = live();
    assert!(presenter.set_stage(at(0.0, 0.0, 2000.0, 1000.0)));
    begin(&mut presenter, LIVE, now);
    receive_box(&mut presenter, 0, 0, now);
    let alone = at(832.0, 332.0, 336.0, 336.0);
    assert_eq!(show_box(&mut presenter, 0, now), (doubled(900.0), alone));

    receive_box(&mut presenter, 1, 200, now);
    let grown = at(832.0, 332.0, 736.0, 336.0);
    assert_eq!(show_box(&mut presenter, 1, now), (doubled(900.0), grown));

    receive_box(&mut presenter, 2, 500, now);
    receive_box(&mut presenter, 3, 600, now);
    let moved = at(232.0, 332.0, 1336.0, 336.0);
    assert_eq!(show_box(&mut presenter, 2, now), (doubled(300.0), moved));
    for (index, width) in [(3, 1536.0), (4, 1736.0)] {
        if index == 4 {
            receive_box(&mut presenter, 4, 700, now);
        }
        let held = at(232.0, 332.0, width, 336.0);
        assert_eq!(
            show_box(&mut presenter, index, now),
            (doubled(300.0), held),
            "step {index}"
        );
    }
}

#[test]
fn recovery_keeps_the_place_of_a_drawing_that_grew_off_center_on_the_same_stage() {
    use kumochi_protocol::message::{SceneDescriptorV1, SceneSnapshotChunk};
    use kumochi_scene::{deferred::Deferred, text::Bounded};

    let stage = at(32.0, 656.0, 2496.0, 704.0);
    let narrower = at(32.0, 656.0, 2296.0, 704.0);
    let ink = |p: &Presenter| {
        let [left, right] = painted_pair(p);
        left.union(right)
    };
    for (id, shown, recovered_stage, x) in [
        (LIVE, 2, stage, 949.0),
        (LIVE, 2, narrower, 545.0),
        (LIVE, 1, stage, 645.0),
        (SceneId(LIVE.0 + 1), 2, stage, 645.0),
    ] {
        let (mut presenter, now) = live();
        presenter.set_stage(stage);
        begin(&mut presenter, LIVE, now);
        for (index, x, width) in [(0, 0, 331), (1, 331, 304)] {
            let shape = format!(
                r#"{{"shape":{{"id":"b{index}","kind":"rect","box":[{x},0,{width},108],"enter":"none"}}}}"#
            );
            receive_object(&mut presenter, index, &shape, now);
            if index < shown {
                show_box(&mut presenter, index, now);
            }
        }
        end(&mut presenter, LIVE, now);
        if shown == 2 {
            assert_eq!(ink(&presenter), at(949.0, 900.0, 1270.0, 216.0));
        }
        let log = presenter.scenes[&LIVE].state.view().recovery_log().to_vec();
        presenter.disconnected();
        let next = GENERATION + 1;
        presenter.connected(next);
        let scene = SceneDescriptorV1::new(id, 2, 2, 2).expect("two steps");
        let scenes = Bounded::new(vec![scene]).expect("one drawing");
        presenter.described(next, &scenes, now).expect("membership");
        let frame = DataToShell::SceneSnapshotV1 {
            chunk: SceneSnapshotChunk {
                scene: id,
                revision: 2,
                ordinal: 0,
                header: Some(header()),
                events: Bounded::new(log).expect("two steps"),
                last: true,
            },
        };
        let effects = presenter
            .data(next, Deferred::new(frame, 0), super::FRAME, now)
            .expect("snapshot");
        presenter.set_stage(recovered_stage);
        presenter
            .completed(recovery(effects).run(&mut Shaper), now)
            .expect("recovery");
        presenter.sample(60_000);
        assert_eq!(ink(&presenter), at(x, 900.0, 1270.0, 216.0));
    }
}

/// A flat line has no area, so the default canvas places it, and a step inside that canvas moves
/// nothing. With the box here first, both are placed by what is drawn, and the line's card stays
/// inside the reserved one. A line right of the canvas keeps the card's whole width.
/// Mutations: hold the line's own bounds; give the line the canvas's card; let a card turn inside out.
#[test]
fn a_flat_line_keeps_its_place_when_a_box_shows() {
    let (line, square) = (
        r#"{"path":{"id":"line","d":"M0 0 L100 0","enter":"none"}}"#,
        r#"{"shape":{"id":"box","kind":"rect","box":[100,50,100,100],"enter":"none"}}"#,
    );
    // The 1920 by 1080 canvas at its own size, or 248 by 198 at twice its size.
    let by_canvas = (
        Affine::pose(1.0, 0.0, Vec2::new(40.0, 20.0)),
        at(20.0, 0.0, 164.0, 64.0),
        at(20.0, 0.0, 264.0, 214.0),
    );
    let by_both = (
        Affine::pose(2.0, 0.0, Vec2::new(800.0, 410.0)),
        at(732.0, 342.0, 336.0, 136.0),
        at(732.0, 342.0, 536.0, 436.0),
    );
    for (late, (place, alone, both)) in [(true, by_canvas), (false, by_both)] {
        let (mut presenter, now) = live();
        assert!(presenter.set_stage(at(0.0, 0.0, 2000.0, 1120.0)));
        begin(&mut presenter, LIVE, now);
        receive_object(&mut presenter, 0, line, now);
        if !late {
            receive_object(&mut presenter, 1, square, now);
        }
        let first = show_box(&mut presenter, 0, now);
        if late {
            receive_object(&mut presenter, 1, square, now);
        }
        let second = show_box(&mut presenter, 1, now);
        assert_eq!([first, second], [(place, alone), (place, both)], "{late}");
    }

    let (mut presenter, now) = live();
    assert!(presenter.set_stage(at(0.0, 0.0, 2000.0, 1120.0)));
    begin(&mut presenter, LIVE, now);
    let outside = r#"{"path":{"id":"line","d":"M3000 0 L3100 0","enter":"none"}}"#;
    receive_object(&mut presenter, 0, outside, now);
    let wide = at(20.0, 0.0, 1960.0, 64.0);
    assert_eq!(show_box(&mut presenter, 0, now), (by_canvas.0, wide));
}

/// Other drawings keep clear of where a finished drawing's waiting step will show, off center.
/// Mutation: keep them clear of the centered place.
#[test]
fn a_waiting_step_reserves_the_place_it_will_show_at() {
    let (mut presenter, now) = live();
    assert!(presenter.set_stage(at(0.0, 0.0, 2000.0, 1000.0)));
    begin(&mut presenter, LIVE, now);
    receive_box(&mut presenter, 0, 0, now);
    show_box(&mut presenter, 0, now);
    receive_box(&mut presenter, 1, 200, now);
    end(&mut presenter, LIVE, now);
    let occupied = |presenter: &Presenter| presenter.scenes[&LIVE].occupied().expect("a card");
    let waiting = occupied(&presenter);
    assert_eq!(waiting[1].0, CardRect(at(832.0, 332.0, 736.0, 336.0)));
    show_box(&mut presenter, 1, now);
    assert_eq!(occupied(&presenter), waiting);
}

#[test]
fn the_placement_count_rises_for_each_pose_placed_again_and_for_nothing_else() {
    let placements = |presenter: &Presenter| presenter.frames().borrow().placements();
    let mut presenter = presenter();
    let now = std::time::Instant::now();
    let next = SceneId(LIVE.0 + 1);
    presenter.set_stage(WIDE);
    described(&mut presenter, &[next, LIVE], now);
    let mut effects = Vec::new();
    for (id, name, others) in [(next, "new", Others::Keep), (LIVE, "old", Others::Clear)] {
        let picture = step(
            r#"{"step":{"id":"draw","put":[{"shape":{"id":"r","kind":"rect","box":[0,0,360,260]}}]}}"#,
        );
        let mut frame = snapshot(id, picture);
        let DataToShell::SceneSnapshotV1 { chunk } = &mut frame else {
            panic!("a snapshot chunk");
        };
        let begin = &mut chunk.header.as_mut().expect("first chunk header").begin;
        begin.scene = WireId::try_from(name.to_owned()).expect("scene name");
        begin.others = others;
        begin.size = Some([360.0, 260.0].map(|axis| axis.try_into().expect("canvas dimension")));
        effects.extend(data(&mut presenter, frame, now).expect("a snapshot chunk"));
    }
    presenter
        .completed(recovery(effects).run(&mut Shaper), now)
        .expect("recovered both");
    presenter.sample(60_000);
    assert_eq!(
        placements(&presenter),
        0,
        "an adoption and a sample place nothing again"
    );

    let extend = step(
        r#"{"step":{"id":"extend","put":[{"shape":{"id":"extra","kind":"rect","box":[360,0,160,260]}}]}}"#,
    );
    activate_step(&mut presenter, LIVE, 1, extend, now);
    assert_eq!(
        placements(&presenter),
        1,
        "the kept peer moved in the consumption"
    );
    presenter.sample(60_000);
    assert_eq!(placements(&presenter), 1);

    let delayed = step(
        r#"{"step":{"id":"delayed","put":[{"shape":{"id":"late","kind":"rect","box":[0,300,700,10],"delay":800}}]}}"#,
    );
    activate_step(&mut presenter, LIVE, 2, delayed, now);
    let moved = placements(&presenter);
    presenter.sample(0);
    let effects = presenter.stop(RUN, now).expect("stop");
    let cut = controls(&effects)
        .into_iter()
        .find_map(|control| match control {
            ControlToBrain::StopScenes { cuts, .. } => cuts.iter().find(|cut| cut.scene == LIVE),
            _ => None,
        })
        .expect("the older drawing's cut");
    acknowledge(&mut presenter, LIVE, 3, cut.cut.clone(), now).expect("cut the delayed rectangle");
    assert_eq!(
        placements(&presenter),
        moved,
        "a cut that frees room moves nothing already drawn"
    );

    assert!(presenter.set_stage(stage()));
    assert_eq!(
        placements(&presenter),
        moved + 2,
        "a stage change places both again"
    );
}

#[test]
fn recovery_uses_the_latest_stage_and_a_stage_change_repaints_without_preparing() {
    let (mut presenter, now, job) = recovering(vec![(LIVE, rect("r"))]);
    presenter.stage = Box::new(Witness);
    assert!(presenter.set_stage(stage()));
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("recovered");
    assert_eq!(
        transform(&presenter),
        Affine::pose(2.0, 0.0, Vec2::new(290.0, 340.0))
    );
    assert!(presenter.sample(0).0.changed);
    assert!(!presenter.sample(0).0.changed);
    assert!(bound_everywhere(&presenter));
    let primitives = presenter.scenes[&LIVE].rest.items()[0].primitives.to_vec();
    let revision = presenter.scenes[&LIVE].rest.revision();
    assert!(presenter.set_stage(at(0.0, 10.0, 98.0, 98.0)));
    assert_eq!(
        transform(&presenter),
        Affine::pose(1.0, 0.0, Vec2::new(44.0, 54.0))
    );
    assert!(presenter.sample(0).0.changed);
    assert!(!presenter.sample(0).0.changed);
    let frames = presenter.frames();
    assert!(!frames.borrow().paint(|frame, _| {
        let [item] = frame.items() else {
            panic!("placement preserves the one visible item")
        };
        assert_eq!(&*item.primitives, primitives);
        Ok::<_, ()>(())
    }));
    assert!(
        bound_everywhere(&presenter),
        "the new sample still has a matching paint cache"
    );
    let scene = &presenter.scenes[&LIVE];
    assert_eq!(scene.rest.revision(), revision);
    assert_eq!(presenter.workers(), 0);
}

#[test]
fn a_pending_first_paint_is_placed_and_a_stage_change_keeps_its_clock_pending() {
    let (mut presenter, now) = live();
    presenter.set_stage(stage());
    begin(&mut presenter, LIVE, now);
    let source = step(
        r#"{"step":{"id":"fade","put":[{"shape":{"id":"r","kind":"rect","box":[0,0,10,10],"enter":"fade","dur":800}}]}}"#,
    );
    let effects = commit(&mut presenter, LIVE, 0, source, now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepare");
    presenter.advance(GENERATION, now).expect("activate");
    assert_eq!(
        transform(&presenter),
        Affine::pose(2.0, 0.0, Vec2::new(290.0, 340.0))
    );
    presenter.sample_at(now).expect("a sample");
    presenter.sample_at(ms(now, 2000)).expect("a sample");
    presenter.set_stage(at(0.0, 10.0, 98.0, 98.0));
    assert!(
        presenter
            .sample_at(ms(now, 2000))
            .expect("a sample")
            .0
            .changed
    );
    let frames = presenter.frames();
    frames.borrow_mut().shown = true;
    let placed = Affine::pose(1.0, 0.0, Vec2::new(44.0, 54.0));
    assert_eq!(painted(&presenter), [(placed, 0.0)]);
    presenter.set_stage(stage());
    assert!(
        presenter
            .sample_at(ms(now, 2000))
            .expect("a sample")
            .0
            .changed
    );
    assert!(presenter.begin_painted(ms(now, 2000)));
    presenter.sample_at(ms(now, 2400)).expect("a sample");
    assert_eq!(
        painted(&presenter),
        [(Affine::pose(2.0, 0.0, Vec2::new(290.0, 340.0)), 0.5)]
    );
    assert!(!presenter.begin_painted(ms(now, 2500)));
}

#[test]
fn placement_preserves_an_empty_pending_slot_and_its_late_appearance_clamp() {
    let (mut presenter, now) = live();
    presenter.set_stage(stage());
    begin(&mut presenter, LIVE, now);
    let source = step(
        r#"{"step":{"id":"delayed","put":[{"shape":{"id":"r","kind":"rect","box":[0,0,10,10],"enter":"fade","dur":800,"delay":200}}]}}"#,
    );
    let effects = commit(&mut presenter, LIVE, 0, source, now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepare");
    presenter.advance(GENERATION, now).expect("activate");
    assert!(!presenter.sample_at(now).expect("a sample").0.visible);
    assert!(
        !presenter
            .sample_at(ms(now, 100))
            .expect("a sample")
            .0
            .visible
    );
    let frames = presenter.frames();
    let epoch = frames.borrow().epoch(LIVE).expect("epoch");
    presenter.set_stage(at(0.0, 10.0, 98.0, 98.0));
    assert_eq!(frames.borrow().epoch(LIVE), Some(epoch));
    assert_eq!(frames.borrow().painted(LIVE), None);
    assert!(!presenter.begin_painted(ms(now, 150)));
    assert!(
        presenter
            .sample_at(ms(now, 300))
            .expect("a sample")
            .0
            .visible
    );
    frames.borrow_mut().shown = true;
    assert_eq!(
        painted(&presenter),
        [(Affine::pose(1.0, 0.0, Vec2::new(44.0, 54.0)), 0.0)]
    );
    let observation = frames.borrow().painted(LIVE).expect("painted");
    presenter.set_stage(stage());
    assert_eq!(frames.borrow().epoch(LIVE), Some(epoch));
    assert_eq!(frames.borrow().painted(LIVE), Some(observation));
    assert!(presenter.begin_painted(ms(now, 400)));
    presenter.sample_at(ms(now, 800)).expect("a sample");
    assert_eq!(
        painted(&presenter),
        [(Affine::pose(2.0, 0.0, Vec2::new(290.0, 340.0)), 0.5)]
    );
    assert!(!presenter.begin_painted(ms(now, 900)));
}

const fn at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect {
        origin: Vec2::new(x, y),
        size: Vec2::new(w, h),
    }
}

/// Begins and activates a drawing with a declared canvas holding one rectangle.
fn draw(
    presenter: &mut Presenter,
    id: SceneId,
    others: Others,
    canvas: [u16; 2],
    now: std::time::Instant,
) {
    draw_as(presenter, RUN, id, others, canvas, now);
}

fn draw_as(
    presenter: &mut Presenter,
    run: RunId,
    id: SceneId,
    others: Others,
    canvas: [u16; 2],
    now: std::time::Instant,
) {
    let mut header = header();
    header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
    header.begin.others = others;
    header.begin.size = Some(canvas.map(|axis| f32::from(axis).try_into().expect("canvas axis")));
    data(
        presenter,
        DataToShell::SceneBegin { scene: id, header },
        now,
    )
    .expect("begin");
    let [w, h] = canvas;
    let picture = step(&format!(
        r#"{{"step":{{"id":"r","put":[{{"shape":{{"id":"r","kind":"rect","box":[0,0,{w},{h}]}}}}]}}}}"#
    ));
    let effects = commit_as(presenter, run, id, 0, picture, now).expect("commit");
    show(presenter, id, 0, effects, now);
}

/// Begins and activates a drawing with a declared canvas holding one diagram of two nodes.
fn draw_diagram(presenter: &mut Presenter, id: SceneId, others: Others, now: std::time::Instant) {
    let mut header = header();
    header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
    header.begin.others = others;
    header.begin.size = Some([520.0, 320.0].map(|axis| axis.try_into().expect("canvas axis")));
    data(
        presenter,
        DataToShell::SceneBegin { scene: id, header },
        now,
    )
    .expect("begin");
    let picture = step(
        r#"{"step":{"id":"d","put":[
            {"diagram":{"id":"d"}},
            {"node":{"id":"a","in":"d","label":"A"}},
            {"node":{"id":"b","in":"d","label":"B"}},
            {"edge":{"id":"e","in":"d","from":"a","to":"b"}}
        ]}}"#,
    );
    activate_step(presenter, id, 0, picture, now);
}

/// Begins and activates a drawing holding one loose node.
fn draw_node(presenter: &mut Presenter, id: SceneId, others: Others, now: std::time::Instant) {
    let mut header = header();
    header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
    header.begin.others = others;
    data(
        presenter,
        DataToShell::SceneBegin { scene: id, header },
        now,
    )
    .expect("begin");
    let picture = step(r#"{"step":{"id":"n","put":[{"node":{"id":"a","label":"A"}}]}}"#);
    activate_step(presenter, id, 0, picture, now);
}

fn shown_cards(presenter: &mut Presenter) -> [Option<CardRect>; MAX_VISIBLE_SCENES] {
    presenter.sample(60_000);
    presenter.frames.borrow_mut().shown = true;
    let mut cards = [Some(CardRect(at(0.0, 0.0, 1.0, 1.0))); MAX_VISIBLE_SCENES];
    presenter.cards(&mut cards);
    cards
}

#[test]
fn backings_back_a_standalone_diagram_and_nothing_else() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    draw_diagram(&mut presenter, LIVE, Others::Clear, now);
    draw(
        &mut presenter,
        SceneId(LIVE.0 + 1),
        Others::Keep,
        [200, 100],
        now,
    );
    draw_node(&mut presenter, SceneId(LIVE.0 + 2), Others::Keep, now);
    let cards = shown_cards(&mut presenter);
    assert!(
        cards[..3].iter().all(Option::is_some),
        "every drawing reserves a card"
    );
    let frames = presenter.frames();
    let frames = frames.borrow();
    let backings = [LIVE, SceneId(LIVE.0 + 1), SceneId(LIVE.0 + 2)]
        .map(|id| frames.backing(id).map(|backing| backing.card));
    assert_eq!(
        backings,
        [cards[0], None, None],
        "a diagram is backed; freeform art and one loose object are not"
    );
    let backing = frames.backing(LIVE).expect("the first diagram is backed");
    let theme = Theme::default();
    assert_eq!([backing.surface, backing.line], [theme.surface, theme.line]);
    assert_eq!(backing.radius, BACKING_RADIUS);
    assert_eq!(
        [LIVE, SceneId(LIVE.0 + 1), SceneId(LIVE.0 + 2)].map(|id| frames.card(id)),
        [cards[0], cards[1], cards[2]],
        "every placed picture hands its card to the stage, backed or not"
    );
}

#[test]
fn a_kept_card_sits_beside_the_older_card_not_beside_its_ink() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    let next = SceneId(LIVE.0 + 1);
    draw(&mut presenter, LIVE, Others::Clear, [200, 100], now);
    let first = Some(CardRect(at(280.0, 80.0, 440.0, 240.0)));
    assert_eq!(shown_cards(&mut presenter), [first, None, None, None]);
    draw(&mut presenter, next, Others::Keep, [120, 100], now);
    assert_eq!(
        shown_cards(&mut presenter),
        [
            first,
            Some(CardRect(at(0.0, 80.0, 280.0, 240.0))),
            None,
            None
        ],
        "the cards touch and the older one stays centred"
    );
    assert_eq!(
        painted_pair(&presenter),
        [
            at(300.0, 100.0, 400.0, 200.0),
            at(20.0, 100.0, 240.0, 200.0)
        ],
        "using the older ink as the obstacle would leave only 30 pixels between inks"
    );
    presenter.set_stage(at(0.0, 0.0, 998.0, 400.0));
    let [older, Some(kept), None, None] = shown_cards(&mut presenter) else {
        panic!("two cards");
    };
    assert_eq!(older, Some(CardRect(at(279.0, 80.0, 440.0, 240.0))));
    assert_eq!([kept.0.origin.x, kept.0.max().x], [0.0, 279.0]);
    let height = 100.0 * (2.0 - 1.0 / 120.0) + 40.0;
    assert!(
        (kept.0.size.y - height).abs() < 1e-3,
        "both side bands are one pixel short; scale is sacrificed, padding never: {kept:?}"
    );
}

#[test]
fn a_stop_cut_refits_a_younger_card_that_no_longer_clears_its_older_peer() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    let next = SceneId(LIVE.0 + 1);
    for (id, others, w, h, delayed) in [
        (LIVE, Others::Clear, 336.0, 20.0, 190.0),
        (next, Others::Keep, 72.0, 50.0, 670.0),
    ] {
        let mut header = header();
        header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
        header.begin.others = others;
        header.begin.size = Some([w, h].map(|axis| axis.try_into().expect("canvas axis")));
        data(
            &mut presenter,
            DataToShell::SceneBegin { scene: id, header },
            now,
        )
        .expect("begin");
        let picture = step(&format!(
            r#"{{"step":{{"id":"s","put":[
                {{"shape":{{"id":"r","kind":"rect","box":[0,0,{w},{h}],"enter":"none"}}}},
                {{"shape":{{"id":"late","kind":"rect","box":[0,{h},{w},{delayed}],"delay":800}}}}
            ]}}}}"#
        ));
        activate_step(&mut presenter, id, 0, picture, now);
        presenter.sample(0);
    }

    presenter.frames.borrow_mut().shown = true;
    let mut cards = [None; MAX_VISIBLE_SCENES];
    let younger = CardRect(at(58.0, 0.0, 76.0, 400.0));
    presenter.cards(&mut cards);
    assert_eq!(
        cards,
        [
            Some(CardRect(at(192.0, 0.0, 616.0, 400.0))),
            Some(younger),
            None,
            None,
        ]
    );

    let effects = presenter.stop(RUN, now).expect("stop");
    let controls = controls(&effects);
    let [ControlToBrain::StopScenes { cuts, .. }] = controls.as_slice() else {
        panic!("one Stop for both cuts");
    };
    let [older_cut, younger_cut] = cuts.as_ref() else {
        panic!("two cuts");
    };
    assert_eq!([older_cut.scene, younger_cut.scene], [LIVE, next]);
    acknowledge(&mut presenter, LIVE, 1, older_cut.cut.clone(), now).expect("older cut");
    presenter.sample(0);
    presenter.cards(&mut cards);
    let older = CardRect(at(144.0, 160.0, 712.0, 80.0));
    assert_eq!(cards, [Some(older), Some(younger), None, None]);

    acknowledge(&mut presenter, next, 1, younger_cut.cut.clone(), now).expect("younger cut");
    presenter.sample(0);
    presenter.cards(&mut cards);
    assert_eq!(
        cards,
        [
            Some(older),
            Some(CardRect(at(408.0, 250.0, 184.0, 140.0))),
            None,
            None,
        ],
        "the younger cut grows in its stale band but can still fit at full scale below"
    );
    assert_eq!(
        painted_pair(&presenter),
        [
            at(164.0, 180.0, 672.0, 40.0),
            at(428.0, 270.0, 144.0, 100.0)
        ]
    );
}

#[test]
fn an_exact_band_fit_is_not_lost_when_the_scaled_width_rounds_up() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    draw(&mut presenter, LIVE, Others::Clear, [280, 100], now);
    let next = SceneId(LIVE.0 + 1);
    draw(&mut presenter, next, Others::Keep, [156, 351], now);
    assert_eq!(
        shown_cards(&mut presenter),
        [
            Some(CardRect(at(200.0, 80.0, 600.0, 240.0))),
            Some(CardRect(at(0.0, 0.0, 200.0, 400.0))),
            None,
            None,
        ],
        "160 / 156 and 360 / 351 give the same scale"
    );
}

#[test]
fn an_exact_side_band_keeps_the_installed_full_stage_scale() {
    for (width, older, kept, height, side) in [
        (960.0, 170, 160, 210, 314.285_7),
        (600.0, 246, 77, 300, 132.4),
    ] {
        let (mut presenter, now) = live();
        presenter.set_stage(at(0.0, 0.0, width, 400.0));
        draw(&mut presenter, LIVE, Others::Clear, [older, height], now);
        for offset in [1, 2] {
            draw(
                &mut presenter,
                SceneId(LIVE.0 + offset),
                Others::Keep,
                [kept, height],
                now,
            );
        }
        let [Some(first), Some(left), Some(right), None] = shown_cards(&mut presenter) else {
            panic!("three cards");
        };
        assert_eq!(left.0, at(0.0, 0.0, side, 400.0));
        assert_eq!(right.0, at(width - side, 0.0, side, 400.0));
        assert_eq!(left.0.max().x.to_bits(), first.0.origin.x.to_bits());
        assert_eq!(first.0.max().x.to_bits(), right.0.origin.x.to_bits());
        let scale = 360.0 / f32::from(height);
        let inks = painted(&presenter);
        assert_eq!(inks.len(), 3);
        for (transform, _) in inks {
            assert_eq!(transform.0[0].to_bits(), scale.to_bits());
            assert_eq!(transform.0[3].to_bits(), scale.to_bits());
        }
    }
}

#[test]
fn subtracting_a_wide_card_preserves_both_exact_side_fits() {
    for (older, kept) in [(504, 98), (544, 78)] {
        let (mut presenter, now) = live();
        presenter.set_stage(at(0.0, 0.0, 960.0, 400.0));
        draw(&mut presenter, LIVE, Others::Clear, [older, 300], now);
        for scene in [SceneId(21), SceneId(22)] {
            draw(&mut presenter, scene, Others::Keep, [kept, 300], now);
        }
        let [Some(first), Some(left), Some(right), None] = shown_cards(&mut presenter) else {
            panic!("three cards");
        };
        assert_eq!(left.0.origin, Vec2::default(), "older width {older}");
        assert_eq!(left.0.max(), Vec2::new(first.0.origin.x, 400.0));
        assert_eq!(right.0.origin, Vec2::new(first.0.max().x, 0.0));
        assert_eq!(right.0.max(), Vec2::new(960.0, 400.0));
        let inks = painted(&presenter);
        assert_eq!(inks.len(), 3);
        for (transform, _) in inks {
            assert_eq!(transform.0[0].to_bits(), 1.2_f32.to_bits());
            assert_eq!(transform.0[3].to_bits(), 1.2_f32.to_bits());
        }
    }
}

#[test]
fn a_pixel_missing_on_each_side_of_a_wide_card_still_forces_the_fallback() {
    for (older, kept) in [(504, 98), (544, 78)] {
        let (mut presenter, now) = live();
        presenter.set_stage(at(0.0, 0.0, 958.0, 400.0));
        draw(&mut presenter, LIVE, Others::Clear, [older, 300], now);
        draw(&mut presenter, SceneId(21), Others::Keep, [kept, 300], now);
        let [Some(first), Some(second), None, None] = shown_cards(&mut presenter) else {
            panic!("two cards");
        };
        assert_eq!(first.0.center(), Vec2::new(479.0, 200.0));
        assert!(!second.0.intersects(first.0));
        let inks = painted(&presenter);
        assert_eq!(inks.len(), 2);
        let (transform, _) = inks[1];
        // A pixel less on that side, over its canvas.
        let scale = 1.2 - 1.0 / f32::from(kept);
        assert!((transform.0[0] - scale).abs() < 1e-5, "{transform:?}");
        assert_eq!(transform.0[3].to_bits(), transform.0[0].to_bits());
    }
}

fn full_scale_trio(area: Rect, older: [u16; 2], kept: [u16; 2], scale: f32) -> [Rect; 3] {
    let (cards, scales) = trio(area, older, kept);
    assert_eq!(scales.map(f32::to_bits), [scale.to_bits(); 3]);
    cards
}

/// An older card and two kept ones, and the scale of each.
fn trio(area: Rect, older: [u16; 2], kept: [u16; 2]) -> ([Rect; 3], [f32; 3]) {
    let (mut presenter, now) = live();
    presenter.set_stage(area);
    draw(&mut presenter, LIVE, Others::Clear, older, now);
    for scene in [SceneId(21), SceneId(22)] {
        draw(&mut presenter, scene, Others::Keep, kept, now);
    }
    let [Some(a), Some(b), Some(c), None] = shown_cards(&mut presenter) else {
        panic!("three cards");
    };
    let inks = painted(&presenter);
    assert_eq!(inks.len(), 3);
    let scales = [0, 1, 2].map(|ink: usize| {
        let (transform, _) = inks[ink];
        assert_eq!(transform.0[3].to_bits(), transform.0[0].to_bits());
        transform.0[0]
    });
    let cards = [a.0, b.0, c.0];
    let rects = painted_rects(&presenter);
    assert_eq!(rects.len(), 3);
    for (card, ink) in cards.into_iter().zip(rects) {
        assert!(card.origin.x < ink.origin.x && card.origin.y < ink.origin.y);
        assert!(ink.max().x < card.max().x && ink.max().y < card.max().y);
    }
    (cards, scales)
}

#[test]
fn a_fractional_work_area_keeps_the_exact_left_then_right_fits() {
    let area = at(80.0 / 1.5 + 32.0, 40.0 / 1.5 + 32.0, 1136.0, 572.0);
    let [middle, left, right] = full_scale_trio(area, [436, 399], [163, 399], 4.0 / 3.0);
    assert_eq!(left.origin, area.origin);
    assert_eq!(left.max(), Vec2::new(342.666_63, area.max().y));
    assert_eq!(middle.origin, Vec2::new(342.666_66, area.origin.y));
    assert_eq!(middle.max(), Vec2::new(964.0, area.max().y));
    assert_eq!(right.origin, Vec2::new(964.0, area.origin.y));
    assert_eq!(right.max(), area.max());
}

#[test]
fn a_fractional_top_keeps_the_exact_lower_then_upper_fits() {
    let area = at(32.0, 176.8, 960.0, 960.0);
    let [middle, below, above] = full_scale_trio(area, [1150, 468], [1150, 291], 0.8);
    assert_eq!(above.origin, area.origin);
    assert_eq!(above.max(), Vec2::new(992.0, 449.599_98));
    assert_eq!(middle.origin, Vec2::new(32.0, 449.6));
    assert_eq!(middle.max(), Vec2::new(992.0, 864.0));
    assert_eq!(below.origin, Vec2::new(32.0, 864.0));
    assert_eq!(below.max(), area.max());
}

#[test]
fn translating_a_stage_does_not_hide_a_pixel_missing_from_each_band() {
    let narrow = at(80.0 / 1.5 + 32.0, 40.0 / 1.5 + 32.0, 1134.0, 572.0);
    let short = at(32.0, 176.8, 960.0, 958.0);
    for (area, older, kept, usual, missing) in [
        (narrow, [436, 399], [163, 399], 4.0_f32 / 3.0, 1.0 / 163.0),
        (short, [1150, 468], [1150, 291], 0.8, 1.0 / 291.0),
    ] {
        let (cards, [first, second, third]) = trio(area, older, kept);
        assert_disjoint(&cards);
        assert_eq!(first.to_bits(), usual.to_bits());
        for scale in [second, third] {
            assert!((scale - (usual - missing)).abs() < 1e-6, "{scale}");
        }
    }
}

#[test]
fn the_first_stage_places_an_already_shown_free_overlay_without_reactivation() {
    let (mut presenter, now) = live();
    draw(&mut presenter, LIVE, Others::Clear, [120, 80], now);
    presenter.sample(60_000);
    presenter.frames.borrow_mut().shown = true;
    assert_eq!(presenter.on_screen(), [Some(LIVE), None, None, None]);
    assert_eq!(painted_rects(&presenter), [at(0.0, 0.0, 120.0, 80.0)]);
    presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
    assert_eq!(
        shown_cards(&mut presenter),
        [
            Some(CardRect(at(160.0, 50.0, 280.0, 200.0))),
            None,
            None,
            None
        ]
    );
    assert_eq!(painted_rects(&presenter), [at(180.0, 70.0, 240.0, 160.0)]);
}

#[test]
fn the_first_stage_backs_an_already_shown_diagram_without_reactivation() {
    let (mut presenter, now) = live();
    draw_diagram(&mut presenter, LIVE, Others::Clear, now);
    presenter.sample(60_000);
    assert_eq!(
        presenter.frames.borrow().backing(LIVE),
        None,
        "a free overlay has no card to back"
    );
    presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
    let backing = presenter
        .frames
        .borrow()
        .backing(LIVE)
        .expect("the first stage resolves the card the sample could not");
    let mut cards = [None; MAX_VISIBLE_SCENES];
    presenter.frames.borrow_mut().shown = true;
    presenter.cards(&mut cards);
    assert_eq!(
        Some(backing.card),
        cards[0],
        "the card is the picture's own"
    );
}

fn pending_keep(
    presenter: &mut Presenter,
    scene: SceneId,
    now: std::time::Instant,
) -> super::super::PrepareJob {
    let mut header = header();
    header.begin.others = Others::Keep;
    data(presenter, DataToShell::SceneBegin { scene, header }, now).expect("begin kept successor");
    only_job(commit(presenter, scene, 0, rect("next"), now).expect("commit successor"))
}

#[test]
fn a_queued_edit_avoids_both_live_and_frozen_older_cards() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
    draw(&mut presenter, LIVE, Others::Clear, [200, 100], now);
    draw(&mut presenter, SceneId(21), Others::Keep, [120, 80], now);
    let edited = SceneId(23);
    for scene in [SceneId(22), edited] {
        draw(&mut presenter, scene, Others::Keep, [20, 20], now);
    }
    shown_cards(&mut presenter);
    let grow = step(
        r#"{"step":{"id":"grow","put":[{"shape":{"id":"more","kind":"rect","box":[0,20,20,30]}}]}}"#,
    );
    let edit = commit(&mut presenter, edited, 1, grow, now).expect("queue edit");
    presenter
        .completed(only_job(edit).run(&mut Shaper), now)
        .expect("prepare edit");
    let marker = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: SceneId(24),
    };
    data(&mut presenter, marker, now).expect("freeze oldest");
    let _pending = pending_keep(&mut presenter, SceneId(24), now);
    presenter
        .consume_ready(edited, 1, now, 0, 0)
        .expect("activate while the successor prepares");
    assert_eq!(
        shown_cards(&mut presenter),
        [
            CardRect(at(160.0, 50.0, 280.0, 200.0)),
            CardRect(at(0.0, 110.0, 80.0, 80.0)),
            CardRect(at(520.0, 80.0, 80.0, 140.0)),
            CardRect(at(80.0, 30.0, 440.0, 240.0)),
        ]
        .map(Some),
        "the left strip is occupied and the old picture still owns the middle"
    );
    assert_eq!(
        painted_rects(&presenter),
        [
            at(100.0, 50.0, 400.0, 200.0),
            at(180.0, 70.0, 240.0, 160.0),
            at(20.0, 130.0, 40.0, 40.0),
            at(540.0, 100.0, 40.0, 40.0),
            at(540.0, 140.0, 40.0, 60.0),
        ]
    );
}

#[test]
fn a_second_replacement_releases_only_the_previous_frozen_obstacle() {
    let (mut presenter, now) = live();
    let successor = evict_oldest(&mut presenter, now, Eviction::Handoff);
    let _pending = pending_keep(&mut presenter, successor, now);
    let marker = DataToShell::ScenesReplaced {
        scenes: vec![SceneId(21)],
        successor: SceneId(25),
    };
    data(&mut presenter, marker, now).expect("replace the next oldest");
    assert_eq!(
        shown_cards(&mut presenter),
        [
            Some(CardRect(at(0.0, 70.0, 160.0, 160.0))),
            Some(CardRect(at(440.0, 70.0, 160.0, 160.0))),
            Some(CardRect(at(160.0, 50.0, 280.0, 200.0))),
            None,
        ]
    );
    assert_eq!(
        presenter.on_screen(),
        [
            Some(SceneId(22)),
            Some(SceneId(23)),
            Some(SceneId(21)),
            None
        ]
    );
    assert_eq!(
        painted_rects(&presenter),
        [
            at(180.0, 70.0, 240.0, 160.0),
            at(20.0, 90.0, 120.0, 120.0),
            at(460.0, 90.0, 120.0, 120.0),
        ]
    );
}

#[test]
fn a_fifth_keep_reclaims_the_frozen_obstacles_bands_only_at_handoff() {
    let (mut presenter, now) = live();
    let successor = evict_oldest(&mut presenter, now, Eviction::Handoff);
    draw(&mut presenter, successor, Others::Keep, [10, 10], now);
    assert_eq!(
        presenter.on_screen(),
        [
            Some(SceneId(21)),
            Some(SceneId(22)),
            Some(SceneId(23)),
            Some(LIVE)
        ]
    );
    assert_eq!(
        shown_cards(&mut presenter),
        [
            Some(CardRect(at(160.0, 50.0, 280.0, 200.0))),
            Some(CardRect(at(0.0, 70.0, 160.0, 160.0))),
            Some(CardRect(at(440.0, 70.0, 160.0, 160.0))),
            Some(CardRect(at(50.0, 235.0, 60.0, 60.0))),
        ]
    );
    assert_eq!(
        painted_rects(&presenter),
        [
            at(180.0, 70.0, 240.0, 160.0),
            at(20.0, 90.0, 120.0, 120.0),
            at(460.0, 90.0, 120.0, 120.0),
            at(70.0, 255.0, 20.0, 20.0),
        ]
    );
}

#[derive(Clone, Copy, Debug)]
enum Eviction {
    Handoff,
    Expiry,
    Discard,
    Unsampled,
}

fn evict_oldest(presenter: &mut Presenter, now: std::time::Instant, ending: Eviction) -> SceneId {
    presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
    draw(presenter, LIVE, Others::Clear, [200, 100], now);
    draw(presenter, SceneId(21), Others::Keep, [120, 80], now);
    for id in [SceneId(22), SceneId(23)] {
        draw(presenter, id, Others::Keep, [60, 60], now);
    }
    if !matches!(ending, Eviction::Unsampled) {
        shown_cards(presenter);
    }
    let successor = SceneId(24);
    let marker = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor,
    };
    data(presenter, marker, now).expect("replace the oldest");
    if !matches!(ending, Eviction::Unsampled) {
        let stacked = Some(CardRect(at(220.0, 70.0, 160.0, 160.0)));
        assert_eq!(
            shown_cards(presenter),
            [
                Some(CardRect(at(160.0, 50.0, 280.0, 200.0))),
                stacked,
                stacked,
                Some(CardRect(at(80.0, 30.0, 440.0, 240.0))),
            ]
        );
    }
    match ending {
        Eviction::Expiry => {
            presenter.tick(ms(now, 250)).expect("expiry");
        }
        Eviction::Discard => presenter.discard_replacement(),
        Eviction::Handoff | Eviction::Unsampled => {}
    }
    successor
}

#[test]
fn an_eviction_without_a_successor_sample_still_releases_the_obstacle() {
    for ending in [Eviction::Expiry, Eviction::Discard, Eviction::Unsampled] {
        let (mut presenter, now) = live();
        evict_oldest(&mut presenter, now, ending);
        assert_eq!(
            shown_cards(&mut presenter),
            [
                Some(CardRect(at(160.0, 50.0, 280.0, 200.0))),
                Some(CardRect(at(0.0, 70.0, 160.0, 160.0))),
                Some(CardRect(at(440.0, 70.0, 160.0, 160.0))),
                None,
            ],
            "{ending:?}"
        );
    }
}

fn hidden_successor_and_keep(delay: u16) -> (Presenter, std::time::Instant) {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    draw(&mut presenter, LIVE, Others::Clear, [100, 100], now);
    let marker = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: SceneId(21),
    };
    data(&mut presenter, marker, now).expect("replace before the first sample");
    delayed_pair(&mut presenter, now, delay);
    assert_eq!(presenter.deadline(), Some(ms(now, 250)));
    assert_eq!(presenter.frames.borrow().swap(), None);
    (presenter, now)
}

fn delayed_pair(presenter: &mut Presenter, now: std::time::Instant, delay: u16) {
    let older = SceneId(21);
    let mut header = header();
    header.begin.size = Some([200.0_f32, 100.0].map(|n| n.try_into().expect("canvas axis")));
    data(
        presenter,
        DataToShell::SceneBegin {
            scene: older,
            header,
        },
        now,
    )
    .expect("begin the delayed drawing");
    let picture = step(&format!(
        r#"{{"step":{{"id":"r","put":[{{"shape":{{"id":"r","kind":"rect","box":[0,0,200,100],"enter":"fade","dur":800,"delay":{delay}}}}}]}}}}"#
    ));
    activate_step(presenter, older, 0, picture, now);
    // Another run's: one of the same run is placed clear of the delayed drawing from the start.
    let run = RunId(6);
    draw_as(presenter, run, SceneId(22), Others::Keep, [120, 100], now);
    presenter.frames.borrow_mut().shown = true;
    assert_only_centered_keep(presenter, now);
}

fn assert_only_centered_keep(presenter: &mut Presenter, at_time: std::time::Instant) {
    presenter.sample_at(at_time).expect("sample before reveal");
    let mut cards = [None; MAX_VISIBLE_SCENES];
    presenter.cards(&mut cards);
    assert_eq!(
        cards,
        [
            Some(CardRect(at(360.0, 80.0, 280.0, 240.0))),
            None,
            None,
            None
        ]
    );
    assert_eq!(painted_rects(presenter), [at(380.0, 100.0, 240.0, 200.0)]);
}

fn assert_revealed_pair(presenter: &mut Presenter, at_time: std::time::Instant) {
    presenter.sample_at(at_time).expect("first nonempty sample");
    let mut cards = [None; MAX_VISIBLE_SCENES];
    presenter.cards(&mut cards);
    assert_eq!(
        cards,
        [
            Some(CardRect(at(280.0, 80.0, 440.0, 240.0))),
            Some(CardRect(at(0.0, 80.0, 280.0, 240.0))),
            None,
            None,
        ]
    );
    assert_eq!(
        painted_pair(presenter),
        [
            at(300.0, 100.0, 400.0, 200.0),
            at(20.0, 100.0, 240.0, 200.0)
        ]
    );
}

#[test]
fn a_delayed_older_card_claims_space_at_reveal_even_without_a_replacement() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    delayed_pair(&mut presenter, now, 200);
    assert_revealed_pair(&mut presenter, ms(now, 200));
}

#[test]
fn replacing_all_ink_does_not_move_a_kept_peer_before_the_new_ink_appears() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 700.0));
    draw(&mut presenter, LIVE, Others::Clear, [200, 100], now);
    let kept = SceneId(21);
    draw(&mut presenter, kept, Others::Keep, [120, 80], now);
    presenter.frames.borrow_mut().shown = true;
    presenter.sample_at(now).expect("sample both drawings");
    let mut cards = [None; MAX_VISIBLE_SCENES];
    let kept_card = Some(CardRect(at(360.0, 485.0, 280.0, 200.0)));
    let kept_ink = at(380.0, 505.0, 240.0, 160.0);
    presenter.cards(&mut cards);
    assert_eq!(
        cards,
        [
            Some(CardRect(at(280.0, 230.0, 440.0, 240.0))),
            kept_card,
            None,
            None,
        ]
    );
    assert_eq!(
        painted_pair(&presenter),
        [at(300.0, 250.0, 400.0, 200.0), kept_ink]
    );

    let replace = step(
        r#"{"step":{"id":"edit","remove":["r"],"put":[{"shape":{"id":"late","kind":"rect","box":[0,0,200,160],"enter":"fade","dur":800,"delay":800}}]}}"#,
    );
    activate_step(&mut presenter, LIVE, 1, replace, now);
    let mut assert_only_kept = |presenter: &Presenter, phase: &str| {
        presenter.cards(&mut cards);
        assert_eq!(cards, [kept_card, None, None, None], "{phase}");
        assert_eq!(painted_rects(presenter), [kept_ink], "{phase}");
    };
    assert_only_kept(&presenter, "after installing the empty generation");
    for delay in [0, 799] {
        presenter
            .sample_at(ms(now, delay))
            .expect("sample before the delayed ink arrives");
        assert_only_kept(&presenter, "during the empty generation");
    }

    presenter
        .sample_at(ms(now, 800))
        .expect("first nonempty sample of the edited drawing");
    presenter.cards(&mut cards);
    assert_eq!(
        cards,
        [
            Some(CardRect(at(280.0, 170.0, 440.0, 360.0))),
            Some(CardRect(at(0.0, 250.0, 280.0, 200.0))),
            None,
            None,
        ]
    );
    assert_eq!(
        painted_pair(&presenter),
        [
            at(300.0, 190.0, 400.0, 320.0),
            at(20.0, 270.0, 240.0, 160.0)
        ]
    );
}

#[test]
fn a_handoff_without_a_frozen_picture_moves_the_keep_at_reveal() {
    let (mut presenter, now) = hidden_successor_and_keep(200);
    assert_only_centered_keep(&mut presenter, ms(now, 199));
    assert_revealed_pair(&mut presenter, ms(now, 200));
}

#[test]
fn expiry_without_a_frozen_picture_moves_the_keep_only_at_reveal() {
    let (mut presenter, now) = hidden_successor_and_keep(300);
    assert_only_centered_keep(&mut presenter, ms(now, 250));
    assert_eq!(presenter.deadline(), None);
    assert_revealed_pair(&mut presenter, ms(now, 300));
}

#[test]
fn discarding_without_a_frozen_picture_moves_the_keep_only_at_reveal() {
    let (mut presenter, now) = hidden_successor_and_keep(200);
    presenter.discard_replacement();
    assert_only_centered_keep(&mut presenter, ms(now, 199));
    assert_eq!(presenter.deadline(), None);
    assert_revealed_pair(&mut presenter, ms(now, 200));
}

#[test]
fn a_tiny_band_cannot_claim_a_fit_by_clipping_the_padding() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 998.0, 300.0));
    draw(&mut presenter, LIVE, Others::Clear, [440, 100], now);
    let next = SceneId(LIVE.0 + 1);
    draw(&mut presenter, next, Others::Keep, [1, 520], now);
    assert_eq!(
        shown_cards(&mut presenter),
        [
            Some(CardRect(at(39.0, 30.0, 920.0, 240.0))),
            Some(CardRect(at(478.75, 0.0, 40.5, 300.0))),
            None,
            None,
        ],
        "the ink fits in 39 pixels at its usual scale, but the card does not"
    );

    presenter.set_stage(at(0.0, 0.0, 1001.0, 300.0));
    let old = Some(CardRect(at(40.5, 30.0, 920.0, 240.0)));
    let side = Some(CardRect(at(0.0, 0.0, 40.5, 300.0)));
    assert_eq!(shown_cards(&mut presenter), [old, side, None, None]);
    let removed = DataToShell::ScenesRemoved { scenes: vec![LIVE] };
    data(&mut presenter, removed, now).expect("remove the first drawing");
    assert_eq!(shown_cards(&mut presenter), [side, None, None, None]);
    let grow = step(
        r#"{"step":{"id":"grow","put":[{"shape":{"id":"more","kind":"rect","box":[1,0,1,520]}}]}}"#,
    );
    activate_step(&mut presenter, next, 1, grow, now);
    let full = Some(CardRect(at(480.0, 0.0, 41.0, 300.0)));
    assert_eq!(
        shown_cards(&mut presenter),
        [full, None, None, None],
        "the scale stays at 0.5, but the old band can no longer hold both pads"
    );
}

#[test]
fn losing_an_obstacle_frees_a_band_for_a_kept_card_that_had_to_overlap() {
    for remove_scene in [false, true] {
        let (mut presenter, now) = live();
        presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
        let second = SceneId(LIVE.0 + 1);
        let third = SceneId(LIVE.0 + 2);
        draw(&mut presenter, LIVE, Others::Clear, [120, 80], now);
        draw(&mut presenter, second, Others::Keep, [200, 100], now);
        draw(&mut presenter, third, Others::Keep, [60, 60], now);
        let first = Some(CardRect(at(160.0, 50.0, 280.0, 200.0)));
        assert_eq!(
            shown_cards(&mut presenter),
            [
                first,
                Some(CardRect(at(80.0, 30.0, 440.0, 240.0))),
                Some(CardRect(at(220.0, 70.0, 160.0, 160.0))),
                None,
            ]
        );
        if remove_scene {
            let removed = DataToShell::ScenesRemoved {
                scenes: vec![second],
            };
            data(&mut presenter, removed, now).expect("remove the middle drawing");
        } else {
            let empty = step(r#"{"step":{"id":"empty","remove":["r"]}}"#);
            activate_step(&mut presenter, second, 1, empty, now);
        }
        let moved = Some(CardRect(at(0.0, 70.0, 160.0, 160.0)));
        assert_eq!(
            shown_cards(&mut presenter),
            [first, moved, None, None],
            "remove_scene={remove_scene}"
        );
        assert_eq!(
            painted_pair(&presenter),
            [at(180.0, 70.0, 240.0, 160.0), at(20.0, 90.0, 120.0, 120.0)]
        );
        let removed = DataToShell::ScenesRemoved { scenes: vec![LIVE] };
        data(&mut presenter, removed, now).expect("remove the first drawing");
        assert_eq!(
            shown_cards(&mut presenter),
            [moved, None, None, None],
            "a card already clear keeps its box"
        );
    }
}

#[test]
fn a_third_and_fourth_kept_drawing_each_find_room_beside_every_older_card() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 700.0));
    draw(&mut presenter, LIVE, Others::Clear, [200, 100], now);
    for offset in 1..4 {
        let id = SceneId(LIVE.0 + offset);
        draw(&mut presenter, id, Others::Keep, [120, 80], now);
    }
    let expected = [
        CardRect(at(280.0, 230.0, 440.0, 240.0)),
        CardRect(at(360.0, 485.0, 280.0, 200.0)),
        CardRect(at(40.0, 485.0, 280.0, 200.0)),
        CardRect(at(680.0, 485.0, 280.0, 200.0)),
    ];
    assert_eq!(shown_cards(&mut presenter), expected.map(Some));

    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    presenter.set_stage(at(0.0, 0.0, 1000.0, 700.0));
    assert_eq!(
        shown_cards(&mut presenter),
        expected.map(Some),
        "a stage change places all four again the same way"
    );

    let grow = step(
        r#"{"step":{"id":"grow","put":[{"shape":{"id":"more","kind":"rect","box":[0,100,200,60]}}]}}"#,
    );
    activate_step(&mut presenter, LIVE, 1, grow, now);
    assert_eq!(
        shown_cards(&mut presenter),
        [
            CardRect(at(280.0, 170.0, 440.0, 360.0)),
            CardRect(at(0.0, 250.0, 280.0, 200.0)),
            CardRect(at(0.0, 475.0, 280.0, 200.0)),
            CardRect(at(0.0, 25.0, 280.0, 200.0)),
        ]
        .map(Some),
        "an older edit moves all three obstructed peers, each around the preceding ones"
    );
}

#[test]
fn a_card_cannot_be_dismissed_with_a_committed_step_the_user_never_saw() {
    use crate::presenter::DismissTarget;

    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
    draw(&mut presenter, LIVE, Others::Clear, [120, 80], now);
    shown_cards(&mut presenter);
    let target = DismissTarget::Card(LIVE);
    assert_eq!(presenter.dismiss_targets(), [target]);
    let later = step(
        r#"{"step":{"id":"later","put":[{"shape":{"id":"later","kind":"rect","box":[0,40,60,40]}}]}}"#,
    );
    commit(&mut presenter, LIVE, 1, later, now).expect("committed, not activated");
    let refused = presenter.dismiss_presented(target, now).expect("dismissal");
    assert_eq!(controls(&refused), Vec::<&ControlToBrain>::new());
    assert_eq!(presenter.dismiss_targets(), [target], "the list has it");
}

/// Mutations: let the pointer take a step that waits, for admission or to be shown; ask again for
/// a pointer; name the revision on screen for the list.
#[test]
fn a_step_that_arrived_unseen_stops_the_pointer_but_not_the_list() {
    use crate::presenter::DismissTarget;

    let target = DismissTarget::Card(LIVE);
    let up = || {
        let (mut presenter, now) = live();
        presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
        draw(&mut presenter, LIVE, Others::Clear, [120, 80], now);
        shown_cards(&mut presenter);
        assert_eq!(presenter.dismiss_birth(target), None, "never on screen");
        assert!(!presenter.has_dismiss_target(), "never on screen");
        assert!(!presenter.frames.borrow().paint(|_, _| Ok::<_, ()>(())));
        assert!(presenter.has_dismiss_target());
        (presenter, now)
    };
    for applied in [false, true] {
        let (mut presenter, now) = up();
        let birth = presenter.dismiss_birth(target).expect("on screen");
        let later = commit_frame(LIVE, 1, loose("later"));
        if applied {
            data(&mut presenter, later, now).expect("committed, not activated");
        } else {
            arrive(&mut presenter, later, now).expect("waiting for admission");
        }
        assert!(!presenter.dismiss_shown(target), "applied: {applied}");
        let pointer = presenter.dismiss_presented(target, now).expect("a pointer");
        assert_eq!(controls(&pointer), Vec::<&ControlToBrain>::new());
        assert_eq!(presenter.dismiss_birth(target), Some(birth));
        let taken = presenter.dismiss_listed(target, now).expect("a choice");
        assert_eq!(controls(&taken), [&dismissed(2, 0)], "applied: {applied}");
    }

    let (mut presenter, now) = up();
    let pointer = presenter.dismiss_presented(target, now).expect("a pointer");
    assert_eq!(controls(&pointer), [&dismissed(1, 0)]);
    let late = commit(&mut presenter, LIVE, 1, loose("later"), now).expect("a step on the way");
    assert_eq!(dismissals(&late), [], "the pointer never saw it");
}

/// Mutations: never ask again; ask after every step; ask while the brain still owes the cut;
/// forget it at a Stop.
#[test]
fn a_dismissal_the_brain_ignored_is_asked_again_once_at_the_newest_revision() {
    use crate::presenter::DismissTarget;

    let up = || {
        let (mut presenter, now) = live();
        presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
        draw(&mut presenter, LIVE, Others::Clear, [120, 80], now);
        shown_cards(&mut presenter);
        assert!(!presenter.frames.borrow().paint(|_, _| Ok::<_, ()>(())));
        (presenter, now)
    };
    let dismiss = |presenter: &mut Presenter, now| {
        let effects = presenter.dismiss_listed(DismissTarget::Card(LIVE), now);
        dismissals(&effects.expect("dismissal"))
    };

    let (mut presenter, now) = up();
    assert_eq!(dismiss(&mut presenter, now), [dismissed(1, 0)]);
    let effects = commit(&mut presenter, LIVE, 1, loose("b"), now).expect("a step on the way");
    assert_eq!(dismissals(&effects), [dismissed(2, 0)]);
    let effects = commit(&mut presenter, LIVE, 2, loose("c"), now).expect("another");
    assert_eq!(dismissals(&effects), [], "once");

    let (mut presenter, now) = up();
    commit(&mut presenter, LIVE, 1, loose("b"), now).expect("a step");
    presenter.stop(RUN, now).expect("a stop");
    assert_eq!(dismiss(&mut presenter, now), [dismissed(2, 0)]);
    let cut = presenter.scenes[&LIVE].cut_now();
    let late = commit_frame(LIVE, 2, loose("c"));
    let late = arrive(&mut presenter, late, now).expect("a step before the cut");
    assert_eq!(dismissals(&late), [], "the cut's revision isn't known yet");
    let behind = DataToShell::SceneCutApplied {
        scene: LIVE,
        revision: 3,
        cut,
    };
    let behind = arrive(&mut presenter, behind, now).expect("the cut waits for the step");
    assert_eq!(dismissals(&behind), []);
    let effects = settle(&mut presenter, late, now).expect("both apply");
    assert_eq!(dismissals(&effects), [dismissed(3, 3)]);

    let (mut presenter, now) = up();
    assert_eq!(dismiss(&mut presenter, now), [dismissed(1, 0)]);
    let scenes = vec![LIVE];
    let effects = data(&mut presenter, DataToShell::ScenesRemoved { scenes }, now).expect("gone");
    assert_eq!(dismissals(&effects), [], "the brain took it");

    let (mut presenter, now) = up();
    assert_eq!(dismiss(&mut presenter, now), [dismissed(1, 0)]);
    presenter.stop(RUN, now).expect("a stop");
    let late = commit(&mut presenter, LIVE, 1, loose("b"), now).expect("a step before the cut");
    assert_eq!(dismissals(&late), []);
    let cut = presenter.scenes[&LIVE].cut_now();
    let effects = acknowledge(&mut presenter, LIVE, 2, cut, now).expect("the cut");
    let again = dismissals(&effects);
    assert_eq!(
        again,
        [dismissed(2, 2)],
        "stopping the answer keeps the choice"
    );
}

fn dismissals(effects: &[Effect]) -> Vec<ControlToBrain> {
    let dismissals = controls(effects)
        .into_iter()
        .filter(|control| matches!(control, ControlToBrain::DismissDrawing { .. }));
    dismissals.cloned().collect()
}

fn loose(id: &str) -> kumochi_scene::Step {
    step(&format!(
        r#"{{"step":{{"id":"{id}","put":[{{"shape":{{"id":"{id}","kind":"rect","box":[0,40,60,40]}}}}]}}}}"#
    ))
}

fn dismissed(revision: u32, cut_revision: u32) -> ControlToBrain {
    ControlToBrain::DismissDrawing {
        scene: LIVE,
        revision,
        cut_revision,
    }
}

#[test]
fn the_plate_alone_can_pick_a_standalone_diagram() {
    use crate::presenter::DismissTarget;

    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    draw_diagram(&mut presenter, LIVE, Others::Clear, now);
    shown_cards(&mut presenter);
    let point = {
        let frames = presenter.frames.borrow();
        let backing = frames.backing(LIVE).expect("diagram plate");
        backing.card.0.max() - Vec2::new(backing.radius, backing.radius)
    };
    assert_eq!(
        presenter.pick_dismissal(point),
        Some(DismissTarget::Card(LIVE))
    );
}

/// Mutation: pick by the card of the whole fit.
#[test]
fn a_press_on_a_canvas_s_empty_part_dismisses_nothing() {
    use crate::presenter::DismissTarget;

    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    draw_diagram(&mut presenter, LIVE, Others::Clear, now);
    shown_cards(&mut presenter);
    let plate = presenter
        .frames
        .borrow()
        .backing(LIVE)
        .expect("a plate")
        .card
        .0;
    assert!(
        plate.max().y < 390.0,
        "the 520 by 320 canvas, fitted, fills the stage's height: {plate:?}"
    );
    let x = plate.center().x;
    let pick = |y| presenter.pick_dismissal(Vec2::new(x, y));
    assert_eq!(
        pick(plate.max().y - 1.0),
        Some(DismissTarget::Card(LIVE)),
        "on the plate"
    );
    assert_eq!(pick(plate.max().y + 1.0), None, "just below the plate");
    assert_eq!(pick(390.0), None, "at the foot of the canvas");
}

/// Mutation: give a frozen picture the whole fit's card.
#[test]
fn a_replaced_drawing_keeps_its_fitted_card_until_its_successor_draws() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    draw_diagram(&mut presenter, LIVE, Others::Clear, now);
    let shown = shown_cards(&mut presenter);
    let replaced = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: SceneId(LIVE.0 + 1),
    };
    data(&mut presenter, replaced, now).expect("replaced");
    let mut frozen = [None; MAX_VISIBLE_SCENES];
    presenter.cards(&mut frozen);
    assert_eq!(frozen, shown);
    assert_eq!(presenter.frames.borrow().card(LIVE), shown[0]);
}

/// Mutations: give the plate the whole fit's card; look for room with the plate.
#[test]
fn two_kept_diagrams_each_get_a_plate_round_their_own_boxes_and_title() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1600.0, 1000.0));
    let next = SceneId(LIVE.0 + 1);
    for (id, others, title) in [
        (LIVE, Others::Clear, ""),
        (next, Others::Keep, r#","title":"Later""#),
    ] {
        let mut header = header();
        header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
        header.begin.others = others;
        header.begin.size = Some([240.0, 200.0].map(|axis| axis.try_into().expect("canvas axis")));
        data(
            &mut presenter,
            DataToShell::SceneBegin { scene: id, header },
            now,
        )
        .expect("begin");
        let picture = step(&format!(
            r#"{{"step":{{"id":"d","put":[
                {{"diagram":{{"id":"d"{title}}}}},
                {{"node":{{"id":"a","in":"d","label":"A"}}}},
                {{"node":{{"id":"b","in":"d","label":"B"}}}}
            ]}}}}"#
        ));
        activate_step(&mut presenter, id, 0, picture, now);
    }
    let cards = shown_cards(&mut presenter);
    // The second centres in the 540 left of the first canvas and its pad.
    let canvases = [
        at(560.0, 300.0, 480.0, 400.0),
        at(30.0, 300.0, 480.0, 400.0),
    ];
    for ((id, card), canvas) in [LIVE, next].into_iter().zip(cards).zip(canvases) {
        let layout = presenter.scenes[&id].view.layout();
        let whole = layout
            .bounds(&WireId::try_from("d".to_owned()).expect("id"))
            .expect("bounds")
            .expect("the diagram, with its title");
        let ink = Affine::pose(2.0, 0.0, canvas.origin).bounds(whole);
        let pad = Vec2::new(20.0, 20.0);
        let plate = CardRect(Rect {
            origin: ink.origin - pad,
            size: ink.size + pad * 2.0,
        });
        assert!(
            plate.0.size.y < canvas.size.y,
            "the canvas has room to spare"
        );
        assert_eq!(card, Some(plate), "{id:?}");
        let frames = presenter.frames.borrow();
        assert_eq!(frames.backing(id).map(|backing| backing.card), card);
    }
}

/// Mutations: trim the card to a stroke's points or without its halo, or to where moving ink rests.
#[test]
fn a_newer_plate_stays_off_a_wide_stroke_and_ink_that_moves() {
    use crate::presenter::DismissTarget;

    let next = SceneId(LIVE.0 + 1);
    let resting = r##"{"shape":{"id":"a","kind":"rect","box":[460,60,80,4],"fill":"#d5dde9","enter":"none"}}"##;
    let moving = r##"{"shape":{"id":"a","kind":"rect","box":[260,60,80,4],"fill":"#d5dde9","enter":"none"}},
        {"anim":{"target":"a","track":"x","ease":"linear","keys":[[0,0],[2000,0],[3000,200]]}}"##;
    let stroke = r#"{"line":{"id":"a","from":[100,78],"to":[500,78],"width":40,"enter":"none"}}"#;
    for (older, y, picked) in [
        (resting, 16_u8, Some(next)),
        (moving, 16, Some(LIVE)),
        (stroke, 16, Some(LIVE)),
        // Only the halo is under this plate.
        (stroke, 7, None),
    ] {
        let (mut presenter, now) = live();
        presenter.set_stage(at(0.0, 0.0, 1240.0, 760.0));
        let newer = format!(
            r#"{{"diagram":{{"id":"d","enter":"none"}}}},
            {{"shape":{{"id":"s","in":"d","kind":"rect","box":[260,{y},80,40],"enter":"none"}}}}"#
        );
        for (id, others, put) in [(LIVE, Others::Clear, older), (next, Others::Keep, &newer)] {
            let mut header = header();
            header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
            header.begin.others = others;
            header.begin.size =
                Some([600.0, 360.0].map(|axis| axis.try_into().expect("canvas axis")));
            data(
                &mut presenter,
                DataToShell::SceneBegin { scene: id, header },
                now,
            )
            .expect("begin");
            let picture = step(&format!(r#"{{"step":{{"id":"d","put":[{put}]}}}}"#));
            // Another run's, so the unfinished first one leaves it no place even when smaller.
            let run = if id == next { RunId(6) } else { RUN };
            let effects = commit_as(&mut presenter, run, id, 0, picture, now).expect("commit");
            show(&mut presenter, id, 0, effects, now);
        }
        presenter.sample(1_000);
        presenter.frames.borrow_mut().shown = true;
        let plate = CardRect(at(520.0, f32::from(y) * 2.0, 200.0, 120.0));
        let covers = |presenter: &Presenter| {
            let frames = presenter.frames.borrow();
            assert_eq!(
                frames.backing(next).map(|backing| backing.card),
                Some(plate)
            );
            frames.card(LIVE).expect("a card").0.intersects(plate.0)
        };
        assert_eq!(covers(&presenter), picked != Some(next), "{older}");
        assert_eq!(
            presenter.pick_dismissal(Vec2::new(620.0, plate.0.max().y - 10.0)),
            picked.map(DismissTarget::Card),
            "{older}"
        );
        let replaced = DataToShell::ScenesReplaced {
            scenes: vec![LIVE, next],
            successor: SceneId(LIVE.0 + 2),
        };
        data(&mut presenter, replaced, now).expect("replaced");
        assert_eq!(covers(&presenter), picked != Some(next), "frozen: {older}");
    }
}

/// A row of the 600 by 360 canvas [`begin_row`] declares: at 2x it is 80 of the canvas's 720.
fn row(name: &str, y: u16) -> kumochi_scene::Step {
    step(&format!(
        r#"{{"step":{{"id":"{name}","put":[{{"shape":{{"id":"{name}","kind":"rect","box":[200,{y},200,40]}}}}]}}}}"#
    ))
}

/// The stage of a 2560 by 1440 display, with 288 free below a centred canvas's card.
const DISPLAY: Rect = Rect {
    origin: Vec2::new(32.0, 32.0),
    size: Vec2::new(2496.0, 1336.0),
};
/// Where [`row`] at 10 paints in a canvas centred on [`DISPLAY`].
const CENTRED: Rect = Rect {
    origin: Vec2::new(1080.0, 360.0),
    size: Vec2::new(400.0, 80.0),
};
/// And where it paints in one centred below the card round a first row, which ends at 460.
const BELOW: Rect = Rect {
    origin: Vec2::new(1080.0, 574.0),
    size: Vec2::new(400.0, 80.0),
};

fn begin_row(
    presenter: &mut Presenter,
    run: RunId,
    id: SceneId,
    others: Others,
    now: std::time::Instant,
) {
    let mut header = header();
    header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
    header.begin.others = others;
    header.begin.size = Some([600.0, 360.0].map(|axis| axis.try_into().expect("canvas axis")));
    let begin = DataToShell::SceneBegin { scene: id, header };
    data(presenter, begin, now).expect("begin");
    let effects = commit_as(presenter, run, id, 0, row("r0", 10), now).expect("commit");
    show(presenter, id, 0, effects, now);
}

fn end(presenter: &mut Presenter, id: SceneId, now: std::time::Instant) {
    let ended = DataToShell::SceneEnd {
        run: RUN,
        scene: id,
        complete: true,
    };
    data(presenter, ended, now).expect("the call ended");
}

fn settled(presenter: &mut Presenter) -> Vec<Rect> {
    presenter.sample(60_000);
    painted_rects(presenter)
}

fn down(rect: Rect, by: f32) -> Rect {
    Rect {
        origin: rect.origin + Vec2::new(0.0, by),
        ..rect
    }
}

/// Mutations: look only beside the reserved card; never count a drawing as finished; count one
/// as being drawn again while an edit's steps wait.
#[test]
fn a_second_drawing_goes_beside_a_finished_one_whose_canvas_leaves_no_room_and_stays() {
    let (mut presenter, now) = live();
    presenter.set_stage(DISPLAY);
    let next = SceneId(LIVE.0 + 1);
    begin_row(&mut presenter, RUN, LIVE, Others::Clear, now);
    end(&mut presenter, LIVE, now);
    begin_row(&mut presenter, RUN, next, Others::Keep, now);
    assert_eq!(settled(&mut presenter), [CENTRED, BELOW]);

    activate_step(&mut presenter, next, 1, row("r1", 100), now);
    assert_eq!(
        settled(&mut presenter),
        [CENTRED, BELOW, down(BELOW, 180.0)],
        "its own step doesn't move it"
    );
    end(&mut presenter, next, now);
    presenter.set_stage(at(32.0, 32.0, 2400.0, 1336.0));
    presenter.set_stage(DISPLAY);
    assert_eq!(
        settled(&mut presenter),
        [CENTRED, BELOW, down(BELOW, 180.0)],
        "a stage change finds the same room"
    );
    let edit = commit(&mut presenter, LIVE, 1, row("r1", 40), now).expect("commit");
    end(&mut presenter, LIVE, now);
    activate_step(&mut presenter, next, 2, row("r2", 30), now);
    let rows = [BELOW, down(BELOW, 180.0), down(BELOW, 40.0)];
    assert_eq!(
        settled(&mut presenter)[1..],
        rows,
        "a waiting edit doesn't move it"
    );
    // The first grows by that edit: 60 of the 114 left between them is taken, then the rest.
    show(&mut presenter, LIVE, 1, edit, now);
    assert_eq!(
        settled(&mut presenter)[2..],
        rows,
        "nor does one that leaves it clear"
    );
    activate_step(&mut presenter, LIVE, 2, row("r2", 60), now);
    assert_eq!(
        settled(&mut presenter)[3..],
        rows.map(|row| down(row, 50.0))
    );
}

/// Mutation: look beside the reserved cards again before keeping the place it has.
#[test]
fn a_drawing_beside_what_the_first_shows_stays_when_a_wider_place_opens() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(32.0, 32.0, 3800.0, 1336.0));
    let ids = [0, 1, 2, 3].map(|more| SceneId(LIVE.0 + more));
    for (id, others) in
        ids.into_iter()
            .zip([Others::Clear, Others::Keep, Others::Keep, Others::Keep])
    {
        begin_row(&mut presenter, RUN, id, others, now);
        end(&mut presenter, id, now);
        settled(&mut presenter);
    }
    let drawn = settled(&mut presenter);
    assert_disjoint(&drawn);
    let [first, _, third, fourth] = drawn[..] else {
        panic!("four rows");
    };
    assert_eq!(fourth.origin, first.origin + Vec2::new(0.0, 214.0));
    let scenes = vec![ids[1]];
    data(&mut presenter, DataToShell::ScenesRemoved { scenes }, now).expect("removed");
    assert_eq!(settled(&mut presenter), [first, third, fourth]);
}

/// Mutations: count a drawing as written before a later one of its run draws, or when another
/// run's does; move a drawing that is on screen over another at its own next step.
#[test]
fn a_drawing_shown_over_another_runs_unfinished_one_never_jumps() {
    let (mut presenter, now) = live();
    presenter.set_stage(DISPLAY);
    let next = SceneId(LIVE.0 + 1);
    begin_row(&mut presenter, RUN, LIVE, Others::Clear, now);
    begin_row(&mut presenter, RunId(6), next, Others::Keep, now);
    assert_eq!(settled(&mut presenter), [CENTRED, CENTRED], "as before");

    end(&mut presenter, LIVE, now);
    end(&mut presenter, next, now);
    activate_step(&mut presenter, next, 1, row("r1", 60), now);
    assert_eq!(
        settled(&mut presenter),
        [CENTRED, CENTRED, down(CENTRED, 100.0)],
        "finishing the first moves nothing already on screen"
    );
}

/// The stage under the dock on a 2560 by 1440 display: a centred canvas starts at 412.5.
const UNDER_DOCK: Rect = Rect {
    origin: Vec2::new(32.0, 177.0),
    size: Vec2::new(2496.0, 1191.0),
};

fn begin_empty(presenter: &mut Presenter, id: SceneId, others: Others, now: std::time::Instant) {
    let mut header = header();
    header.begin.scene = WireId::try_from(format!("s{}", id.0)).expect("scene name");
    header.begin.others = others;
    header.begin.size = Some([600.0, 360.0].map(|axis| axis.try_into().expect("canvas axis")));
    let begin = DataToShell::SceneBegin { scene: id, header };
    data(presenter, begin, now).expect("begin");
}

fn prepare_row(
    presenter: &mut Presenter,
    id: SceneId,
    index: u32,
    y: u16,
    now: std::time::Instant,
) {
    let effects = commit(presenter, id, index, row(&format!("r{index}"), y), now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepare");
}

/// Mutations: count a drawing as unfinished until its call ends; leave out the steps it hasn't
/// shown; ask for room for the second one's whole canvas.
#[test]
fn two_drawings_of_one_reply_stay_apart_in_either_order_and_never_move() {
    // Below a card whose last row is at 20 a canvas's 760 fits. Below one at 55 only 745 is left.
    for [first, second] in [[20, 55], [55, 20]] {
        for together in [true, false] {
            let (mut presenter, now) = live();
            presenter.set_stage(UNDER_DOCK);
            let ids = [LIVE, SceneId(LIVE.0 + 1)];
            let consume = |presenter: &mut Presenter, id, index| {
                presenter
                    .consume_ready(id, index, now, 0, 0)
                    .expect("activate");
                settled(presenter)
            };
            for (id, others, last) in [
                (ids[0], Others::Clear, first),
                (ids[1], Others::Keep, second),
            ] {
                begin_empty(&mut presenter, id, others, now);
                for (index, y) in [(0, 10), (1, last)] {
                    prepare_row(&mut presenter, id, index, y, now);
                    if !together {
                        consume(&mut presenter, id, index);
                    }
                }
                if !together {
                    end(&mut presenter, id, now);
                }
            }
            if together {
                consume(&mut presenter, ids[0], 0);
                let shown = consume(&mut presenter, ids[1], 0);
                consume(&mut presenter, ids[0], 1);
                let drawn = consume(&mut presenter, ids[1], 1);
                assert_eq!([drawn[0], drawn[2]], shown[..], "nothing shown moves");
                for id in ids {
                    end(&mut presenter, id, now);
                }
            }
            let drawn = settled(&mut presenter);
            let [upper, lower] = [&drawn[..2], &drawn[2..]].map(|rows| rows[0].union(rows[1]));
            assert_eq!(upper.origin, Vec2::new(1080.0, 432.5));
            assert!(
                lower.origin.y >= upper.max().y + 40.0,
                "their cards are apart: {first} then {second}, together: {together}"
            );
        }
    }
}

/// Mutations: leave out a first drawing whose entrance is delayed, or that hasn't started; leave
/// it out only when the stage changes.
#[test]
fn a_second_drawing_is_clear_of_a_first_whose_ink_comes_later() {
    let cases = [(200, true), (800, true), (0, false)];
    for ((delay, started), across) in cases.into_iter().flat_map(|c| [(c, 0.0), (c, 1.0)]) {
        let (mut presenter, now) = live();
        presenter.set_stage(UNDER_DOCK);
        let next = SceneId(LIVE.0 + 1);
        begin_empty(&mut presenter, LIVE, Others::Clear, now);
        let picture = step(&format!(
            r#"{{"step":{{"id":"r0","put":[{{"shape":{{"id":"r0","kind":"rect","box":[200,10,200,40],"enter":"fade","dur":100,"delay":{delay}}}}}]}}}}"#
        ));
        let effects = commit(&mut presenter, LIVE, 0, picture, now).expect("commit");
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("prepare");
        let start = |presenter: &mut Presenter, id| {
            presenter.consume_ready(id, 0, now, 0, 0).expect("activate");
        };
        if started {
            start(&mut presenter, LIVE);
        }
        prepare_second(&mut presenter, next, now);
        start(&mut presenter, next);
        presenter.frames.borrow_mut().shown = true;
        presenter.sample(0);
        let mut before = painted_rects(&presenter);
        let moved = UNDER_DOCK.origin + Vec2::new(across, 0.0);
        presenter.set_stage(Rect {
            origin: moved,
            ..UNDER_DOCK
        });
        before.last_mut().expect("the second's ink").origin.x += across;
        if !started {
            start(&mut presenter, LIVE);
        }
        let after = settled(&mut presenter);
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].origin, Vec2::new(1080.0 + across, 432.5));
        assert!(after[1].origin.y >= after[0].max().y + 40.0, "{delay}");
        assert_eq!(before.last(), Some(&after[1]), "only the stage moves it");
    }
}

fn prepare_second(presenter: &mut Presenter, id: SceneId, now: std::time::Instant) {
    begin_empty(presenter, id, Others::Keep, now);
    prepare_row(presenter, id, 0, 10, now);
}

/// Mutation: search beside the reserved card of now, without the steps already prepared.
#[test]
fn a_second_drawing_leaves_room_for_the_firsts_prepared_growth() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 1000.0, 400.0));
    draw(&mut presenter, LIVE, Others::Clear, [100, 100], now);
    let growth = step(
        r#"{"step":{"id":"more","put":[{"shape":{"id":"more","kind":"rect","box":[100,0,100,100]}}]}}"#,
    );
    let effects = commit(&mut presenter, LIVE, 1, growth, now).expect("commit");
    presenter
        .completed(only_job(effects).run(&mut Shaper), now)
        .expect("prepare");
    let next = SceneId(LIVE.0 + 1);
    draw(&mut presenter, next, Others::Keep, [120, 100], now);
    let second = *settled(&mut presenter).last().expect("the second's ink");
    presenter
        .consume_ready(LIVE, 1, now, 0, 0)
        .expect("activate");
    let after = settled(&mut presenter);
    assert_eq!(after.last(), Some(&second), "the first grows beside it");
    assert_disjoint(&[after[0].union(after[1]), second]);
}

/// Mutation: don't wait for a first drawing that is replacing another.
#[test]
fn a_second_drawing_waits_for_a_first_still_replacing_another() {
    let (mut presenter, now) = live();
    presenter.set_stage(UNDER_DOCK);
    let generation = presenter.generation.expect("live");
    let [first, second] = [1, 2].map(|more| SceneId(LIVE.0 + more));
    begin_row(&mut presenter, RunId(1), LIVE, Others::Clear, now);
    settled(&mut presenter);
    let marker = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: first,
    };
    data(&mut presenter, marker, now).expect("replace");
    begin_empty(&mut presenter, first, Others::Clear, now);
    prepare_row(&mut presenter, first, 0, 10, now);
    prepare_second(&mut presenter, second, now);
    let limit = now + std::time::Duration::from_millis(250);
    assert_eq!(presenter.waits_for_older(second), Some(limit));
    presenter.advance(generation, now).expect("advance");
    assert_eq!(presenter.scenes[&second].view.activated(), 0);
    let shown = settled(&mut presenter);
    assert_eq!(presenter.waits_for_older(second), None);
    presenter.advance(generation, now).expect("advance");
    let both = settled(&mut presenter);
    assert_eq!(both[..1], shown[..]);
    assert!(both[1].origin.y >= both[0].max().y + 40.0);
}

/// The same display with the chat open: a centred canvas starts at 602.5.
const OVER_CHAT: Rect = Rect {
    origin: Vec2::new(32.0, 597.0),
    size: Vec2::new(2496.0, 771.0),
};

/// The first drawing's rows across its whole canvas, which leave less beside them than below.
fn wide_row(name: &str, y: u16) -> kumochi_scene::Step {
    step(&format!(
        r#"{{"step":{{"id":"{name}","put":[{{"shape":{{"id":"{name}","kind":"rect","box":[0,{y},600,40]}}}}]}}}}"#
    ))
}

/// Shows a drawing whose ink ends at `last` plus 40, then a second one, and returns what is
/// painted and the scale of the second.
fn over_chat(
    stage: Rect,
    last: u16,
    second: kumochi_scene::Step,
) -> (Presenter, std::time::Instant, f32) {
    let (mut presenter, now) = live();
    presenter.set_stage(stage);
    begin_empty(&mut presenter, LIVE, Others::Clear, now);
    activate_step(&mut presenter, LIVE, 0, wide_row("r0", 10), now);
    activate_step(&mut presenter, LIVE, 1, wide_row("r1", last), now);
    let next = SceneId(LIVE.0 + 1);
    begin_empty(&mut presenter, next, Others::Keep, now);
    activate_step(&mut presenter, next, 0, second, now);
    presenter.sample(60_000);
    let scale = scale_of(&presenter, next);
    (presenter, now, scale)
}

fn scale_of(presenter: &Presenter, id: SceneId) -> f32 {
    let frames = presenter.frames.borrow();
    let mut slots = frames.slots.iter().flatten();
    let (_, slot) = slots.find(|(peer, _)| *peer == id).expect("its slot");
    slot.frame.items()[0].transform.0[0]
}

/// Mutations: never shrink; take the first free region instead of the largest; fit it again at
/// each step.
#[test]
fn a_second_drawing_shrinks_beside_the_first_when_the_chat_is_open_and_keeps_its_size() {
    type Row = fn(&str, u16) -> kumochi_scene::Step;
    let cases: [(Row, u16, u16, f32); 4] = [
        (wide_row, 20, 55, 565.5 / 360.0),
        (wide_row, 55, 20, 495.5 / 360.0),
        // Narrower ones leave more at their left.
        (row, 20, 55, 988.0 / 600.0),
        (row, 55, 20, 988.0 / 600.0),
    ];
    for (row_of, first, second, scale) in cases {
        let (mut presenter, now) = live();
        presenter.set_stage(OVER_CHAT);
        let next = SceneId(LIVE.0 + 1);
        begin_empty(&mut presenter, LIVE, Others::Clear, now);
        begin_empty(&mut presenter, next, Others::Keep, now);
        let kept: Row = row;
        for (id, row_of, last) in [(LIVE, row_of, first), (next, kept, second)] {
            for (index, y) in [(0, 10), (1, last)] {
                let picture = row_of(&format!("r{index}"), y);
                let effects = commit(&mut presenter, id, index, picture, now).expect("commit");
                presenter
                    .completed(only_job(effects).run(&mut Shaper), now)
                    .expect("prepare");
            }
        }
        let mut consume = |id, index| {
            presenter
                .consume_ready(id, index, now, 0, 0)
                .expect("activate");
            settled(&mut presenter)
        };
        consume(LIVE, 0);
        let shown = consume(next, 0);
        consume(LIVE, 1);
        let drawn = consume(next, 1);
        assert_eq!([drawn[0], drawn[2]], shown[..], "nothing shown moves");
        let [older, newer] = [&drawn[..2], &drawn[2..]].map(|rows| rows[0].union(rows[1]));
        assert_eq!(older.origin.y.to_bits(), 642.5_f32.to_bits());
        for ink in &drawn[..2] {
            assert_eq!(ink.size.y.to_bits(), 80.0_f32.to_bits(), "its usual size");
        }
        for ink in &drawn[2..] {
            assert!((ink.size.y - 40.0 * scale).abs() < 0.01, "{first}: {ink:?}");
        }
        let apart = Vec2::new(39.9, 39.9);
        let around = Rect {
            origin: older.origin - apart,
            size: older.size + apart * 2.0,
        };
        assert!(!around.intersects(newer), "{first} then {second}");
    }
}

/// Mutations: drop either limit; leave out how far the words are already scaled, by themselves or
/// by what holds them or by its fit, or how far they once were; always round the scale down.
#[test]
fn a_second_drawing_too_small_to_read_is_centred_at_its_usual_size() {
    let usual = 2.0_f32.to_bits();
    let (.., least) = over_chat(OVER_CHAT, 86, row("r0", 10));
    assert!((least - 433.5 / 360.0).abs() < 1e-5, "{least}");
    let (.., past) = over_chat(OVER_CHAT, 87, row("r0", 10));
    assert_eq!(past.to_bits(), usual, "under 60% of its size");

    let words = |size, more: &str| {
        let text = format!(
            r#"{{"step":{{"id":"t","put":[{{"text":{{"id":"t","at":[200,10],"text":"hi","size":{size}}}}}{more}]}}}}"#
        );
        let (.., scale) = over_chat(OVER_CHAT, 55, step(&text));
        scale
    };
    assert!((words(9, "") - 495.5 / 360.0).abs() < 1e-5, "12.4 px");
    assert_eq!(words(8, "").to_bits(), usual, "they would be 11 px");
    let halved = r#",{"anim":{"target":"t","track":"scale","keys":[[0,1],[100,0.5]]}}"#;
    assert_eq!(
        words(16, halved).to_bits(),
        1.0_f32.to_bits(),
        "and so would these"
    );
    let grown = r#",{"anim":{"target":"t","track":"scale","keys":[[0,0.5],[2000,0.5],[2100,1]]}}"#;
    assert_eq!(
        words(16, grown).to_bits(),
        usual,
        "and these, for two seconds"
    );
    let held = r#"{"step":{"id":"t","put":[{"diagram":{"id":"d","enter":"none"}},{"text":{"id":"t","in":"d","at":[200,10],"text":"hi","size":16}},{"anim":{"target":"d","track":"scale","keys":[[0,0.5],[2000,0.5],[2100,1]]}}]}}"#;
    let (.., scale) = over_chat(OVER_CHAT, 55, step(held));
    assert_eq!(scale.to_bits(), usual, "or in a diagram that is");

    // Five of these nodes need the diagram shrunk to fit its canvas, and four don't.
    for (nodes, limited) in [(4, true), (5, false)] {
        let edge = |n| {
            format!(
                r#"{{"edge":{{"id":"e{n}","from":"n{n}","to":"n{}"}}}},"#,
                n + 1
            )
        };
        let nodes: String = (0..nodes)
            .map(|n| {
                format!(r#"{{"node":{{"id":"n{n}","in":"d","label":"A longer label {n}"}}}},"#)
            })
            .chain((0..nodes - 1).map(edge))
            .collect();
        let picture = format!(
            r#"{{"step":{{"id":"t","put":[{{"diagram":{{"id":"d","dir":"right"}}}},{nodes}{{"text":{{"id":"t","in":"d","at":[0,0],"text":"hi","size":10}}}}]}}}}"#
        );
        let (presenter, ..) = over_chat(OVER_CHAT, 55, step(&picture));
        let view = &presenter.scenes[&SceneId(LIVE.0 + 1)].view;
        let most = view.band().expect("a place").most;
        assert_eq!(most.is_finite(), limited, "{most}");
    }

    let exact = Rect {
        size: Vec2::new(2496.0, 860.0),
        ..OVER_CHAT
    };
    let text =
        r#"{"step":{"id":"t","put":[{"text":{"id":"t","at":[200,10],"text":"hi","size":8}}]}}"#;
    let (.., scale) = over_chat(exact, 55, step(text));
    assert_eq!(scale.to_bits(), 1.5_f32.to_bits(), "exactly 12 px");
}

/// Mutation: try its last place at its last size.
#[test]
fn a_second_drawing_not_yet_shown_takes_its_usual_size_when_room_opens() {
    let (mut presenter, now) = live();
    presenter.set_stage(OVER_CHAT);
    let next = SceneId(LIVE.0 + 1);
    begin_empty(&mut presenter, LIVE, Others::Clear, now);
    activate_step(&mut presenter, LIVE, 0, wide_row("r0", 55), now);
    settled(&mut presenter);
    begin_empty(&mut presenter, next, Others::Keep, now);
    activate_step(&mut presenter, next, 0, row("r0", 10), now);
    let scale = |presenter: &Presenter| {
        let (card, _) = presenter.scenes[&next]
            .view
            .card_geometry()
            .expect("a card");
        (card.0.size.y - 40.0) / 360.0
    };
    assert!(scale(&presenter) < 1.5);
    presenter.set_stage(UNDER_DOCK);
    assert_eq!(scale(&presenter).to_bits(), 2.0_f32.to_bits());
    presenter.set_stage(OVER_CHAT);
    assert!(scale(&presenter) < 1.5);
    let scenes = vec![LIVE];
    data(&mut presenter, DataToShell::ScenesRemoved { scenes }, now).expect("removed");
    let alone = settled(&mut presenter);
    assert_eq!(alone, [at(1080.0, 642.5, 400.0, 80.0)]);
}

/// Mutation: let the scale that fits a band round up.
#[test]
fn a_drawing_fits_every_band_at_the_scale_that_fits_it_there() {
    let (mut presenter, now) = live();
    draw(&mut presenter, LIVE, Others::Clear, [100, 960], now);
    let layout = &presenter.scenes[&LIVE].rest;
    for height in 0_u16..2000 {
        let free = at(0.0, 0.0, 4000.0, 1000.0 + f32::from(height) / 100.0);
        let stage = at(0.0, 0.0, 4000.0, 4000.0);
        assert!(layout.fitted(stage, free.into()).is_some(), "{height}");
    }
}

/// Mutation: size it again when it next shows something, or keep the size of a stage that is gone.
#[test]
fn a_smaller_drawing_emptied_and_drawn_again_keeps_its_size() {
    let next = SceneId(LIVE.0 + 1);
    let (mut presenter, now, scale) = over_chat(OVER_CHAT, 55, row("r0", 10));
    assert!(scale < 1.5, "{scale}");
    let scenes = vec![LIVE];
    data(&mut presenter, DataToShell::ScenesRemoved { scenes }, now).expect("removed");
    settled(&mut presenter);
    let empty = step(r#"{"step":{"id":"empty","remove":["r0"]}}"#);
    activate_step(&mut presenter, next, 1, empty, now);
    assert_eq!(settled(&mut presenter), []);
    activate_step(&mut presenter, next, 2, row("r2", 10), now);
    settled(&mut presenter);
    assert_eq!(scale_of(&presenter, next).to_bits(), scale.to_bits());

    let empty = step(r#"{"step":{"id":"none","remove":["r2"]}}"#);
    activate_step(&mut presenter, next, 3, empty, now);
    settled(&mut presenter);
    presenter.set_stage(UNDER_DOCK);
    activate_step(&mut presenter, next, 4, row("r4", 10), now);
    settled(&mut presenter);
    assert_eq!(scale_of(&presenter, next).to_bits(), 2.0_f32.to_bits());
}

/// Mutations: shrink a drawing at its own next step; let one grow back there; keep the size of a
/// stage that is gone.
#[test]
fn a_second_drawing_is_sized_for_each_stage_and_keeps_its_size_on_it() {
    let next = SceneId(LIVE.0 + 1);
    let (mut presenter, now, usual) = over_chat(UNDER_DOCK, 55, row("r0", 10));
    assert_eq!(usual.to_bits(), 2.0_f32.to_bits());
    presenter.set_stage(OVER_CHAT);
    let apart = settled(&mut presenter);
    assert!(apart[2].origin.y >= apart[1].max().y + 40.0);
    let smaller = scale_of(&presenter, next);
    assert!((smaller - 495.5 / 360.0).abs() < 1e-5, "{smaller}");
    activate_step(&mut presenter, next, 1, row("r1", 60), now);
    assert_eq!(settled(&mut presenter)[..3], apart[..]);
    presenter.set_stage(UNDER_DOCK);
    settled(&mut presenter);
    assert_eq!(scale_of(&presenter, next).to_bits(), usual.to_bits());
    presenter.set_stage(OVER_CHAT);
    settled(&mut presenter);
    let outside = step(
        r#"{"step":{"id":"out","put":[{"shape":{"id":"out","kind":"rect","box":[200,360,200,60]}}]}}"#,
    );
    activate_step(&mut presenter, next, 2, outside, now);
    settled(&mut presenter);
    assert_eq!(scale_of(&presenter, next).to_bits(), smaller.to_bits());
}

/// Mutation: put the second drawing at the bottom though it still covers what the first shows.
#[test]
fn two_drawings_on_a_stage_too_short_for_both_are_centred_and_never_move() {
    let (mut presenter, now) = live();
    // The same display with the chat open.
    presenter.set_stage(at(32.0, 597.0, 2496.0, 771.0));
    let next = SceneId(LIVE.0 + 1);
    let centred = down(CENTRED, 282.5);
    begin_row(&mut presenter, RUN, LIVE, Others::Clear, now);
    // Then even a drawing at 60% of its size has no room.
    let tall = step(
        r#"{"step":{"id":"tall","put":[{"shape":{"id":"tall","kind":"rect","box":[0,60,600,90]}}]}}"#,
    );
    activate_step(&mut presenter, LIVE, 1, tall, now);
    begin_row(&mut presenter, RUN, next, Others::Keep, now);
    let first = [centred, at(680.0, 742.5, 1200.0, 180.0)];
    assert_eq!(settled(&mut presenter), [first[0], first[1], centred]);
    activate_step(&mut presenter, next, 1, row("r1", 60), now);
    end(&mut presenter, LIVE, now);
    end(&mut presenter, next, now);
    assert_eq!(
        settled(&mut presenter),
        [first[0], first[1], centred, down(centred, 100.0)]
    );
}

/// Mutation: centre a drawing that grows into another when no other place is clear.
#[test]
fn a_drawing_that_grows_into_another_with_nowhere_clear_to_go_stays() {
    let (mut presenter, now) = live();
    presenter.set_stage(UNDER_DOCK);
    let next = SceneId(LIVE.0 + 1);
    begin_row(&mut presenter, RUN, LIVE, Others::Clear, now);
    activate_step(&mut presenter, LIVE, 1, row("r1", 55), now);
    begin_row(&mut presenter, RUN, next, Others::Keep, now);
    let before = settled(&mut presenter);
    assert_eq!(before[2].origin, Vec2::new(1080.0, 648.0), "at the bottom");
    activate_step(&mut presenter, next, 1, row("r1", 0), now);
    let after = settled(&mut presenter);
    assert_eq!(after[..3], before[..]);
    assert_eq!(
        after[3],
        down(before[2], -20.0),
        "its card now covers the first's"
    );
}

/// Mutations: don't wait; wait past the limit, or for a drawing that is gone, stopped or another
/// run's; sleep past the end of the wait.
#[test]
fn a_second_drawing_waits_briefly_for_the_firsts_steps() {
    let next = SceneId(LIVE.0 + 1);
    let shown = |presenter: &Presenter| presenter.scenes[&next].view.activated();
    let ms = std::time::Duration::from_millis;
    let waiting = |run: RunId| {
        let (mut presenter, now) = live();
        presenter.set_stage(UNDER_DOCK);
        begin_empty(&mut presenter, LIVE, Others::Clear, now);
        prepare_row(&mut presenter, LIVE, 0, 10, now);
        let late = commit(&mut presenter, LIVE, 1, row("r1", 60), now).expect("commit");
        begin_empty(&mut presenter, next, Others::Keep, now);
        let effects = commit_as(&mut presenter, run, next, 0, row("r0", 10), now).expect("commit");
        presenter
            .completed(only_job(effects).run(&mut Shaper), now)
            .expect("prepare");
        let generation = presenter.generation.expect("live");
        presenter.advance(generation, now).expect("advance");
        (presenter, now, generation, only_job(late))
    };

    let (mut presenter, now, generation, late) = waiting(RUN);
    assert_eq!(shown(&presenter), 0);
    let ready = now + ms(20);
    presenter
        .completed(late.run(&mut Shaper), ready)
        .expect("prepare");
    assert!(presenter.next_wake(ready).is_some_and(|at| at <= ready));
    presenter.advance(generation, ready).expect("advance");
    assert_eq!(shown(&presenter), 1, "the first's last step is ready");

    let (mut presenter, now, generation, _never) = waiting(RUN);
    let [before, limit] = [249, 250].map(|after| now + ms(after));
    presenter.advance(generation, before).expect("advance");
    assert_eq!(shown(&presenter), 0);
    presenter.sample(60_000);
    assert_eq!(presenter.next_wake(before), Some(limit));
    presenter.advance(generation, limit).expect("advance");
    assert_eq!(shown(&presenter), 1, "it never becomes ready");
    let drawn = settled(&mut presenter);
    assert_eq!(drawn[0], drawn[1], "so how far it reaches isn't known");

    let (mut presenter, now, generation, _never) = waiting(RUN);
    let other = SceneId(LIVE.0 + 2);
    begin_empty(&mut presenter, other, Others::Keep, now);
    let effects = commit_as(&mut presenter, RunId(6), other, 0, row("r0", 10), now);
    presenter
        .completed(only_job(effects.expect("commit")).run(&mut Shaper), now)
        .expect("prepare");
    presenter.advance(generation, now).expect("advance");
    assert_eq!(shown(&presenter), 0);
    let bound = presenter.scenes[&other].view.activated();
    assert_eq!(bound, 1, "another run's third doesn't wait");

    let (mut presenter, now) = live();
    begin_empty(&mut presenter, LIVE, Others::Clear, now);
    prepare_row(&mut presenter, LIVE, 0, 10, now);
    let _never = commit(&mut presenter, LIVE, 1, row("r1", 60), now).expect("commit");
    begin_empty(&mut presenter, next, Others::Keep, now);
    let frame = DataToShell::SceneStepCommit {
        run: RUN,
        scene: next,
        index: 0,
        step: row("r0", 10),
        speech: None,
    };
    let effects = arrive(&mut presenter, frame, now).expect("commit");
    presenter
        .completed(super::only_admission(effects).run(), now + ms(100))
        .expect("admit");
    let until = presenter.waits_for_older(next);
    assert_eq!(until, Some(now + ms(250)), "however long admission takes");

    let (mut presenter, now) = live();
    begin_empty(&mut presenter, LIVE, Others::Clear, now);
    let _never = commit(&mut presenter, LIVE, 0, row("r0", 10), now).expect("commit");
    begin_empty(&mut presenter, next, Others::Clear, now);
    prepare_row(&mut presenter, next, 0, 10, now);
    let until = presenter.waits_for_older(next);
    assert_eq!(until, None, "one that keeps nothing doesn't wait");

    let (mut presenter, now, generation, _never) = waiting(RUN);
    let scenes = vec![LIVE];
    data(&mut presenter, DataToShell::ScenesRemoved { scenes }, now).expect("removed");
    presenter.advance(generation, now).expect("advance");
    assert_eq!(shown(&presenter), 1, "the first is dismissed");

    let (mut presenter, now, generation, _never) = waiting(RUN);
    presenter.stop(RUN, now).expect("stop");
    presenter
        .advance(generation, now + ms(250))
        .expect("advance");
    assert_eq!(shown(&presenter), 0, "Stop ends the second too");
    assert!(presenter.waits_for_older(next).is_none());

    let (mut presenter, now, ..) = waiting(RUN);
    presenter.clear(now).expect("clear");
    assert!(presenter.scenes.is_empty(), "erase takes both");

    let (mut presenter, now, _, _never) = waiting(RunId(6));
    assert_eq!(shown(&presenter), 1, "another run's doesn't wait");
    let third = SceneId(LIVE.0 + 2);
    begin_empty(&mut presenter, third, Others::Keep, now);
    prepare_row(&mut presenter, third, 0, 10, now);
    let waits = [next, third].map(|id| presenter.waits_for_older(id));
    assert_eq!(waits, [None, Some(now + ms(250))], "only first ink waits");
}

/// Mutation: place again only the drawings after the one about to show.
#[test]
fn a_drawing_not_yet_shown_when_the_first_finishes_goes_beside_it() {
    let (mut presenter, now) = live();
    presenter.set_stage(DISPLAY);
    begin_row(&mut presenter, RUN, LIVE, Others::Clear, now);
    assert_eq!(settled(&mut presenter), [CENTRED]);
    let next = SceneId(LIVE.0 + 1);
    begin_row(&mut presenter, RunId(6), next, Others::Keep, now);
    end(&mut presenter, LIVE, now);
    assert_eq!(settled(&mut presenter), [CENTRED, BELOW]);
}

/// Mutations: ignore the end of the first's call; count it as unwritten again once an edit ends.
#[test]
fn a_later_runs_drawing_goes_beside_a_finished_one_even_while_an_edit_waits() {
    let (mut presenter, now) = live();
    presenter.set_stage(DISPLAY);
    let next = SceneId(LIVE.0 + 1);
    begin_row(&mut presenter, RUN, LIVE, Others::Clear, now);
    end(&mut presenter, LIVE, now);
    let _unprepared = commit(&mut presenter, LIVE, 1, row("r1", 40), now).expect("commit");
    end(&mut presenter, LIVE, now);
    begin_row(&mut presenter, RunId(6), next, Others::Keep, now);
    assert_eq!(settled(&mut presenter), [CENTRED, BELOW]);
}

/// Mutation: count a stopped or a reopened drawing as still being drawn.
#[test]
fn a_stopped_or_reopened_drawing_counts_as_finished() {
    let next = SceneId(LIVE.0 + 1);
    let (mut presenter, now) = live();
    presenter.set_stage(DISPLAY);
    begin_row(&mut presenter, RUN, LIVE, Others::Clear, now);
    settled(&mut presenter);
    presenter.stop(RUN, now).expect("stop");
    let cut = presenter.scenes[&LIVE].cut_now();
    acknowledge(&mut presenter, LIVE, 1, cut, now).expect("the cut");
    begin_row(&mut presenter, RunId(6), next, Others::Keep, now);
    assert_eq!(settled(&mut presenter), [CENTRED, BELOW], "stopped");

    let mut presenter = super::presenter();
    presenter.set_stage(DISPLAY);
    described(&mut presenter, &[next, LIVE], now);
    let mut effects = Vec::new();
    for (id, name, others) in [(next, "new", Others::Keep), (LIVE, "old", Others::Clear)] {
        let mut frame = snapshot(id, row("r0", 10));
        let DataToShell::SceneSnapshotV1 { chunk } = &mut frame else {
            panic!("a snapshot chunk");
        };
        let begin = &mut chunk.header.as_mut().expect("first chunk header").begin;
        begin.scene = WireId::try_from(name.to_owned()).expect("scene name");
        begin.others = others;
        begin.size = Some([600.0, 360.0].map(|axis| axis.try_into().expect("canvas axis")));
        effects.extend(data(&mut presenter, frame, now).expect("a snapshot chunk"));
    }
    presenter
        .completed(recovery(effects).run(&mut Shaper), now)
        .expect("recovered both");
    assert_eq!(settled(&mut presenter), [CENTRED, BELOW], "reopened");
}

#[test]
fn a_dashed_foreground_card_does_not_win_through_a_gap() {
    use crate::presenter::DismissTarget;
    use kumochi_scene::display::Prim;

    let (presenter, front) = overlapping_pick_cards(step(
        r#"{"step":{"id":"edge","put":[{"line":{"id":"dash","from":[0,0],"to":[100,0],"width":4,"dash":true}}]}}"#,
    ));
    let (gap, ink) = {
        let frames = presenter.frames.borrow();
        let (_, slot) = frames
            .slots
            .iter()
            .flatten()
            .find(|(id, _)| *id == front)
            .expect("front slot");
        let [item] = slot.frame.items() else {
            panic!("one foreground stroke")
        };
        let [
            Prim::Line {
                points,
                dashed: true,
                ..
            },
        ] = item.primitives.as_ref()
        else {
            panic!("one dashed line");
        };
        let along = |x| item.transform.point(points[0] + Vec2::new(x, 0.0));
        (along(48.0), along(43.0))
    };
    assert_eq!(
        presenter.pick_dismissal(ink),
        Some(DismissTarget::Card(front))
    );
    assert_eq!(
        presenter.pick_dismissal(gap),
        Some(DismissTarget::Card(LIVE))
    );
}

#[test]
fn a_foreground_strokes_painted_join_wins_over_the_rear_card() {
    use crate::presenter::DismissTarget;
    use kumochi_scene::display::Prim;

    let (presenter, front) = overlapping_pick_cards(step(
        r#"{"step":{"id":"edge","put":[{"path":{"id":"corner","d":"M10 40 L50 40 L50 80","width":8}}]}}"#,
    ));
    let (join, beyond) = {
        let frames = presenter.frames.borrow();
        let (_, slot) = frames
            .slots
            .iter()
            .flatten()
            .find(|(id, _)| *id == front)
            .expect("front slot");
        let [item] = slot.frame.items() else {
            panic!("one foreground stroke")
        };
        let [Prim::Line { points, .. }] = item.primitives.as_ref() else {
            panic!("one joined stroke");
        };
        assert_eq!(
            points.as_ref(),
            [
                Vec2::new(10.0, 40.0),
                Vec2::new(50.0, 40.0),
                Vec2::new(50.0, 80.0)
            ]
        );
        (
            item.transform.point(Vec2::new(51.0, 39.0)),
            item.transform.point(Vec2::new(55.0, 35.0)),
        )
    };
    assert_eq!(
        presenter.pick_dismissal(beyond),
        Some(DismissTarget::Card(LIVE))
    );
    assert_eq!(
        presenter.pick_dismissal(join),
        Some(DismissTarget::Card(front))
    );
}

fn overlapping_pick_cards(foreground: kumochi_scene::Step) -> (Presenter, SceneId) {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 240.0, 140.0));
    let mut rear_header = header();
    rear_header.begin.size = Some([200.0, 100.0].map(|axis| axis.try_into().expect("canvas axis")));
    data(
        &mut presenter,
        DataToShell::SceneBegin {
            scene: LIVE,
            header: rear_header,
        },
        now,
    )
    .expect("begin rear drawing");
    activate_step(
        &mut presenter,
        LIVE,
        0,
        step(
            r#"{"step":{"id":"rear","put":[{"shape":{"id":"rear","kind":"rect","box":[0,0,200,100],"fill":"blue"}}]}}"#,
        ),
        now,
    );
    let front = SceneId(LIVE.0 + 1);
    let mut hdr = header();
    hdr.begin.scene = WireId::try_from("front".to_owned()).expect("scene name");
    hdr.begin.others = Others::Keep;
    data(
        &mut presenter,
        DataToShell::SceneBegin {
            scene: front,
            header: hdr,
        },
        now,
    )
    .expect("begin foreground");
    activate_step(&mut presenter, front, 0, foreground, now);
    let [Some(rear), Some(front_bounds), None, None] = shown_cards(&mut presenter) else {
        panic!("two shown cards");
    };
    assert!(rear.0.intersects(front_bounds.0));
    (presenter, front)
}

#[test]
fn a_kept_drawing_with_no_room_beside_the_older_card_takes_the_whole_stage() {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 600.0, 300.0));
    let next = SceneId(LIVE.0 + 1);
    draw(&mut presenter, LIVE, Others::Clear, [120, 80], now);
    draw(&mut presenter, next, Others::Keep, [200, 100], now);
    for offset in 2..4 {
        let id = SceneId(LIVE.0 + offset);
        draw(&mut presenter, id, Others::Keep, [20, 20], now);
    }
    assert_eq!(
        shown_cards(&mut presenter),
        [
            CardRect(at(160.0, 50.0, 280.0, 200.0)),
            CardRect(at(80.0, 30.0, 440.0, 240.0)),
            CardRect(at(0.0, 110.0, 80.0, 80.0)),
            CardRect(at(0.0, 205.0, 80.0, 80.0)),
        ]
        .map(Some),
        "only the second needs the fallback; the smaller cards fit beside both"
    );
}

/// A centred first drawing, a narrow second below it and a wide third above it: their union
/// spans the stage's height, but the gap left of the second is free.
fn gap_beside_the_second(fourth: [u16; 2]) -> (Presenter, std::time::Instant) {
    let (mut presenter, now) = live();
    presenter.set_stage(at(0.0, 0.0, 600.0, 500.0));
    draw(&mut presenter, LIVE, Others::Clear, [200, 100], now);
    let canvases = [[20, 45], [180, 45], fourth];
    for (offset, canvas) in (1..).zip(canvases) {
        draw(
            &mut presenter,
            SceneId(LIVE.0 + offset),
            Others::Keep,
            canvas,
            now,
        );
    }
    (presenter, now)
}

const FIRST: CardRect = CardRect(at(80.0, 130.0, 440.0, 240.0));
const SECOND: CardRect = CardRect(at(260.0, 370.0, 80.0, 130.0));
const THIRD: CardRect = CardRect(at(100.0, 0.0, 400.0, 130.0));

/// A kept card takes a gap between older cards that their bounding box would hide, and an
/// older drawing's edit that leaves it clear doesn't move it, though a fresh search would now
/// centre it a little further left. Mutations: search around the union of the older cards;
/// search afresh for a card that is still clear.
#[test]
fn a_kept_card_takes_the_gap_the_older_cards_union_would_hide() {
    let (mut presenter, now) = gap_beside_the_second([70, 45]);
    let fourth = CardRect(at(40.0, 370.0, 180.0, 130.0));
    assert_eq!(
        shown_cards(&mut presenter),
        [FIRST, SECOND, THIRD, fourth].map(Some),
        "the gap left of the second card, not a centred overlap"
    );

    let wider = step(
        r#"{"step":{"id":"wider","put":[{"shape":{"id":"w","kind":"rect","box":[0,0,35,45]}}]}}"#,
    );
    activate_step(&mut presenter, SceneId(LIVE.0 + 1), 1, wider, now);
    assert_eq!(
        shown_cards(&mut presenter),
        [
            FIRST,
            CardRect(at(245.0, 370.0, 110.0, 130.0)),
            THIRD,
            fourth
        ]
        .map(Some),
        "the second widens in its band; the fourth, still clear, keeps its exact box"
    );
}

/// The control: a fourth card the gap can't hold at 60% of its size takes the whole stage, centred
/// over the older cards, at its normal scale.
#[test]
fn a_kept_card_too_wide_for_any_gap_is_centred_over_the_older_cards() {
    let (mut presenter, _) = gap_beside_the_second([190, 45]);
    assert_eq!(
        shown_cards(&mut presenter),
        [
            FIRST,
            SECOND,
            THIRD,
            CardRect(at(90.0, 185.0, 420.0, 130.0))
        ]
        .map(Some)
    );
}
