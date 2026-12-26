use std::{
    cell::RefCell,
    collections::VecDeque,
    time::{Duration, Instant},
};

use kumochi_protocol::message::{ControlToBrain, MaxFrameRate, RunId};
use kumochi_scene::display::TextMeasure;

use super::{
    Port, ack_paint, completed, draw_changed, draw_changed_at, end_scene_connection,
    forget_scene_connection, frame_at, line_changed, overdue, scene_effects_at, stop_run, watchdog,
    watchdog_fired,
};
use crate::escape::stop_drawing;
use crate::presence::frame_rate::FrameLoop;
use crate::presenter::fixture::{
    GENERATION, LIVE, RUN, Shaper, begin, commit, commit_as, live, logged, only_job, preparing,
    presenter, rect, step,
};
use crate::presenter::{Completion, Effect, Presenter, Sample};

#[derive(Debug, PartialEq)]
enum Event {
    Credit(u32),
    Sent(ControlToBrain),
    Told(ControlToBrain),
    Work,
    Place,
    Ended,
    Synced,
    Arm(Option<Instant>),
    Runs,
    Cut,
    Retired,
}

/// A shell that records what the sequences do to it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches a test flips"
)]
struct Fake {
    presenter: Presenter,
    frames: FrameLoop,
    /// The session's generation as each read sees it; the last one stays.
    generations: RefCell<VecDeque<Option<u64>>>,
    armed: Option<Instant>,
    refuse_narration: bool,
    retries: usize,
    repaints: bool,
    runs: Result<(), &'static str>,
    overdue: bool,
    refuse_control: bool,
    refuse_stop: bool,
    log: Vec<Event>,
}

impl Fake {
    fn new(presenter: Presenter) -> Self {
        Self {
            presenter,
            frames: FrameLoop::default(),
            generations: RefCell::new(VecDeque::from([Some(GENERATION)])),
            armed: None,
            refuse_narration: false,
            retries: 0,
            repaints: false,
            runs: Ok(()),
            overdue: false,
            refuse_control: false,
            refuse_stop: false,
            log: Vec::new(),
        }
    }

    fn connected(&self) -> bool {
        self.generations
            .borrow()
            .front()
            .copied()
            .flatten()
            .is_some()
    }

    fn count(&self, event: &Event) -> usize {
        self.log.iter().filter(|logged| *logged == event).count()
    }
}

impl Port for Fake {
    type Error = &'static str;

    fn presenter(&mut self) -> &mut Presenter {
        &mut self.presenter
    }

    fn frames(&mut self) -> &mut FrameLoop {
        &mut self.frames
    }

    fn max_frame_rate(&mut self) -> MaxFrameRate {
        MaxFrameRate::AUTOMATIC
    }

    fn generation(&self) -> Option<u64> {
        let mut generations = self.generations.borrow_mut();
        if generations.len() > 1 {
            generations.pop_front().flatten()
        } else {
            generations.front().copied().flatten()
        }
    }

    fn counted(&self) -> bool {
        true
    }

    fn armed(&self) -> Option<Instant> {
        self.armed
    }

    fn send_control(&mut self, control: ControlToBrain) -> bool {
        self.log.push(Event::Sent(control));
        !self.refuse_control
    }

    fn send_stop(&mut self, message: ControlToBrain) -> bool {
        self.log.push(Event::Sent(message));
        !self.refuse_stop
    }

    fn tell(&mut self, message: ControlToBrain) {
        self.log.push(Event::Told(message));
    }

    fn grant(&mut self, bytes: u32) {
        self.log.push(Event::Credit(bytes));
    }

    fn work(&mut self, _: impl FnOnce(&mut dyn TextMeasure) -> Completion + Send + 'static) {
        self.log.push(Event::Work);
    }

    fn place(&mut self) {
        self.log.push(Event::Place);
    }

    fn publish_plain_escape(&mut self) {}

    fn narration_refused(&mut self, _: Instant) -> bool {
        self.refuse_narration && self.connected()
    }

    fn retry_narration(&mut self) {
        self.retries += 1;
    }

    fn follow_drawn(&mut self) {}

    fn sync(&mut self, _: Sample) -> Result<(), &'static str> {
        self.log.push(Event::Synced);
        Ok(())
    }

    fn repaint_line(&mut self) -> bool {
        self.repaints
    }

    fn arm_frame(&mut self) -> bool {
        true
    }

    fn activity_changed(&mut self, _: Instant) -> bool {
        true
    }

    fn end_connection(&mut self) {
        self.log.push(Event::Ended);
    }

    fn forget_connection(&mut self) {
        *self.generations.borrow_mut() = VecDeque::from([None]);
    }

    fn runs_changed(&mut self) -> Result<(), &'static str> {
        self.log.push(Event::Runs);
        self.runs
    }

    fn runs_changed_at(&mut self, _: Instant) -> Result<(), &'static str> {
        self.log.push(Event::Runs);
        self.runs
    }

    fn arm(&mut self, deadline: Option<Instant>) {
        self.log.push(Event::Arm(deadline));
        self.armed = deadline;
    }

    fn cut(&mut self) {
        self.log.push(Event::Cut);
    }

    fn host_overdue(&mut self, _: Instant) -> bool {
        if self.overdue {
            self.log.push(Event::Retired);
        }
        self.overdue
    }
}

/// A live scene, drawn, shown and painted.
fn shown() -> (Presenter, Instant) {
    let (mut shown, now) = live();
    begin(&mut shown, LIVE, now);
    let job = only_job(commit_as(&mut shown, RUN, LIVE, 0, rect("a"), now).expect("commit"));
    shown
        .completed(job.run(&mut Shaper), now)
        .expect("prepared");
    shown.advance(GENERATION, now).expect("activate");
    shown.sample_at(now).expect("a sample");
    shown.frames.borrow_mut().shown = true;
    assert!(!shown.frames.borrow().paint(|_, _| Ok::<_, ()>(())));
    (shown, now)
}

#[test]
fn an_app_switch_settles_only_the_overlays_credit_and_leaves_the_hold_live() {
    use crate::drawing::Chunk;
    use crate::runs::{Runs, ScreenTarget};
    use kumochi_protocol::message::{GestureId, SceneDescriptor, SceneId, ThreadId};

    let (presenter, now) = shown();
    let mut fake = Fake::new(presenter);
    let mut runs = Runs::default();
    runs.connected(GENERATION);
    runs.settings(ThreadId(1));
    runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None)
        .expect("hold");
    let other = SceneId(31);
    for (scene, bytes) in [(LIVE, 17), (other, 29)] {
        let chunk = Chunk {
            scene,
            revision: 0,
            steps: Vec::new(),
            last: true,
            bytes,
        };
        assert_eq!(runs.apply_snapshot(GENERATION, chunk), Ok(0));
    }
    super::app_switched(&mut fake, &mut runs, Instant::now(), now);
    assert_eq!(
        fake.log,
        [
            Event::Credit(17),
            Event::Sent(ControlToBrain::ClearScenes {
                scene_ids: vec![SceneId(20)],
            }),
            Event::Cut,
            Event::Synced,
        ]
    );
    assert!(runs.working());
    assert_eq!(runs.take_hold_cancel(), None);
    let remaining = runs
        .apply_scenes(&[SceneDescriptor {
            scene: other,
            revision: 0,
            committed: 0,
        }])
        .expect("unrelated snapshot");
    assert_eq!(remaining.credit, 29);
    assert_eq!(remaining.clear, None);
    assert_eq!(runs.escape_scenes(), Some([Some(other), None, None, None]));
}

#[test]
fn a_switch_drops_a_frozen_picture_without_clearing_an_unknown_successor() {
    use crate::presenter::fixture::data;
    use kumochi_protocol::message::{DataToShell, SceneId};

    let (mut presenter, now) = shown();
    let replacement = DataToShell::ScenesReplaced {
        scenes: vec![LIVE],
        successor: SceneId(25),
    };
    data(&mut presenter, replacement, now).expect("replacement");
    assert_eq!(presenter.on_screen(), [Some(LIVE), None, None, None]);
    let mut fake = Fake::new(presenter);
    let mut runs = crate::runs::Runs::default();
    super::app_switched(&mut fake, &mut runs, Instant::now(), now);
    assert_eq!(fake.presenter.on_screen(), [None; 4]);
    assert_eq!(&fake.log[..2], &[Event::Cut, Event::Synced]);
    assert!(
        matches!(fake.log[2], Event::Arm(Some(_))),
        "the successor's record stays, bounded by its deadline: {:?}",
        fake.log
    );
    super::app_switched(&mut fake, &mut runs, Instant::now(), now);
    assert_eq!(fake.log.len(), 3, "nothing more to do");
}

#[test]
fn a_watchdog_timer_rearmed_since_or_from_another_session_does_nothing() {
    let now = Instant::now();
    let later = now + Duration::from_millis(10);
    let mut fake = Fake::new(presenter());
    fake.armed = Some(later);
    assert_eq!(watchdog_fired(&mut fake, now, Some(GENERATION)), Ok(()));
    assert_eq!(
        watchdog_fired(&mut fake, later, Some(GENERATION + 1)),
        Ok(())
    );
    assert_eq!(fake.log, []);
    assert_eq!(watchdog_fired(&mut fake, later, Some(GENERATION)), Ok(()));
    assert_eq!(fake.log.first(), Some(&Event::Arm(None)));
    assert_eq!(fake.log.last(), Some(&Event::Runs));
}

#[test]
fn a_watchdog_rearmed_between_frames_retries_a_busy_narration() {
    let (presenter, now) = shown();
    let mut fake = Fake::new(presenter);
    watchdog(&mut fake, now, false);
    assert_eq!(fake.retries, 1);
    draw_changed_at(&mut fake, now);
    assert_eq!(fake.retries, 2, "a frame retries it once");
}

#[test]
fn a_step_shown_under_a_session_that_changed_mid_acknowledgement_ends_the_connection() {
    let (mut shown, now) = live();
    begin(&mut shown, LIVE, now);
    let job = only_job(commit_as(&mut shown, RUN, LIVE, 0, rect("a"), now).expect("commit"));
    shown
        .completed(job.run(&mut Shaper), now)
        .expect("prepared");
    shown.advance(GENERATION, now).expect("activate");
    shown.sample_at(now).expect("a sample");
    shown.frames.borrow_mut().shown = true;
    assert!(!shown.frames.borrow().paint(|_, _| Ok::<_, ()>(())));
    let mut fake = Fake::new(shown);
    fake.generations = RefCell::new(VecDeque::from([Some(GENERATION), Some(GENERATION + 1)]));
    assert_eq!(ack_paint(&mut fake, false), Ok(()));
    assert!(
        !fake
            .log
            .iter()
            .any(|event| matches!(event, Event::Sent(ControlToBrain::StepShown { .. }))),
        "no step is shown to the new session: {:?}",
        fake.log
    );
    assert_eq!(fake.count(&Event::Ended), 1);
    assert_eq!(fake.generation(), None);
}

#[test]
fn a_consumption_that_ends_the_session_stops_the_dispatch() {
    let mut fake = Fake::new(presenter());
    fake.refuse_narration = true;
    let effects = vec![Effect::ConsumptionReady {
        scene: LIVE,
        index: 0,
    }];
    assert!(!scene_effects_at(&mut fake, Ok(effects), Instant::now()));
    assert_eq!(fake.count(&Event::Ended), 1);
    assert_eq!(
        fake.count(&Event::Synced),
        1,
        "only the nested dispatch drew"
    );
}

#[test]
fn a_completion_applies_the_steps_already_ready_before_its_own_effects() {
    let (presenter, now, first) = preparing();
    let mut fake = Fake::new(presenter);
    commit(&mut fake.presenter, LIVE, 1, rect("b"), now).expect("a matching step");
    assert_eq!(completed(&mut fake, first.run(&mut Shaper)), Ok(()));
    let ready = Event::Sent(ControlToBrain::StepReady {
        run: RUN,
        scene: LIVE,
        index: 0,
    });
    let ready_at = fake.log.iter().position(|event| *event == ready);
    let work_at = fake.log.iter().position(|event| *event == Event::Work);
    assert_eq!(fake.log.first(), Some(&Event::Place));
    assert!(
        matches!((ready_at, work_at), (Some(ready), Some(work)) if ready < work),
        "the step ready goes out before the next step's work: {:?}",
        fake.log
    );
}

#[test]
fn a_stop_without_a_drawing_to_stop_is_told_to_the_brain() {
    let (presenter, _) = live();
    let mut fake = Fake::new(presenter);
    let stop = ControlToBrain::Stop {
        run: RunId(9),
        revealed: vec![1],
    };
    stop_run(&mut fake, stop.clone());
    assert_eq!(fake.log, [Event::Told(stop)]);
}

#[test]
fn esc_before_the_first_begin_cancels_the_late_step_and_allows_the_next_run() {
    use crate::escape::{MovingStop, stop_moving};
    use crate::link::policy::scene_disposition;
    use crate::presenter::fixture::{
        FRAME, acknowledge, commit_frame, controls, failed, settle, zero_cut,
    };
    use crate::runs::Runs;
    use kumochi_protocol::message::{DataToShell, Phase, SceneFailure, SceneId, ThreadId};
    use kumochi_scene::deferred::Deferred;

    let (presenter, now) = live();
    let mut fake = Fake::new(presenter);
    let mut runs = Runs::default();
    runs.connected(GENERATION);
    let thread = ThreadId(1);
    runs.apply_state(RUN, thread, Phase::Answering, None);
    let (MovingStop::Run(stop), None) = stop_moving(&mut runs, &fake.presenter, now) else {
        panic!("Esc stops the working run");
    };
    stop_run(&mut fake, stop);
    assert_eq!(
        fake.log,
        [Event::Told(ControlToBrain::Stop {
            run: RUN,
            revealed: Vec::new(),
        })]
    );

    let presenter = &mut fake.presenter;
    runs.apply_state(RUN, thread, Phase::Interrupted, None);
    begin(presenter, LIVE, now);
    let commit = |presenter: &mut Presenter, runs: &Runs, frame| {
        let disposition = scene_disposition(runs, Some(GENERATION), GENERATION, &frame);
        let effects = presenter
            .data_with_disposition(GENERATION, Deferred::new(frame, 0), FRAME, disposition, now)
            .expect("commit arrives on the current pair");
        settle(presenter, effects, now).expect("the commit mirrors")
    };
    let late = commit(presenter, &runs, commit_frame(LIVE, 0, rect("late")));
    assert!(
        !late
            .iter()
            .any(|effect| matches!(effect, Effect::Prepare(_)))
    );
    assert_eq!(controls(&late), [&failed(LIVE, 0, SceneFailure::Cancelled)]);
    presenter.advance(GENERATION, now).expect("advance");
    assert!(!presenter.sample_at(now).expect("sample").0.visible);
    acknowledge(presenter, LIVE, 1, zero_cut(), now).expect("the cut applies");
    runs.apply_data(DataToShell::RunEnd { run: RUN }, FRAME);

    let run = RunId(RUN.0 + 1);
    let scene = SceneId(LIVE.0 + 1);
    runs.apply_state(run, thread, Phase::Answering, None);
    begin(presenter, scene, now);
    let next = commit(
        presenter,
        &runs,
        DataToShell::SceneStepCommit {
            run,
            scene,
            index: 0,
            step: rect("next"),
            speech: None,
        },
    );
    presenter
        .completed(only_job(next).run(&mut Shaper), now)
        .expect("prepared");
    assert_eq!(
        controls(&presenter.take_ready()),
        [&ControlToBrain::StepReady {
            run,
            scene,
            index: 0,
        }]
    );
    presenter.advance(GENERATION, now).expect("advance");
    assert!(presenter.sample_at(now).expect("sample").0.visible);
}

#[test]
fn a_line_that_only_repaints_draws_nothing() {
    let mut fake = Fake::new(presenter());
    fake.repaints = true;
    line_changed(&mut fake);
    assert_eq!(fake.log, []);
    fake.repaints = false;
    line_changed(&mut fake);
    assert_eq!(fake.count(&Event::Synced), 1);
}

#[test]
fn a_frame_whose_runs_update_fails_returns_the_error() {
    let now = Instant::now();
    let mut fake = Fake::new(presenter());
    fake.runs = Err("refused");
    assert!(fake.frames.want(now));
    assert_eq!(frame_at(&mut fake, now, None), Err("refused"));
    assert_eq!(fake.count(&Event::Runs), 1);
}

/// A named path through the owner, run on a fake showing a live scene.
type Case = (&'static str, fn(&mut Fake, Instant));

#[test]
fn every_path_that_clears_stops_or_fails_a_shown_scene_cuts_once() {
    let cases: [Case; 9] = [
        ("stop", |fake, _| {
            let stop = ControlToBrain::Stop {
                run: RUN,
                revealed: Vec::new(),
            };
            stop_run(fake, stop);
        }),
        ("Esc's stop", |fake, now| {
            let effects = stop_drawing(&mut fake.presenter, now).expect("a run to stop");
            scene_effects_at(fake, effects, now);
        }),
        ("clear", |fake, now| {
            let effects = fake.presenter.clear(now);
            scene_effects_at(fake, effects, now);
        }),
        ("refuse all", |fake, now| {
            let effects = fake.presenter.refuse_all(now);
            scene_effects_at(fake, effects, now);
        }),
        ("paint failed", |fake, _| {
            assert!(
                fake.presenter
                    .frames
                    .borrow()
                    .paint(|_, _| Err(std::fmt::Error))
            );
            assert_eq!(ack_paint(fake, true), Ok(()));
        }),
        ("failed step", |fake, now| {
            let failing = step(concat!(
                r#"{"step":{"id":"f","put":[{"text":"#,
                r#"{"id":"f","at":[0,0],"text":"unshapeable"}}]}}"#,
            ));
            let job = commit_as(&mut fake.presenter, RUN, LIVE, 1, failing, now).expect("a step");
            assert_eq!(completed(fake, only_job(job).run(&mut Shaper)), Ok(()));
        }),
        ("refused clear", |fake, now| {
            fake.refuse_stop = true;
            let effects = fake.presenter.clear(now);
            scene_effects_at(fake, effects, now);
        }),
        ("connection ended", |fake, _| end_scene_connection(fake)),
        ("connection forgotten", |fake, _| {
            forget_scene_connection(fake);
        }),
    ];
    for (case, run) in cases {
        let (presenter, now) = shown();
        let mut fake = Fake::new(presenter);
        run(&mut fake, now);
        assert_eq!(fake.count(&Event::Cut), 1, "{case}: {:?}", fake.log);
    }
}

/// Mutation: keep it for the drawing's next step.
#[test]
fn a_listed_dismissal_the_queue_refuses_is_not_asked_by_a_later_step() {
    for refused in [true, false] {
        let (presenter, now) = shown();
        let mut fake = Fake::new(presenter);
        assert!(!fake.presenter.frames.borrow().paint(|_, _| Ok::<_, ()>(())));
        fake.refuse_control = refused;
        let target = crate::presenter::DismissTarget::Card(LIVE);
        let asked = fake.presenter.dismiss_listed(target, now);
        scene_effects_at(&mut fake, asked, now);
        fake.refuse_control = false;
        let effects = commit_as(&mut fake.presenter, RUN, LIVE, 1, rect("b"), now);
        scene_effects_at(&mut fake, effects, now);
        let sent = |revision| {
            Event::Sent(ControlToBrain::DismissDrawing {
                scene: LIVE,
                revision,
                cut_revision: 0,
            })
        };
        assert_eq!(fake.count(&sent(1)), 1);
        assert_eq!(fake.count(&sent(2)), usize::from(!refused), "{refused}");
    }
}

#[test]
fn a_dismissal_the_queue_refuses_leaves_the_current_picture_and_pair_alone() {
    let (presenter, now) = shown();
    let mut fake = Fake::new(presenter);
    fake.refuse_control = true;
    fake.refuse_stop = true;
    let dismiss = ControlToBrain::DismissDrawing {
        scene: LIVE,
        revision: 1,
        cut_revision: 0,
    };
    scene_effects_at(&mut fake, Ok(vec![Effect::Control(dismiss.clone())]), now);
    assert_eq!(fake.count(&Event::Sent(dismiss)), 1);
    assert_eq!(fake.count(&Event::Cut), 0);
    assert!(fake.connected());
    assert_eq!(
        fake.presenter.frames().borrow().on_screen(),
        [Some(LIVE), None, None, None]
    );
}

#[test]
fn a_step_or_scene_the_shell_fails_logs_its_reason_and_no_content() {
    let (presenter, now) = shown();
    let mut fake = Fake::new(presenter);
    let log = logged(|| {
        let failing = step(concat!(
            r#"{"step":{"id":"f","put":[{"text":"#,
            r#"{"id":"f","at":[0,0],"text":"unshapeable"}}]}}"#,
        ));
        let job = commit_as(&mut fake.presenter, RUN, LIVE, 1, failing, now).expect("a step");
        assert_eq!(completed(&mut fake, only_job(job).run(&mut Shaper)), Ok(()));
        let failed = ControlToBrain::SceneFailed { scene: LIVE };
        scene_effects_at(&mut fake, Ok(vec![Effect::Control(failed)]), now);
    });
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("presenter::owner"))
        .map(str::trim)
        .collect();
    assert_eq!(
        lines,
        [
            "WARN kumochi_shell_core::presenter::owner: a step couldn't be prepared reason=TextMeasure",
            "WARN kumochi_shell_core::presenter::owner: a scene failed",
        ]
    );
    let marker = "unshapeable";
    let bytes = format!("{:?}", marker.as_bytes());
    assert!(
        !log.contains(marker) && !log.contains(&bytes[1..bytes.len() - 1]),
        "{log}"
    );
}

#[test]
fn a_dispatch_that_clears_nothing_does_not_cut() {
    let mut fake = Fake::new(presenter());
    let ready = ControlToBrain::StepReady {
        run: RUN,
        scene: LIVE,
        index: 0,
    };
    let effects = vec![Effect::Control(ready.clone())];
    scene_effects_at(&mut fake, Ok(effects), Instant::now());
    assert_eq!(fake.log.first(), Some(&Event::Sent(ready)));
    assert_eq!(fake.count(&Event::Cut), 0);
}

#[test]
fn a_dispatch_that_fails_and_clears_cuts_once_after_its_controls() {
    let mut fake = Fake::new(presenter());
    let failed = ControlToBrain::SceneFailed { scene: LIVE };
    let cleared = ControlToBrain::ClearDrawing {
        scene_ids: vec![LIVE],
    };
    let effects = vec![
        Effect::Control(failed.clone()),
        Effect::Control(cleared.clone()),
    ];
    scene_effects_at(&mut fake, Ok(effects), Instant::now());
    assert_eq!(
        fake.log[..3],
        [Event::Sent(failed), Event::Sent(cleared), Event::Cut]
    );
    assert_eq!(fake.count(&Event::Cut), 1);
}

#[test]
fn an_overdue_host_is_retired_then_its_drawings_refused() {
    let (presenter, now) = shown();
    let mut fake = Fake::new(presenter);
    fake.overdue = true;
    overdue(&mut fake, now);
    assert_eq!(
        fake.log.get(..3),
        Some(
            &[
                Event::Retired,
                Event::Sent(ControlToBrain::SceneFailed { scene: LIVE }),
                Event::Cut,
            ][..]
        ),
        "the retire comes first: {:?}",
        fake.log
    );
    assert_eq!(fake.count(&Event::Cut), 1);
    let (presenter, now) = shown();
    let mut on_time = Fake::new(presenter);
    overdue(&mut on_time, now);
    assert_eq!(on_time.log, [], "a host on time changes nothing");
}

#[test]
fn the_frame_path_never_cuts() {
    let (presenter, now) = shown();
    let mut fake = Fake::new(presenter);
    assert!(fake.frames.want(now));
    frame_at(&mut fake, now, None).expect("the frame step");
    draw_changed(&mut fake);
    let deadline = now + Duration::from_millis(5);
    fake.armed = Some(deadline);
    assert_eq!(
        watchdog_fired(&mut fake, deadline, Some(GENERATION)),
        Ok(())
    );
    assert_eq!(fake.count(&Event::Synced), 3, "each drew: {:?}", fake.log);
    assert_eq!(fake.count(&Event::Cut), 0);
}
