use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use async_channel::Receiver;
use kumochi_protocol::message::{ControlToBrain, DataToShell, Incarnation, RunId, SceneId};
use kumochi_render::fixture::{self, Asked, Stage};
use kumochi_render::{Failure, Outcome, Stager, Tick};
use kumochi_scene::Step;
use kumochi_scene::deferred::Deferred;
use kumochi_scene::layout::SurfaceGeometry;
use kumochi_scene::text::Bounded;
use kumochi_scene::theme::Theme;
use kumochi_shell_core::presenter::Effect;
use kumochi_shell_core::presenter::fixture::{
    Charged, RUN, Shaper, commit_frame, header, rect, step,
};
use kumochi_shell_core::runs::RunDisposition;

use super::*;
use crate::platform::shell::NativeEvent;

const A: SceneId = SceneId(1);
const B: SceneId = SceneId(2);

/// A presenter on generation 1 staged by the renderer's own stager, so its frames can be painted.
pub(crate) fn staged() -> Presenter {
    kumochi_scene::deferred::start().expect("the dropper starts");
    let surface = SurfaceGeometry::Overlay {
        default_canvas: [1920.0, 1080.0],
    };
    let mut presenter =
        Presenter::new(surface, Arc::new(Theme::default()), Box::new(Stager::new()));
    presenter.connected(1);
    presenter
}

thread_local! {
    /// The system's scheme on this test's thread, dark until the test turns it light; a pump run on
    /// another thread would read dark.
    static SYSTEM_DARK: Cell<bool> = const { Cell::new(true) };
}

/// Whether the system is dark, as this test's thread last turned it.
pub(crate) fn system_dark() -> bool {
    SYSTEM_DARK.get()
}

/// The system turns light for the rest of this test.
pub(crate) fn system_turns_light() {
    SYSTEM_DARK.set(false);
}

/// Preparations the owner asked for, held until the test runs them.
pub(crate) type Jobs = Rc<RefCell<Vec<Work>>>;

/// A spawn that queues each preparation in `jobs`.
pub(crate) fn queued(jobs: &Jobs) -> Spawn {
    let jobs = Rc::clone(jobs);
    Box::new(move |work| jobs.borrow_mut().push(work))
}

/// The reducer's link, session and settings, and the drawing state, as the port borrows them,
/// over a fake stage.
struct Rig {
    link: LinkHandle,
    heard: Option<Receiver<ControlToBrain>>,
    session: Option<Session>,
    prefs: Settings,
    drawings: Drawings,
    stage: Option<Stage>,
    jobs: Jobs,
    saved_drawing_notice: SavedDrawingNotice,
}

impl Rig {
    /// Connected on generation 1 over a link that records every control.
    fn new() -> Self {
        let mut link = LinkHandle::detached();
        let heard = Some(link.record_controls());
        let (painter, stage) = fixture::painter();
        Self::connected(link, heard, painter, Some(stage))
    }

    /// The same over a link that refuses every control.
    fn refusing() -> Self {
        let (painter, stage) = fixture::painter();
        Self::connected(LinkHandle::detached(), None, painter, Some(stage))
    }

    /// The same as `new`, over a presenter whose caches aren't the renderer's, so none records.
    fn unrecordable() -> Self {
        let mut rig = Self::new();
        let mut presenter = Presenter::new(
            SurfaceGeometry::Overlay {
                default_canvas: [1920.0, 1080.0],
            },
            Arc::new(Theme::default()),
            Box::new(Charged(0)),
        );
        presenter.connected(1);
        rig.drawings.presenter = presenter;
        rig.driver().described(1, &Bounded::default());
        rig
    }

    /// Connected on generation 1, with no v1 scene described, so live frames apply at once.
    fn connected(
        link: LinkHandle,
        heard: Option<Receiver<ControlToBrain>>,
        painter: Painter,
        stage: Option<Stage>,
    ) -> Self {
        let jobs = Jobs::default();
        let mut rig = Self {
            link,
            heard,
            session: Some(Session::detached(1, Incarnation(1))),
            prefs: Settings::default(),
            drawings: Drawings::new(staged(), painter, queued(&jobs), system_dark),
            stage,
            jobs,
            saved_drawing_notice: SavedDrawingNotice::default(),
        };
        rig.driver().connected();
        rig.driver().described(1, &Bounded::default());
        rig
    }

    fn driver(&mut self) -> Driver<'_> {
        Driver {
            link: &self.link,
            session: &mut self.session,
            prefs: &self.prefs,
            drawings: &mut self.drawings,
            saved_drawing_notice: &mut self.saved_drawing_notice,
        }
    }

    fn stage(&self) -> &Stage {
        self.stage.as_ref().expect("a fake stage")
    }

    fn frame(&mut self, generation: u64, frame: DataToShell, bytes: u32) {
        self.driver().scene(
            generation,
            Deferred::new(frame, 0),
            bytes,
            RunDisposition::Live,
        );
    }

    /// Runs every queued preparation, and the ones their completions queue: how many ran.
    fn work(&mut self) -> usize {
        let mut ran = 0;
        loop {
            let work = std::mem::take(&mut *self.jobs.borrow_mut());
            if work.is_empty() {
                return ran;
            }
            for run in work {
                ran += 1;
                let done = run(&mut Shaper);
                self.driver().prepared(done);
            }
        }
    }

    /// Opens the host, settles its receipt and confirms its show, as the host's receipts will.
    fn show(&mut self) {
        self.drawings.open();
        let opens = self.stage().controls().into_iter();
        let mut opens = opens.filter_map(|asked| match asked {
            Asked::Open { host, request, .. } => Some((host, request)),
            _ => None,
        });
        let (Some((host, request)), None) = (opens.next(), opens.next()) else {
            panic!("one open is sent");
        };
        let opened = self.stage().opened(host, request);
        self.driver().stage(opened);
    }

    /// Answers every queued frame with `outcome`, settling after each: how many there were.
    fn answer(&mut self, outcome: Outcome) -> usize {
        let mut answered = 0;
        while let Some(event) = self.stage().answer(outcome, None) {
            answered += 1;
            self.driver().stage(event);
            self.driver().settle();
        }
        answered
    }

    /// Takes every barrier the painter sent as cleared, settling after each: how many there were.
    fn clear(&mut self) -> usize {
        let mut cleared = 0;
        loop {
            let asked = self.stage().controls().into_iter();
            let barriers: Vec<_> = asked
                .filter_map(|asked| match asked {
                    Asked::Barrier { request } => Some(request),
                    _ => None,
                })
                .collect();
            if barriers.is_empty() {
                return cleared;
            }
            for request in barriers {
                cleared += 1;
                let event = self.stage().cleared(request);
                self.driver().stage(event);
                self.driver().settle();
            }
        }
    }

    /// A shown host with A's first step, an entering rectangle, committed, prepared and painted.
    fn drawn() -> Self {
        Self::drawing(rect("a"))
    }

    /// A shown host with `step` committed as A's first, prepared and painted.
    fn drawing(step: Step) -> Self {
        let mut rig = Self::new();
        rig.show();
        rig.frame(1, begin(A), 10);
        rig.frame(1, commit_frame(A, 0, step), 20);
        rig.work();
        rig.driver().settle();
        rig
    }

    fn heard(&self) -> Vec<ControlToBrain> {
        let heard = self.heard.as_ref().expect("a recording link");
        std::iter::from_fn(|| heard.try_recv().ok()).collect()
    }

    /// The generations of the sessions the root was asked to end, in order.
    fn ended(&self) -> Vec<u64> {
        self.drawings
            .acts
            .iter()
            .map(|act| match act {
                Act::End(_, session) => session.generation(),
                act => panic!("only ends: {act:?}"),
            })
            .collect()
    }
}

fn begin(scene: SceneId) -> DataToShell {
    DataToShell::SceneBegin {
        scene,
        header: header(),
    }
}

/// A rectangle with no entrance, so each change is one frame: a moving entrance owes another
/// frame if a millisecond passes before its paint is answered.
fn still(id: &str) -> Step {
    step(&format!(
        r#"{{"step":{{"id":"{id}","put":[{{"shape":{{"id":"{id}","kind":"rect","box":[0,0,10,10],"enter":"none"}}}}]}}}}"#
    ))
}

fn shown(scene: SceneId, index: u32) -> ControlToBrain {
    ControlToBrain::StepShown {
        run: RUN,
        scene,
        index,
    }
}

fn failure(control: &ControlToBrain) -> bool {
    matches!(
        control,
        ControlToBrain::SceneFailed { .. } | ControlToBrain::StepFailed { .. }
    )
}

#[test]
fn a_scene_arrives_prepares_and_shows_through_the_presenter() {
    let mut rig = Rig::new();
    let open = rig.session.clone().expect("a session");
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    let ran = rig.work();
    let synced = rig.drawings.sample.map(|sample| sample.visible);
    let ready = rig.heard();
    rig.show();
    let frames = rig.drawings.presenter.frames();
    assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
    let Ok(()) = owner::ack_paint(&mut rig.driver(), false);
    let step = (RUN, A, 0);
    assert_eq!(
        (ran, synced, ready, rig.heard(), open.granted()),
        (
            2,
            Some(true),
            vec![ControlToBrain::StepReady {
                run: step.0,
                scene: step.1,
                index: step.2
            }],
            vec![ControlToBrain::StepShown {
                run: step.0,
                scene: step.1,
                index: step.2
            }],
            30
        )
    );
}

#[test]
fn a_paint_before_the_host_is_shown_shows_no_step() {
    let mut rig = Rig::new();
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.work();
    rig.heard();
    let frames = rig.drawings.presenter.frames();
    frames.borrow_mut().shown = true;
    assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
    let Ok(()) = owner::ack_paint(&mut rig.driver(), false);
    assert_eq!(rig.heard(), []);
}

#[test]
fn stale_generation_frames_earn_nothing() {
    let mut rig = Rig::new();
    let open = rig.session.clone().expect("a session");
    rig.frame(0, begin(A), 10);
    rig.frame(2, begin(B), 20);
    rig.work();
    let stale = open.granted();
    rig.frame(1, begin(A), 40);
    rig.work();
    assert_eq!((stale, open.granted()), (0, 40));
}

#[test]
fn a_data_frame_earns_its_bytes_on_its_own_connection_only() {
    let mut rig = Rig::new();
    let open = rig.session.clone().expect("a session");
    rig.driver().data(0, 5);
    rig.driver().data(2, 7);
    rig.driver().data(1, 11);
    assert_eq!(open.granted(), 11);
}

#[test]
fn a_refused_control_seals_the_session_once() {
    let mut rig = Rig::refusing();
    let open = rig.session.clone().expect("a session");
    rig.frame(1, begin(A), 50);
    rig.frame(1, commit_frame(A, 0, rect("a")), 60);
    rig.work();
    let sealed = (
        rig.ended(),
        open.open(),
        open.granted(),
        rig.session.is_none(),
    );
    rig.frame(1, begin(B), 70);
    rig.frame(1, commit_frame(A, 1, rect("b")), 70);
    rig.work();
    assert_eq!(sealed, (vec![1], false, 110, true));
    assert_eq!(
        (rig.ended(), open.granted()),
        (vec![1], 110),
        "nothing more is credited or ended on it"
    );
}

#[test]
fn a_seal_ends_the_connection_once() {
    let mut rig = Rig::refusing();
    let failed = || {
        Ok(vec![Effect::Control(ControlToBrain::SceneFailed {
            scene: A,
        })])
    };
    let now = Instant::now();
    owner::scene_effects_at(&mut rig.driver(), failed(), now);
    owner::scene_effects_at(&mut rig.driver(), failed(), now);
    assert_eq!((rig.ended(), rig.session.is_none()), (vec![1], true));
}

#[test]
fn a_refused_stop_seals_the_session_once() {
    let mut rig = Rig::refusing();
    let open = rig.session.clone().expect("a session");
    let stop = || ControlToBrain::Stop {
        run: RUN,
        revealed: Vec::new(),
    };
    owner::stop_run(&mut rig.driver(), stop());
    owner::stop_run(&mut rig.driver(), stop());
    assert_eq!((rig.ended(), open.open()), (vec![1], false));
}

#[test]
fn a_broken_stream_ends_the_connection_once() {
    let mut rig = Rig::new();
    rig.frame(1, begin(A), 10);
    rig.frame(1, begin(A), 10);
    let ended = (rig.ended(), rig.session.is_none());
    rig.frame(1, begin(A), 10);
    assert_eq!(ended, (vec![1], true));
    assert_eq!(rig.ended(), vec![1], "a later frame ends nothing more");
}

#[test]
fn a_told_run_stop_keeps_the_connection() {
    let mut rig = Rig::new();
    let stop = || ControlToBrain::Stop {
        run: RUN,
        revealed: Vec::new(),
    };
    let effects = Ok(vec![Effect::Control(stop())]);
    owner::scene_effects_at(&mut rig.driver(), effects, Instant::now());
    assert_eq!(
        (rig.heard(), rig.session.is_some(), rig.ended()),
        (vec![stop()], true, Vec::new())
    );
}

#[test]
fn a_frame_the_port_cannot_arm_leaves_the_loop_idle() {
    let mut link = LinkHandle::detached();
    let heard = Some(link.record_controls());
    let mut rig = Rig::connected(link, heard, fixture::closed(), None);
    owner::want_frames(&mut rig.driver());
    assert!(rig.drawings.frames.want(Instant::now()));
}

#[test]
fn a_watchdog_firing_at_its_armed_deadline_disarms_it() {
    let mut rig = Rig::new();
    let deadline = Instant::now();
    rig.driver().arm(Some(deadline));
    let Ok(()) = owner::watchdog_fired(&mut rig.driver(), deadline, Some(1));
    assert_eq!(rig.drawings.watchdog(), None);
}

#[test]
fn two_cuts_before_the_painter_takes_one_owe_one() {
    let mut rig = Rig::new();
    let failed = vec![Effect::Control(ControlToBrain::SceneFailed { scene: A })];
    owner::scene_effects_at(&mut rig.driver(), Ok(failed), Instant::now());
    rig.driver().ended();
    let owed = [rig.drawings.take_cut(), rig.drawings.take_cut()];
    assert_eq!(owed, [true, false]);
}

#[test]
fn a_connection_the_link_left_is_forgotten_disarmed_with_a_cut_and_not_ended() {
    let mut rig = Rig::new();
    let deadline = Instant::now();
    rig.driver().arm(Some(deadline));
    let armed = rig.drawings.watchdog();
    rig.driver().ended();
    assert_eq!(
        (armed, rig.drawings.watchdog()),
        (
            Some(Watchdog {
                deadline,
                generation: Some(1),
                kind: WakeKind::Ordinary,
            }),
            None
        )
    );
    assert_eq!(
        (rig.session.is_none(), rig.drawings.take_cut(), rig.ended()),
        (true, true, Vec::new())
    );
}

#[test]
fn a_committed_step_is_painted_and_shown_once_through_the_stage() {
    let mut rig = Rig::drawing(still("a"));
    rig.heard();
    let answered = rig.answer(Outcome::Presented);
    assert_eq!(
        (rig.heard(), answered),
        (vec![shown(A, 0)], 1),
        "the step's one frame went to the stage"
    );
}

#[test]
fn the_draw_timing_fixture_stamps_a_step_once_on_the_counted_paint_that_showed_it() {
    struct Rows(Rc<RefCell<Vec<u8>>>);
    impl io::Write for Rows {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut rig = Rig::drawing(still("a"));
    let rows = Rc::new(RefCell::new(Vec::new()));
    let presented = paint_stamps::Presented::default();
    let counter = || 4242;
    let out = Rows(Rc::clone(&rows));
    paint_stamps::observe(
        &mut rig.drawings.presenter,
        counter,
        out,
        Rc::clone(&presented),
    );
    rig.drawings.presented = Some(Rc::clone(&presented));
    rig.heard();
    assert_eq!(rig.answer(Outcome::Presented), 1);
    assert_eq!(rig.heard(), [shown(A, 0)]);
    let text = String::from_utf8(rows.take()).unwrap();
    let row = format!("paint {} {} {} 0 4242 ", std::process::id(), RUN.0, A.0);
    let lag = text
        .strip_prefix(&row)
        .and_then(|lag| lag.strip_suffix('\n'))
        .and_then(|lag| lag.parse::<u64>().ok());
    assert!(lag.is_some_and(|us| us < 60_000_000), "one row: {text:?}");
    assert_eq!(
        presented.get(),
        None,
        "only the counted paint's window stamps"
    );
    assert_eq!(rig.answer(Outcome::Presented), 0);
    assert!(rows.borrow().is_empty(), "a step is stamped once");
}

use crate::scratch;

#[test]
fn an_interrupted_clock_read_refuses_the_paint_stamp() {
    let dir = scratch::dir("draw-paint-interrupted");
    let path = dir.join("paint");
    let mut rig = Rig::drawing(still("a"));
    let presented = paint_stamps::Presented::default();
    paint_stamps::observe(
        &mut rig.drawings.presenter,
        || {
            std::thread::sleep(Duration::from_millis(1));
            4242
        },
        std::fs::File::create_new(&path).unwrap(),
        Rc::clone(&presented),
    );
    rig.drawings.presented = Some(presented);
    rig.heard();
    assert_eq!(rig.answer(Outcome::Presented), 1);
    assert_eq!(rig.heard(), [shown(A, 0)]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
}

#[test]
fn a_step_that_activates_on_a_narrated_pair_leaves_its_onset_stamp() {
    let dir = scratch::dir("draw-narrated-pair");
    let path = dir.join("onsets");
    let stamps = paint_stamps::Stamps::narrated(std::fs::File::create_new(&path).unwrap());
    let (events, _wakes) = async_channel::unbounded();
    let mut rig = Rig::new();
    rig.session = Some(Session::detached_conducted(
        &rig.link,
        1,
        Incarnation(1),
        &events,
    ));
    rig.driver().connected();
    rig.driver().described(1, &Bounded::default());
    paint_stamps::observe(&mut rig.drawings.presenter, || 4242, io::sink(), stamps);
    rig.show();
    rig.frame(1, begin(A), 10);
    let now = step(r#"{"step":{"id":"a","start":"now"}}"#);
    rig.frame(1, commit_frame(A, 0, now), 20);
    rig.work();
    rig.driver().settle();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!(
            "onset {} {} {} 0 4242 0 0\n",
            std::process::id(),
            RUN.0,
            A.0
        ),
        "a step with no speech has no predicted start"
    );
}

#[test]
fn rest_stamps_follow_the_counted_step_and_its_activation_not_the_last_wake() {
    use std::fs::{self, File};
    use std::sync::atomic::{AtomicI64, Ordering};

    use kumochi_shell_core::presenter::fixture::{activated, begin, commit, only_job};

    static CLOCK: AtomicI64 = AtomicI64::new(100);
    let dir = scratch::dir("draw-rest");
    let rest = dir.join("rest");
    let paint = dir.join("paint");
    let mut rig = Rig::new();
    rig.show();
    let stamps = paint_stamps::Stamps::recording(File::create_new(&rest).unwrap());
    paint_stamps::observe(
        &mut rig.drawings.presenter,
        || CLOCK.fetch_add(10, Ordering::Relaxed),
        File::create_new(&paint).unwrap(),
        Rc::clone(&stamps),
    );
    rig.drawings.presented = Some(Rc::clone(&stamps));
    let assert_route_cleared = |route| {
        assert!(
            matches!(stamps.via.get(), paint_stamps::Via::Other),
            "{route} route leaked"
        );
    };
    let prepare = |rig: &mut Rig, scene, index, step, now| {
        let p = &mut rig.drawings.presenter;
        if index == 0 {
            begin(p, scene, now);
        }
        let job = only_job(commit(p, scene, index, step, now).unwrap());
        assert!(p.completed(job.run(&mut Shaper), now).unwrap().is_empty());
    };
    let start = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    prepare(&mut rig, A, 0, still("a"), start);
    owner::draw_changed_at(&mut rig.driver(), start);
    let frames = rig.drawings.presenter.frames();
    frames.borrow_mut().shown = true;
    assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
    assert!(rig.drawings.presenter.begin_painted(start));
    rig.driver().settle();
    assert_eq!(rig.answer(Outcome::Presented), 1);
    assert_eq!(rig.heard(), [shown(A, 0)]);

    let delayed = step(
        r#"{"step":{"id":"b","start":{"after":"a","ms":200},"put":[{"shape":{"id":"b","kind":"rect","box":[10,0,10,10],"enter":"none"}}]}}"#,
    );
    prepare(&mut rig, A, 1, delayed, start);
    owner::draw_changed_at(&mut rig.driver(), start);
    let due = start + Duration::from_millis(200);
    assert_eq!(rig.driver().armed(), Some(due));
    assert_eq!(activated(&rig.drawings.presenter, A), 1);
    rig.driver().due(due + Duration::from_micros(12_500));
    assert_route_cleared("watchdog");
    assert_eq!(activated(&rig.drawings.presenter, A), 2);
    assert_eq!(rig.heard(), []);
    assert_eq!(fs::read_to_string(&paint).unwrap().lines().count(), 1);
    rig.driver().settle();
    assert_eq!(rig.answer(Outcome::Presented), 1);
    assert_eq!(rig.heard(), [shown(A, 1)]);

    let tick = Instant::now();
    rig.driver().arm(tick.checked_sub(Duration::from_millis(3)));
    rig.driver().due(tick);
    prepare(&mut rig, A, 2, still("c"), Instant::now());
    let scheduled = tick.checked_sub(Duration::from_millis(1)).unwrap();
    rig.driver().frame(scheduled, None);
    assert_route_cleared("frame");
    rig.driver().settle();
    assert_eq!(rig.answer(Outcome::Presented), 1);
    assert_eq!(rig.heard(), [shown(A, 2)]);
    rig.drawings.watchdog = Some(Watchdog {
        deadline: tick,
        generation: Some(0),
        kind: WakeKind::Ordinary,
    });
    rig.driver().due(tick);
    assert_eq!(rig.driver().armed(), Some(tick));
    prepare(&mut rig, A, 3, still("d"), Instant::now());
    owner::draw_changed(&mut rig.driver());
    rig.driver().settle();
    assert_eq!(fs::read_to_string(&rest).unwrap(), "");
    let answer = rig.stage().answer(Outcome::Presented, None).unwrap();
    prepare(&mut rig, B, 0, still("extra"), Instant::now());
    owner::draw_changed(&mut rig.driver());
    rig.driver().stage(answer);
    assert_eq!(rig.heard(), [shown(A, 3)]);
    assert_draw_timing_rows(&rest, &paint);
}

fn assert_draw_timing_rows(rest: &std::path::Path, paint: &std::path::Path) {
    use std::fs;

    let pid = std::process::id();
    let text = fs::read_to_string(rest).unwrap();
    assert!(text.ends_with('\n'));
    let rows: Vec<_> = text.lines().collect();
    assert_eq!(rows.len(), 4);
    let ages = |i: usize, prefix: &str| {
        let fields = rows[i].strip_prefix(prefix).unwrap();
        let mut values = fields.split(' ').map(|v| v.parse::<u64>().unwrap());
        let ages: [u64; 4] = std::array::from_fn(|_| values.next().unwrap());
        assert_eq!(values.next(), None);
        ages
    };
    let [d, w, t, f] = ages(1, &format!("rest {pid} 5 1 1 130 140 watchdog 1 "));
    assert_eq!((d - w, t, f), (12_500, 0, 0));
    let [d, w, t, f] = ages(2, &format!("rest {pid} 5 1 2 160 170 frame 1 "));
    assert_eq!(d - w, 3000);
    assert!(t > f);
    assert_eq!(rows[3], format!("rest {pid} 5 1 3 190 200 other 0 0 0 0 0"));
    assert_eq!(rows[0], format!("rest {pid} 5 1 0 100 110 other 0 0 0 0 0"));
    let text = fs::read_to_string(paint).unwrap();
    let mut paints = text.lines();
    for (i, qpc) in [120, 150, 180, 230].into_iter().enumerate() {
        let (row, _) = paints.next().unwrap().rsplit_once(' ').unwrap();
        assert_eq!(row, format!("paint {pid} 5 1 {i} {qpc}"));
    }
    assert_eq!(paints.next(), None);
}

#[test]
fn a_change_synced_before_an_unchanged_sample_is_still_painted() {
    let mut rig = Rig::new();
    rig.show();
    rig.driver().settle();
    rig.answer(Outcome::Presented);
    let changed = Sample {
        visible: true,
        changed: true,
    };
    let Ok(()) = rig.driver().sync(changed);
    let Ok(()) = rig.driver().sync(Sample {
        changed: false,
        ..changed
    });
    rig.driver().settle();
    assert_eq!(rig.answer(Outcome::Presented), 1);
    rig.driver().settle();
    assert_eq!(rig.answer(Outcome::Presented), 0, "nothing new to paint");
}

#[test]
fn the_cut_reaches_the_stage_before_the_next_paint() {
    let mut rig = Rig::new();
    rig.show();
    rig.driver().settle();
    rig.answer(Outcome::Presented);
    rig.driver().ended();
    rig.drawings.dirty = true;
    rig.driver().settle();
    let asked = rig.stage().controls();
    assert!(
        matches!(asked[..], [Asked::Retire { .. }, Asked::Barrier { .. }]),
        "the empty host retires, then the cut: {asked:?}"
    );
    assert_eq!(
        rig.answer(Outcome::Presented),
        0,
        "nothing is painted behind it"
    );
}

#[test]
fn two_cuts_in_one_event_send_one_barrier() {
    let mut rig = Rig::new();
    rig.show();
    rig.driver().settle();
    rig.answer(Outcome::Presented);
    let failed = vec![Effect::Control(ControlToBrain::SceneFailed { scene: A })];
    owner::scene_effects_at(&mut rig.driver(), Ok(failed), Instant::now());
    rig.driver().ended();
    rig.driver().settle();
    let mut barriers = rig
        .stage()
        .controls()
        .into_iter()
        .filter_map(|asked| match asked {
            Asked::Barrier { request } => Some(request),
            _ => None,
        });
    let (Some(request), None) = (barriers.next(), barriers.next()) else {
        panic!("one barrier");
    };
    let cleared = rig.stage().cleared(request);
    rig.driver().stage(cleared);
    rig.driver().settle();
    let barriers = rig.stage().controls().into_iter();
    let barriers = barriers.filter(|asked| matches!(asked, Asked::Barrier { .. }));
    assert_eq!(barriers.count(), 0, "no second barrier waited behind it");
}

#[test]
fn a_tick_at_rest_asks_for_no_other_and_idles_the_loop() {
    let mut rig = Rig::new();
    assert!(rig.drawings.frames.want(Instant::now()));
    let tick = rig.stage().tick(None);
    rig.driver().stage(tick);
    assert_eq!(rig.stage().controls(), []);
    assert!(
        rig.drawings.frames.want(Instant::now()),
        "the loop went idle"
    );
}

#[test]
fn a_tick_while_the_drawing_moves_asks_for_the_next() {
    let mut rig = Rig::drawn();
    let asked = rig.stage().controls();
    let tick = rig.stage().tick(None);
    rig.driver().stage(tick);
    assert_eq!(
        (asked, rig.stage().controls()),
        (vec![Asked::Tick], vec![Asked::Tick])
    );
}

#[test]
fn an_authored_deadline_needs_the_current_generation_and_matching_scale() {
    let mut rig = Rig::new();
    rig.show();
    let at = Instant::now() + Duration::from_secs(30);
    rig.driver()
        .arm_watchdog(Some((at, owner::WakeKind::AuthoredRest)));
    assert_eq!(rig.drawings.fine_deadline(Some(1)), Some(at));
    assert_eq!(rig.drawings.fine_deadline(Some(2)), None);
    assert_eq!(rig.drawings.fine_deadline(None), None);

    rig.drawings.mismatch = Some(at);
    assert_eq!(rig.drawings.fine_deadline(Some(1)), None);
    rig.drawings.mismatch = None;
    assert_eq!(rig.drawings.fine_deadline(Some(1)), Some(at));
}

#[test]
fn the_deadline_is_the_watchdogs_or_the_painters_and_a_spent_due_is_not_woken_for_again() {
    let mut rig = Rig::new();
    let watchdog = Instant::now() + Duration::from_secs(60);
    rig.driver().arm(Some(watchdog));
    let armed = rig.driver().settle();
    rig.driver().due(watchdog);
    let fired = (rig.drawings.watchdog(), rig.driver().settle());
    rig.drawings
        .painter
        .open(Instant::now())
        .expect("an open is sent");
    let opening = rig.drawings.painter.next_due().expect("an open is due");
    let first = rig.driver().settle();
    rig.driver().due(opening);
    let spent = rig.driver().settle();
    let later = opening + Duration::from_secs(1);
    rig.driver().arm(Some(later));
    assert_eq!(
        (armed, fired, first, spent, rig.driver().settle()),
        (
            Some(watchdog),
            (None, None),
            Some(opening),
            None,
            Some(later)
        )
    );
}

#[test]
fn a_late_answer_after_a_new_connection_shows_nothing_and_owes_nothing() {
    let mut rig = Rig::drawn();
    rig.driver().ended();
    rig.session = Some(Session::detached(2, Incarnation(2)));
    rig.driver().connected();
    rig.driver().described(2, &Bounded::default());
    rig.heard();
    let late = rig
        .stage()
        .answer(Outcome::Dropped, None)
        .expect("the old frame");
    rig.driver().stage(late);
    rig.driver().settle();
    let painted = rig.answer(Outcome::Presented);
    assert_eq!((rig.heard(), painted), (Vec::new(), 0));
}

#[test]
fn an_old_connections_late_answer_owes_no_paint_with_no_cut_pending() {
    let mut rig = Rig::drawn();
    rig.session = Some(Session::detached(2, Incarnation(2)));
    rig.driver().connected();
    rig.driver().described(2, &Bounded::default());
    rig.frame(2, begin(B), 10);
    rig.frame(2, commit_frame(B, 0, still("b")), 20);
    rig.work();
    rig.driver().settle();
    rig.heard();
    let late = rig
        .stage()
        .answer(Outcome::Dropped, None)
        .expect("the old frame");
    rig.driver().stage(late);
    rig.driver().settle();
    let painted = rig.answer(Outcome::Presented);
    assert_eq!(
        (rig.heard(), painted),
        (vec![shown(B, 0)], 1),
        "only the new connection's own frame"
    );
}

#[test]
fn a_prepared_drawing_on_the_native_route_prints_none_of_its_content() {
    const MARK: &str = "zq-sentinel-7";
    let mut rig = Rig::new();
    let text = format!(
        r#"{{"step":{{"id":"t","say":"{MARK}","put":[{{"text":{{"id":"t","at":[0,0],"text":"{MARK}"}}}}]}}}}"#
    );
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, step(&text)), 20);
    let printed = loop {
        let work = rig.jobs.borrow_mut().pop().expect("the step is prepared");
        let done = work(&mut Shaper);
        if matches!(&done, Completion::Prepared { result, .. } if result.is_ok()) {
            break format!("{:?}", NativeEvent::Prepared(Box::new(done)));
        }
        rig.driver().prepared(done);
    };
    let bytes = format!("{:?}", MARK.as_bytes());
    let bytes = bytes.trim_matches(['[', ']']);
    assert!(!printed.contains(MARK), "{printed}");
    assert!(!printed.contains(bytes), "{printed}");
    assert_eq!(printed, "Prepared");
}

#[test]
fn a_stopped_runs_late_commit_is_credited_and_never_shown() {
    let mut rig = Rig::new();
    let open = rig.session.clone().expect("a session");
    rig.show();
    rig.frame(1, begin(A), 10);
    let stop = ControlToBrain::Stop {
        run: RUN,
        revealed: Vec::new(),
    };
    owner::stop_run(&mut rig.driver(), stop);
    rig.driver().settle();
    rig.clear();
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.work();
    rig.driver().settle();
    rig.answer(Outcome::Presented);
    let steps = rig.heard().into_iter().filter(|control| {
        matches!(
            control,
            ControlToBrain::StepReady { .. } | ControlToBrain::StepShown { .. }
        )
    });
    assert_eq!((steps.count(), open.granted()), (0, 30));
}

#[test]
fn a_picture_whose_build_failed_is_refused_once() {
    let mut rig = Rig::drawn();
    rig.heard();
    rig.answer(Outcome::Failed(Failure::Build));
    let refused = rig.heard().into_iter().filter(failure).count();
    rig.frame(1, commit_frame(A, 1, rect("b")), 20);
    rig.work();
    rig.driver().settle();
    rig.answer(Outcome::Presented);
    let more = rig.heard();
    assert_eq!(refused, 1);
    assert!(
        !more
            .iter()
            .any(|control| failure(control) || *control == shown(A, 1)),
        "the failed scene stays failed: {more:?}"
    );
}

#[test]
fn a_picture_that_cannot_be_recorded_is_refused_once() {
    let mut rig = Rig::unrecordable();
    rig.show();
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.work();
    rig.heard();
    rig.driver().settle();
    let refused = rig.heard();
    rig.driver().settle();
    assert_eq!(
        refused.iter().filter(|control| failure(control)).count(),
        1,
        "{refused:?}"
    );
    rig.answer(Outcome::Presented);
    let more = rig.heard();
    assert!(
        !more
            .iter()
            .any(|control| failure(control) || *control == shown(A, 0)),
        "refused once, and never shown: {more:?}"
    );
}

#[test]
fn the_route_holds_every_event_the_stage_may_owe_in_order() {
    let (sink, heard) = route();
    let (_painter, stage) = fixture::painter();
    let mut posted = Vec::new();
    for _ in 0..SINK_EVENTS {
        let event = stage.tick(None);
        posted.push(*event.as_report());
        assert!(sink.post(event).is_ok());
    }
    let refused = sink.post(stage.tick(None)).is_err();
    let delivered: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .map(|event| *event.as_report())
        .collect();
    assert_eq!((delivered, refused), (posted, true));
}

#[test]
fn a_post_wakes_the_waiting_pump_and_the_stages_end_is_heard_after_its_events() {
    struct Woken(std::sync::atomic::AtomicUsize);
    impl std::task::Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let (sink, heard) = route();
    let (_painter, stage) = fixture::painter();
    let woken = Arc::new(Woken(std::sync::atomic::AtomicUsize::new(0)));
    let waker = std::task::Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    let waited = heard.poll_recv(&mut cx).is_pending();
    assert!(sink.post(stage.tick(None)).is_ok());
    let after_post = woken.0.load(std::sync::atomic::Ordering::Relaxed);
    drop(sink);
    let taken = matches!(heard.poll_recv(&mut cx), Poll::Ready(Ok(_)));
    let ended = matches!(heard.poll_recv(&mut cx), Poll::Ready(Err(RecvError)));
    assert_eq!((waited, after_post, taken, ended), (true, 1, true, true));
}

#[test]
fn a_new_run_after_a_stopped_one_still_draws() {
    let mut rig = Rig::new();
    rig.show();
    rig.frame(1, begin(A), 10);
    owner::stop_run(
        &mut rig.driver(),
        ControlToBrain::Stop {
            run: RUN,
            revealed: Vec::new(),
        },
    );
    rig.heard();
    let next = RunId(RUN.0 + 1);
    rig.frame(1, begin(B), 10);
    rig.frame(
        1,
        DataToShell::SceneStepCommit {
            run: next,
            scene: B,
            index: 0,
            step: rect("b"),
            speech: None,
        },
        20,
    );
    rig.work();
    rig.driver().settle();
    let cleared = rig.clear();
    rig.answer(Outcome::Presented);
    assert_eq!(cleared, 1, "the stop's cut");
    assert!(rig.heard().contains(&ControlToBrain::StepShown {
        run: next,
        scene: B,
        index: 0
    }));
}

fn opens(asked: &[Asked]) -> Vec<(HostId, RequestId)> {
    let opens = asked.iter().filter_map(|asked| match *asked {
        Asked::Open { host, request, .. } => Some((host, request)),
        _ => None,
    });
    opens.collect()
}

fn restacks(asked: &[Asked]) -> Vec<(RequestId, Option<WindowRef>)> {
    let restacks = asked.iter().filter_map(|asked| match *asked {
        Asked::Restack {
            request, behind, ..
        } => Some((request, behind)),
        _ => None,
    });
    restacks.collect()
}

fn retires(asked: &[Asked]) -> Vec<RequestId> {
    let retires = asked.iter().filter_map(|asked| match *asked {
        Asked::Retire { request, .. } => Some(request),
        _ => None,
    });
    retires.collect()
}

fn failures(heard: &[ControlToBrain]) -> usize {
    heard.iter().filter(|control| failure(control)).count()
}

#[test]
fn the_open_carries_the_last_anchor_and_a_new_placement_restacks_once() {
    let mut rig = Rig::new();
    rig.driver().anchored(Some(Anchor(WindowRef(7))));
    assert_eq!(rig.stage().controls(), [], "no host to place yet");
    rig.drawings.open();
    let asked = rig.stage().controls();
    let [
        Asked::Open {
            host,
            request,
            behind,
            ..
        },
    ] = asked[..]
    else {
        panic!("one open: {asked:?}");
    };
    assert_eq!(behind, Some(WindowRef(7)));
    let opened = rig.stage().opened(host, request);
    rig.driver().stage(opened);
    let _asked = rig.stage().controls();
    rig.driver().anchored(Some(Anchor(WindowRef(8))));
    let placed = restacks(&rig.stage().controls());
    assert_eq!(
        placed.iter().map(|(_, behind)| *behind).collect::<Vec<_>>(),
        [Some(WindowRef(8))]
    );
}

#[test]
fn a_wrong_stack_ends_the_host_only_for_the_current_anchors_restack() {
    let mut rig = Rig::drawn();
    let host = rig.drawings.host.tracked().expect("the open host");
    let _asked = rig.stage().controls();
    let wrong = |request| Report::Restacked {
        request,
        host,
        stack: Stack::Wrong,
    };
    rig.driver().anchored(Some(Anchor(WindowRef(7))));
    let [(sent, _)] = restacks(&rig.stage().controls())[..] else {
        panic!("one restack is sent");
    };
    rig.driver().anchored(Some(Anchor(WindowRef(8))));
    rig.driver().anchored(None);
    let answer = rig.stage().report(wrong(sent));
    rig.driver().stage(answer);
    rig.driver().settle();
    let asked = rig.stage().controls();
    let [(queued, _)] = restacks(&asked)[..] else {
        panic!("the waiting restack goes out");
    };
    let answer = rig.stage().report(wrong(queued));
    rig.driver().stage(answer);
    rig.driver().settle();
    let asked = [asked, rig.stage().controls()].concat();
    assert_eq!(
        retires(&asked),
        [],
        "neither answers for the cleared anchor"
    );
    rig.driver().anchored(Some(Anchor(WindowRef(9))));
    let [(current, _)] = restacks(&rig.stage().controls())[..] else {
        panic!("the new anchor's restack is sent");
    };
    let answer = rig.stage().report(wrong(current));
    rig.driver().stage(answer);
    rig.driver().settle();
    assert_eq!(
        retires(&rig.stage().controls()).len(),
        1,
        "the current anchor's answer ends the host"
    );
}

#[test]
fn a_stop_then_the_stage_end_refuse_a_drawing_still_preparing_once() {
    let mut rig = Rig::new();
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.driver().settle();
    rig.heard();
    let stopped = rig.stage().report(Report::Stopped {
        host: None,
        gone: false,
    });
    rig.driver().stage(stopped);
    rig.driver().settle();
    assert_eq!(
        failures(&rig.heard()),
        1,
        "the stop refuses in its own turn"
    );
    rig.driver().stage_ended();
    rig.driver().settle();
    assert_eq!(
        failures(&rig.heard()),
        0,
        "the route's end finds nothing more"
    );
}

#[test]
fn the_stage_end_refuses_a_drawing_still_preparing() {
    let mut rig = Rig::new();
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.driver().settle();
    rig.heard();
    rig.driver().stage_ended();
    rig.driver().settle();
    assert_eq!(failures(&rig.heard()), 1);
}

#[test]
fn the_stage_end_refuses_the_drawing_once() {
    let mut rig = Rig::drawn();
    rig.answer(Outcome::Presented);
    rig.heard();
    rig.driver().stage_ended();
    rig.driver().settle();
    rig.driver().settle();
    assert_eq!(failures(&rig.heard()), 1);
}

#[test]
fn a_failed_open_refuses_the_drawing_once_at_the_next_settle() {
    let mut rig = Rig::new();
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.work();
    rig.driver().settle();
    let [(host, request)] = opens(&rig.stage().controls())[..] else {
        panic!("the visible sample opens the host");
    };
    let result = Err(kumochi_render::OpenFailure {
        kind: kumochi_render::HostFailure::Window,
        gone: true,
    });
    let failed = rig.stage().report(Report::Opened {
        request,
        host,
        result,
    });
    rig.driver().stage(failed);
    assert_eq!(
        failures(&rig.heard()),
        0,
        "the receipt only owes the refusal"
    );
    rig.driver().settle();
    rig.driver().settle();
    assert_eq!(failures(&rig.heard()), 1);
    assert_eq!(
        opens(&rig.stage().controls()),
        [],
        "nothing reopens for what was refused"
    );
}

#[test]
fn an_open_the_painter_refuses_is_refused_in_the_same_settle() {
    let mut link = LinkHandle::detached();
    let heard = Some(link.record_controls());
    let mut rig = Rig::connected(link, heard, fixture::closed(), None);
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.work();
    rig.driver().settle();
    assert_eq!(failures(&rig.heard()), 1);
    rig.driver().settle();
    assert_eq!(failures(&rig.heard()), 0, "one refusal");
}

#[test]
fn an_open_past_its_deadline_is_retired_and_its_drawing_refused() {
    let mut rig = Rig::new();
    rig.frame(1, begin(A), 10);
    rig.frame(1, commit_frame(A, 0, rect("a")), 20);
    rig.work();
    rig.driver().settle();
    assert_eq!(opens(&rig.stage().controls()).len(), 1);
    rig.heard();
    rig.driver()
        .due(Instant::now() + kumochi_render::limits::OPEN_DEADLINE);
    assert_eq!(retires(&rig.stage().controls()).len(), 1);
    assert_eq!(failures(&rig.heard()), 1);
}

#[test]
fn a_new_session_retires_the_last_sessions_host_before_its_scenes_arrive() {
    let mut rig = Rig::drawn();
    rig.answer(Outcome::Presented);
    let _asked = rig.stage().controls();
    rig.session = Some(Session::detached(2, Incarnation(2)));
    rig.driver().connected();
    rig.driver().settle();
    assert_eq!(retires(&rig.stage().controls()).len(), 1);
}

#[test]
fn a_forgotten_connection_retires_the_host_and_opens_nothing_after_its_proof() {
    let mut rig = Rig::drawn();
    rig.answer(Outcome::Presented);
    let host = rig.drawings.host.tracked().expect("the open host");
    let _asked = rig.stage().controls();
    rig.driver().ended();
    rig.driver().settle();
    let [request] = retires(&rig.stage().controls())[..] else {
        panic!("the empty host is retired");
    };
    let retired = rig.stage().report(Report::Retired {
        request,
        host,
        gone: true,
    });
    rig.driver().stage(retired);
    rig.driver().settle();
    assert_eq!(opens(&rig.stage().controls()), []);
}

#[test]
fn an_admitted_quit_retires_the_host_before_its_message_arrives() {
    let mut rig = Rig::drawn();
    rig.answer(Outcome::Presented);
    rig.heard();
    let host = rig.drawings.host.tracked().expect("the open host");
    let _asked = rig.stage().controls();
    assert!(rig.link.begin_quit());
    rig.driver().settle();
    let [request] = retires(&rig.stage().controls())[..] else {
        panic!("the quit retires the host");
    };
    let retired = rig.stage().report(Report::Retired {
        request,
        host,
        gone: true,
    });
    rig.driver().stage(retired);
    rig.driver().settle();
    assert_eq!(
        opens(&rig.stage().controls()),
        [],
        "nothing opens after admission"
    );
    let (proved, proof) = async_channel::bounded(1);
    rig.driver().quit(proved);
    assert_eq!(
        proof.try_recv(),
        Err(TryRecvError::Closed),
        "the proof is in already"
    );
}

/// The link admitted the quit before the root's `QuitBegun`: a settle in that window refuses
/// nothing, since the scenes go with the session. Mutation: start `quitting` only at `QuitBegun`.
#[test]
fn a_settle_after_link_quit_admission_refuses_no_drawing() {
    let mut rig = Rig::drawn();
    rig.answer(Outcome::Presented);
    rig.heard();
    rig.link.begin_quit();
    rig.driver().settle();
    assert_eq!(
        failures(&rig.heard()),
        0,
        "the quit ends its scenes, it doesn't fail them"
    );
}

/// The quit reports no drawing as failed, whichever path produced the failure: what the
/// watchdog or a refusal would send is dropped once the quit began, whether the link admitted it
/// or the root asked. Mutation: report it anyway.
#[test]
fn the_quit_reports_no_drawing_as_failed() {
    fn failed() -> Vec<Effect> {
        vec![Effect::Control(ControlToBrain::SceneFailed { scene: A })]
    }
    let mut rig = Rig::new();
    owner::scene_effects_at(&mut rig.driver(), Ok(failed()), Instant::now());
    assert_eq!(failures(&rig.heard()), 1, "without a quit it is reported");

    rig.driver().quit(async_channel::bounded(1).0);
    owner::scene_effects_at(&mut rig.driver(), Ok(failed()), Instant::now());
    assert_eq!(
        failures(&rig.heard()),
        0,
        "after QuitBegun the quit ends its scenes, it doesn't fail them"
    );

    let mut rig = Rig::new();
    rig.link.begin_quit();
    owner::scene_effects_at(&mut rig.driver(), Ok(failed()), Instant::now());
    assert_eq!(
        failures(&rig.heard()),
        0,
        "after the link admitted the quit, before QuitBegun"
    );
}

#[test]
fn the_current_anchors_coalesced_restack_answers_for_it() {
    let mut rig = Rig::drawn();
    let host = rig.drawings.host.tracked().expect("the open host");
    let _asked = rig.stage().controls();
    rig.driver().anchored(Some(Anchor(WindowRef(7))));
    let [(sent, _)] = restacks(&rig.stage().controls())[..] else {
        panic!("one restack is sent");
    };
    rig.driver().anchored(Some(Anchor(WindowRef(8))));
    let behind = rig.stage().report(Report::Restacked {
        request: sent,
        host,
        stack: Stack::Behind,
    });
    rig.driver().stage(behind);
    let [(queued, Some(WindowRef(8)))] = restacks(&rig.stage().controls())[..] else {
        panic!("the waiting restack goes out for the current anchor");
    };
    let wrong = rig.stage().report(Report::Restacked {
        request: queued,
        host,
        stack: Stack::Wrong,
    });
    rig.driver().stage(wrong);
    rig.driver().settle();
    assert_eq!(retires(&rig.stage().controls()).len(), 1);
}

#[test]
fn the_quit_holds_its_proof_until_the_retire_answers_and_opens_nothing_after() {
    let mut rig = Rig::drawn();
    rig.answer(Outcome::Presented);
    rig.heard();
    let host = rig.drawings.host.tracked().expect("the open host");
    let _asked = rig.stage().controls();
    let (proved, proof) = async_channel::bounded(1);
    rig.driver().quit(proved);
    rig.driver().settle();
    let [request] = retires(&rig.stage().controls())[..] else {
        panic!("the quit retires the host");
    };
    let heard = rig.heard();
    assert_eq!(
        failures(&heard),
        0,
        "the quit ends its scenes, it doesn't fail them: {heard:?}"
    );
    assert_eq!(proof.try_recv(), Err(TryRecvError::Empty));
    let retired = rig.stage().report(Report::Retired {
        request,
        host,
        gone: true,
    });
    rig.driver().stage(retired);
    rig.driver().settle();
    assert_eq!(proof.try_recv(), Err(TryRecvError::Closed));
    rig.frame(1, begin(B), 10);
    rig.frame(1, commit_frame(B, 0, rect("b")), 20);
    rig.work();
    rig.driver().settle();
    assert_eq!(opens(&rig.stage().controls()), []);
    assert_eq!(
        failures(&rig.heard()),
        0,
        "a drawing after the quit goes with it"
    );
}

#[test]
fn a_build_draws_where_its_stage_hosts_or_for_an_admitted_replay() {
    use StartMode::{Draw, Normal};
    let staged = Roles::wired(&[Role::Surfaces, Role::Drawing]);
    let unstaged = Roles::wired(&[Role::Surfaces, Role::Keys, Role::Pointer]);
    assert!(
        draws(staged, true, Normal),
        "a hosting stage draws without the replay"
    );
    assert!(
        !draws(staged, false, Normal),
        "a dormant host never sees a stored drawing"
    );
    assert!(draws(staged, false, Draw), "the replay's fresh profile");
    assert!(!draws(unstaged, true, Draw), "no stage, no drawings");
    let (natives, _heard) = async_channel::unbounded();
    assert!(Drawings::started(system_dark, &natives).is_ok());
}

#[test]
fn a_closed_renderer_is_no_started_owner() {
    let mut closed = fixture::closed();
    closed.want_tick();
    assert!(closed.closed(), "the stage refused the tick");
    let started = Drawings::ready(
        closed,
        || panic!("a closed renderer starts no preparation thread"),
        system_dark,
    );
    assert_eq!(
        started.err().map(|refused| refused.to_string()),
        Some("the renderer is closed".to_owned())
    );
}

#[path = "drawing_place_tests.rs"]
mod place;

thread_local! {
    /// Where this test's pointer is.
    static POINTER: Cell<Option<(PhysicalPoint, Instant)>> = const { Cell::new(None) };
}

/// A 2560 by 1440 primary display, and a 3840 by 2160 one, both at 100%.
const PRIMARY_1440: Primary = || {
    Some((
        PhysicalRect {
            origin: [0, 0],
            size: [2560, 1440],
        },
        1.0,
    ))
};
const PRIMARY_2160: Primary = || {
    Some((
        PhysicalRect {
            origin: [0, 0],
            size: [3840, 2160],
        },
        1.0,
    ))
};

type Primary = fn() -> Option<(PhysicalRect, f32)>;

impl Rig {
    /// A screen hold's line started with the pointer at (100, 100) on `primary`.
    fn start_line(&mut self, primary: Primary) {
        self.drawings.cursor = Box::new(|| POINTER.get());
        self.drawings.primary = primary;
        self.drawings.display_at = |_| None;
        self.drawings
            .start_line(GestureId(1), PhysicalPoint([100, 100]), Instant::now());
        drop(self.stage().controls());
    }

    /// One tick due `due` with the pointer at `at`, then the settle after it: what the stage was
    /// asked.
    fn tick_at(&mut self, at: [i32; 2], due: Instant) -> Vec<Asked> {
        POINTER.set(Some((PhysicalPoint(at), due)));
        let tick = self.stage().report(Report::Tick(Tick {
            at: due,
            interval: None,
        }));
        self.driver().stage(tick);
        self.driver().settle();
        self.stage().controls()
    }

    /// The painter's line: its points and width.
    fn line(&self) -> Option<(Vec<[f32; 2]>, f32)> {
        let line = self.drawings.painter.hold_line()?;
        let centres = line
            .samples
            .iter()
            .map(|sample| sample.offset.map(|at| f32::from(at) + 0.5))
            .collect();
        Some((centres, line.width))
    }
}

/// The line starts past the dead zone, 24 logical pixels from where the hold began: short of it
/// the painter has no line and no host opens; at it the painter takes the line, the middle of
/// each pixel, and the host opens for it alone. The line eases on the ticks' clock, however late
/// either tick is handled: the first is due a minute from now, the second one 144 Hz frame after
/// it. Mutations: keep the host wanted for a line with no points; hand the painter the line on
/// every tick; sample the line at the wall clock.
#[test]
fn a_hold_s_line_opens_the_host_only_past_the_dead_zone() {
    let mut rig = Rig::new();
    rig.start_line(PRIMARY_1440);
    assert!(rig.stage().warm(), "a screen hold asks for its mask");
    let first = Instant::now() + Duration::from_secs(60);
    let short = rig.tick_at([123, 100], first);
    assert_eq!(
        (opens(&short).len(), rig.line()),
        (0, None),
        "inside the dead zone"
    );
    let past = rig.tick_at([124, 100], first + Duration::from_millis(7));
    // 7 ms of a 12 ms lag takes the eased point 24 * (1 - e^(-7/12)) = 10.6 pixels on: 111.
    let points = vec![[100.5, 100.5], [111.5, 100.5], [124.5, 100.5]];
    assert_eq!((opens(&past).len(), rig.line()), (1, Some((points, 10.0))));
}

/// The line is the brain's painter's edge at the display's shrink to the picture: 2 for
/// 2560 by 1440 and 3 for 3840 by 2160. Mutation: draw at the core's width.
#[test]
fn a_hold_s_line_is_as_wide_as_the_picture_s_edge_on_its_display() {
    let widths = [PRIMARY_1440, PRIMARY_2160].map(|primary| {
        let mut rig = Rig::new();
        rig.start_line(primary);
        rig.tick_at([200, 100], Instant::now());
        rig.line().map(|(_, width)| width)
    });
    assert_eq!(widths, [Some(10.0), Some(15.0)]);
}

/// A stopped line leaves the painter none at once and retires the host it alone wanted.
#[test]
fn a_stopped_line_clears_and_retires_its_host() {
    let mut rig = Rig::new();
    rig.start_line(PRIMARY_1440);
    let asked = rig.tick_at([200, 100], Instant::now());
    let [(host, request)] = opens(&asked)[..] else {
        panic!("the line opened the host");
    };
    let opened = rig.stage().opened(host, request);
    rig.driver().stage(opened);
    rig.drawings.stop_line();
    rig.driver().settle();
    let asked = rig.stage().controls();
    let retires = asked
        .iter()
        .filter(|asked| matches!(asked, Asked::Retire { .. }));
    assert_eq!((rig.line(), retires.count()), (None, 1));
}

#[test]
fn an_ended_host_cannot_reopen_from_its_old_hold_line() {
    let mut rig = Rig::new();
    rig.start_line(PRIMARY_1440);
    let asked = rig.tick_at([200, 100], Instant::now());
    let [(host, request)] = opens(&asked)[..] else {
        panic!("the line opened a host");
    };
    let opened = rig.stage().opened(host, request);
    rig.driver().stage(opened);
    let ended = rig.stage().report(Report::Ended {
        host,
        why: kumochi_render::HostEnd::Device,
    });
    rig.driver().stage(ended);
    let asked = rig.tick_at([240, 100], Instant::now());
    assert_eq!((rig.line(), opens(&asked).len()), (None, 0));
}

#[test]
fn a_stationary_cursor_read_after_key_up_keeps_the_picture_without_ink() {
    let mut rig = Rig::new();
    rig.start_line(PRIMARY_1440);
    let edge = Instant::now();
    let read = edge + Duration::from_micros(50);
    rig.tick_at([100, 100], read);
    assert!(matches!(
        rig.drawings
            .freeze_line(GestureId(1), PhysicalPoint([100, 100]), edge, read),
        Freeze::Empty(_)
    ));
}

#[test]
fn key_up_processed_at_its_receipt_deadline_does_not_start_another_wait() {
    let mut rig = Rig::new();
    rig.start_line(PRIMARY_1440);
    let read = Instant::now();
    rig.tick_at([200, 100], read);
    let edge = read + Duration::from_nanos(1);
    let deadline = edge + Duration::from_millis(34);
    assert!(matches!(
        rig.drawings
            .freeze_line(GestureId(1), PhysicalPoint([200, 100]), edge, deadline),
        Freeze::Refused
    ));
    assert_eq!(
        rig.drawings
            .hold_line()
            .expect("the moving trail")
            .frozen_at,
        None
    );
}

#[test]
fn a_tick_later_than_the_cursor_read_does_not_postdate_the_trail() {
    let mut rig = Rig::new();
    let start = Instant::now();
    let read = start + Duration::from_millis(7);
    rig.drawings.primary = PRIMARY_1440;
    rig.drawings.cursor = Box::new(move || Some((PhysicalPoint([200, 100]), read)));
    rig.drawings
        .start_line(GestureId(1), PhysicalPoint([100, 100]), start);
    let tick = rig.stage().tick_at(start + Duration::from_millis(21), None);
    rig.driver().stage(tick);

    let line = rig.drawings.hold_line().expect("the sampled trail");
    let samples: Vec<_> = line
        .samples
        .iter()
        .map(|sample| (sample.offset, sample.born_ms))
        .collect();
    assert_eq!(samples, [([100, 100], 7), ([200, 100], 7)]);
}

/// With no line running, a tick at rest asks for no other. Mutation: keep ticking with no line.
#[test]
fn a_tick_after_the_line_stopped_asks_for_no_other() {
    let mut rig = Rig::new();
    rig.start_line(PRIMARY_1440);
    rig.drawings.stop_line();
    assert_eq!(rig.tick_at([200, 100], Instant::now()), []);
}

/// A pointer that goes off the primary display keeps no point there, and its release is refused.
#[test]
fn a_pointer_off_the_display_leaves_the_release_an_empty_path() {
    let mut rig = Rig::new();
    rig.start_line(PRIMARY_1440);
    let off = [2570, 100];
    rig.tick_at(off, Instant::now());
    assert_eq!(rig.line(), None);
    let now = Instant::now();
    assert!(matches!(
        rig.drawings
            .freeze_line(GestureId(1), PhysicalPoint(off), now, now),
        Freeze::Refused
    ));
}
