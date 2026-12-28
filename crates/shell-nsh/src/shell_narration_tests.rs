//! The pump over a pair whose steps wait for Kumo's sentences.

use kumochi_protocol::message::{Narration, SceneDescriptorV1, SpeechDecision};
use kumochi_shell_core::presenter::fixture::{activated, snapshot};

use super::*;

struct Rig {
    shell: Shell,
    link: LinkHandle,
    heard: Receiver<ControlToBrain>,
    jobs: Jobs,
    events: Sender<LinkEvent>,
    wakes: Receiver<LinkEvent>,
    _stage: fixture::Stage,
}

impl Rig {
    fn new() -> Self {
        let (link, heard) = recording();
        let (painter, stage) = fixture::painter();
        let jobs = Jobs::default();
        let drawings = Drawings::new(staged(), painter, queued(&jobs), system_dark);
        let (shell, _) = place_with(
            Shell::drawing(link.clone(), drawings),
            WIRED,
            Instant::now(),
        );
        let (events, wakes) = async_channel::unbounded();
        Self {
            shell,
            link,
            heard,
            jobs,
            events,
            wakes,
            _stage: stage,
        }
    }

    fn conducted(&self, generation: u64) -> Session {
        Session::detached_conducted(
            &self.link,
            generation,
            Incarnation(generation),
            &self.events,
        )
    }

    /// Connects `session`, whose brain keeps `scenes`.
    fn connect(&mut self, session: &Session, scenes: &[SceneId]) {
        let generation = session.generation();
        let kept = scenes
            .iter()
            .map(|scene| SceneDescriptorV1::new(*scene, 1, 1, 1).expect("counts"));
        let scenes = Bounded::new(kept.collect()).expect("few scenes");
        self.shell.apply(LinkEvent::Connected(session.clone()));
        self.shell.apply(LinkEvent::ScenesV1 { generation, scenes });
        drop(controls(&self.heard));
    }

    fn send(&mut self, generation: u64, frame: DataToShell) {
        self.shell.apply(scene(generation, frame, 10));
        prepare(&mut self.shell, &self.jobs);
    }

    /// Draws a scene of one speech step for a run the shell knows, so only its sentence can hold it.
    fn draw_a(&mut self, generation: u64) {
        let mut answering = typed_state(RUN, 1, Phase::Answering);
        if let LinkEvent::RunState { generation: on, .. } = &mut answering {
            *on = generation;
        }
        self.shell.apply(answering);
        self.send(generation, begin(A));
        self.send(generation, commit_frame(A, 0, rect("a")));
    }

    fn shown(&mut self, scene: SceneId) -> u32 {
        self.shell
            .drive(|driver| activated(driver.presenter(), scene))
            .expect("the shell draws")
    }

    fn wake(&self) -> LinkEvent {
        let event = self.wakes.try_recv().expect("the narration wakes the pump");
        assert!(matches!(event, LinkEvent::NarrationReady(_)));
        event
    }

    fn decisions(&self) -> Vec<SpeechDecision> {
        let decided = controls(&self.heard).into_iter();
        decided
            .filter_map(|control| match control {
                ControlToBrain::SpeechDecision(_, decision) => Some(decision),
                _ => None,
            })
            .collect()
    }

    fn retries(&mut self) -> Vec<(Session, NarrationRetry)> {
        let owed = std::mem::take(&mut self.shell.owed);
        let mut retries = Vec::new();
        for owed in owed {
            match owed {
                Owed::Act(Act::RetryNarration(session, retry)) => retries.push((session, retry)),
                owed => self.shell.owed.push(owed),
            }
        }
        retries
    }

    fn ends(&self) -> Vec<u64> {
        let owed = self.shell.owed.iter();
        owed.filter_map(|owed| match owed {
            Owed::Act(Act::End(_, session)) => Some(session.generation()),
            _ => None,
        })
        .collect()
    }
}

#[test]
fn only_a_shell_that_draws_on_a_host_that_speaks_asks_for_narration() {
    for (models, draws, asked) in [
        (VoiceModels::BOTH, true, Narration::Conducted),
        (VoiceModels::BOTH, false, Narration::Plain),
        (VoiceModels::NONE, true, Narration::Plain),
        (VoiceModels::NONE, false, Narration::Plain),
    ] {
        assert_eq!(
            narration(models, draws),
            asked,
            "{models:?}, draws: {draws}"
        );
    }
    let here = if cfg!(any(windows, target_os = "macos")) {
        Narration::Conducted
    } else {
        Narration::Plain
    };
    assert_eq!(
        narration(Os::VOICE_MODELS, true),
        here,
        "Windows and the Mac speak replies"
    );
}

#[test]
fn a_step_waits_for_its_sentence_on_every_conducted_pair_and_never_on_a_plain_one() {
    for (reconnected, conducted) in [(false, true), (true, true), (false, false)] {
        let mut rig = Rig::new();
        if reconnected {
            let lost = rig.conducted(1);
            rig.connect(&lost, &[]);
            rig.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        }
        let pair = if conducted {
            rig.conducted(2)
        } else {
            Session::detached_queued(2, Incarnation(2))
        };
        rig.connect(&pair, &[]);
        rig.draw_a(2);
        assert_eq!(rig.shown(A), u32::from(!conducted));
        assert!(rig.retries().is_empty());
        assert!(pair.open());
    }
}

#[test]
fn a_step_the_brain_kept_through_a_reconnect_never_waits_for_the_lost_voice() {
    let mut rig = Rig::new();
    let lost = rig.conducted(1);
    rig.connect(&lost, &[]);
    rig.draw_a(1);
    assert_eq!(rig.shown(A), 0);
    rig.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let pair = rig.conducted(2);
    rig.connect(&pair, &[A]);
    rig.send(2, snapshot(A, rect("a")));
    assert_eq!(rig.shown(A), 1);
}

#[test]
fn a_narration_wake_is_taken_only_on_its_own_pair() {
    let mut rig = Rig::new();
    let (lost, pair) = (rig.conducted(1), rig.conducted(2));
    rig.connect(&pair, &[]);
    pair.announce_unknown_step(RUN, A);
    let current = rig.wake();
    lost.announce_unknown_step(RUN, A);
    let stale = rig.wake();
    rig.shell.apply(stale);
    assert_eq!(rig.decisions(), []);
    rig.shell.apply(current);
    assert_eq!(rig.decisions(), [SpeechDecision::Discard]);
    assert!(pair.open());
}

#[test]
fn a_busy_narration_is_waited_for_once_off_the_pump_and_resumes_only_its_pair() {
    let mut rig = Rig::new();
    let (other, pair) = (rig.conducted(1), rig.conducted(1));
    rig.connect(&pair, &[]);
    pair.announce_unknown_step(RUN, A);
    let wake = rig.wake();
    let busy = pair.hold_narration();
    rig.shell.apply(wake);
    rig.shell.drive(|driver| owner::draw_changed(driver));
    let mut retries = rig.retries();
    let (waiting, retry) = retries.pop().expect("the busy pair is retried");
    assert!(retries.is_empty(), "one wait at a time");
    assert_eq!(rig.decisions(), []);
    drop(busy);
    (retry.0)();
    let now = Instant::now();
    rig.shell.native(NativeEvent::NarrationRetried(other), now);
    assert_eq!(rig.decisions(), [], "another pair's wait");
    rig.shell
        .native(NativeEvent::NarrationRetried(waiting), now);
    assert_eq!(rig.decisions(), [SpeechDecision::Discard]);
    assert!(pair.open());
}

#[test]
fn a_refused_narration_ends_its_pair_once_and_a_closed_pair_is_left_to_its_link() {
    for closed in [false, true] {
        let mut rig = Rig::new();
        let elsewhere = LinkHandle::detached();
        let pair = Session::detached_conducted(&elsewhere, 1, Incarnation(1), &rig.events);
        if closed {
            pair.close();
        }
        rig.connect(&pair, &[]);
        rig.shell.drive(|driver| owner::draw_changed(driver));
        assert!(!pair.open(), "every holder of the pair sees it closed");
        assert_eq!(rig.ends(), if closed { vec![] } else { vec![1] });
    }
}
