use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use kumochi_brain::coordinator::NarratedRun;
use kumochi_brain::store::{Interruption, RunEnd};
use kumochi_protocol::message::{
    ControlToBrain, Cursor, DataToShell, Incarnation, Phase, RunId, SceneId, SegmentId,
    SegmentStart, SpeechDecision, SpeechDispatch, SpeechPromise, SpeechRetirement, StepRef,
    ThreadId,
};

use super::{LOCAL_QUIET, Narrated, Output, RECEIPT_QUEUED, bound, narrated_shared};
use crate::escape::{MovingStop, RunStop, run_stop, stop_moving};
use crate::link::{LinkEvent, LinkHandle, Session, queued::Reader};
use crate::presenter::{Effect, Presenter, fixture};
use crate::runs::Runs;
use crate::speaker::conductor::{
    Assignment, Binding, Picture, PictureLevel, PictureState, RouteStamp, View,
};
use crate::speaker::queued::{Command, DrawingIo, Ordered, unattended};

struct Pair {
    link: LinkHandle,
    session: Session,
    bridge: Arc<Narrated>,
    reader: Reader,
    presenter: Presenter,
    now: Instant,
    _events: async_channel::Sender<LinkEvent>,
    wakes: async_channel::Receiver<LinkEvent>,
    _out: async_channel::Sender<ControlToBrain>,
    decisions: async_channel::Receiver<ControlToBrain>,
}

impl Pair {
    fn new() -> Self {
        let mut link = LinkHandle::detached();
        (link.shared, _) = narrated_shared();
        let bridge = {
            let state = link.shared.output.lock();
            state.queued.as_ref().unwrap().narrated.clone().unwrap()
        };
        let mut session = Session::detached_queued(1, Incarnation(1));
        let (out, decisions) = async_channel::bounded(4);
        let io = Arc::get_mut(&mut session.io).unwrap();
        io.narrated = Some(Arc::clone(&bridge));
        io.control = Some(out.downgrade());
        let (events, wakes) = async_channel::unbounded();
        assert!(bridge.register_pair(
            &session.io,
            &link.shared,
            &session.closing,
            &Arc::new(OnceLock::new()),
            &events
        ));
        let (mut presenter, now) = fixture::live();
        session.attach_narration(&mut presenter);
        Self {
            link,
            session,
            bridge,
            reader: Reader::default(),
            presenter,
            now,
            _events: events,
            wakes,
            _out: out,
            decisions,
        }
    }

    fn bind(&self, run: u64, scene: u64, index: u32) -> (Assignment, mpsc::Receiver<Command>) {
        let (input, commands, _) = unattended();
        let mut active = bound(RECEIPT_QUEUED | LOCAL_QUIET);
        active.id = RunId(run);
        active.input = Some(input);
        let mut state = self.link.shared.output.lock();
        state.queued.as_mut().unwrap().active = Some(active);
        let Output::Queued(output) = state.output else {
            panic!("queued")
        };
        (
            Assignment {
                session: 1,
                output,
                run: RunId(run),
                segment: SegmentId(0),
                step: StepRef {
                    scene: SceneId(scene),
                    index,
                },
            },
            commands,
        )
    }

    fn read(&mut self, frame: DataToShell) -> Option<DataToShell> {
        self.reader
            .frame(
                &self.link.shared.output,
                1,
                frame,
                1,
                &self.session.io,
                Some(&self.bridge),
            )
            .unwrap()
    }

    fn begin(&mut self, scene: SceneId) -> DataToShell {
        self.read(DataToShell::SceneBegin {
            scene,
            header: fixture::header(),
        })
        .unwrap()
    }

    fn commit_frame(a: Assignment, id: &str) -> DataToShell {
        let step = fixture::step(&format!(
            r#"{{"step":{{"id":"{id}","start":"speech","say":"words","put":[{{"shape":{{"id":"{id}","kind":"rect","box":[0,0,10,10],"enter":"none"}}}}]}}}}"#
        ));
        DataToShell::SceneStepCommit {
            run: a.run,
            scene: a.step.scene,
            index: a.step.index,
            speech: Some(SpeechPromise {
                output_generation: a.output,
                segment: a.segment,
            }),
            step,
        }
    }

    fn commit(&mut self, a: Assignment, id: &str) -> DataToShell {
        self.read(Self::commit_frame(a, id)).unwrap()
    }

    fn prepare(&mut self, commit: DataToShell) {
        let job = fixture::only_job(fixture::data(&mut self.presenter, commit, self.now).unwrap());
        let effects = self
            .presenter
            .completed(job.run(&mut fixture::Shaper), self.now)
            .unwrap();
        assert!(
            effects.is_empty(),
            "unexpected prepare effects: {effects:?}"
        );
    }

    fn announce(&mut self, a: Assignment) {
        assert!(
            self.read(DataToShell::SegmentQueued {
                run: a.run,
                segment: a.segment,
                output_generation: a.output,
                start: SegmentStart::Speech,
                step: Some(a.step),
            })
            .is_none()
        );
    }

    fn update(&mut self) {
        assert!(
            self.session
                .update_narration(&self.link, &mut self.presenter, self.now)
        );
    }

    fn advance(&mut self) {
        assert!(self.presenter.advance(1, self.now).unwrap().is_empty());
        if self.presenter.take_narration_change() {
            self.update();
        }
    }

    fn paint(&mut self, a: Assignment) {
        assert!(self.presenter.sample_at(self.now).unwrap().0.visible);
        let frames = self.presenter.frames();
        frames.borrow_mut().shown = true;
        assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
        self.presenter.begin_painted(self.now);
        let shown = self
            .presenter
            .take_shown(1)
            .into_iter()
            .flatten()
            .map(|s| (s.run, s.scene, s.index))
            .collect::<Vec<_>>();
        assert_eq!(shown, [(a.run, a.step.scene, a.step.index)]);
        assert_eq!(self.presenter.take_shown(1), [None; 4]);
    }

    fn wake(&self) -> bool {
        let LinkEvent::NarrationReady(wake) = self.wakes.try_recv().unwrap() else {
            panic!("narration wake")
        };
        self.session.accepts_narration(wake)
    }

    fn reconcile_wake(&mut self) {
        assert!(self.wake());
        self.update();
    }

    fn allow(&mut self, a: Assignment, commands: &mpsc::Receiver<Command>) -> Binding {
        let mut worker = self.bridge.worker(a.run, || {}, |_| {});
        let view = worker
            .view()
            .unwrap()
            .expect("the worker sees the prepared head");
        assert_eq!((view.binding.assignment, view.view), (a, View::Eligible));
        assert!(matches!(commands.try_recv(), Ok(Command::Narrate(step)) if step == a));
        assert!(self.decisions.is_empty());
        assert!(worker.ordered(Ordered::Applied(view.binding)));
        self.reconcile_wake();
        assert!(matches!(commands.try_recv(), Ok(Command::Allow(key)) if key == view.binding));
        let key = SpeechDispatch {
            run: a.run,
            output: a.output,
            segment: a.segment,
        };
        assert_eq!(
            self.decisions.try_recv(),
            Ok(ControlToBrain::SpeechDecision(key, SpeechDecision::Allow))
        );
        assert!(self.bridge.taken(1, key));
        worker.picture(
            view.binding,
            Some(PictureLevel {
                binding: view.binding,
                route: RouteStamp::Live(1),
                state: PictureState::Owned(Picture::At(Duration::ZERO)),
            }),
        );
        self.reconcile_wake();
        view.binding
    }

    fn first_commit(&mut self) -> (Assignment, mpsc::Receiver<Command>) {
        let (a, commands) = self.bind(5, 20, 0);
        let begin = self.begin(a.step.scene);
        fixture::data(&mut self.presenter, begin, self.now).unwrap();
        let commit = self.commit(a, "a");
        self.prepare(commit);
        (a, commands)
    }

    fn first(&mut self) -> (Assignment, mpsc::Receiver<Command>) {
        let (a, commands) = self.first_commit();
        self.announce(a);
        assert!(self.wake());
        (a, commands)
    }
}

/// Four steps of one drawing: `a` holds the speaker, `b` waits its turn, `c` is unannounced.
fn waiting() -> (Pair, [Assignment; 3], mpsc::Receiver<Command>) {
    let mut pair = Pair::new();
    let (a, commands) = pair.first();
    pair.update();
    let next = |index: u32| Assignment {
        segment: SegmentId(index),
        step: StepRef { index, ..a.step },
        ..a
    };
    let (b, c) = (next(1), next(2));
    let commit = pair.commit(b, "b");
    pair.prepare(commit);
    pair.announce(b);
    pair.reconcile_wake();
    let commit = pair.commit(c, "c");
    pair.prepare(commit);
    pair.advance();
    assert_eq!(
        fixture::activated(&pair.presenter, a.step.scene),
        0,
        "every step waits for its sentence"
    );
    (pair, [a, b, c], commands)
}

#[test]
fn a_voice_that_stops_mid_drawing_releases_every_waiting_step_without_the_runs_end() {
    let (mut pair, steps, _commands) = waiting();
    let [a, ..] = steps;
    assert!(pair.link.shared.output.revoke_queued(1, a.run));
    assert!(pair.wake(), "the stop itself brings the drawing back");
    pair.bridge.stop(a.run);
    pair.bridge.stop(RunId(a.run.0 + 1));
    assert!(
        pair.wakes.is_empty(),
        "a later stop has no news of this run"
    );
    for step in steps {
        pair.advance();
        pair.paint(step);
    }
    let step = StepRef { index: 3, ..a.step };
    let mut commit = Pair::commit_frame(Assignment { step, ..a }, "d");
    if let DataToShell::SceneStepCommit { speech, .. } = &mut commit {
        *speech = None;
    }
    let commit = pair.read(commit).expect("a step with no sentence");
    pair.prepare(commit);
    pair.advance();
    pair.paint(Assignment { step, ..a });
    assert!(pair.decisions.is_empty(), "nothing asks for sound");
}

#[test]
fn esc_on_a_finished_answers_voice_lets_its_drawing_go_on() {
    let (mut pair, steps, _commands) = waiting();
    let [a, ..] = steps;
    let output = &pair.link.shared.output;
    output.queued_terminal(1, a.run);
    assert_eq!(output.stop_locally(1, a.run), Ok(()));
    assert!(pair.wake(), "the stop itself brings the drawing back");
    for step in steps {
        pair.advance();
        pair.paint(step);
    }
}

#[test]
fn an_allowed_step_starts_once_when_its_voice_stops_first() {
    let mut pair = Pair::new();
    let (a, commands) = pair.first();
    pair.update();
    pair.allow(a, &commands);
    assert!(pair.link.shared.output.revoke_queued(1, a.run));
    assert!(pair.wake());
    pair.update();
    pair.advance();
    pair.paint(a);
    pair.advance();
    assert_eq!(fixture::activated(&pair.presenter, a.step.scene), 1);
}

#[test]
fn a_stopped_answer_shows_none_of_its_waiting_steps() {
    let (mut pair, [a, ..], _commands) = waiting();
    pair.presenter.stop(a.run, pair.now).unwrap();
    assert_eq!(pair.link.shared.output.stop(1, a.run), Ok(()));
    pair.update();
    pair.advance();
    assert_eq!(fixture::activated(&pair.presenter, a.step.scene), 0);
}

#[test]
fn a_replaced_drawing_shows_none_of_its_waiting_steps() {
    let (mut pair, [a, ..], _commands) = waiting();
    let _marker = pair
        .read(DataToShell::ScenesReplaced {
            scenes: vec![a.step.scene],
            successor: SceneId(21),
        })
        .unwrap();
    assert!(pair.link.shared.output.revoke_queued(1, a.run));
    pair.advance();
    assert_eq!(fixture::activated(&pair.presenter, a.step.scene), 0);
}

#[test]
fn the_next_answers_step_follows_the_ones_a_stopped_voice_left_waiting() {
    let (mut pair, steps, _commands) = waiting();
    let [a, ..] = steps;
    assert!(pair.link.shared.output.revoke_queued(1, a.run));
    assert!(pair.wake());
    let end = DataToShell::RunEnd { run: a.run };
    assert_eq!(pair.read(end.clone()), Some(end));
    let (next, commands) = pair.bind(6, a.step.scene.0, 3);
    let commit = pair.commit(next, "d");
    pair.prepare(commit);
    pair.announce(next);
    for step in steps {
        pair.advance();
        pair.paint(step);
    }
    pair.advance();
    assert_eq!(
        fixture::activated(&pair.presenter, a.step.scene),
        3,
        "the next answer's step still waits for its own sentence"
    );
    pair.update();
    pair.allow(next, &commands);
    pair.advance();
    pair.paint(next);
}

#[test]
fn a_busy_bridge_delays_a_released_step_until_its_retry() {
    let (mut pair, [a, ..], _commands) = waiting();
    assert!(pair.link.shared.output.revoke_queued(1, a.run));
    let bridge = Arc::clone(&pair.bridge);
    let held = bridge.hold_state();
    pair.advance();
    assert_eq!(fixture::activated(&pair.presenter, a.step.scene), 0);
    let retry = pair.session.retry_narration().expect("a retry of the read");
    drop(held);
    retry();
    assert!(pair.session.resumes_narration(&pair.session));
    pair.advance();
    pair.paint(a);
}

/// A real answer of three narrated boxes read by the shell, `a` first.
struct Answer {
    pair: Pair,
    brain: NarratedRun,
    runs: Runs,
    steps: [Assignment; 3],
    commands: mpsc::Receiver<Command>,
}

impl Answer {
    fn new() -> Self {
        let pair = Pair::new();
        let (bound, commands) = pair.bind(NarratedRun::RUN.0, 0, 0);
        let (brain, frames) = NarratedRun::new(bound.output, 3);
        let scene = frames
            .iter()
            .find_map(|frame| match frame {
                DataToShell::SceneBegin { scene, .. } => Some(*scene),
                _ => None,
            })
            .expect("a drawing");
        let steps = [0, 1, 2].map(|index| Assignment {
            segment: SegmentId(index),
            step: StepRef { scene, index },
            ..bound
        });
        let mut runs = Runs::default();
        runs.connected(1);
        runs.settings(ThreadId(1));
        runs.apply_scenes(&[]).expect("valid");
        runs.apply_state(bound.run, ThreadId(4), Phase::Answering, None);
        let mut answer = Self {
            pair,
            brain,
            runs,
            steps,
            commands,
        };
        answer.read(frames);
        answer
    }

    /// Reads frames off the pipe, each to the drawing or the runs as a shell routes it. The sound
    /// itself has no speaker here.
    fn read(&mut self, frames: Vec<DataToShell>) {
        for frame in frames {
            if matches!(frame, DataToShell::SpeechPcm(_)) {
                continue;
            }
            let Some(frame) = self.pair.read(frame) else {
                continue;
            };
            match frame {
                DataToShell::SceneStepCommit { .. } => self.pair.prepare(frame),
                DataToShell::SceneBegin { .. } | DataToShell::SceneEnd { .. } => {
                    fixture::data(&mut self.pair.presenter, frame, self.pair.now).unwrap();
                }
                frame => {
                    self.runs.apply_data(frame, 1);
                }
            }
        }
        while !self.pair.wakes.is_empty() {
            self.pair.reconcile_wake();
        }
    }

    fn tell(&mut self, message: ControlToBrain) {
        let frames = self.brain.hear(message);
        self.read(frames);
    }

    /// The first sentence plays with its box shown.
    fn speak_first(&mut self) {
        let [a, ..] = self.steps;
        self.pair.advance();
        let _binding = self.pair.allow(a, &self.commands);
        self.pair.advance();
        self.pair.paint(a);
        self.tell(ControlToBrain::SpeechDecision(
            SpeechDispatch {
                run: a.run,
                output: a.output,
                segment: a.segment,
            },
            SpeechDecision::Allow,
        ));
    }

    /// The first sentence played to its end, and the second hasn't started.
    fn end_first(&mut self) {
        let [a, ..] = self.steps;
        let mut worker = self.pair.bridge.worker(a.run, || {}, |_| {});
        let view = worker.view().unwrap().expect("the first sentence");
        assert_eq!(view.binding.assignment, a);
        assert!(worker.ordered(Ordered::Ended {
            binding: view.binding,
            played: true,
        }));
        self.pair.reconcile_wake();
        self.tell(ControlToBrain::SpeechRetired(SpeechRetirement {
            run: a.run,
            output: a.output,
            segment: a.segment,
            retired: NarratedRun::SAMPLES,
            heard: NarratedRun::SAMPLES,
            final_segment: true,
        }));
    }

    /// Esc, as both shells ask what it stops.
    fn esc(&mut self) {
        let (stop, _) = stop_moving(&mut self.runs, &self.pair.presenter, self.pair.now);
        self.stop(stop);
    }

    /// A hold over the voice, as `NativeShell` asks what it stops.
    fn hold(&mut self) {
        let run = NarratedRun::RUN;
        let stop = match self.runs.quiet_run(run) {
            Some(message) => MovingStop::Voice(message),
            None => MovingStop::Run(self.runs.fence_run(run).expect("the live run")),
        };
        self.stop(stop);
    }

    fn stop(&mut self, stop: MovingStop) {
        let run = NarratedRun::RUN;
        let (now, presenter) = (self.pair.now, &mut self.pair.presenter);
        let messages = match stop {
            MovingStop::Voice(message) => vec![message],
            MovingStop::Run(message) => match run_stop(presenter, message, now) {
                RunStop::Tell(message) => vec![message],
                RunStop::PlaceAndStop(run) => {
                    let effects = presenter.stop(run, now).unwrap().into_iter();
                    let told = effects.filter_map(|effect| match effect {
                        Effect::Control(message) => Some(message),
                        _ => None,
                    });
                    told.collect()
                }
            },
            MovingStop::Drawing | MovingStop::Idle => panic!("the answer moves"),
        };
        assert_eq!(self.pair.link.shared.output.stop(1, run), Ok(()));
        for message in messages {
            self.tell(message);
        }
    }
}

/// Mutations: the brain never says the answer is written; the shell fences a written run as any
/// other; the brain ends a written run as stopped.
#[test]
fn a_stop_over_a_written_answer_ends_its_voice_and_leaves_its_drawing() {
    for (hold, between, written) in [false, true].into_iter().flat_map(|hold| {
        [(false, true), (true, true), (false, false), (true, false)]
            .map(|(between, written)| (hold, between, written))
    }) {
        let case = format!("hold={hold} between={between} written={written}");
        let mut answer = Answer::new();
        let [a, b, c] = answer.steps;
        if written {
            let frames = answer.brain.finish_writing();
            assert!(frames.contains(&DataToShell::ReplyWritten { run: a.run }));
            answer.read(frames);
        }
        answer.speak_first();
        if between {
            answer.end_first();
        }
        if hold {
            answer.hold();
        } else {
            answer.esc();
        }
        for step in [b, c] {
            answer.pair.advance();
            if written {
                answer.pair.paint(step);
            }
        }
        let shown = fixture::activated(&answer.pair.presenter, a.step.scene);
        assert_eq!(shown, if written { 3 } else { 1 }, "{case}");
        assert_eq!(answer.runs.output_fenced(a.run), !written, "{case}");
        let cursor = between.then_some(Cursor {
            segment: a.segment,
            sample: NarratedRun::SAMPLES,
        });
        answer.tell(ControlToBrain::SpeechStopped { run: a.run, cursor });
        let end = if written {
            RunEnd::Done
        } else {
            // The answer's words are made up, so nothing was ever sent to a model.
            RunEnd::Interrupted(Interruption::StoppedUnsent)
        };
        assert_eq!(answer.brain.end(), Some(end), "{case}");
    }
}

/// Mutation: quiet a written run at every press.
#[test]
fn a_second_esc_after_the_voice_stopped_ends_the_drawing() {
    let mut answer = Answer::new();
    let [a, ..] = answer.steps;
    let frames = answer.brain.finish_writing();
    answer.read(frames);
    answer.speak_first();
    answer.esc();
    answer.esc();
    answer.pair.advance();
    assert_eq!(
        fixture::activated(&answer.pair.presenter, a.step.scene),
        1,
        "the waiting steps never show"
    );
    let cursor = None;
    answer.tell(ControlToBrain::SpeechStopped { run: a.run, cursor });
    assert_eq!(answer.brain.end(), Some(RunEnd::Done));
}
