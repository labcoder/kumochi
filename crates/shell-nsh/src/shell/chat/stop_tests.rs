//! The box's Stop on typed work (OSC-1666): it stops only what it was pressed for. The run it
//! stops is resolved at delivery from proof, and later turns and newer waiting sends keep going.

use kumochi_shell_core::threads::chat::RowKey;

use super::*;
use crate::platform::shell::chat::compose;
use crate::platform::shell::chat::{Input as ChatInput, PreviewShown};

impl Opened {
    /// The box's Stop as its button posts it now, through the shared handoff.
    pub(super) fn stop_press(&mut self) -> Input {
        self.shell.chat_settle(Instant::now());
        let shown = self
            .shell
            .composer_for_tests()
            .expect("the view was told a composer");
        let stop = shown.stop.expect("the box shows Stop");
        let fence = self.shell.link.input_fence();
        let mut posted = None;
        compose::press_stop(stop, Some(&fence), |input| posted = Some(input));
        posted.expect("a Stop with its visit is posted")
    }
}

pub(super) fn typed_state(run: u64, turn: u32, phase: Phase) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(1),
        phase,
        error: None,
        origin: Some(RunOrigin::Typed { turn }),
    }
}

fn plain_stop(run: u64) -> ControlToBrain {
    ControlToBrain::Stop {
        run: RunId(run),
        revealed: Vec::new(),
    }
}

#[test]
fn stop_finishes_the_visible_answer_and_late_output_cannot_resume_it() {
    use kumochi_shell_core::threads::chat::{Answer, Row};

    let mut chat = chat_open();
    chat.stored(PageEventKind::User);
    let _ = chat.send("Write it out.");
    let run = RunId(5);
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    };
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Answering));
    let _ = chat.shell.apply(data(DataToShell::AssistantText {
        run,
        delta: "**Drift:** Water".into(),
    }));
    chat.step();
    let check = |chat: &Opened, answer| {
        assert_eq!(chat.shell.chat.writing(), answer == Answer::Writing);
        chat.shell.chat.read(|_, rows, shown| {
            assert_eq!(shown.unwrap().part(0).0, "**Drift:** Water");
            assert_eq!(
                rows.rows().last(),
                Some(&(RowKey::Answer(run), Row::Kumo(answer)))
            );
        });
    };
    check(&chat, Answer::Writing);
    let stop = chat.stop_press();
    chat.ask(stop);
    chat.step();
    check(&chat, Answer::Stopped);
    for event in [
        data(DataToShell::AssistantText {
            run,
            delta: " keeps going".into(),
        }),
        typed_state(5, 1, Phase::Interrupted),
        data(DataToShell::RunEnd { run }),
    ] {
        let _ = chat.shell.apply(event);
        chat.step();
        check(&chat, Answer::Stopped);
    }
}

/// Both endings of a stopped run arrive before the pump settles: its answer reads Stopped, never
/// Done. Mutation: let a fenced run's late `RunState` write the phase.
#[test]
fn a_late_done_never_finishes_a_stopped_answer() {
    use kumochi_shell_core::threads::chat::{Answer, Row};

    let mut chat = chat_open();
    chat.stored(PageEventKind::User);
    let _ = chat.send("Write it out.");
    let run = RunId(5);
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    };
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Answering));
    let _ = chat.shell.apply(data(DataToShell::AssistantText {
        run,
        delta: "First".into(),
    }));
    let stop = chat.stop_press();
    chat.ask(stop);
    let _ = chat.shell.apply(data(DataToShell::RunEnd { run }));
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Done));
    chat.step();
    chat.shell.chat.read(|_, rows, _| {
        assert_eq!(
            rows.rows().last(),
            Some(&(RowKey::Answer(run), Row::Kumo(Answer::Stopped)))
        );
    });
}

#[test]
fn stop_fences_a_late_no_drawing_notice() {
    let mut chat = chat_open();
    let _ = chat.send("Draw it.");
    chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    let stop = chat.stop_press();
    chat.ask(stop);
    chat.step();
    assert_eq!(controls_of(&chat.controls), [plain_stop(5)]);
    chat.shell.apply(LinkEvent::DrawingNotice {
        generation: 1,
        key: ErrorKey::DrawingNotReturned,
        thread: ThreadId(1),
        run: RunId(5),
    });
    assert_eq!(chat.step().0, None);
    assert_eq!(chat.shell.peek_drawing_notice(), None);
}

#[test]
fn a_task_stays_stopped_when_both_endings_arrive_before_the_next_pump_settle() {
    let mut chat = chat_open();
    let task = ThreadId(9);
    assert!(chat.shell.chat.runs_mut().select_thread(Some(task)));
    chat.shell.chat.fixture_task(task, Vec::new());
    let run = RunId(5);
    let _ = chat.shell.apply(run_state(task.0, run.0, Phase::Answering));
    chat.shell.chat_data(
        1,
        DataToShell::AssistantText {
            run,
            delta: "First".into(),
        },
        8,
    );
    let stop = chat.stop_press();
    assert!(chat.shell.chat.writing());
    chat.ask(stop);
    chat.shell.chat_data(1, DataToShell::RunEnd { run }, 8);
    let _ = chat.shell.apply(run_state(task.0, run.0, Phase::Done));
    chat.step();
    assert!(!chat.shell.chat.writing());
    chat.shell.chat.read(|_, _, shown| {
        let shown = shown.unwrap();
        assert_eq!(shown.part(0).0, "First");
        assert!(!shown.done);
    });
}

/// H2: Stop pressed on turn 1 before any run answers it; R5 is named for turn 1 before delivery,
/// and is the run it stops. Mutation: drop the typed proof from `Runs::stoppable_for`.
#[test]
fn a_stop_pressed_before_its_turn_is_named_stops_the_run_named_by_delivery() {
    let mut chat = chat_open();
    let _ = chat.send("first");
    assert_eq!(chat.turns().len(), 1, "turn 1 goes");
    let stop = chat.stop_press();
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    drop(controls_of(&chat.controls));

    chat.ask(stop);
    assert_eq!(controls_of(&chat.controls), [plain_stop(5)]);
}

/// H2: turn 2, sent after the press once R5 answered turn 1 and ended, keeps going: delivery
/// cancels nothing of it, and R6, named for turn 2 after delivery, moves on unstopped.
#[test]
fn a_turn_sent_after_the_press_survives_it() {
    let mut chat = chat_open();
    let _ = chat.send("first");
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Answering));
    let stop = chat.stop_press();
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Done));
    let _ = chat.shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::RunEnd { run: RunId(5) },
        bytes: 1,
    });
    let told = chat.send("second");
    assert_eq!(chat.turns().len(), 2, "turns 1 and 2 go: {told:?}");
    drop(controls_of(&chat.controls));

    chat.ask(stop);
    assert_eq!(
        controls_of(&chat.controls),
        [],
        "nothing moves that the press was for"
    );
    let _ = chat.shell.apply(typed_state(6, 2, Phase::Thinking));
    drop(chat.step());
    assert_eq!(
        controls_of(&chat.controls),
        [],
        "turn 2's run isn't stopped"
    );
    assert_eq!(chat.shell.chat.runs().stoppable(), Some(RunId(6)));
}

/// H2: a send that waits on a question, pressed after the Stop, survives it: confirming it later
/// sends it. Mutation: `Veto::StopFor` clears the waiting intent as Esc's veto does.
#[test]
fn a_newer_waiting_send_survives_a_stale_stop() {
    let mut chat = chat_open();
    let stale = chat.shell.stop_for_tests();
    chat.asked("second");

    chat.ask(stale);
    chat.confirm("second");
    assert_eq!(chat.turns().len(), 1, "the waiting send goes");
}

/// A stale Stop, delivered after turn 2 was sent, keeps turn 2's words: refused,
/// they come home to the box once. Mutation: `Veto::StopFor` clears every claim.
#[test]
fn a_stale_stop_keeps_a_later_turn_s_words() {
    let mut chat = chat_open();
    let _ = chat.send("first");
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Answering));
    let stop = chat.stop_press();
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Done));
    let _ = chat.shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::RunEnd { run: RunId(5) },
        bytes: 1,
    });
    let _ = chat.send("second");
    drop(chat.turns());
    chat.ask(stop);
    drop(chat.step());

    let _ = chat.shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 2,
        thread: Some(ThreadId(1)),
        reason: None,
    });
    let homes: Vec<_> = (chat.box_told().into_iter())
        .filter_map(|told| match told {
            BoxTold::Write(write) => Some(write.words.as_str().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(homes, ["second"], "turn 2's words come home once");
}

/// A Stop pressed on the box retires the open visit's previews: the card it shows goes, and
/// the fetch in flight is cancelled. Mutation: drop the queued retirement from `stop_for`.
#[test]
fn a_stop_retires_the_open_visits_previews() {
    let mut chat = chat_open();
    let _ = chat.send("first");
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    let key = RowKey::Answer(RunId(5));
    let url = "https://example.com/page";
    let _ = chat.shell.native(
        NativeEvent::Chat(
            chat.visit.clone(),
            ChatInput::LoadPreview {
                key,
                url: url.to_owned(),
            },
        ),
        Instant::now(),
    );
    assert_eq!(
        chat.shell.chat.previews(key),
        vec![(url.to_owned(), PreviewShown::Loading)],
        "the clicked link shows its card while the brain fetches it"
    );
    let request = controls_of(&chat.controls)
        .into_iter()
        .find_map(|control| match control {
            ControlToBrain::LinkPreview { request, .. } => Some(request),
            _ => None,
        })
        .expect("the click asks the brain for the preview");

    let stop = chat.stop_press();
    let version = chat.shell.chat.version();
    chat.ask(stop);

    assert!(
        chat.shell.chat.version() > version,
        "the rows are told the card went"
    );
    assert_eq!(
        chat.shell.chat.previews(key),
        [],
        "the stopped answer's card is gone"
    );
    let cancels: Vec<_> = controls_of(&chat.controls)
        .into_iter()
        .filter(|control| matches!(control, ControlToBrain::CancelLinkPreview { .. }))
        .collect();
    assert_eq!(cancels, [ControlToBrain::CancelLinkPreview { request }]);
}

/// A Stop keeps the last control slot for itself: a retryable preview cancel waits in the
/// retirement queue instead of taking it. Mutation: send the cancels before the press's Stop.
#[test]
fn a_preview_cancel_yields_the_last_control_slot_to_stop() {
    use kumochi_protocol::message::ThreadOp;

    let mut chat = chat_open();
    let heard = chat.shell.link.record_controls_bounded();
    let _ = chat.send("first");
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    let key = RowKey::Answer(RunId(5));
    let url = "https://example.com/page";
    let _ = chat.shell.native(
        NativeEvent::Chat(
            chat.visit.clone(),
            ChatInput::LoadPreview {
                key,
                url: url.to_owned(),
            },
        ),
        Instant::now(),
    );
    let request = controls_of(&heard)
        .into_iter()
        .find_map(|control| match control {
            ControlToBrain::LinkPreview { request, .. } => Some(request),
            _ => None,
        })
        .expect("the click asks the brain for the preview");
    let stop = chat.stop_press();
    drop(controls_of(&heard));
    let pair = chat.shell.session.clone().expect("connected");
    let filler = || {
        ControlToBrain::ThreadOp(ThreadOp::AcknowledgeDone {
            thread: ThreadId(99),
            run: RunId(1),
        })
    };
    while chat.shell.link.send_control(&pair, filler()) {}
    // One slot free: the Stop can go, and its retryable cancel cannot.
    assert!(heard.try_recv().is_ok());

    chat.ask(stop);

    let sent = controls_of(&heard);
    assert_eq!(
        sent.last(),
        Some(&plain_stop(5)),
        "the Stop took the last slot"
    );
    assert!(
        sent[..sent.len() - 1]
            .iter()
            .all(|control| matches!(control, ControlToBrain::ThreadOp(_)))
    );
    assert!(
        chat.shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Wake(_)))),
        "the refused cancel waits for a retry"
    );

    chat.shell.send_preview_cancels();
    assert_eq!(
        controls_of(&heard),
        [ControlToBrain::CancelLinkPreview { request }],
        "the cancel goes once a slot frees"
    );
}

/// A Stop from an earlier pair retires nothing of the pair opened since: the new pair's
/// preview keeps loading and no cancel goes for it. Mutation: retire on the visit alone.
#[test]
fn a_stale_stops_preview_retirement_leaves_the_new_pair_alone() {
    let mut chat = chat_open();
    let _ = chat.send("first");
    let stop = chat.stop_press();
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    chat.shell.link.set_recorded_generation(2);
    let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
    let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
    let _ = chat.shell.native(
        NativeEvent::Chat(chat.visit.clone(), ChatInput::Enter),
        Instant::now(),
    );
    let key = RowKey::Answer(RunId(6));
    let url = "https://example.com/new";
    let _ = chat.shell.native(
        NativeEvent::Chat(
            chat.visit.clone(),
            ChatInput::LoadPreview {
                key,
                url: url.to_owned(),
            },
        ),
        Instant::now(),
    );
    assert_eq!(
        chat.shell.chat.previews(key),
        vec![(url.to_owned(), PreviewShown::Loading)]
    );
    drop(controls_of(&chat.controls));

    chat.ask(stop);

    assert_eq!(
        chat.shell.chat.previews(key),
        vec![(url.to_owned(), PreviewShown::Loading)],
        "the old pair's press leaves the new pair's preview"
    );
    assert_eq!(controls_of(&chat.controls), [], "no cancel goes for it");
}

/// Esc keeps the last control slot for its Stop too: the cancel it queues waits for the settle
/// after the Stop. Mutation: retire and send the cancel before the Stop.
#[test]
fn an_esc_preview_cancel_yields_the_last_control_slot_to_stop() {
    use kumochi_protocol::message::ThreadOp;
    use kumochi_shell_core::escape::SpeechEscapeOwner;

    let mut chat = chat_open();
    let heard = chat.shell.link.record_controls_bounded();
    let _ = chat.send("first");
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    let key = RowKey::Answer(RunId(5));
    let url = "https://example.com/page";
    let _ = chat.shell.native(
        NativeEvent::Chat(
            chat.visit.clone(),
            ChatInput::LoadPreview {
                key,
                url: url.to_owned(),
            },
        ),
        Instant::now(),
    );
    let request = controls_of(&heard)
        .into_iter()
        .find_map(|control| match control {
            ControlToBrain::LinkPreview { request, .. } => Some(request),
            _ => None,
        })
        .expect("the click asks the brain for the preview");
    let pair = chat.shell.session.clone().expect("connected");
    let filler = || {
        ControlToBrain::ThreadOp(ThreadOp::AcknowledgeDone {
            thread: ThreadId(99),
            run: RunId(1),
        })
    };
    while chat.shell.link.send_control(&pair, filler()) {}
    // One slot free: the Stop can go, and its retryable cancel cannot.
    assert!(heard.try_recv().is_ok());

    super::super::escape::press(&mut chat.shell, SpeechEscapeOwner::Panel);

    let sent = controls_of(&heard);
    assert_eq!(
        sent.last(),
        Some(&plain_stop(5)),
        "the Stop took the last slot"
    );
    assert!(
        sent[..sent.len() - 1]
            .iter()
            .all(|control| matches!(control, ControlToBrain::ThreadOp(_)))
    );

    // The settle after the press sends the queued cancel.
    chat.shell.chat_settle(Instant::now());
    assert_eq!(
        controls_of(&heard),
        [ControlToBrain::CancelLinkPreview { request }],
        "the cancel goes at the settle after the Stop"
    );
}

impl Opened {
    /// A loading preview on `key`, and the request the click sent for it.
    fn loading_preview(&mut self) -> u32 {
        let _ = self.send("first");
        let _ = self.shell.apply(typed_state(5, 1, Phase::Thinking));
        let key = RowKey::Answer(RunId(5));
        let url = "https://example.com/page";
        let _ = self.shell.native(
            NativeEvent::Chat(
                self.visit.clone(),
                ChatInput::LoadPreview {
                    key,
                    url: url.to_owned(),
                },
            ),
            Instant::now(),
        );
        assert_eq!(
            self.shell.chat.previews(key),
            vec![(url.to_owned(), PreviewShown::Loading)],
            "the clicked link shows its card while the brain fetches it"
        );
        controls_of(&self.controls)
            .into_iter()
            .find_map(|control| match control {
                ControlToBrain::LinkPreview { request, .. } => Some(request),
                _ => None,
            })
            .expect("the click asks the brain for the preview")
    }

    /// The card on `key` is gone and its one fetch is cancelled.
    fn assert_preview_retired(&mut self, key: RowKey, request: u32) {
        assert_eq!(self.shell.chat.previews(key), [], "the card is gone");
        let cancels: Vec<_> = controls_of(&self.controls)
            .into_iter()
            .filter(|control| matches!(control, ControlToBrain::CancelLinkPreview { .. }))
            .collect();
        assert_eq!(cancels, [ControlToBrain::CancelLinkPreview { request }]);
    }
}

/// A host lost under the open visit retires its previews: the card goes and the fetch in flight
/// is cancelled. Mutation: drop the host check from `chat_settle`.
#[test]
fn a_lost_host_retires_the_open_visits_previews() {
    let mut chat = chat_open();
    let request = chat.loading_preview();
    let key = RowKey::Answer(RunId(5));
    for event in [
        TypingEvent::Deactivated(1, Front::Other),
        TypingEvent::Hidden(1),
    ] {
        chat.shell
            .native(NativeEvent::Typing(event), Instant::now());
    }
    assert!(chat.shell.panel().is_none(), "the host is lost");
    chat.shell.chat_settle(Instant::now());
    chat.assert_preview_retired(key, request);
}

/// Esc retires the open visit's previews: the card goes and the fetch in flight is cancelled.
/// Mutation: drop the retirement from Esc's stop.
#[test]
fn an_esc_retires_the_open_visits_previews() {
    use kumochi_shell_core::escape::SpeechEscapeOwner;

    let mut chat = chat_open();
    let request = chat.loading_preview();
    let key = RowKey::Answer(RunId(5));
    super::super::escape::press(&mut chat.shell, SpeechEscapeOwner::Panel);
    chat.shell.chat_settle(Instant::now());
    chat.assert_preview_retired(key, request);
}

/// A drawing that outlasts its answer (OSC-2089): the box's Stop is there for it, and a send isn't.
mod drawing {
    use kumochi_shell_core::presenter::fixture::step;
    use kumochi_shell_core::presenter::owner::Port as _;

    use super::*;
    use crate::drawing::tests::{Jobs, queued};
    use crate::platform::shell::drawing_tests::prepare;

    const OLD: (RunId, SceneId) = (RunId(5), SceneId(10));
    const NEW: (RunId, SceneId) = (RunId(6), SceneId(11));

    impl Opened {
        fn drawing(jobs: &Jobs) -> Self {
            let (painter, _stage) = stage::painter();
            let mut chat = chat_open_with(|link| {
                let drawings = Drawings::new(staged(), painter, queued(jobs), system_dark);
                Shell::drawing(link, drawings)
            });
            chat.shell.apply(LinkEvent::ScenesV1 {
                generation: 1,
                scenes: Bounded::default(),
            });
            chat
        }

        /// `run` draws one step, still to prepare, which then moves for a second.
        fn draws(&mut self, (run, id): (RunId, SceneId)) {
            let moving = step(
                r#"{"step":{"id":"motion","put":[{"shape":{"id":"r","kind":"rect","box":[0,0,10,10],"enter":"none"}},{"anim":{"target":"r","track":"x","keys":[[0,0],[1000,100]]}}]}}"#,
            );
            let commit = DataToShell::SceneStepCommit {
                run,
                scene: id,
                index: 0,
                step: moving,
                speech: None,
            };
            self.shell.apply(begin(1, id, 10));
            self.shell.apply(scene(1, commit, 20));
        }

        /// `run`'s answer ends while its drawing still goes on.
        fn outlasted(&mut self, (run, id): (RunId, SceneId)) {
            self.shell.apply(run_state(1, run.0, Phase::Answering));
            self.draws((run, id));
            for event in [
                run_state(1, run.0, Phase::Done),
                LinkEvent::Data {
                    generation: 1,
                    message: DataToShell::RunEnd { run },
                    bytes: 2,
                },
            ] {
                self.shell.apply(event);
            }
            assert!(!self.shell.chat.runs().working(), "the answer is over");
        }

        fn shows_stop(&mut self, now: Instant) -> bool {
            self.shell.chat_settle(now);
            let shown = self.shell.composer_for_tests();
            shown.expect("the view was told a composer").stop.is_some()
        }

        /// The runs whose drawing moves now.
        fn moving(&self) -> Vec<RunId> {
            let Scenes::Drawn(drawings) = &self.shell.scenes else {
                panic!("a drawing shell");
            };
            drawings.presenter().moving_runs(Instant::now()).collect()
        }

        /// The runs the brain was told to stop, each with whether by its drawing.
        fn stopped(&self) -> Vec<(RunId, bool)> {
            (controls_of(&self.controls).into_iter())
                .filter_map(|told| match told {
                    ControlToBrain::StopScenes { run, .. } => Some((run, true)),
                    ControlToBrain::Stop { run, .. } => Some((run, false)),
                    _ => None,
                })
                .collect()
        }
    }

    /// Mutations: show Stop only while a run works; count only a step on screen; leave Stop until
    /// the next event that isn't the drawing's own wake.
    #[test]
    fn stop_shows_until_a_drawing_that_outlasts_its_answer_rests() {
        let jobs = Jobs::default();
        let mut chat = Opened::drawing(&jobs);
        chat.outlasted(OLD);
        assert!(chat.shows_stop(Instant::now()), "its step still waits");
        prepare(&mut chat.shell, &jobs);
        let now = Instant::now();
        assert!(chat.shows_stop(now), "it moves");
        chat.shell.drive(|driver| {
            let frames = driver.presenter().frames();
            frames.borrow_mut().shown = true;
            assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
            assert!(driver.presenter().begin_painted(now), "its first paint");
        });
        let Scenes::Drawn(drawings) = &chat.shell.scenes else {
            panic!("a drawing shell");
        };
        let rest = drawings.presenter().next_wake(now).expect("a wake at rest");
        assert!(!chat.shows_stop(rest), "it rests");
    }

    /// Mutations: end the drawing as its next message goes; end only the new run; end the drawing
    /// again with that run.
    #[test]
    fn a_send_leaves_the_drawing_and_one_stop_then_ends_both() {
        let jobs = Jobs::default();
        let mut chat = Opened::drawing(&jobs);
        chat.outlasted(OLD);
        prepare(&mut chat.shell, &jobs);
        let _ = chat.send("What is that?");
        assert_eq!(chat.moving(), [OLD.0], "the send leaves it");
        chat.shell.apply(typed_state(NEW.0.0, 1, Phase::Thinking));
        assert_eq!(chat.moving(), [OLD.0], "and so does its run");
        assert_eq!(chat.stopped(), []);
        let stop = chat.stop_press();
        chat.ask(stop);
        assert_eq!(chat.stopped(), [(OLD.0, true), (NEW.0, false)]);
        assert_eq!(chat.moving(), []);
        assert!(!chat.shows_stop(Instant::now()));
    }

    /// Mutation: end every drawing that moves as the press is delivered.
    #[test]
    fn a_stop_shown_for_one_drawing_leaves_a_newer_one() {
        let jobs = Jobs::default();
        let mut chat = Opened::drawing(&jobs);
        chat.outlasted(OLD);
        prepare(&mut chat.shell, &jobs);
        let stop = chat.stop_press();
        chat.outlasted(NEW);
        prepare(&mut chat.shell, &jobs);
        chat.ask(stop);
        assert_eq!(chat.stopped(), [(OLD.0, true)]);
        assert_eq!(chat.moving(), [NEW.0]);
        assert!(chat.shows_stop(Instant::now()), "for the newer one");
    }

    /// A send asks before it stops another task's run, so the Stop shown for a drawing beside it
    /// never does, nor that run's drawing, though its turn went before the press. Mutations: name the
    /// working task's run in the press; let its turn count as the work the press was for; name the
    /// newest drawing that moves.
    #[test]
    fn a_stop_for_a_drawing_leaves_another_tasks_run() {
        const TASK: ThreadId = ThreadId(2);
        let jobs = Jobs::default();
        let mut chat = Opened::drawing(&jobs);
        chat.outlasted(OLD);
        prepare(&mut chat.shell, &jobs);
        let audio = chat.shell.link.audio_session();
        {
            let mut runs = chat.shell.chat.runs_mut();
            assert!(runs.select_thread(Some(TASK)));
            let sent = runs.submit_with_audio("Price it", audio, |_| Ok(()));
            assert_eq!(sent, Ok(()));
            runs.back_to_kumo();
        }
        chat.shell.apply(LinkEvent::RunState {
            generation: 1,
            run: NEW.0,
            thread: TASK,
            phase: Phase::Thinking,
            error: None,
            origin: Some(RunOrigin::Typed { turn: 1 }),
        });
        chat.draws(NEW);
        prepare(&mut chat.shell, &jobs);
        let stop = chat.stop_press();
        chat.ask(stop);
        assert_eq!(chat.stopped(), [(OLD.0, true)]);
        assert_eq!(chat.moving(), [NEW.0]);
        assert_eq!(chat.shell.chat.runs().stoppable(), Some(NEW.0));
    }

    /// Send and stop it, then Stop before the brain names the new run: the message just sent ends
    /// with the drawing, whether its run is named before the press lands or after. Mutation: count
    /// no turn while another task works.
    #[test]
    fn a_stop_right_after_send_and_stop_it_ends_the_message_just_sent() {
        const SENT: RunId = RunId(7);
        const WORDS: &str = "What is that?";
        for named_first in [true, false] {
            let jobs = Jobs::default();
            let mut chat = Opened::drawing(&jobs);
            chat.outlasted(OLD);
            prepare(&mut chat.shell, &jobs);
            chat.shell.apply(run_state(2, NEW.0.0, Phase::Thinking));
            chat.press(WORDS);
            drop(chat.step());
            chat.confirm(WORDS);
            assert_eq!(chat.turns().len(), 1, "the message went");
            let stop = chat.stop_press();
            if named_first {
                chat.shell.apply(typed_state(SENT.0, 1, Phase::Thinking));
                chat.ask(stop);
            } else {
                chat.ask(stop);
                chat.shell.apply(typed_state(SENT.0, 1, Phase::Thinking));
            }
            assert_eq!(
                chat.stopped(),
                [(OLD.0, true), (SENT, false)],
                "named first: {named_first}"
            );
        }
    }
}
