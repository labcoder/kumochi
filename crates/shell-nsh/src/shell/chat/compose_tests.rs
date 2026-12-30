//! The message box's wiring through the pump: what each ask sends, what the box is told, and when
//! the question closes. The send decision and draft custody are shell-core's tests.

use async_channel::Receiver;
use kumochi_protocol::message::{
    Action, ClaudeVersion, ControlToBrain, DataToBrain, DataToShell, Deleted, DeliveryProof,
    DockPosition, EventId, GestureId, HistoryFailure, HistoryFailureCause, PageEvent,
    PageEventKind, PageOf, Phase, RepeatHow, RunId, RunOrigin, ScreenChoice, ScreenRecipient,
    TaskFact, TaskRun, TaskRunOutcome, TaskState, ThreadId, ThreadKind, ThreadRow, UserError,
    WorkingTask,
};
use kumochi_render::{Report as StageReport, fixture as stage};
use kumochi_shell_core::attach::{NoPick, Press};
use kumochi_shell_core::custody::{Pane, SlotKey, Source};
use kumochi_shell_core::link::output::{ActiveRun, PairForTests, TurnBlock};
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::Open;
use kumochi_shell_core::threads::chat::{Reason, Row};
use kumochi_shell_core::voice::barge::{RECHECK, WAIT};

use super::escape::{press, speak, speaker_stops, tick};
use super::*;
use crate::drawing::tests::{staged, system_dark};
use crate::platform::shell::chat::attach::{ImageShown, Seen};
use crate::platform::shell::chat::boxed::{BoxInput, BoxTold};
use crate::platform::shell::chat::compose::{Asking, Composer, Input, Said, Told, Trailing};
use crate::platform::shell::chat::pick::{ChipShown, ModelShown};
use crate::platform::shell::chat::{self, Host, Visit};
use crate::platform::shell::hold::tests as hold_tests;
use crate::words::catalog;
use kumochi_shell_core::escape::SpeechEscapeOwner;

#[path = "boxed_tests.rs"]
mod boxed;

#[path = "stop_tests.rs"]
mod stop;

struct Opened {
    shell: Shell,
    sent: Receiver<DataToBrain>,
    controls: Receiver<ControlToBrain>,
    visit: Visit,
    /// Kumo's history read, unanswered.
    read: Option<u32>,
    /// The box [`Opened::field`] mounted, at its latest source.
    at: Option<Source>,
}

/// A placed shell on pair 1 with Kumo's chat (thread 1) open on panel opening 1's Chat tab.
fn chat_open() -> Opened {
    chat_open_with(Shell::new)
}

/// Kumo's chat open on the shell `make` builds over a recording link.
fn chat_open_with(make: impl FnOnce(LinkHandle) -> Shell) -> Opened {
    chat_open_on(make, session(1))
}

/// Kumo's chat open on `pair`.
fn chat_open_on(make: impl FnOnce(LinkHandle) -> Shell, pair: Session) -> Opened {
    let (mut link, sent) = LinkHandle::recording();
    let controls = link.record_controls();
    let (mut shell, _) = place(make(link), Instant::now());
    let _ = shell.apply(LinkEvent::Connected(pair));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let visit = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(visit.clone(), chat::Input::Enter),
        Instant::now(),
    );
    let mut opened = Opened {
        shell,
        sent,
        controls,
        visit,
        read: None,
        at: None,
    };
    opened.step();
    opened.read =
        std::iter::from_fn(|| opened.sent.try_recv().ok()).find_map(|frame| match frame {
            DataToBrain::PageRequest {
                request,
                page: PageOf::Events { .. },
            } => Some(request),
            _ => None,
        });
    drop(opened.turns());
    drop(controls_of(&opened.controls));
    opened
}

/// Kumo's chip before the brain answers its choice by id.
fn kumo_checking() -> ChipShown {
    ChipShown {
        model: ModelShown::Checking,
        read_only: true,
        picker: None,
    }
}

/// The picture button while the model is being checked. Mac test builds disable picture workers.
fn image_checking() -> Option<ImageShown> {
    cfg!(windows).then_some(ImageShown {
        chips: Vec::new(),
        stamp: None,
        cut: None,
        picking: false,
        off: Some(NoPick::ModelUnknown),
        press: Press::Plain,
    })
}

/// Kumo's box as the pump projects it now.
fn kumo_box(shell: &Shell) -> (SlotKey, Pane) {
    (SlotKey::Kumo, shell.chat.box_pane_for_tests())
}

fn controls_of(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    std::iter::from_fn(|| heard.try_recv().ok()).collect()
}

fn run_state(thread: u64, run: u64, phase: Phase) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(thread),
        phase,
        error: None,
        origin: None,
    }
}

fn accepted_turn(thread: u64, run: u64, origin: RunOrigin) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(thread),
        phase: Phase::Thinking,
        error: None,
        origin: Some(origin),
    }
}

fn refused_run(thread: ThreadId, run: u64, error: UserError) -> LinkEvent {
    let mut state = run_state(thread.0, run, Phase::Failed);
    if let LinkEvent::RunState { error: said, .. } = &mut state {
        *said = Some(error);
    }
    state
}

fn mended_in_connections(key: ErrorKey) -> UserError {
    UserError::new(key, vec![], vec![Action::OpenSettings]).expect("one action")
}

fn message_of(run: u64, kind: PageEventKind) -> PageEvent {
    PageEvent {
        id: EventId(run),
        created_ms: 0,
        run: Some(RunId(run)),
        kind,
        text: "my words".into(),
        cut: false,
        written: true,
    }
}

fn not_sent(run: u64) -> PageEvent {
    message_of(
        run,
        PageEventKind::ConnectionFailed {
            failure: HistoryFailure {
                cause: HistoryFailureCause::Refused,
                delivery: DeliveryProof::NotSent,
            },
            screen: None,
        },
    )
}

/// Why each message shown was refused, oldest first.
fn reasons(shell: &Shell) -> Vec<Option<Reason>> {
    shell.chat.read(|_, rows, _| {
        (rows.rows().iter())
            .filter_map(|(_, row)| match row {
                Row::Mine(mine) => Some(mine.reason),
                _ => None,
            })
            .collect()
    })
}

/// Mutations: keep every reason once Claude Code is signed out or ready; end one with a repeated state,
/// or a signed-out one with the state it names.
#[test]
fn a_refusals_reason_goes_once_claude_codes_state_is_over() {
    use kumochi_protocol::message::{ClaudeCodeView, ConnectionsView, KeyView};

    let version = ClaudeVersion {
        major: 2,
        minor: 1,
        patch: 306,
    };
    let mut opened = chat_open();
    let now = |opened: &mut Opened, claude_code| {
        let _ = opened.shell.apply(LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic: KeyView::Missing,
                anthropic_revision: None,
                claude_code,
            },
        });
        reasons(&opened.shell)
    };
    let refuse = |opened: &mut Opened, run, key| {
        let event = refused_run(ThreadId(1), run, mended_in_connections(key));
        let _ = opened.shell.apply(event);
    };
    let reason = |key| {
        let connections = true;
        Some(Reason { key, connections })
    };
    let (cleanup, out, failed) = (
        reason(ErrorKey::ClaudeCodeCleanupPending),
        reason(ErrorKey::ClaudeCodeSignedOut),
        reason(ErrorKey::ClaudeCodeFailed),
    );

    now(&mut opened, ClaudeCodeView::CleanupPending);
    refuse(&mut opened, 7, ErrorKey::ClaudeCodeCleanupPending);
    refuse(&mut opened, 8, ErrorKey::ClaudeCodeSignedOut);
    opened.paged(vec![not_sent(9), not_sent(8), not_sent(7)]);
    assert_eq!(
        now(&mut opened, ClaudeCodeView::Disconnecting),
        [cleanup, out, None]
    );
    assert_eq!(
        now(&mut opened, ClaudeCodeView::SignedOut { version }),
        [None, out, None],
        "the folder is gone"
    );
    let ready = ClaudeCodeView::Ready { version };
    assert_eq!(now(&mut opened, ready), [None; 3], "connected again");
    refuse(&mut opened, 9, ErrorKey::ClaudeCodeFailed);
    assert_eq!(
        now(&mut opened, ready),
        [None, None, failed],
        "only the key's half changed"
    );
}

/// Mutations: drop the reason a `RunState` brings; show it whatever the run, the conversation, the
/// connection or the answer already begun.
#[test]
fn a_kept_message_says_why_claude_code_refused_that_run_alone() {
    const TASK: ThreadId = ThreadId(9);
    const KUMO: ThreadId = ThreadId(1);
    let task = |opened: &mut Opened, run| {
        opened.shell.chat.fixture_update(|threads, _| {
            threads.show_for(Some(TASK));
            let request = (threads.requests().into_iter())
                .find_map(|frame| match frame {
                    DataToBrain::PageRequest {
                        request,
                        page: PageOf::Events { .. },
                    } => Some(request),
                    _ => None,
                })
                .expect("the task's history is read");
            let events = vec![not_sent(run)];
            let page = DataToShell::Page {
                request,
                thread: TASK,
                events,
                next: None,
            };
            threads.receive(page, 1);
        });
        reasons(&opened.shell)
    };

    let mut opened = chat_open();
    let _ = opened.shell.apply(run_state(1, 7, Phase::Thinking));
    let _ = opened.shell.apply(refused_run(
        KUMO,
        7,
        mended_in_connections(ErrorKey::ClaudeCodeUnavailable),
    ));
    let _ = opened
        .shell
        .apply(refused_run(KUMO, 8, ErrorKey::ClaudeCodeFailed.into()));
    let _ = opened.shell.apply(refused_run(
        KUMO,
        9,
        mended_in_connections(ErrorKey::ModelUnavailable),
    ));
    let _ = opened.shell.apply(run_state(1, 10, Phase::Answering));
    let _ = opened.shell.apply(LinkEvent::Data {
        generation: 1,
        bytes: 5,
        message: DataToShell::AssistantText {
            run: RunId(10),
            delta: "Hello".into(),
        },
    });
    let _ = opened
        .shell
        .apply(refused_run(KUMO, 10, ErrorKey::ClaudeCodeFailed.into()));
    let _ = opened.shell.apply(refused_run(
        TASK,
        11,
        mended_in_connections(ErrorKey::ClaudeCodeSignedOut),
    ));
    opened.paged(vec![
        message_of(10, PageEventKind::FailedUser),
        not_sent(9),
        message_of(8, PageEventKind::FailedUser),
        not_sent(7),
    ]);
    let reason = |key, connections| Some(Reason { key, connections });
    assert_eq!(
        reasons(&opened.shell),
        [
            reason(ErrorKey::ClaudeCodeUnavailable, true),
            reason(ErrorKey::ClaudeCodeFailed, false),
            None,
            None,
        ],
        "each run's own, and none for another connection's or a begun answer"
    );
    assert_eq!(task(&mut opened, 7), [None], "another conversation");
    assert_eq!(
        task(&mut opened, 11),
        [reason(ErrorKey::ClaudeCodeSignedOut, true)]
    );
    let _ = opened.shell.apply(LinkEvent::Connected(session(2)));
    assert_eq!(task(&mut opened, 11), [None], "another connection");
}

#[test]
fn a_missed_reply_is_told_once_in_its_chat_but_a_stopped_reply_is_not() {
    use kumochi_shell_core::speaker::PlaybackFailure;

    for (reason, line) in [
        (
            PlaybackFailure::Interrupted,
            "Couldn't play this reply aloud.",
        ),
        (
            PlaybackFailure::Unavailable,
            "Spoken replies need an available audio output.",
        ),
    ] {
        let mut opened = chat_open();
        opened.shell.apply(run_state(1, 7, Phase::Answering));
        let pair = opened.shell.session.clone().unwrap();
        let _publish = pair.speak_for_tests(RunId(7));
        let before = opened.step().0;
        pair.fail_playback_for_tests(reason);
        opened.shell.apply(run_state(1, 7, Phase::Done));
        let after = opened.step().0;
        let words =
            crate::platform::typing_view::tests::mounted_box_text(before.into_iter().chain(after));
        assert_eq!(words.iter().filter(|word| word.as_str() == line).count(), 1);
        pair.fail_playback_for_tests(reason);
        assert_eq!(opened.step().0, None);
        opened.shell.apply(run_state(1, 8, Phase::Answering));
        assert_eq!(opened.step().0.unwrap().reply_notice, None);
        let _next = pair.speak_for_tests(RunId(8));
        let stop = opened.stop_press();
        opened.ask(stop);
        pair.fail_playback_for_tests(reason);
        assert_eq!(opened.step().0.unwrap().reply_notice, None);
    }
}

#[test]
fn a_finished_turn_whose_draws_were_all_refused_shows_one_chat_notice() {
    const LINE: &str = "No drawing came back.";
    let mut opened = chat_open();
    opened.shell.apply(run_state(1, 7, Phase::Thinking));
    let before = opened.step().0;
    let refused = || LinkEvent::DrawingNotice {
        generation: 1,
        key: ErrorKey::DrawingNotReturned,
        thread: ThreadId(1),
        run: RunId(7),
    };
    opened.shell.apply(refused());
    opened.shell.apply(run_state(1, 7, Phase::Done));
    let after = opened.step().0;
    let words =
        crate::platform::typing_view::tests::mounted_box_text(before.into_iter().chain(after));
    assert_eq!(words.iter().filter(|word| word.as_str() == LINE).count(), 1);
    opened.shell.apply(refused());
    assert_eq!(opened.step().0, None);
}

#[test]
fn a_replacement_loss_wins_over_the_same_turns_generic_notice() {
    use ErrorKey::{DrawingNotReturned, DrawingReplacementFailed};

    for keys in [
        [DrawingNotReturned, DrawingReplacementFailed],
        [DrawingReplacementFailed, DrawingNotReturned],
    ] {
        let mut opened = chat_open();
        opened.shell.apply(run_state(1, 7, Phase::Thinking));
        opened.step();
        let notice = |run, key| LinkEvent::DrawingNotice {
            generation: 1,
            key,
            thread: ThreadId(1),
            run: RunId(run),
        };
        opened.shell.apply(notice(6, DrawingNotReturned));
        assert_eq!(opened.step().0, None, "an older run cannot add a notice");
        for key in keys {
            opened.shell.apply(notice(7, key));
        }
        opened.shell.apply(run_state(1, 7, Phase::Done));
        let composer = opened.step().0.expect("the box gets the failure");
        assert_eq!(composer.reply_notice, Some(Text::DrawingReplacementFailed));
        assert_eq!(
            opened.shell.peek_drawing_notice(),
            Some(Text::DrawingReplacementFailed)
        );
        let _ = opened.send("draw another");
        opened
            .shell
            .apply(accepted_turn(1, 8, RunOrigin::Typed { turn: 1 }));
        assert_eq!(opened.step().0.expect("the next turn").reply_notice, None);
        for key in keys {
            opened.shell.apply(notice(7, key));
        }
        assert_eq!(opened.step().0, None, "an obsolete notice stays dismissed");
    }
}

#[test]
fn a_late_drawing_failure_shows_in_the_mounted_box() {
    const LINE: &str = "The replacement couldn't be drawn. Your previous drawings were removed.";
    let mut opened = chat_open();
    opened.shell.apply(run_state(1, 7, Phase::Thinking));
    opened.step();
    opened.shell.apply(run_state(1, 7, Phase::Done));
    let before = opened.step().0;
    let notice = |generation, thread, run| LinkEvent::DrawingNotice {
        generation,
        key: ErrorKey::DrawingReplacementFailed,
        thread: ThreadId(thread),
        run: RunId(run),
    };
    for (generation, thread, run) in [(0, 1, 7), (1, 8, 6)] {
        opened.shell.apply(notice(generation, thread, run));
        assert!(
            !opened.shell.owed.iter().any(
                |owed| matches!(owed, Owed::Next(Next::PeekCopy(copy)) if copy.second == LINE)
            )
        );
        assert_eq!(opened.step().0, None);
    }
    opened.shell.apply(notice(1, 1, 7));
    let peek = opened
        .shell
        .owed
        .iter()
        .find_map(|owed| match owed {
            Owed::Next(Next::PeekCopy(copy)) => Some(copy.clone()),
            _ => None,
        })
        .expect("the notice updates the peek");
    assert_eq!(peek.action, None);
    let frame = crate::ui::card::tests::mounted_glance(peek, LINE);
    assert_eq!(frame.size.height, nsh_core::Points(32.0));
    assert!(frame.size.width <= nsh_core::Points(316.0));
    let after = opened.step().0;
    opened.shell.apply(notice(1, 1, 7));
    assert_eq!(opened.step().0, None, "a duplicate does not update the box");
    let words =
        crate::platform::typing_view::tests::mounted_box_text(before.into_iter().chain(after));
    assert_eq!(
        words.iter().filter(|text| text.as_str() == LINE).count(),
        1,
        "{words:?}",
    );
    opened.shell.apply(accepted_turn(
        8,
        8,
        RunOrigin::Hold {
            gesture: GestureId(1),
        },
    ));
    opened.shell.apply(run_state(8, 8, Phase::Done));
    opened.step();
    assert_eq!(
        opened.shell.peek_drawing_notice(),
        Some(Text::DrawingReplacementFailed),
        "another conversation keeps this line"
    );
    assert_eq!(cleared(&opened.send("draw it again")), ["draw it again"]);
    opened.shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(1)),
        reason: None,
    });
    let told = opened.box_told();
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("the refused words return to the box: {told:?}");
    };
    opened.at = Some(opened.apply(write));
    opened.step();
    assert_eq!(
        opened.shell.peek_drawing_notice(),
        Some(Text::DrawingReplacementFailed),
        "the refused turn leaves the line"
    );
    assert_eq!(
        cleared(&opened.send("try another drawing")),
        ["try another drawing"]
    );
    opened
        .shell
        .apply(accepted_turn(1, 9, RunOrigin::Typed { turn: 2 }));
    let composer = opened.step().0.expect("the accepted turn updates the box");
    assert_eq!(composer.reply_notice, None);
    assert_eq!(opened.shell.peek_drawing_notice(), None);
    opened.shell.apply(notice(1, 1, 7));
    assert_eq!(opened.shell.peek_drawing_notice(), None, "no old duplicate");
    opened.shell.apply(LinkEvent::Connected(session(2)));
    opened.shell.apply(settings_at(2, DockPosition::Center));
    opened.shell.apply(notice(1, 1, 7));
    assert_eq!(opened.step().0.and_then(|shown| shown.reply_notice), None);
}

#[test]
fn rejected_saved_drawings_share_one_notice_in_the_mounted_box() {
    use kumochi_shell_core::presenter::fixture::{snapshot, step};

    const LINE: &str = "A saved drawing couldn't be shown.";
    let jobs = crate::drawing::tests::Jobs::default();
    let (painter, _stage) = stage::painter();
    let mut opened = chat_open_with(|link| {
        Shell::drawing(
            link,
            Drawings::new(
                staged(),
                painter,
                crate::drawing::tests::queued(&jobs),
                system_dark,
            ),
        )
    });
    let ids = [SceneId(10), SceneId(11)];
    let scenes = ids.map(|id| SceneDescriptorV1::new(id, 1, 1, 1).unwrap());
    opened.shell.apply(LinkEvent::ScenesV1 {
        generation: 1,
        scenes: Bounded::new(scenes.to_vec()).unwrap(),
    });
    for id in ids {
        let bad = step(
            r#"{"step":{"id":"t","put":[{"text":{"id":"t","at":[10,10],"text":"unshapeable"}}]}}"#,
        );
        opened.shell.apply(scene(1, snapshot(id, bad), 64));
    }
    let before = opened.step().0;
    assert_eq!(
        super::super::drawing_tests::prepare(&mut opened.shell, &jobs),
        1
    );
    assert_eq!(
        controls(&opened.controls),
        [ControlToBrain::ClearScenes {
            scene_ids: ids.to_vec()
        }],
    );
    assert_eq!(
        opened
            .shell
            .owed
            .iter()
            .filter(|owed| {
                matches!(owed, Owed::Next(Next::PeekCopy(copy)) if copy.second == LINE)
            })
            .count(),
        1,
    );
    let after = opened.step().0;
    let words =
        crate::platform::typing_view::tests::mounted_box_text(before.into_iter().chain(after));
    assert_eq!(
        words.iter().filter(|text| text.as_str() == LINE).count(),
        1,
        "{words:?}"
    );
    opened.shell.apply(accepted_turn(
        8,
        9,
        RunOrigin::Hold {
            gesture: GestureId(1),
        },
    ));
    let composer = opened.step().0.expect("the accepted hold updates the box");
    assert_eq!(composer.reply_notice, None);
    assert_eq!(opened.shell.peek_drawing_notice(), None);
}

const TASK: WorkingTask = WorkingTask {
    thread: ThreadId(8),
    run: RunId(2),
};

impl Opened {
    fn ask(&mut self, input: Input) {
        self.ask_at(input, Instant::now());
    }

    fn ask_at(&mut self, input: Input, now: Instant) {
        let next = (self.shell).native(NativeEvent::Compose(self.visit.clone(), input), now);
        assert!(next.is_none());
    }

    /// Settles the pump as its loop does: the box's projection when it changed, and what it was told.
    fn step(&mut self) -> (Option<Composer>, Vec<Told>) {
        self.shell.chat_settle(Instant::now());
        let mut composer = None;
        let mut told = Vec::new();
        for owed in self.shell.owed.drain(..) {
            match owed {
                Owed::Next(Next::Composer(shown)) => composer = Some(*shown),
                Owed::Next(Next::Compose(answer)) => told.push(answer),
                _ => {}
            }
        }
        (composer, told)
    }

    /// The typed turns sent so far; page reads are left out.
    fn turns(&self) -> Vec<DataToBrain> {
        std::iter::from_fn(|| self.sent.try_recv().ok())
            .filter(|frame| {
                matches!(
                    frame,
                    DataToBrain::TextSubmit { .. }
                        | DataToBrain::ReplaceTask { .. }
                        | DataToBrain::LocalText { .. }
                )
            })
            .collect()
    }

    /// Kumo's history reads `kind` as its one message, event 1.
    fn stored(&mut self, kind: PageEventKind) {
        self.stored_words(kind, "my words".into());
    }

    fn stored_words(&mut self, kind: PageEventKind, text: String) {
        self.paged(vec![PageEvent {
            id: EventId(1),
            created_ms: 0,
            run: None,
            kind,
            text,
            cut: false,
            written: false,
        }]);
    }

    /// Kumo's history reads `events`, newest first.
    fn paged(&mut self, events: Vec<PageEvent>) {
        let _ = self.shell.apply(LinkEvent::Data {
            generation: 1,
            bytes: 40,
            message: DataToShell::Page {
                request: self.read.take().expect("Kumo's history was read"),
                thread: ThreadId(1),
                next: None,
                events,
            },
        });
    }

    fn repeat(&mut self) {
        self.repeat_under(None);
    }

    /// Presses event 1's repeat under the line naming `under`.
    fn repeat_under(&mut self, under: Option<ScreenRecipient>) {
        self.repeat_as(RepeatHow::AskAgain, under);
    }

    fn repeat_as(&mut self, how: RepeatHow, under: Option<ScreenRecipient>) {
        let input = chat::Input::Repeat(EventId(1), how, under);
        let _ = self
            .shell
            .native(NativeEvent::Chat(self.visit.clone(), input), Instant::now());
    }

    fn repeats(&self) -> Vec<DataToBrain> {
        std::iter::from_fn(|| self.sent.try_recv().ok())
            .filter(|frame| {
                matches!(
                    frame,
                    DataToBrain::Repeat { .. } | DataToBrain::RepeatSentOn { .. }
                )
            })
            .collect()
    }

    /// The box shown now, mounted as editor 9 on first use, at its latest source.
    fn field(&mut self) -> Source {
        if let Some(at) = self.at {
            return at;
        }
        let (at, _) = self.mount(9);
        self.at = Some(at);
        at
    }

    /// Types `words` into the box and presses Enter, settling nothing.
    fn press(&mut self, words: &str) {
        self.press_at(words, Instant::now());
    }

    /// [`Opened::press`] at `now`.
    fn press_at(&mut self, words: &str, now: Instant) {
        self.press_on(words, self.shell.seen_for_tests(), now);
    }

    /// [`Opened::press_at`] on a box that showed `seen`.
    fn press_on(&mut self, words: &str, seen: Seen, now: Instant) {
        let at = self.field();
        let source = Source {
            edits: at.edits + 1,
            ..at
        };
        self.at = Some(source);
        let words = words.into();
        self.ask_at(
            Input::Box(BoxInput::Press {
                source,
                words,
                seen,
            }),
            now,
        );
    }

    /// [`Opened::press`], then what the box was told; a clear is applied.
    fn send(&mut self, words: &str) -> Vec<BoxTold> {
        self.press(words);
        let told = self.box_told();
        if let [BoxTold::Clear { write, .. }] = told.as_slice() {
            let write = write.clone();
            self.at = Some(self.apply(&write));
        }
        told
    }

    /// The box's Not now, for the question shown now.
    fn not_now(&mut self) {
        let source = self.field();
        let offer = self.offer();
        self.ask(Input::Box(BoxInput::NotNow { source, offer }));
    }

    /// The box's Send and stop it, with `words` in its field, for the question shown now.
    fn confirm(&mut self, words: &str) {
        let source = self.field();
        let offer = self.offer();
        self.ask(Input::Box(BoxInput::Confirm {
            source,
            words: words.into(),
            offer,
        }));
    }

    /// Task 8's run 2 works, then a press of `words` asks.
    fn asked(&mut self, words: &str) {
        let _ = self.field();
        let _ = self
            .shell
            .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
        self.press(words);
        let (composer, told) = self.step();
        assert_eq!(
            composer.and_then(|c| c.asking).map(|a| a.task),
            Some(None),
            "the question is up, unnamed while no page names the run"
        );
        assert!(told.is_empty());
        assert_eq!(self.turns(), []);
    }
}

/// The words each clear says went.
fn cleared(told: &[BoxTold]) -> Vec<&str> {
    told.iter()
        .filter_map(|told| match told {
            BoxTold::Clear { sent, .. } => Some(sent.as_str()),
            _ => None,
        })
        .collect()
}

/// The refusals the box was told, its words kept.
fn kept(told: &[BoxTold]) -> Vec<Text> {
    told.iter()
        .filter_map(|told| match told {
            BoxTold::Kept { text, .. } => Some(*text),
            _ => None,
        })
        .collect()
}

#[test]
fn an_open_chat_shows_an_online_box_with_nothing_working() {
    let (mut link, _sent) = LinkHandle::recording();
    let _controls = link.record_controls();
    let (mut shell, _) = placed(link, Instant::now());
    shell.offer_typed_screen_for_tests(false);
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    shell.chat_settle(Instant::now());
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Composer(_)))),
        "no box is shown before a visit"
    );
    let _ = shell.native(
        NativeEvent::Chat(Visit::new(Host::Panel(1)), chat::Input::Enter),
        Instant::now(),
    );
    shell.chat_settle(Instant::now());
    let shown = shell.owed.drain(..).find_map(|owed| match owed {
        Owed::Next(Next::Composer(shown)) => Some(*shown),
        _ => None,
    });
    assert_eq!(
        shown,
        Some(Composer {
            online: true,
            working: false,
            stop: None,
            stops: false,
            asking: None,
            chip: kumo_checking(),
            slot: Some(kumo_box(&shell)),
            held: None,
            held_for: None,
            held_pictured: false,
            given_back: None,
            reply_notice: None,
            image: image_checking(),
            app: None,
            screen: None,
        })
    );
}

#[test]
fn a_box_entered_before_the_pair_opens_goes_online_as_it_connects_with_no_input() {
    let (mut link, _sent) = LinkHandle::recording();
    let _controls = link.record_controls();
    let (mut shell, _) = placed(link, Instant::now());
    open(&mut shell);
    active(&mut shell, 1);
    let _ = shell.native(
        NativeEvent::Chat(Visit::new(Host::Panel(1)), chat::Input::Enter),
        Instant::now(),
    );
    shell.chat_settle(Instant::now());
    let composers = |shell: &mut Shell| -> Vec<bool> {
        shell
            .owed
            .drain(..)
            .filter_map(|owed| match owed {
                Owed::Next(Next::Composer(shown)) => Some(shown.online),
                _ => None,
            })
            .collect()
    };
    assert_eq!(composers(&mut shell), [false]);
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    shell.chat_settle(Instant::now());
    assert_eq!(composers(&mut shell), [true], "the offline line clears");
}

#[cfg(windows)]
#[test]
fn sending_by_box_repeat_or_voice_returns_to_the_latest_message() {
    for send in [
        |chat: &mut Opened| assert_eq!(cleared(&chat.send("new")), ["new"]),
        |chat: &mut Opened| {
            chat.repeat();
            assert_eq!(chat.repeats().len(), 1);
        },
        |chat: &mut Opened| hold_tests::thinking_in_chat(&mut chat.shell),
    ] {
        let mut chat = chat_open();
        let _ = chat.field();
        chat.stored_words(PageEventKind::FailedUser, "An earlier message. ".repeat(90));
        crate::platform::chat_view::tests::assert_send_follows(chat.shell.chat.clone(), || {
            send(&mut chat);
        });
    }
}

#[test]
fn an_accepted_send_goes_once_and_tells_the_box_which_words_went() {
    let mut chat = chat_open();
    let told = chat.send("hello, café ✓");
    assert_eq!(cleared(&told), ["hello, café ✓"]);
    assert_eq!(
        chat.turns(),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(1)),
            text: "hello, café ✓".into(),
        }]
    );
}

#[test]
fn a_refused_send_keeps_the_words_and_carries_the_core_refusal() {
    let mut chat = chat_open();
    let long = "x".repeat(kumochi_protocol::frame::Pipe::Data.max_payload());
    assert_eq!(kept(&chat.send(&long)), [Text::TurnTooLong]);
    assert!(chat.send(" \n ").is_empty(), "a blank send changes nothing");
    assert_eq!(chat.turns(), []);
}

#[test]
fn offline_the_box_stays_and_a_send_goes_nowhere() {
    let mut chat = chat_open();
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let (composer, _) = chat.step();
    assert_eq!(composer.map(|c| c.online), Some(false));
    assert_eq!(kept(&chat.send("kept")), [Text::TurnOffline]);
    assert_eq!(chat.turns(), []);
}

#[test]
fn a_repeat_that_would_stop_a_task_asks_first_and_send_and_stop_it_sends_the_event() {
    let mut chat = chat_open();
    let _ = chat.field();
    chat.stored(PageEventKind::FailedUser);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    chat.repeat();
    let (composer, _) = chat.step();
    assert_eq!(composer.and_then(|c| c.asking).map(|a| a.task), Some(None));
    assert_eq!(chat.repeats(), []);
    chat.not_now();
    chat.step();
    chat.confirm("");
    assert_eq!(chat.repeats(), [], "Not now spends the press");

    chat.repeat();
    let (composer, _) = chat.step();
    assert!(
        composer.and_then(|c| c.asking).is_some(),
        "pressed again, it asks again"
    );
    chat.confirm("");
    chat.step();
    assert_eq!(
        chat.repeats(),
        [DataToBrain::Repeat {
            turn: 1,
            thread: ThreadId(1),
            event: EventId(1),
            how: RepeatHow::AskAgain,
            working: Some(TASK),
        }]
    );
}

/// A press answers only the question its buttons were rendered for: a stale Not now or Send and
/// stop it, queued before a newer question replaced it on the same visit, sends nothing and
/// leaves the newer one standing. The newer question is checked with another run of the same
/// task and with another task.
#[test]
fn a_stale_answer_to_an_earlier_question_sends_nothing() {
    for newer in [
        WorkingTask {
            thread: TASK.thread,
            run: RunId(TASK.run.0 + 1),
        },
        WorkingTask {
            thread: ThreadId(TASK.thread.0 + 1),
            run: RunId(TASK.run.0 + 1),
        },
    ] {
        let mut chat = chat_open();
        let _ = chat.field();
        chat.stored(PageEventKind::FailedUser);
        let _ = chat
            .shell
            .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
        // A: a normal send's question.
        chat.press("draft");
        chat.step();
        let stale = chat.offer().expect("A asked");
        // B: the repeat's question replaces it on the same visit.
        let _ = chat
            .shell
            .apply(run_state(newer.thread.0, newer.run.0, Phase::Thinking));
        chat.repeat();
        chat.step();
        let fresh = chat.offer().expect("B asked");
        assert_ne!(stale, fresh);
        // A's old Not now and Send and stop it answer nothing.
        let source = chat.field();
        chat.ask(Input::Box(BoxInput::NotNow {
            source,
            offer: Some(stale),
        }));
        chat.step();
        assert!(chat.shell.asking(), "B stays after A's Not now");
        chat.ask(Input::Box(BoxInput::Confirm {
            source,
            words: "draft".into(),
            offer: Some(stale),
        }));
        chat.step();
        // A's old answers send nothing at all: no turn, no repeat.
        let sent: Vec<DataToBrain> = std::iter::from_fn(|| chat.sent.try_recv().ok()).collect();
        assert_eq!(sent, [], "A's Send and stop it sends nothing");
        assert!(chat.shell.asking(), "B stays after A's Send and stop it");
        // B's own answer goes, naming the task it stops.
        chat.confirm("");
        chat.step();
        assert_eq!(
            chat.repeats(),
            [DataToBrain::Repeat {
                turn: 1,
                thread: ThreadId(1),
                event: EventId(1),
                how: RepeatHow::AskAgain,
                working: Some(newer),
            }]
        );
    }
}

#[test]
fn a_refused_repeat_leaves_the_box_free_for_the_next_draft() {
    let mut chat = chat_open();
    let _ = chat.field();
    chat.stored(PageEventKind::FailedUser);
    chat.repeat();
    drop(chat.step());
    let _ = chat.shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(1)),
        reason: None,
    });
    drop(chat.step());
    chat.press("draft");
    assert_eq!(
        chat.turns().len(),
        1,
        "a refused repeat puts no empty unsent item in the slot"
    );
}

/// A send's question asked about the box's words, so an edit closes it and stops nothing; a
/// repeat's and a Carry on's ask about a stopped conversation, so typing leaves them open and a
/// repeat still goes on Send and stop it. Mutation: close any question on `Edited`.
#[test]
fn editing_the_box_closes_a_sends_question_and_leaves_a_repeat_or_carry_on_open() {
    let mut chat = chat_open();
    chat.asked("my words");
    chat.ask(Input::Edited);
    let (composer, told) = chat.step();
    assert_eq!(composer.map(|c| c.asking), Some(None));
    assert!(told.is_empty());
    assert_eq!(chat.turns(), []);
    chat.confirm("my words");
    assert_eq!(chat.turns(), [], "an answer after the edit is spent");

    let mut chat = chat_open();
    let _ = chat.field();
    chat.stored(PageEventKind::FailedUser);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    chat.repeat();
    chat.step();
    chat.ask(Input::Edited);
    chat.confirm("");
    chat.step();
    assert_eq!(
        chat.repeats().len(),
        1,
        "a repeat's question stays and its press goes"
    );

    let mut chat = chat_open();
    let _ = chat.field();
    chat.noted();
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    chat.carry_on();
    chat.ask(Input::Edited);
    chat.confirm("");
    chat.step();
    assert_eq!(
        chat.turns().len(),
        1,
        "a Carry on's question stays and its answer goes"
    );
}

#[test]
fn not_now_closes_the_question_and_stops_nothing() {
    let mut chat = chat_open();
    chat.asked("my words");
    let asked_at = chat.field();
    chat.press("again");
    assert!(
        chat.step().1.is_empty(),
        "a send while the question is up waits for it"
    );
    chat.at = Some(asked_at);
    chat.not_now();
    let (composer, told) = chat.step();
    assert_eq!(composer.map(|c| c.asking), Some(None));
    assert!(told.is_empty());
    assert_eq!(chat.turns(), []);
    assert_eq!(controls_of(&chat.controls), []);
    chat.confirm("my words");
    assert_eq!(chat.turns(), [], "an answer after Not now is spent");
}

#[test]
fn the_question_closes_with_nothing_stopped_when_the_task_ends_first() {
    let mut chat = chat_open();
    chat.asked("my words");
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Done));
    let (composer, told) = chat.step();
    assert_eq!(composer.map(|c| c.asking), Some(None));
    assert!(told.is_empty());
    chat.confirm("my words");
    assert!(chat.step().1.is_empty());
    assert_eq!(chat.turns(), []);
    assert_eq!(controls_of(&chat.controls), []);
}

#[test]
fn leaving_the_chat_tab_closes_the_question() {
    let mut chat = chat_open();
    chat.asked("my words");
    let _ = chat.shell.native(
        NativeEvent::Chat(chat.visit.clone(), chat::Input::Leave),
        Instant::now(),
    );
    chat.step();
    let back = Visit::new(Host::Panel(1));
    let _ = chat.shell.native(
        NativeEvent::Chat(back.clone(), chat::Input::Enter),
        Instant::now(),
    );
    let (composer, _) = chat.step();
    assert_eq!(composer.and_then(|c| c.asking), None);
    chat.visit = back;
    chat.confirm("my words");
    assert_eq!(chat.turns(), []);
}

#[test]
fn send_and_stop_it_sends_the_words_and_names_only_the_task_asked_about() {
    let mut chat = chat_open();
    chat.asked("my words");
    chat.confirm("my words");
    let (composer, told) = chat.step();
    assert_eq!(composer.map(|c| c.asking), Some(None));
    assert!(
        matches!(told.as_slice(), [Told::Box(BoxTold::Clear { sent, .. })] if sent == "my words"),
        "{told:?}"
    );
    assert_eq!(
        chat.turns(),
        [DataToBrain::ReplaceTask {
            turn: 1,
            target: Some(ThreadId(1)),
            working: TASK,
            text: "my words".into(),
        }]
    );
}

#[test]
fn an_answer_with_edited_words_sends_nothing_and_keeps_them() {
    let mut chat = chat_open();
    chat.asked("my words");
    chat.confirm("my words, edited");
    assert_eq!(kept(&chat.box_told()), [Text::TurnBusy]);
    assert_eq!(chat.turns(), []);
}

#[test]
fn a_replacement_the_brain_refuses_gives_its_words_back() {
    let mut chat = chat_open();
    chat.asked("my words");
    chat.confirm("my words");
    let told = chat.box_told();
    let [BoxTold::Clear { write, .. }] = told.as_slice() else {
        panic!("the replacement went: {told:?}");
    };
    let write = write.clone();
    let cleared = chat.apply(&write);
    let _ = chat.shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(1)),
        reason: None,
    });
    let told = chat.box_told();
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("the words come back once: {told:?}");
    };
    assert_eq!(write.words.as_str(), "my words");
    assert_eq!(
        write.if_at,
        Some(cleared),
        "to Kumo's box, typed on the Chat tab"
    );
}

#[test]
fn stop_stops_the_moving_run_and_the_box_shows_it_working_until_then() {
    let mut chat = chat_open();
    chat.ask(chat.shell.stop_for_tests());
    assert_eq!(controls_of(&chat.controls), [], "nothing works yet");
    let _ = chat.shell.apply(run_state(1, 5, Phase::Answering));
    let (composer, _) = chat.step();
    assert_eq!(composer.map(|c| c.working), Some(true));
    chat.ask(chat.shell.stop_for_tests());
    assert!(matches!(
        controls_of(&chat.controls).as_slice(),
        [ControlToBrain::Stop { run: RunId(5), .. }]
    ));
    let (composer, told) = chat.step();
    assert_eq!(composer.map(|c| c.working), Some(false));
    assert!(told.is_empty(), "the box keeps what was written");
}

#[test]
fn a_stale_visit_asks_nothing() {
    let mut chat = chat_open();
    let _ = chat.field();
    chat.visit = Visit::new(Host::Panel(1));
    chat.press("hello");
    assert!(chat.step().1.is_empty());
    assert_eq!(chat.turns(), []);
}

#[test]
fn esc_closes_the_question_first_and_stops_only_on_the_next_press() {
    let mut chat = chat_open();
    chat.asked("my words");
    assert_eq!(
        typed(&mut chat.shell, [TypingEvent::Escape(1)]),
        Vec::<String>::new()
    );
    assert_eq!(
        controls_of(&chat.controls),
        [],
        "the question's task keeps working"
    );
    let (composer, told) = chat.step();
    assert_eq!(composer.map(|c| c.asking), Some(None));
    assert!(told.is_empty(), "the words stay");
    chat.confirm("my words");
    assert_eq!(chat.turns(), [], "the closed question can't be answered");
    assert_eq!(
        typed(&mut chat.shell, [TypingEvent::Escape(1)]),
        Vec::<String>::new()
    );
    assert!(matches!(
        controls_of(&chat.controls).as_slice(),
        [ControlToBrain::Stop { run: RunId(2), .. }]
    ));
}

#[test]
fn another_tasks_run_keeps_send_so_a_send_can_ask() {
    let mut chat = chat_open();
    chat.shell.offer_typed_screen_for_tests(false);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    let (composer, _) = chat.step();
    assert_eq!(
        composer,
        Some(Composer {
            online: true,
            working: false,
            stop: None,
            stops: true,
            asking: None,
            chip: kumo_checking(),
            slot: Some(kumo_box(&chat.shell)),
            held: None,
            held_for: None,
            held_pictured: false,
            given_back: None,
            reply_notice: None,
            image: image_checking(),
            app: None,
            screen: None,
        }),
        "the box still shows Send, and Esc would stop the task"
    );
}

#[test]
fn esc_before_a_sent_turns_run_starts_stops_that_run_when_it_arrives() {
    let mut chat = chat_open();
    let _ = chat.field();
    chat.press("hello");
    let (composer, told) = chat.step();
    assert!(
        matches!(told.as_slice(), [Told::Box(BoxTold::Clear { sent, .. })] if sent == "hello"),
        "{told:?}"
    );
    assert_eq!(composer.map(|c| c.working), Some(true));
    assert_eq!(chat.turns().len(), 1);
    assert_eq!(
        typed(&mut chat.shell, [TypingEvent::Escape(1)]),
        Vec::<String>::new()
    );
    assert_eq!(controls_of(&chat.controls), [], "no run to stop yet");
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(1),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    chat.step();
    assert!(matches!(
        controls_of(&chat.controls).as_slice(),
        [ControlToBrain::Stop { run: RunId(5), .. }]
    ));
}

#[test]
fn what_the_box_is_told_never_prints_its_words() {
    const MARK: &str = "sentinel-7f3a";
    let carried = [Next::Composer(Box::new(Composer {
        online: true,
        working: false,
        stop: None,
        stops: false,
        asking: Some(Asking {
            task: Some(MARK.into()),
            offer: None,
        }),
        chip: ChipShown::default(),
        slot: None,
        held: None,
        held_for: None,
        held_pictured: false,
        given_back: None,
        reply_notice: None,
        image: None,
        app: Some(kumochi_protocol::message::AppName::new(MARK).expect("a name")),
        screen: None,
    }))];
    for next in carried {
        let shown = format!("{next:?}");
        assert!(!shown.contains(MARK), "{shown}");
        assert!(
            !shown
                .as_bytes()
                .windows(MARK.len())
                .any(|w| w == MARK.as_bytes())
        );
    }
}

#[test]
fn the_draw_fixture_asks_once_its_pair_admits_turns() {
    let (link, sent) = LinkHandle::recording();
    let (mut shell, _) = placed(link, Instant::now());
    shell.fixture = Some("Draw the timing fixture.");
    let typed = |sent: &Receiver<DataToBrain>| -> Vec<DataToBrain> {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { .. }))
            .collect()
    };
    let _ = shell.apply(LinkEvent::State(LinkState::Connecting));
    assert_eq!(typed(&sent), [], "no session, no question");
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(1)),
            text: "Draw the timing fixture.".into(),
        }]
    );
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    assert_eq!(typed(&sent), [], "asked once");
    for phase in [Phase::Thinking, Phase::Done] {
        let _ = shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RunId(5),
            thread: ThreadId(1),
            phase,
            error: None,
            origin: Some(RunOrigin::Typed { turn: 1 }),
        });
    }
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    assert_eq!(typed(&sent), [], "asked once, even once its run has ended");
}

#[test]
fn the_draw_fixture_waits_for_the_answer_to_the_replays_model() {
    let (mut link, sent) = LinkHandle::recording();
    let controls = link.record_controls();
    let (mut shell, _) = placed(link, Instant::now());
    shell.fixture = Some("Draw the timing fixture.");
    shell.replay = Some(kumochi_protocol::message::ModelChoice {
        model: kumochi_protocol::message::ModelSlug::new("draw-replay").expect("slug"),
        effort: kumochi_protocol::message::Effort::Low,
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
    });
    let typed = |sent: &Receiver<DataToBrain>| -> Vec<DataToBrain> {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { .. }))
            .collect()
    };
    let answered = |generation| {
        let mut event = settings_at(generation, DockPosition::Center);
        if let LinkEvent::Settings { answer, .. } = &mut event {
            *answer = true;
        }
        event
    };
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    assert_eq!(
        typed(&sent),
        [],
        "turns are admitted, but the model is in flight"
    );
    assert_eq!(controls.len(), 1, "the model was sent");
    let _ = shell.apply(answered(2));
    assert_eq!(typed(&sent), [], "another pair's answer isn't this one's");
    let _ = shell.apply(answered(1));
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(1)),
            text: "Draw the timing fixture.".into(),
        }],
        "the answer asks it"
    );
}

#[test]
fn a_drawing_shell_asks_the_draw_fixture_only_once_its_stage_is_warmed_or_stopped() {
    for (report, why) in [
        (StageReport::Warmed, "the warm's report asks it"),
        (
            StageReport::Stopped {
                host: None,
                gone: true,
            },
            "a stopped stage has no warm left to wait for",
        ),
    ] {
        asks_the_draw_fixture_after(report, why);
    }
}

#[test]
fn a_narrated_draw_fixture_waits_for_this_pairs_spoken_replies() {
    use kumochi_protocol::message::{PartState, VoiceView};

    let (link, sent) = LinkHandle::recording();
    let (painter, stage) = stage::painter();
    let now = Instant::now();
    let dir = crate::scratch::dir("draw-voice-wait");
    let onsets = dir.join("onsets");
    let drawings = Drawings::new(staged(), painter, Box::new(|_| {}), system_dark)
        .narrated(std::fs::File::create_new(onsets).unwrap());
    let mut shell = Shell::drawing(link, drawings);
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    let place = shell.settings(Position::Center, now).expect("asked");
    assert!(shell.native(answered(&place), now).is_none(), "placed");
    shell.fixture = Some("Draw the timing fixture.");
    let asked = |sent: &Receiver<DataToBrain>| {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { .. }))
            .count()
    };
    let voice = |generation, spoken_replies| LinkEvent::Voice {
        generation,
        view: VoiceView {
            speech_input: PartState::Ready,
            spoken_replies,
            multilingual: None,
            gpu: None,
        },
    };
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    shell.stage(stage.report(StageReport::Warmed));
    assert_eq!(asked(&sent), 0, "warm, but no word of the voice yet");
    let _ = shell.apply(voice(1, PartState::NotInstalled));
    assert_eq!(asked(&sent), 0, "its first sentence would go unspoken");
    let _ = shell.apply(voice(2, PartState::Ready));
    assert_eq!(asked(&sent), 0, "another pair's voice isn't this one's");
    let _ = shell.apply(voice(1, PartState::Ready));
    assert_eq!(asked(&sent), 1);
}

fn asks_the_draw_fixture_after(report: StageReport, why: &str) {
    let (link, sent) = LinkHandle::recording();
    let (painter, stage) = stage::painter();
    let now = Instant::now();
    let mut shell = Shell::drawing(
        link,
        Drawings::new(staged(), painter, Box::new(|_| {}), system_dark),
    );
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    let place = shell.settings(Position::Center, now).expect("asked");
    assert!(shell.native(answered(&place), now).is_none(), "placed");
    shell.fixture = Some("Draw the timing fixture.");
    let typed = |sent: &Receiver<DataToBrain>| -> Vec<DataToBrain> {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { .. }))
            .collect()
    };
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    assert_eq!(
        (typed(&sent), stage.warm()),
        (vec![], true),
        "turns are admitted and the question woke the stage, but the device isn't made"
    );
    shell.stage(stage.report(report));
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(1)),
            text: "Draw the timing fixture.".into(),
        }],
        "{why}"
    );
}

#[test]
fn the_box_ends_in_the_talk_keys_until_it_holds_words_and_in_stop_while_it_works() {
    let idle = Composer::default();
    let working = Composer {
        working: true,
        ..Composer::default()
    };
    assert_eq!(
        [
            idle.trailing(""),
            idle.trailing(" \n "),
            idle.trailing("hi"),
            working.trailing(""),
            working.trailing("hi"),
        ],
        [
            Trailing::Keys,
            Trailing::Keys,
            Trailing::Send,
            Trailing::Stop,
            Trailing::Stop
        ]
    );
}

mod picker {
    use kumochi_protocol::message::{
        AccountOp, AccountView, ChoiceRead, ChoiceRev,
        ConnectionKind::{self, AnthropicKey, ChatGpt, ClaudeCode},
        ControlToShell, DataToShell,
        Effort::{self, High, Low, Medium},
        EffortSet, ErrorKey, ModelChoice, ModelInfo, ModelName, ModelSlug, NoticeRevision,
        PlanState, SavedChoice, ScreenHolds, ScreenRecipient, SettingsOp, ThreadOp,
    };
    use kumochi_shell_core::attach::{self, AttachId};
    use kumochi_shell_core::custody::{Reader, Reminder};
    use kumochi_shell_core::picker::{Click, DefaultEntry, Key};
    use kumochi_shell_core::presence::typing::ScreenCheck;
    use kumochi_shell_core::runs::MODEL_WRITE_TIME;
    use kumochi_shell_core::threads::chat::{Answer, Row};

    use super::*;
    use crate::platform::shell::chat::attach::{AttachInput, Chip, FilePicked, SealImage};
    use crate::platform::shell::chat::pick::{ModelRow, PickInput};

    fn choice(slug: &str, effort: Effort, connection: ConnectionKind) -> ModelChoice {
        ModelChoice {
            model: ModelSlug::new(slug).expect("slug"),
            effort,
            connection,
        }
    }

    /// A catalog whose every model takes an image.
    fn catalog(connection: ConnectionKind, models: &[(&str, &str, &[Effort])]) -> LinkEvent {
        let slugs: Vec<_> = models.iter().map(|(slug, ..)| *slug).collect();
        catalog_seeing(connection, models, Some(&slugs))
    }

    /// A catalog that says only `images` take one, or doesn't say.
    fn catalog_seeing(
        connection: ConnectionKind,
        models: &[(&str, &str, &[Effort])],
        images: Option<&[&str]>,
    ) -> LinkEvent {
        let slug = |slug: &&str| ModelSlug::new(slug).expect("slug");
        LinkEvent::Data {
            generation: 1,
            message: DataToShell::Models {
                connection,
                images: images.map(|slugs| slugs.iter().map(slug).collect()),
                models: models
                    .iter()
                    .map(|(slug, name, levels)| ModelInfo {
                        slug: ModelSlug::new(slug).expect("slug"),
                        display_name: ModelName::new(name).expect("name"),
                        supported_efforts: EffortSet::new(levels.iter().copied()),
                    })
                    .collect(),
            },
            bytes: 20,
        }
    }

    fn row(place: usize, name: &str) -> ModelRow {
        ModelRow {
            place,
            name: name.into(),
            picked: false,
        }
    }

    fn picked(place: usize, name: &str) -> ModelRow {
        ModelRow {
            picked: true,
            ..row(place, name)
        }
    }

    /// Pair 1's settings with `default` saved.
    fn defaulting(default: ModelChoice) -> LinkEvent {
        let LinkEvent::Settings {
            generation,
            mut view,
            answer,
        } = settings_at(1, DockPosition::Center)
        else {
            unreachable!("settings_at gives settings");
        };
        view.default_model = Some(default);
        LinkEvent::Settings {
            generation,
            view,
            answer,
        }
    }

    /// Kumo's chat open with `default` saved, both catalogs held, and Kumo read as following it.
    fn offered(default: ModelChoice) -> Opened {
        offered_to(default, SavedChoice::Inherit)
    }

    /// Kumo's chat open with `default` saved, both catalogs held, and Kumo's choice read as `kumo`.
    fn offered_to(default: ModelChoice, kumo: SavedChoice) -> Opened {
        offer_in(chat_open(), default, kumo)
    }

    fn offer_in(mut opened: Opened, default: ModelChoice, kumo: SavedChoice) -> Opened {
        let _ = opened.shell.apply(defaulting(default));
        let _ = opened.shell.apply(catalog(
            ChatGpt,
            &[
                ("gpt-a", "Luna", &[Low, Medium, High]),
                ("gpt-b", "Terra", &[Low, High]),
            ],
        ));
        let _ = opened
            .shell
            .apply(catalog(ClaudeCode, &[("opus", "Opus", &[Medium, High])]));
        opened.shell.read_answered(1, found(kumo, 0));
        let _ = opened.shell.apply(LinkEvent::Account {
            generation: 1,
            view: AccountView::SignedIn {
                email: None,
                plan: PlanState::Enabled,
                recovery: None,
            },
        });
        opened
    }

    #[test]
    fn carry_on_does_not_ask_for_the_borrowed_tasks_screen_offer() {
        use kumochi_protocol::message::{ScreenOff, ScreenRecipient};

        let kumo = choice("opus", High, ClaudeCode);
        let mut opened = offered_to(
            choice("gpt-a", High, ChatGpt),
            SavedChoice::Chosen(kumo.clone()),
        );
        let _ = opened.field();
        opened.noted();
        let _ = opened
            .shell
            .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
        assert!(opened.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
        let ask_main = ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
            connection: ClaudeCode,
            slug: kumo.model.clone(),
        }));
        assert_eq!(
            controls_of(&opened.controls),
            std::slice::from_ref(&ask_main)
        );

        let (composer, _) = opened.carry_on();
        assert!(composer.and_then(|c| c.asking).is_some());
        assert_eq!(opened.target(), Target::Task(STOPPED.0));
        assert_eq!(kumo_box(&opened.shell).0, SlotKey::Kumo);
        assert_eq!(
            controls_of(&opened.controls),
            [ControlToBrain::ReadModel {
                request: 2,
                thread: STOPPED.0,
            }]
        );
        opened.shell.read_answered(
            2,
            found(SavedChoice::Chosen(choice("gpt-b", High, ChatGpt)), 1),
        );
        let _ = opened.shell.apply(LinkEvent::ScreenOfferAnswered {
            generation: 1,
            state: ScreenHolds::Off(ScreenOff::ModelCantSee),
        });
        drop(opened.step());
        assert_eq!(controls_of(&opened.controls), [], "no ask on the loan");

        opened.not_now();
        drop(opened.step());
        assert_eq!(opened.target(), Target::Kumo);
        opened
            .shell
            .read_answered(3, found(SavedChoice::Chosen(kumo), 0));
        drop(opened.step());
        assert_eq!(
            controls_of(&opened.controls)
                .into_iter()
                .filter(|message| matches!(message, ControlToBrain::ScreenOfferFor(_)))
                .collect::<Vec<_>>(),
            [ask_main]
        );
        assert_eq!(opened.turns(), []);
    }

    /// Drawings and an input counter in place, as a shell that can show a hold the screen has.
    /// Keep what it returns: it is the drawings' stage.
    fn screen_wired(opened: &mut Opened) -> impl Sized + use<> {
        let (painter, stage) = stage::painter();
        let mut drawings = Drawings::new(staged(), painter, Box::new(|_| {}), system_dark);
        drawings.cursor = Box::new(|| None);
        drawings.primary = || None;
        opened.shell.scenes = Scenes::Drawn(Box::new(drawings));
        opened.shell.counter = Some(|| 1);
        opened.shell.voice_models.speech_input = true;
        opened.shell.watch_failed = false;
        stage
    }

    fn takes_pictures(slug: &str, name: &str, connection: ConnectionKind) -> ScreenHolds {
        ScreenHolds::On {
            model: ModelName::new(name).expect("name"),
            connection,
            slug: ModelSlug::new(slug).expect("slug"),
            revision: NoticeRevision::FIRST,
        }
    }

    /// The brain's word on the default model's pictures, settled as the pump does.
    fn default_pictures(opened: &mut Opened, state: ScreenHolds) {
        let _ = opened.shell.apply(LinkEvent::ScreenHolds {
            generation: 1,
            state,
        });
        settle(&mut opened.shell, &mut drop, &mut drop);
    }

    /// [`history_to`] one stored event.
    fn history_read(opened: &mut Opened, thread: ThreadId) {
        history_to(opened, thread, 1);
    }

    /// Answers every read `thread`'s history owes, at least one, with events up to `newest`.
    fn history_to(opened: &mut Opened, thread: ThreadId, newest: u64) {
        let mut answered = false;
        loop {
            settle(&mut opened.shell, &mut drop, &mut drop);
            let read = std::iter::from_fn(|| opened.sent.try_recv().ok()).find_map(|frame| {
                let DataToBrain::PageRequest { request, page } = frame else {
                    return None;
                };
                matches!(page, PageOf::Events { thread: read, .. } if read == thread)
                    .then_some(request)
            });
            let Some(request) = read else {
                break;
            };
            answered = true;
            let event = |id| PageEvent {
                id: EventId(id),
                created_ms: 0,
                run: None,
                kind: PageEventKind::TaskStopped {
                    thread: STOPPED.0,
                    run: STOPPED.1,
                },
                text: String::new(),
                cut: false,
                written: false,
            };
            let _ = opened.shell.apply(LinkEvent::Data {
                generation: 1,
                bytes: 40,
                message: DataToShell::Page {
                    request,
                    thread,
                    next: None,
                    events: (1..=newest).rev().map(event).collect(),
                },
            });
        }
        assert!(answered, "the history is read");
    }

    /// The line about screenshots in the conversation shown, and the model it names.
    fn screen_line(opened: &Opened) -> Option<(Text, String)> {
        use kumochi_shell_core::threads::chat::{Notice, RowKey};

        opened.shell.chat.read(|threads, rows, _| {
            let line = threads
                .visible_screen_note()
                .map(|note| (note.text, note.model.as_str().to_owned()));
            let rowed = (rows.rows().iter())
                .filter(|(key, _)| matches!(key, RowKey::Notice(Notice::Screen, _)))
                .count();
            assert_eq!(
                rowed,
                usize::from(line.is_some()),
                "the line has its one row"
            );
            line
        })
    }

    /// Switching the default to a model on the person's own server says a hold can't include the
    /// screen, and allowing that model screenshots says it could. Mutation: never call
    /// `Threads::screen_sees`.
    #[test]
    fn a_default_that_stops_or_starts_taking_pictures_says_so_once_in_the_chat() {
        use kumochi_protocol::message::ScreenOff;

        let local = ConnectionKind::LocalChat;
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let _stage = screen_wired(&mut opened);
        opened.noted();
        default_pictures(&mut opened, takes_pictures("gpt-a", "Luna", ChatGpt));
        assert_eq!(screen_line(&opened), None, "the first answer is no change");

        let _ = opened
            .shell
            .apply(catalog_seeing(local, &[("here", "Here", &[])], Some(&[])));
        let _ = opened.shell.apply(defaulting(choice("here", Low, local)));
        default_pictures(&mut opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
        history_read(&mut opened, ThreadId(1));
        let cant = Some((Text::ScreenNoteCant, "Here".into()));
        assert_eq!(screen_line(&opened), cant, "before the person allows it");
        for off in [
            ScreenOff::ModelCantSee,
            ScreenOff::NotReady,
            ScreenOff::TurnedOff,
        ] {
            default_pictures(&mut opened, ScreenHolds::Off(off));
            assert_eq!(screen_line(&opened), cant, "{off:?} changes nothing");
        }

        // The person allows it in Settings, which took chat's place, and comes back.
        let chat = |opened: &mut Opened, input| {
            let event = NativeEvent::Chat(opened.visit.clone(), input);
            let _ = opened.shell.native(event, Instant::now());
        };
        chat(&mut opened, chat::Input::Leave);
        default_pictures(&mut opened, takes_pictures("here", "Here", local));
        chat(&mut opened, chat::Input::Enter);
        history_read(&mut opened, ThreadId(1));
        assert_eq!(
            screen_line(&opened),
            Some((Text::ScreenNoteCan, "Here".into())),
            "once the person allowed it"
        );
    }

    /// The chat's line that a hold could send a screenshot waits while Screen Recording's row
    /// read off, and shows once it reads on. Mutation: say it by the model and the setting alone.
    #[test]
    fn the_could_send_line_waits_while_screen_recording_reads_off() {
        use kumochi_protocol::message::ScreenOff;
        use kumochi_shell_core::grants::{Access, Effect, Grant, Grants, Offer, Seen};

        use crate::platform::GrantReport;

        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let _stage = screen_wired(&mut opened);
        opened.noted();
        opened.shell.grants = Grants::new(&[Grant::Screen]);
        let reads = |opened: &mut Opened, access| {
            let [Effect::Read(_, read)] = opened.shell.grants.refresh(&[Grant::Screen])[..] else {
                panic!("one read");
            };
            let offer = Offer::Prompt;
            let seen = Some(Seen { access, offer });
            (opened.shell).grant_told(GrantReport::Read(Grant::Screen, read, seen));
            settle(&mut opened.shell, &mut drop, &mut drop);
        };
        let local = ConnectionKind::LocalChat;
        default_pictures(&mut opened, takes_pictures("gpt-a", "Luna", ChatGpt));
        let _ = opened
            .shell
            .apply(catalog_seeing(local, &[("here", "Here", &[])], Some(&[])));
        let _ = opened.shell.apply(defaulting(choice("here", Low, local)));
        default_pictures(&mut opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
        history_read(&mut opened, ThreadId(1));
        let cant = Some((Text::ScreenNoteCant, "Here".into()));
        assert_eq!(screen_line(&opened), cant);
        let revisit = |opened: &mut Opened| {
            for input in [chat::Input::Leave, chat::Input::Enter] {
                let event = NativeEvent::Chat(opened.visit.clone(), input);
                let _ = opened.shell.native(event, Instant::now());
            }
            history_read(opened, ThreadId(1));
        };
        reads(&mut opened, Access::Off);
        default_pictures(&mut opened, takes_pictures("here", "Here", local));
        assert_eq!(screen_line(&opened), cant, "no hold could send one");
        reads(&mut opened, Access::On);
        revisit(&mut opened);
        let can = Some((Text::ScreenNoteCan, "Here".into()));
        assert_eq!(screen_line(&opened), can, "allowing it says so");
    }

    /// Moving to a task whose own model can't see and back is no change of the default. Mutation:
    /// follow an `own` target's answer too.
    #[test]
    fn a_tasks_own_model_says_nothing_about_the_default() {
        use kumochi_protocol::message::ScreenOff;

        let task = ThreadId(9);
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let _stage = screen_wired(&mut opened);
        opened.noted();
        default_pictures(&mut opened, takes_pictures("gpt-a", "Luna", ChatGpt));
        let answered = |opened: &mut Opened, state| {
            settle(&mut opened.shell, &mut drop, &mut drop);
            let _ = opened.shell.apply(LinkEvent::ScreenOfferAnswered {
                generation: 1,
                state,
            });
            settle(&mut opened.shell, &mut drop, &mut drop);
        };

        assert!(opened.shell.chat.runs_mut().select_thread(Some(task)));
        settle(&mut opened.shell, &mut drop, &mut drop);
        let own = SavedChoice::Chosen(choice("opus", High, ClaudeCode));
        answer_selected_model(&mut opened, task, found(own, 1));
        answered(&mut opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
        {
            let runs = opened.shell.chat.runs();
            assert!(
                matches!(
                    runs.screen_notice(runs.screen_target(&opened.shell.prefs)),
                    kumochi_shell_core::runs::ScreenNotice::ModelCantSee(_)
                ),
                "the task's own model was answered for"
            );
        }

        opened.shell.chat.runs_mut().back_to_kumo();
        settle(&mut opened.shell, &mut drop, &mut drop);
        answer_selected_model(&mut opened, ThreadId(1), found(SavedChoice::Inherit, 0));
        answered(&mut opened, takes_pictures("gpt-a", "Luna", ChatGpt));
        assert_eq!(screen_line(&opened), None, "the default never stopped");
        default_pictures(&mut opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
        answered(&mut opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
        history_read(&mut opened, ThreadId(1));
        assert_eq!(
            screen_line(&opened),
            Some((Text::ScreenNoteCant, "Luna".into())),
            "its own change still says so"
        );
    }

    /// A task that follows the default gets the line while it is the one open, and Kumo's chat
    /// doesn't. Mutation: tell only Kumo's conversation.
    #[test]
    fn an_open_task_that_follows_the_default_gets_the_line() {
        use kumochi_protocol::message::ScreenOff;

        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let _stage = screen_wired(&mut opened);
        opened.noted();
        default_pictures(&mut opened, takes_pictures("gpt-a", "Luna", ChatGpt));
        let tasks = Visit::new(Host::Panel(1));
        for input in [
            chat::TasksInput::Enter(String::new()),
            chat::TasksInput::Open(Open::Task(STOPPED.0)),
        ] {
            let _ = opened
                .shell
                .native(NativeEvent::Tasks(tasks.clone(), input), Instant::now());
        }
        settle(&mut opened.shell, &mut drop, &mut drop);
        answer_selected_model(&mut opened, STOPPED.0, found(SavedChoice::Inherit, 0));
        history_read(&mut opened, STOPPED.0);
        assert_eq!(screen_line(&opened), None);

        default_pictures(&mut opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
        history_read(&mut opened, STOPPED.0);
        assert_eq!(
            screen_line(&opened),
            Some((Text::ScreenNoteCant, "Luna".into()))
        );
        let _ = opened.shell.native(
            NativeEvent::Tasks(tasks, chat::TasksInput::Leave),
            Instant::now(),
        );
        settle(&mut opened.shell, &mut drop, &mut drop);
        assert_eq!(opened.target(), Target::Kumo);
        assert_eq!(
            screen_line(&opened),
            None,
            "Kumo's chat wasn't the one open"
        );
    }

    /// A shell that can't show a hold the screen, from the start, in a build that can't hear, or
    /// since it lost its screen watch or its keys for good, never says a hold could. Once it can
    /// again, the change is still said.
    /// Mutations: drop the `screen_hold_lasts` check; leave the check out of `screen_stamp`.
    #[test]
    fn a_shell_that_cannot_take_the_screen_leaves_no_line_about_it() {
        use kumochi_protocol::message::ScreenOff;

        use crate::platform::shell::keys::{KeysLoss, KeysState};

        type Break = fn(&mut Shell);
        let breaks: [(Break, Break); 4] = [
            (
                |shell| shell.counter = None,
                |shell| shell.counter = Some(|| 1),
            ),
            (
                |shell| shell.voice_models.speech_input = false,
                |shell| shell.voice_models.speech_input = true,
            ),
            (
                |shell| shell.watch_failed = true,
                |shell| shell.watch_failed = false,
            ),
            (
                |shell| {
                    let lost = NativeEvent::KeysLost(KeysLoss::Failed);
                    let _ = shell.native(lost, Instant::now());
                },
                |shell| shell.keys.state = KeysState::Armed,
            ),
        ];
        for (lose, find) in breaks {
            let mut opened = offered(choice("gpt-a", High, ChatGpt));
            let _stage = screen_wired(&mut opened);
            opened.noted();
            default_pictures(&mut opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
            lose(&mut opened.shell);
            default_pictures(&mut opened, takes_pictures("gpt-a", "Luna", ChatGpt));
            let sees = opened.shell.chat.read(|threads, _, _| threads.sees);
            assert_eq!(sees, Some(Text::ScreenNoteCant), "it still can't");
            find(&mut opened.shell);
            history_read(&mut opened, ThreadId(1));
            assert_eq!(
                screen_line(&opened),
                Some((Text::ScreenNoteCan, "Luna".into())),
                "it can again"
            );
        }
    }

    /// The local model's catalog, and it the default, which takes no pictures yet; then the person
    /// allows it.
    fn allowed_here(opened: &mut Opened) {
        use kumochi_protocol::message::ScreenOff;

        let local = ConnectionKind::LocalChat;
        let catalog = catalog_seeing(local, &[("here", "Here", &[])], Some(&[]));
        let _ = opened.shell.apply(catalog);
        let _ = opened.shell.apply(defaulting(choice("here", Low, local)));
        default_pictures(opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
        default_pictures(opened, takes_pictures("here", "Here", local));
    }

    /// Terra on `ChatGPT` becomes the default, which also takes pictures.
    fn terra(opened: &mut Opened) {
        let terra = choice("gpt-b", High, ChatGpt);
        let _ = opened.shell.apply(defaulting(terra));
        default_pictures(opened, takes_pictures("gpt-b", "Terra", ChatGpt));
    }

    /// The local model becomes the default again, no longer allowed pictures: no line names a model
    /// until its refusal.
    fn here_refuses(opened: &mut Opened) {
        use kumochi_protocol::message::ScreenOff;

        let local = ConnectionKind::LocalChat;
        let _ = opened.shell.apply(defaulting(choice("here", Low, local)));
        settle(&mut opened.shell, &mut drop, &mut drop);
        assert_eq!(screen_line(opened), None, "it hasn't answered yet");
        default_pictures(opened, ScreenHolds::Off(ScreenOff::ModelCantSee));
    }

    /// `thread` open and following the default, its history read: Kumo's chat, or else a task.
    fn following(thread: ThreadId) -> (Opened, Visit, impl Sized) {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let stage = screen_wired(&mut opened);
        opened.noted();
        default_pictures(&mut opened, takes_pictures("gpt-a", "Luna", ChatGpt));
        if thread == ThreadId(1) {
            let chat = opened.visit.clone();
            return (opened, chat, stage);
        }
        let tasks = Visit::new(Host::Panel(1));
        for input in [
            chat::TasksInput::Enter(String::new()),
            chat::TasksInput::Open(Open::Task(thread)),
        ] {
            let event = NativeEvent::Tasks(tasks.clone(), input);
            let _ = opened.shell.native(event, Instant::now());
        }
        settle(&mut opened.shell, &mut drop, &mut drop);
        answer_selected_model(&mut opened, thread, found(SavedChoice::Inherit, 0));
        history_read(&mut opened, thread);
        (opened, tasks, stage)
    }

    /// Allowing the model on the person's own server screenshots and then picking a `ChatGPT` model,
    /// in one visit to Settings: back in chat, after "Now on Terra", the line names Terra. So it
    /// does when the conversation stayed open and its history was still out. Turning sharing off
    /// meanwhile leaves none, and neither does a task that was left. Mutation: keep the first name
    /// of a waiting line.
    #[test]
    fn a_line_still_waiting_for_its_place_names_the_model_that_is_the_default_now() {
        use kumochi_protocol::message::ScreenOff;

        let kumo = ThreadId(1);
        for (thread, left, shares) in [kumo, STOPPED.0].into_iter().flat_map(|thread| {
            [(true, true), (true, false), (false, true), (false, false)]
                .map(|(left, shares)| (thread, left, shares))
        }) {
            let (mut opened, visit, _stage) = following(thread);
            let (leave, enter) = if thread == kumo {
                let of = |input| NativeEvent::Chat(visit.clone(), input);
                (of(chat::Input::Leave), of(chat::Input::Enter))
            } else {
                let of = |input| NativeEvent::Tasks(visit.clone(), input);
                let enter = chat::TasksInput::Enter(String::new());
                (of(chat::TasksInput::Leave), of(enter))
            };
            if left {
                let _ = opened.shell.native(leave, Instant::now());
            }
            allowed_here(&mut opened);
            terra(&mut opened);
            if !shares {
                default_pictures(&mut opened, ScreenHolds::Off(ScreenOff::TurnedOff));
            }
            let _ = opened.shell.apply(events_changed(thread));
            if left {
                let _ = opened.shell.native(enter, Instant::now());
            }
            history_to(&mut opened, thread, 2);
            let said = shares && (thread == kumo || !left);
            let line = said.then(|| (Text::ScreenNoteCan, "Terra".into()));
            let case = format!("{thread:?}, left {left}, shares {shares}");
            assert_eq!(screen_line(&opened), line, "{case}");
        }
    }

    /// With the conversation open meanwhile, Settings in the pop-out, the newest line moves to the
    /// new default, before its own answer comes too. One that then turns out to take no pictures
    /// says so, each time. Mutations: keep the name of a placed line; take a refusal after a line
    /// taken back for a repeat.
    #[test]
    fn the_newest_line_never_names_a_model_that_is_no_longer_the_default() {
        for thread in [ThreadId(1), STOPPED.0] {
            let (mut opened, _, _stage) = following(thread);
            allowed_here(&mut opened);
            history_read(&mut opened, thread);
            let here = Some((Text::ScreenNoteCan, "Here".into()));
            assert_eq!(screen_line(&opened), here, "{thread:?}");

            let picked = defaulting(choice("gpt-b", High, ChatGpt));
            let _ = opened.shell.apply(picked);
            settle(&mut opened.shell, &mut drop, &mut drop);
            assert_eq!(screen_line(&opened), None, "Terra hasn't answered yet");
            for round in 1..=2 {
                terra(&mut opened);
                history_read(&mut opened, thread);
                let now = Some((Text::ScreenNoteCan, "Terra".into()));
                assert_eq!(screen_line(&opened), now, "{thread:?}, round {round}");

                here_refuses(&mut opened);
                history_read(&mut opened, thread);
                let now = Some((Text::ScreenNoteCant, "Here".into()));
                assert_eq!(screen_line(&opened), now, "{thread:?}, round {round}");
            }
        }
    }

    /// A line taken back is still owed when the one that stands for it was never seen: Settings
    /// covers Kumo's chat, or its history is out, while two more models are picked. Mutation: let
    /// a line still waiting for its place settle what was owed.
    #[test]
    fn a_refusal_is_said_after_a_line_nobody_saw() {
        for left in [true, false] {
            let kumo = ThreadId(1);
            let (mut opened, visit, _stage) = following(kumo);
            allowed_here(&mut opened);
            history_read(&mut opened, kumo);
            let chat = |opened: &mut Opened, input| {
                if left {
                    let event = NativeEvent::Chat(visit.clone(), input);
                    let _ = opened.shell.native(event, Instant::now());
                }
            };
            chat(&mut opened, chat::Input::Leave);
            terra(&mut opened);
            here_refuses(&mut opened);
            chat(&mut opened, chat::Input::Enter);
            history_read(&mut opened, kumo);
            let line = Some((Text::ScreenNoteCant, "Here".into()));
            assert_eq!(screen_line(&opened), line, "left {left}");
        }
    }

    /// Switching to another model that takes pictures and straight back, before or after its answer,
    /// leaves one line, naming the model it came back to. Mutation: take a line back without saying
    /// it again.
    #[test]
    fn switching_to_another_model_and_straight_back_leaves_one_line() {
        for (thread, answers) in [ThreadId(1), STOPPED.0]
            .into_iter()
            .flat_map(|thread| [(thread, false), (thread, true)])
        {
            let (mut opened, _, _stage) = following(thread);
            allowed_here(&mut opened);
            history_read(&mut opened, thread);
            let here = Some((Text::ScreenNoteCan, "Here".into()));
            assert_eq!(screen_line(&opened), here, "{thread:?}");
            if answers {
                terra(&mut opened);
            } else {
                let terra = defaulting(choice("gpt-b", High, ChatGpt));
                let _ = opened.shell.apply(terra);
                settle(&mut opened.shell, &mut drop, &mut drop);
            }
            let local = ConnectionKind::LocalChat;
            let _ = opened.shell.apply(defaulting(choice("here", Low, local)));
            default_pictures(&mut opened, takes_pictures("here", "Here", local));
            history_read(&mut opened, thread);
            assert_eq!(screen_line(&opened), here, "{thread:?}, answered {answers}");
        }
    }

    /// A line with a message after it says what was true there: it keeps its name, and moving
    /// between two models that take pictures adds none, even when it took the place of another line.
    /// Mutations: rename or drop any line; leave a line owed once it has its place.
    #[test]
    fn a_line_with_a_message_after_it_keeps_its_name() {
        for (thread, replaced) in [ThreadId(1), STOPPED.0]
            .into_iter()
            .flat_map(|thread| [(thread, false), (thread, true)])
        {
            let (mut opened, _, _stage) = following(thread);
            allowed_here(&mut opened);
            history_read(&mut opened, thread);
            if replaced {
                terra(&mut opened);
                history_read(&mut opened, thread);
            }
            let _ = opened.shell.apply(events_changed(thread));
            history_to(&mut opened, thread, 2);
            if replaced {
                let local = ConnectionKind::LocalChat;
                let _ = opened.shell.apply(defaulting(choice("here", Low, local)));
                default_pictures(&mut opened, takes_pictures("here", "Here", local));
            } else {
                terra(&mut opened);
            }
            let name = if replaced { "Terra" } else { "Here" };
            let line = Some((Text::ScreenNoteCan, name.into()));
            assert_eq!(screen_line(&opened), line, "{thread:?}");
            opened.shell.chat.read(|threads, _, _| {
                let after = threads.visible_screen_note().and_then(|note| note.after);
                assert_eq!(after, Some(EventId(1)), "{thread:?}");
            });
        }
    }

    fn events_changed(thread: ThreadId) -> LinkEvent {
        LinkEvent::Data {
            generation: 1,
            bytes: 40,
            message: DataToShell::EventsChanged { thread },
        }
    }

    fn answer_selected_model(opened: &mut Opened, target: ThreadId, result: ChoiceRead) {
        let request = controls_of(&opened.controls)
            .into_iter()
            .find_map(|message| match message {
                ControlToBrain::ReadModel { request, thread } if thread == target => Some(request),
                _ => None,
            })
            .expect("the selected chat's model is read");
        opened.shell.read_answered(request, result);
    }

    #[test]
    fn returning_the_loan_updates_news_chip_before_offering_its_screen() {
        let now = Instant::now();
        let cuts = CutView::default();
        let mut opened = offer_in(
            chat_open_with(|link| Shell::with_chat(link, chat::Chat::default(), cuts.clone())),
            choice("gpt-a", High, ChatGpt),
            SavedChoice::Inherit,
        );
        let (painter, _stage) = stage::painter();
        let mut drawings = Drawings::new(staged(), painter, Box::new(|_| {}), system_dark);
        drawings.cursor = Box::new(|| None);
        drawings.primary = || None;
        opened.shell.scenes = Scenes::Drawn(Box::new(drawings));
        opened.shell.counter = Some(|| 1);
        opened.shell.watch_failed = false;
        let _ = opened
            .shell
            .native(NativeEvent::Display(Changed::default()), now);
        let offer = |shell: &Shell| cuts.at_down(1, shell.link.choice_revision()).1;
        let _ = opened.field();
        opened.noted();
        assert!(opened.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
        let tasks = Visit::new(Host::Panel(1));
        for input in [
            chat::TasksInput::Enter(String::new()),
            chat::TasksInput::Open(Open::New),
            chat::TasksInput::Leave,
        ] {
            let _ = opened
                .shell
                .native(NativeEvent::Tasks(tasks.clone(), input), now);
            settle(&mut opened.shell, &mut drop, &mut drop);
        }
        assert_eq!(opened.target(), Target::Kumo);
        answer_selected_model(&mut opened, ThreadId(1), found(SavedChoice::Inherit, 0));
        settle(&mut opened.shell, &mut drop, &mut drop);
        let _ = opened
            .shell
            .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
        let (composer, _) = opened.carry_on();
        assert!(composer.and_then(|c| c.asking).is_some());

        answer_selected_model(
            &mut opened,
            STOPPED.0,
            found(SavedChoice::Chosen(choice("gpt-b", High, ChatGpt)), 1),
        );
        let _ = opened.shell.apply(LinkEvent::ScreenHolds {
            generation: 1,
            state: ScreenHolds::On {
                model: ModelName::new("Luna").expect("name"),
                connection: ChatGpt,
                slug: ModelSlug::new("gpt-a").expect("slug"),
                revision: NoticeRevision::FIRST,
            },
        });
        let _ = opened.shell.native(
            NativeEvent::Tasks(tasks, chat::TasksInput::Enter(String::new())),
            now,
        );
        settle(&mut opened.shell, &mut drop, &mut drop);
        assert_eq!(opened.target(), Target::Task(STOPPED.0));
        assert_eq!(offer(&opened.shell), None, "a loan cannot take the screen");
        let lent_chip = opened.shell.composer_for_tests().expect("composer").chip;

        let _ = opened
            .shell
            .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Done));
        let mut shown = None;
        let choice = opened.shell.link.choice_revision();
        let mut before_chip = None;
        settle(&mut opened.shell, &mut drop, &mut |next| {
            if let Next::Composer(composer) = next {
                before_chip = Some(cuts.at_down(1, choice).1);
                shown = Some(composer);
            }
        });
        assert_eq!(opened.target(), Target::New);
        assert_eq!(
            shown.expect("the same settle posts the chip").chip.model,
            model("Luna", High)
        );
        assert_eq!(
            lent_chip,
            ChipShown {
                model: ModelShown::Checking,
                read_only: true,
                picker: None,
            }
        );
        assert_eq!(
            before_chip,
            Some(None),
            "no offer before the chip is posted"
        );
        assert_eq!(
            offer(&opened.shell).map(|offer| (offer.target.0, offer.revision)),
            Some((None, NoticeRevision::FIRST))
        );
    }

    fn sets(choice: ModelChoice) -> [ControlToBrain; 1] {
        [ControlToBrain::Settings(SettingsOp::SetDefaultModel(
            choice,
        ))]
    }

    fn key_only(anthropic: kumochi_protocol::message::KeyView) -> Opened {
        use kumochi_protocol::message::{ClaudeCodeView, ConnectionsView};

        let mut opened = chat_open();
        let _ = opened
            .shell
            .apply(defaulting(choice("sonnet", High, AnthropicKey)));
        opened
            .shell
            .read_answered(1, found(SavedChoice::Inherit, 0));
        let _ = opened.shell.apply(LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic,
                anthropic_revision: Some(1),
                claude_code: ClaudeCodeView::NotFound,
            },
        });
        opened
    }

    #[test]
    fn an_empty_key_catalog_offline_does_not_ask_for_another_model() {
        let mut opened = key_only(kumochi_protocol::message::KeyView::Unconfirmed);
        let _ = opened.shell.apply(catalog_seeing(AnthropicKey, &[], None));
        let shown = opened.step().0.unwrap().chip.model;
        assert_eq!(crate::ui::picker::chip_text(&shown), "Choose a model");
    }

    #[test]
    fn a_withdrawn_key_model_keeps_the_words_and_image_and_says_why() {
        let mut opened = key_only(kumochi_protocol::message::KeyView::Ready);
        let sonnet = || catalog(AnthropicKey, &[("sonnet", "Sonnet", &[High])]);
        let _ = opened.shell.apply(sonnet());
        let _ = opened.field();
        let to = ScreenRecipient {
            connection: AnthropicKey,
            slug: ModelSlug::new("sonnet").unwrap(),
        };
        opened
            .shell
            .attach_for_tests(SlotKey::Kumo, &to, Some(Ok(attach::sealed_for_tests())));
        assert_eq!(kumo_press(&mut opened), Press::Attached);

        let _ = opened.shell.apply(catalog(AnthropicKey, &[]));
        let shown = opened.step().0.unwrap().chip.model;
        assert_eq!(crate::ui::picker::chip_text(&shown), "Pick another");
        assert_eq!(
            kept(&opened.send("look")),
            [Text::ChatRepeatModelUnavailable]
        );
        assert_eq!(opened.turns(), []);
        let _ = opened.shell.apply(sonnet());
        assert_eq!(kumo_press(&mut opened), Press::Attached);
    }

    #[test]
    fn a_key_without_the_wanted_level_shows_provider_default_without_a_write() {
        let mut opened = offered(choice("sonnet", High, AnthropicKey));
        let _ = opened
            .shell
            .apply(catalog(AnthropicKey, &[("sonnet", "Sonnet", &[Low])]));
        let shown = opened.step().0.unwrap().chip.model;
        assert_eq!(
            crate::ui::picker::chip_text(&shown),
            "Sonnet · Provider default"
        );
        assert_eq!(controls_of(&opened.controls), []);
    }

    #[test]
    fn the_chip_opens_the_picker_and_each_pick_writes_kumos_default() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let composer = opened.step().0.expect("the catalogs name the chip");
        assert_eq!(
            composer.chip.model,
            ModelShown::Model {
                name: "Luna".into(),
                effort: Some(Text::EffortHigh)
            }
        );
        assert_eq!(composer.chip.picker, None);

        opened.ask(Input::Pick(PickInput::Open));
        let picker = opened.step().0.and_then(|c| c.chip.picker).expect("open");
        assert_eq!(
            picker.groups,
            [
                (ChatGpt, vec![picked(0, "Luna"), row(1, "Terra")]),
                (ClaudeCode, vec![row(2, "Opus")]),
            ]
        );
        assert_eq!(
            (picker.highlight, picker.levels, picker.level),
            (Some(0), vec![Low, Medium, High], Some(High))
        );
        assert_eq!(controls_of(&opened.controls), []);

        opened.ask(Input::Pick(PickInput::Model(2, Click::Single)));
        assert_eq!(
            controls_of(&opened.controls),
            sets(choice("opus", High, ClaudeCode))
        );
        let composer = opened.step().0.expect("the pick shows");
        assert_eq!(
            composer.chip.model,
            ModelShown::Model {
                name: "Opus".into(),
                effort: Some(Text::EffortHigh)
            }
        );
        assert_eq!(
            composer.chip.picker.map(|p| (p.levels, p.level)),
            Some((vec![Medium, High], Some(High))),
            "still open, on Opus's levels"
        );

        opened.ask(Input::Pick(PickInput::Level(Medium)));
        assert_eq!(
            controls_of(&opened.controls),
            sets(choice("opus", Medium, ClaudeCode))
        );
        let composer = opened.step().0.expect("closed");
        assert_eq!(composer.chip.picker, None);
        assert_eq!(
            composer.chip.model,
            ModelShown::Model {
                name: "Opus".into(),
                effort: Some(Text::EffortMedium)
            }
        );
    }

    #[test]
    fn a_withdrawn_default_asks_for_another_and_esc_writes_nothing() {
        let mut opened = offered(choice("gpt-old", Low, ChatGpt));
        let composer = opened.step().0.expect("named");
        assert_eq!(composer.chip.model, ModelShown::PickAnother);
        opened.ask(Input::Pick(PickInput::Open));
        let picker = opened.step().0.and_then(|c| c.chip.picker).expect("open");
        assert_eq!(
            (picker.highlight, picker.levels, picker.level),
            (None, Vec::new(), None)
        );
        opened.ask(Input::Pick(PickInput::Search("ter".into())));
        opened.ask(Input::Pick(PickInput::Key(Key::Escape)));
        assert_eq!(controls_of(&opened.controls), []);
        assert_eq!(opened.step().0.map(|c| c.chip.picker), Some(None));
        opened.ask(Input::Pick(PickInput::Level(Low)));
        assert_eq!(
            controls_of(&opened.controls),
            [],
            "nothing is open to pick from"
        );
    }

    #[test]
    fn the_plan_cards_pick_opens_kumos_picker_only_while_the_card_offers_it() {
        use kumochi_protocol::message::{
            DeliveryProof, HistoryFailure, HistoryFailureCause, PageEventKind,
        };
        use kumochi_shell_core::threads::chat::Card;

        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let pick_another = |opened: &mut Opened| {
            let next = opened.shell.native(
                NativeEvent::Chat(opened.visit.clone(), chat::Input::PickModel),
                Instant::now(),
            );
            assert!(next.is_none());
            opened.step().0.and_then(|c| c.chip.picker).is_some()
        };
        assert!(!pick_another(&mut opened), "no card, no picker");
        opened.stored(PageEventKind::ConnectionFailed {
            failure: HistoryFailure {
                cause: HistoryFailureCause::ChatGptUsageLimit,
                delivery: DeliveryProof::NotAccepted,
            },
            screen: None,
        });
        drop(opened.step());
        assert_eq!(
            opened.shell.chat.card(),
            Some(Card::PlanUsedUp { pick: true })
        );
        assert!(pick_another(&mut opened), "the box's own picker opens");
        assert_eq!(controls_of(&opened.controls), [], "opening picks nothing");
    }

    #[test]
    fn a_message_data_retention_failed_opens_the_boxs_picker_with_no_card() {
        use kumochi_protocol::message::{
            DeliveryProof, HistoryFailure, HistoryFailureCause, PageEventKind,
        };

        for (cause, opens) in [
            (HistoryFailureCause::AnthropicRetention, true),
            (HistoryFailureCause::ChatGptUnsupported, true),
            (HistoryFailureCause::ChatGptInvalid, true),
            (HistoryFailureCause::AnthropicInvalid, true),
            (HistoryFailureCause::ClaudeCodeInvalid, true),
            (HistoryFailureCause::AnthropicCredit, false),
        ] {
            let failure = HistoryFailure {
                cause,
                delivery: DeliveryProof::NotAccepted,
            };
            for kind in [
                PageEventKind::ConnectionFailed {
                    failure,
                    screen: None,
                },
                PageEventKind::FailedLocal {
                    failure: Some(failure),
                },
                PageEventKind::Repeated {
                    how: RepeatHow::AskAgain,
                    failure: Some(failure),
                    screen: None,
                },
            ] {
                let mut opened = offered(choice("gpt-a", High, ChatGpt));
                opened.stored(kind);
                drop(opened.step());
                assert_eq!(opened.shell.chat.card(), None);
                let _ = opened.shell.native(
                    NativeEvent::Chat(opened.visit.clone(), chat::Input::PickModel),
                    Instant::now(),
                );
                let picker = opened.step().0.and_then(|c| c.chip.picker);
                assert_eq!(picker.is_some(), opens, "{cause:?}");
                assert_eq!(controls_of(&opened.controls), [], "opening picks nothing");
            }
        }
    }

    #[test]
    fn a_tasks_message_data_retention_failed_opens_the_picker_on_the_tasks_own_choice() {
        use kumochi_protocol::message::{
            DeliveryProof, HistoryFailure, HistoryFailureCause, PageEventKind,
        };

        let mut opened = task_on(SavedChoice::Chosen(choice("opus", High, ClaudeCode)));
        opened.shell.chat.fixture_task(
            OWN,
            vec![PageEvent {
                id: EventId(1),
                created_ms: 0,
                run: None,
                kind: PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::AnthropicRetention,
                        delivery: DeliveryProof::NotAccepted,
                    },
                    screen: None,
                },
                text: "my words".into(),
                cut: false,
                written: false,
            }],
        );
        let _ = opened.shell.native(
            NativeEvent::Chat(opened.visit.clone(), chat::Input::PickModel),
            Instant::now(),
        );
        let picker = opened.step().0.and_then(|c| c.chip.picker);
        let picker = picker.expect("the box's picker opens");
        assert!(
            picker.default.is_some(),
            "only a chat's own offers the default"
        );
    }

    #[test]
    fn leaving_the_chat_closes_the_picker() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        opened.ask(Input::Pick(PickInput::Open));
        assert!(opened.step().0.is_some_and(|c| c.chip.picker.is_some()));
        let _ = opened.shell.native(
            NativeEvent::Chat(opened.visit.clone(), chat::Input::Leave),
            Instant::now(),
        );
        drop(opened.step());
        let _ = opened.shell.native(
            NativeEvent::Chat(opened.visit.clone(), chat::Input::Enter),
            Instant::now(),
        );
        assert_eq!(opened.step().0.map(|c| c.chip.picker), Some(None));
    }

    #[test]
    fn an_unsent_pick_leaves_the_picker_on_the_chips_model() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        opened.ask(Input::Pick(PickInput::Open));
        drop(opened.step());
        opened.ask(Input::Pick(PickInput::Search("a".into())));
        opened.shell.session.as_ref().expect("connected").close();
        opened.ask(Input::Pick(PickInput::Model(1, Click::Single)));
        assert_eq!(controls_of(&opened.controls), []);
        let picker = opened
            .step()
            .0
            .and_then(|c| c.chip.picker)
            .expect("still open");
        assert_eq!(
            (picker.query.as_str(), picker.levels, picker.level),
            ("a", vec![Low, Medium, High], Some(High)),
            "Luna's levels, the search kept"
        );
        assert_eq!(
            picker.groups,
            [(ChatGpt, vec![picked(0, "Luna"), row(1, "Terra")])]
        );
    }

    #[test]
    fn a_catalog_from_an_older_connection_is_dropped() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let LinkEvent::Data { message, bytes, .. } =
            catalog(ChatGpt, &[("gpt-b", "Terra", &[Low])])
        else {
            unreachable!("catalog gives data");
        };
        let _ = opened.shell.apply(LinkEvent::Data {
            generation: 0,
            message,
            bytes,
        });
        assert_eq!(
            opened.step().0.map(|c| c.chip.model),
            Some(ModelShown::Model {
                name: "Luna".into(),
                effort: Some(Text::EffortHigh)
            })
        );
    }

    const KUMO: ThreadId = ThreadId(1);
    const OWN: ThreadId = ThreadId(9);

    fn found(choice: SavedChoice, revision: u64) -> ChoiceRead {
        ChoiceRead::Found {
            choice,
            revision: ChoiceRev(revision),
        }
    }

    fn set(request: u32, thread: ThreadId, choice: Option<ModelChoice>) -> [ControlToBrain; 1] {
        [ControlToBrain::ThreadOp(ThreadOp::SetModel {
            request,
            thread,
            choice,
        })]
    }

    /// The brain's answer to write `request` on pair 1.
    fn written(request: u32, thread: ThreadId, result: ChoiceRead) -> LinkEvent {
        LinkEvent::ModelChoice {
            generation: 1,
            reply: ControlToShell::ThreadModelSet {
                request,
                thread,
                result,
            },
        }
    }

    fn model(name: &str, effort: Effort) -> ModelShown {
        ModelShown::Model {
            name: name.into(),
            effort: Some(kumochi_shell_core::picker::effort_name(effort)),
        }
    }

    /// Use the default while the chat follows the default, the keys on it.
    const FOLLOWING: DefaultEntry = DefaultEntry {
        ticked: true,
        highlighted: true,
    };
    /// Use the default while the chat holds its own choice.
    const OFFERED: DefaultEntry = DefaultEntry {
        ticked: false,
        highlighted: false,
    };

    /// Task 9 open in the box with `own` read as its choice (read 2); the default is Luna · High.
    fn task_on(own: SavedChoice) -> Opened {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        assert!(opened.shell.chat.runs_mut().select_thread(Some(OWN)));
        opened.shell.read_answered(2, found(own, 1));
        drop(opened.step());
        drop(controls_of(&opened.controls));
        opened
    }

    fn on(slug: &str) -> ScreenRecipient {
        ScreenRecipient {
            connection: ChatGpt,
            slug: ModelSlug::new(slug).expect("slug"),
        }
    }

    /// Kumo's chat following Luna at High, with an image ready for it.
    fn kumo_with_image() -> Opened {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let _ = opened.field();
        (opened.shell).attach_for_tests(
            SlotKey::Kumo,
            &on("gpt-a"),
            Some(Ok(attach::sealed_for_tests())),
        );
        assert_eq!(kumo_press(&mut opened), Press::Attached);
        drop(controls_of(&opened.controls));
        opened
    }

    fn kumo_press(opened: &mut Opened) -> Press {
        drop(opened.step());
        opened.shell.attached_for_tests(SlotKey::Kumo)
    }

    /// The brain's answer to the default's write.
    fn saved(default: ModelChoice) -> LinkEvent {
        match defaulting(default) {
            LinkEvent::Settings {
                generation, view, ..
            } => LinkEvent::Settings {
                generation,
                view,
                answer: true,
            },
            _ => unreachable!("defaulting gives settings"),
        }
    }

    const CHOOSE: Press = Press::Kept(Text::AttachChoose);
    const NOT_READY: Press = Press::Kept(Text::AttachNotReady);

    /// An image outlives an effort change, and Send waits for the brain's answer. Mutations: bind
    /// the image to `choice_revision`; read the queued default as the recipient.
    #[test]
    fn an_effort_change_keeps_the_image_and_blocks_send_until_it_is_saved() {
        let mut opened = kumo_with_image();
        let choices = opened.shell.link.choice_revision();
        opened.ask(Input::Pick(PickInput::Open));
        opened.ask(Input::Pick(PickInput::Level(Low)));
        assert_eq!(
            controls_of(&opened.controls),
            sets(choice("gpt-a", Low, ChatGpt))
        );
        assert_eq!(opened.shell.link.choice_revision(), choices + 1);
        assert_eq!(kept(&opened.send("look")), [Text::AttachNotReady]);
        assert_eq!(kumo_press(&mut opened), NOT_READY);
        let _ = opened.shell.apply(saved(choice("gpt-a", Low, ChatGpt)));
        assert_eq!(kumo_press(&mut opened), Press::Attached);
        assert_eq!(opened.turns(), []);
    }

    /// Mutation: leave the slug out of the binding.
    #[test]
    fn a_different_model_removes_the_image_and_the_words_wait() {
        let mut opened = kumo_with_image();
        opened.ask(Input::Pick(PickInput::Open));
        opened.ask(Input::Pick(PickInput::Model(1, Click::Double)));
        assert_eq!(kumo_press(&mut opened), NOT_READY, "not answered yet");
        let _ = opened.shell.apply(saved(choice("gpt-b", High, ChatGpt)));
        assert_eq!(kumo_press(&mut opened), CHOOSE);
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-a", High, ChatGpt)));
        assert_eq!(kumo_press(&mut opened), CHOOSE, "it never comes back");
        assert_eq!(kept(&opened.send("look")), [Text::AttachChoose]);
        assert_eq!(opened.turns(), []);
    }

    /// Mutations: wipe on any model write; bind the image to `choice_revision`.
    #[test]
    fn another_chats_model_change_keeps_this_chats_image() {
        let mut opened = kumo_with_image();
        assert!(opened.shell.chat.runs_mut().select_thread(Some(OWN)));
        opened
            .shell
            .read_answered(2, found(SavedChoice::Inherit, 1));
        drop(opened.step());
        drop(controls_of(&opened.controls));
        let choices = opened.shell.link.choice_revision();
        opened.ask(Input::Pick(PickInput::Open));
        opened.ask(Input::Pick(PickInput::Model(1, Click::Double)));
        let terra = choice("gpt-b", High, ChatGpt);
        assert_eq!(
            controls_of(&opened.controls),
            set(3, OWN, Some(terra.clone()))
        );
        assert_eq!(opened.shell.link.choice_revision(), choices + 1);
        let answer = found(SavedChoice::Chosen(terra), 2);
        let _ = opened.shell.apply(written(3, OWN, answer));
        assert_eq!(kumo_press(&mut opened), NOT_READY, "another chat shows");

        assert!(opened.shell.chat.runs_mut().select_thread(Some(KUMO)));
        opened
            .shell
            .read_answered(4, found(SavedChoice::Inherit, 0));
        assert_eq!(kumo_press(&mut opened), Press::Attached);
    }

    /// Mutation: bind the image to `choice_revision`.
    #[test]
    fn turning_hold_to_talk_off_keeps_the_image() {
        let mut opened = kumo_with_image();
        let choices = opened.shell.link.choice_revision();
        let off = ControlToBrain::Settings(SettingsOp::SetHoldToTalk(false));
        let pair = opened.shell.open_session().expect("a pair");
        assert!(opened.shell.link.send_control(&pair, off));
        assert_eq!(opened.shell.link.choice_revision(), choices + 1);
        assert_eq!(kumo_press(&mut opened), Press::Attached);
    }

    /// A sign-in may be another account of the same kind, on the same model: every held image
    /// goes. Mutation: leave the account out of the binding.
    #[test]
    fn a_sign_in_to_the_same_kind_of_account_removes_every_image() {
        let mut opened = kumo_with_image();
        let pair = opened.shell.open_session().expect("a pair");
        let sign_in = ControlToBrain::AccountOp(AccountOp::SignIn);
        assert!(opened.shell.link.send_control(&pair, sign_in));
        assert_eq!(kumo_press(&mut opened), CHOOSE);
        assert_eq!(kept(&opened.send("look")), [Text::AttachChoose]);
        assert_eq!(opened.turns(), []);
    }

    /// While a key is being replaced the shell still lists the old key's models, so an image picked
    /// then has no known recipient; it has one again once the brain says the new key works.
    /// Mutation: read the recipient from the model list alone.
    #[test]
    fn an_image_has_no_recipient_while_its_key_is_being_replaced() {
        use kumochi_protocol::message::{
            ClaudeCodeView, ConnectionOp, ConnectionsView, KeyCheckOutcome, KeyView,
        };
        use kumochi_shell_core::attach::Recipient;
        use kumochi_shell_core::connections::{Surface, Taken};
        use std::sync::Arc;

        let ready = |revision| LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic: KeyView::Ready,
                anthropic_revision: Some(revision),
                claude_code: ClaudeCodeView::NotFound,
            },
        };
        let key_stage = |outcome| LinkEvent::KeyStage {
            generation: 1,
            reply: ControlToShell::AnthropicKeyCheck {
                request: 1,
                outcome,
            },
        };
        let sonnet = || catalog(AnthropicKey, &[("sonnet", "Sonnet", &[High])]);
        let known = Recipient::Known(ScreenRecipient {
            connection: AnthropicKey,
            slug: ModelSlug::new("sonnet").expect("slug"),
        });
        let now = Instant::now();
        let mut opened = offered(choice("sonnet", High, AnthropicKey));
        let shell = &mut opened.shell;
        let _ = shell.apply(sonnet());
        let _ = shell.apply(ready(1));
        assert_eq!(shell.recipient_for_tests(), known);

        let link = shell.link.clone();
        let pair = shell.session.clone().unwrap();
        let owner = Arc::new(());
        let model = shell.connections_for_tests();
        model.admit_key_entry_for_test();
        model.open(Surface::Settings, |_| true);
        let (ticket, mut frame) = model
            .lend_key(&link, &pair, Arc::downgrade(&owner), now)
            .unwrap();
        let marker = b"sk-ant-api-SENTINEL";
        frame.as_mut()[..marker.len()].copy_from_slice(marker);
        model.key_returned(&ticket, Taken::Draft(frame, marker.len()), now);
        let _ = shell.apply(key_stage(KeyCheckOutcome::ReadyToSubmit));
        drop(controls_of(&opened.controls));
        let account = shell.link.account_revision();
        let _ = shell.apply(key_stage(KeyCheckOutcome::Checked));
        assert_eq!(
            controls_of(&opened.controls),
            [ControlToBrain::Connection(
                ConnectionOp::CommitAnthropicKey { request: 1 }
            )]
        );
        assert_eq!(shell.link.account_revision(), account + 1);
        assert_eq!(shell.recipient_for_tests(), Recipient::Unknown, "saving");
        let _ = shell.apply(key_stage(KeyCheckOutcome::Committed(2)));
        let _ = shell.apply(catalog(AnthropicKey, &[]));
        let _ = shell.apply(sonnet());
        assert_eq!(shell.recipient_for_tests(), Recipient::Unknown, "checking");
        let _ = shell.apply(ready(2));
        assert_eq!(shell.recipient_for_tests(), known);
    }

    /// The brain takes no image while its last word on the key is inconclusive, though it still lists
    /// the models: the image waits, and can go once the same key is good again. A check that finds
    /// another key removes it. Mutations: count an unconfirmed key as settled; count a check as an
    /// account change; leave the key out of the binding.
    #[test]
    fn an_image_waits_out_an_inconclusive_key_check_and_another_key_removes_it() {
        use kumochi_protocol::message::{
            ClaudeCodeView, ConnectionsView, KeyRecoveryRead, KeyView,
        };
        use kumochi_shell_core::connections::{ActionKind, Surface};

        fn heard(opened: &mut Opened, anthropic: KeyView, anthropic_revision: Option<u64>) {
            let _ = opened.shell.apply(LinkEvent::Connections {
                generation: 1,
                view: ConnectionsView {
                    anthropic,
                    anthropic_revision,
                    claude_code: ClaudeCodeView::NotFound,
                },
            });
        }
        /// The user's Check, whose read finds the key at `revision` and whose answer is `end`.
        fn check(opened: &mut Opened, request: u64, revision: u64, end: KeyView) {
            let pair = opened.shell.open_session().expect("a pair");
            let mut asked = None;
            let model = opened.shell.connections_for_tests();
            let check = (model.rows(Instant::now())[2].actions.iter())
                .find(|action| action.kind() == ActionKind::Check)
                .expect("Check")
                .clone();
            assert!(model.check(&check, |op| asked.replace(op).is_none()));
            let asked = asked.expect("a check");
            assert!(opened.shell.link.send_control(&pair, asked));
            assert_eq!(kumo_press(opened), NOT_READY, "asked");
            heard(opened, KeyView::Checking, None);
            heard(opened, KeyView::Checking, Some(revision));
            let _ = opened.shell.apply(LinkEvent::KeyStage {
                generation: 1,
                reply: ControlToShell::AnthropicKeyReconciled {
                    request,
                    read: Some(KeyRecoveryRead::Present {
                        revision,
                        rejection: None,
                    }),
                },
            });
            heard(opened, end, Some(revision));
            let sonnet = catalog(AnthropicKey, &[("sonnet", "Sonnet", &[High])]);
            let _ = opened.shell.apply(sonnet);
        }

        let mut opened = offered(choice("sonnet", High, AnthropicKey));
        (opened.shell.connections_for_tests()).open(Surface::Settings, |_| true);
        let sonnet = catalog(AnthropicKey, &[("sonnet", "Sonnet", &[High])]);
        let _ = opened.shell.apply(sonnet);
        heard(&mut opened, KeyView::Ready, Some(1));
        let _ = opened.field();
        let to = ScreenRecipient {
            connection: AnthropicKey,
            slug: ModelSlug::new("sonnet").expect("slug"),
        };
        let image = Some(Ok(attach::sealed_for_tests()));
        opened.shell.attach_for_tests(SlotKey::Kumo, &to, image);
        assert_eq!(kumo_press(&mut opened), Press::Attached);

        // A send Anthropic refused leaves the key unconfirmed with no check asked for.
        heard(&mut opened, KeyView::Unconfirmed, Some(1));
        assert_eq!(kumo_press(&mut opened), NOT_READY);
        check(&mut opened, 1, 1, KeyView::Unconfirmed);
        assert_eq!(kumo_press(&mut opened), NOT_READY);
        assert_eq!(kept(&opened.send("look")), [Text::AttachNotReady]);

        check(&mut opened, 2, 1, KeyView::Ready);
        assert_eq!(kumo_press(&mut opened), Press::Attached);

        check(&mut opened, 3, 2, KeyView::Ready);
        assert_eq!(kumo_press(&mut opened), CHOOSE);
        assert_eq!(kept(&opened.send("look")), [Text::AttachChoose]);
        assert_eq!(opened.turns(), []);
    }

    /// Words sent with an image that the brain never kept come back as any others do, said as not sent,
    /// and the image never does: the box asks for a choice instead of sending them alone. Mutation:
    /// ask for no choice when the words come home.
    #[test]
    fn words_sent_with_an_image_come_back_as_any_do_and_without_it() {
        use kumochi_shell_core::custody::Why;

        for failed in [
            None,
            Some(ErrorKey::LocalOff),
            Some(ErrorKey::LocalNotAnswering),
            Some(ErrorKey::ImageUnavailable),
            Some(ErrorKey::LocalMoved),
        ] {
            let mut opened = kumo_with_image();
            assert_eq!(cleared(&opened.send("look")), ["look"]);
            let cleared = opened.field();
            assert_eq!(kumo_press(&mut opened), Press::Plain, "the image went");
            opened.ask(Input::Box(BoxInput::Leave {
                source: Source {
                    edits: cleared.edits + 1,
                    ..cleared
                },
                words: "next".into(),
            }));
            let state = |phase, error| LinkEvent::RunState {
                generation: 1,
                run: RunId(5),
                thread: KUMO,
                phase,
                error,
                origin: Some(RunOrigin::Typed { turn: 1 }),
            };
            if let Some(key) = failed {
                let _ = opened.shell.apply(state(Phase::Thinking, None));
                let _ = opened.shell.apply(LinkEvent::TurnKept {
                    generation: 1,
                    run: RunId(5),
                    kept: false,
                });
                let _ = opened.shell.apply(state(Phase::Failed, Some(key.into())));
            } else {
                let _ = opened.shell.apply(LinkEvent::TurnRefused {
                    generation: 1,
                    turn: 1,
                    thread: Some(KUMO),
                    reason: Some(ErrorKey::ImageBusy.into()),
                });
            }
            let held = opened.step().0.and_then(|composer| composer.held);
            assert_eq!(held, Some(Why::NotSent), "{failed:?}");
            assert_eq!(kumo_press(&mut opened), CHOOSE, "{failed:?}");

            let (fresh, draft) = opened.mount(10);
            opened.ask(Input::Box(BoxInput::Restore {
                source: fresh,
                field: draft,
            }));
            let told = opened.box_told();
            let [BoxTold::Write(write)] = told.as_slice() else {
                panic!("{told:?}");
            };
            assert_eq!(
                write.words.as_str(),
                "look

next"
            );
            opened.at = Some(opened.apply(write));
            let _sent = opened.turns();
            assert_eq!(kept(&opened.send("look")), [Text::AttachChoose]);
            assert_eq!(opened.turns(), []);
        }
    }

    /// The account changes after the brain began the run but before the shell hears so. The turn is
    /// taken back, not stopped; the name that crossed it still binds the words, and if the brain never
    /// kept the turn, the run's loss of its image brings them back once, asking for an image. A kept
    /// one's words stay in the chat. Mutations: tell the brain to stop; end the claim with the run.
    #[test]
    fn an_account_change_that_crosses_the_runs_name_loses_no_words() {
        for kept in [false, true] {
            let mut opened = kumo_with_image();
            assert_eq!(cleared(&opened.send("look")), ["look"]);
            drop(controls_of(&opened.controls));
            let session = opened.shell.open_session().expect("open");
            let change = ControlToBrain::AccountOp(AccountOp::SignIn);
            assert!(opened.shell.link.send_control(&session, change.clone()));
            let withdraw = ControlToBrain::WithdrawAttached { turn: 1 };
            assert_eq!(controls_of(&opened.controls), [withdraw, change]);

            let state = |phase, error| LinkEvent::RunState {
                generation: 1,
                run: RunId(5),
                thread: KUMO,
                phase,
                error,
                origin: Some(RunOrigin::Typed { turn: 1 }),
            };
            let _ = opened.shell.apply(state(Phase::Thinking, None));
            assert!(
                !opened
                    .box_told()
                    .iter()
                    .any(|told| matches!(told, BoxTold::Write(_)))
            );
            let lost = || state(Phase::Failed, Some(ErrorKey::ImageUnavailable.into()));
            let _ = opened.shell.apply(LinkEvent::TurnKept {
                generation: 1,
                run: RunId(5),
                kept,
            });
            let _ = opened.shell.apply(lost());
            let home = |told: &[BoxTold]| -> Vec<String> {
                (told.iter())
                    .filter_map(|told| match told {
                        BoxTold::Write(write) => Some(write.words.as_str().to_owned()),
                        _ => None,
                    })
                    .collect()
            };
            let expected: &[&str] = if kept { &[] } else { &["look"] };
            assert_eq!(home(&opened.box_told()), expected, "kept {kept}");
            if !kept {
                assert_eq!(kumo_press(&mut opened), CHOOSE);
            }
            let _ = opened.shell.apply(lost());
            assert_eq!(home(&opened.box_told()), Vec::<String>::new(), "once");
            assert_eq!(opened.turns().len(), 1, "never sent again");
        }
    }

    /// The image goes with the words it was attached to, for the model it was attached for, and
    /// leaves the box. Mutations: write the words as a plain turn; keep the image.
    #[test]
    fn a_ready_image_goes_with_the_words_and_leaves_the_box() {
        let mut opened = kumo_with_image();
        while opened.sent.try_recv().is_ok() {}
        assert_eq!(cleared(&opened.send("look")), ["look"]);
        let sent: Vec<_> = std::iter::from_fn(|| opened.sent.try_recv().ok()).collect();
        let [
            DataToBrain::ImageBegin { turn: 1, lens },
            DataToBrain::ImageChunk { turn: 1, bytes },
            submit,
        ] = sent.as_slice()
        else {
            panic!("{sent:?}");
        };
        assert_eq!(lens, &[3]);
        assert_eq!(bytes.0.as_slice(), attach::sealed_for_tests().jpeg());
        let expected = DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Attached(on("gpt-a")),
            thread: Some(KUMO),
            text: "look".into(),
        };
        assert!(*submit == expected, "{submit:?}");
        assert_eq!(kumo_press(&mut opened), Press::Plain);
    }

    /// Several go as one turn, in order, and a press on fewer than the box holds now sends none.
    /// Mutations: send the first; name the set by its first image.
    #[test]
    fn several_images_go_as_one_turn_and_only_as_they_were_shown() {
        let mut opened = kumo_with_image();
        opened.shell.offer_images_for_tests();
        drop(opened.step());
        let one = opened.shell.seen_for_tests();
        let second = attach::sealed_of(&[7, 8]);
        (opened.shell).attach_for_tests(SlotKey::Kumo, &on("gpt-a"), Some(Ok(second)));
        drop(opened.step());
        let two = opened.shell.seen_for_tests();
        while opened.sent.try_recv().is_ok() {}
        opened.press_on("look", one, Instant::now());
        assert_eq!(kept(&opened.box_told()), [Text::AttachOther], "one more");
        assert!(opened.sent.try_recv().is_err());
        let third = attach::sealed_of(&[9]);
        (opened.shell).attach_for_tests(SlotKey::Kumo, &on("gpt-a"), Some(Ok(third)));
        drop(opened.step());
        let slot = SlotKey::Kumo;
        let (id, _) = image_of(&opened).chips[2].clone();
        opened.ask(Input::Attach(AttachInput::Remove { slot, id }));
        drop(opened.step());
        opened.press_on("look", two, Instant::now());
        assert_eq!(kept(&opened.box_told()), [Text::AttachOther], "one gone");
        assert!(opened.sent.try_recv().is_err());
        assert_eq!(cleared(&opened.send("look")), ["look"]);
        let sent: Vec<_> = std::iter::from_fn(|| opened.sent.try_recv().ok()).collect();
        let [
            DataToBrain::ImageBegin { lens, .. },
            DataToBrain::ImageChunk { bytes: first, .. },
            DataToBrain::ImageChunk { bytes: second, .. },
            DataToBrain::TextSubmit { .. },
        ] = sent.as_slice()
        else {
            panic!("{sent:?}");
        };
        assert_eq!(lens, &[3, 2]);
        assert_eq!(first.0.as_slice(), attach::sealed_for_tests().jpeg());
        assert_eq!(second.0.as_slice(), [7, 8]);
        assert_eq!(kumo_press(&mut opened), Press::Plain);
    }

    /// Kumo's chat following Luna with its box mounted, on a shell that can attach images.
    fn attaching() -> Opened {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        opened.shell.offer_images_for_tests();
        let _ = opened.field();
        opened
    }

    fn image_of(opened: &Opened) -> ImageShown {
        let shown = opened.shell.composer_for_tests().and_then(|c| c.image);
        shown.expect("images can be attached")
    }

    /// Presses the picture button on the chip shown now: the file window it opens.
    fn choose(opened: &mut Opened) -> Option<AttachId> {
        drop(opened.step());
        let over = image_of(opened).blocked().map(|(id, _)| *id);
        let slot = SlotKey::Kumo;
        opened.ask(Input::Attach(AttachInput::Choose { slot, over }));
        let owed = opened.shell.owed.iter().find_map(|owed| match owed {
            Owed::Next(Next::PickImage { id, .. }) => Some(*id),
            _ => None,
        });
        drop(opened.step());
        owed
    }

    /// File window `id`'s answer: the seal it asks for.
    fn answered(opened: &mut Opened, id: AttachId, answer: FilePicked) -> Option<AttachId> {
        let _ = (opened.shell).native(NativeEvent::ImagePicked(id, answer), Instant::now());
        let owed = opened.shell.owed.iter().find_map(|owed| match owed {
            Owed::Next(Next::SealImages(seals)) => {
                assert!(!format!("{seals:?}").contains("plans"));
                Some(seals[0].id_for_tests())
            }
            _ => None,
        });
        drop(opened.step());
        owed
    }

    /// The seal of `id` ends well.
    fn sealed(opened: &mut Opened, id: AttachId) {
        let sealed = NativeEvent::ImageSealed(id, Ok(attach::sealed_for_tests()));
        let _ = opened.shell.native(sealed, Instant::now());
        drop(opened.step());
    }

    fn a_file() -> FilePicked {
        FilePicked::Files(vec!["plans/chart.png".into()])
    }

    #[test]
    fn erase_cancels_the_image_sheet_and_seal_even_when_the_brain_refuses() {
        use kumochi_protocol::message::EraseState;
        use kumochi_shell_core::runs::Models;

        // One image, then several of a choice, each with a seal of its own.
        let cases = [(true, false), (true, true), (false, false)];
        for ((picked, ready), count) in cases.into_iter().flat_map(|c| [(c, 1), (c, 3)]) {
            let files = || {
                let files = (0..count).map(|at| format!("plans/{at}.png").into());
                FilePicked::Files(files.collect())
            };
            let mut opened = attaching();
            let id = choose(&mut opened).unwrap();
            let mut seals: Vec<(AttachId, attach::SealCancel)> = Vec::new();
            if picked {
                let answer = NativeEvent::ImagePicked(id, files());
                let _ = opened.shell.native(answer, Instant::now());
                for owed in &opened.shell.owed {
                    if let Owed::Next(Next::SealImages(job)) = owed {
                        let each =
                            |seal: &SealImage| (seal.id_for_tests(), seal.cancel_for_tests());
                        seals.extend(job.iter().map(each));
                    }
                }
                drop(opened.step());
                assert_eq!(seals.len(), count);
            }
            let shell = &mut opened.shell;
            let opening = shell.opening.unwrap();
            shell.confirm_erase(opening + 1, Models::Keep);
            assert!(!shell.inert());
            assert!(!seals.iter().any(|(_, cancel)| cancel.cancelled()));
            if ready {
                for (id, _) in &seals {
                    sealed(&mut opened, *id);
                }
                assert_eq!(kumo_press(&mut opened), Press::Attached);
            }
            let shell = &mut opened.shell;
            shell.confirm_erase(opening, Models::Keep);
            assert!(shell.inert());
            shell.erase_screen();
            assert!(shell.owed.iter().any(|owed| matches!(owed, Owed::Next(Next::Screen(screen)) if crate::platform::erase::inert(screen.status))));
            drop(opened.step());
            assert!(seals.iter().all(|(_, cancel)| cancel.cancelled()));
            let shell = &mut opened.shell;
            assert_eq!(shell.picking_image(), !picked);
            let _ = shell.apply(LinkEvent::ProfileErase {
                generation: 1,
                request: Some(1),
                state: EraseState::Busy,
                maintenance: false,
            });
            assert!(!shell.inert());
            let back = NativeEvent::Chat(opened.visit.clone(), chat::Input::Enter);
            assert!(shell.native(back, Instant::now()).is_none());
            drop(opened.step());
            if !picked {
                assert_eq!(choose(&mut opened), None);
                assert_eq!(answered(&mut opened, id, files()), None);
            } else if !ready {
                for (id, _) in &seals {
                    sealed(&mut opened, *id);
                }
            }
            assert_eq!(kumo_press(&mut opened), CHOOSE);
            let removed = if seals.len() > 1 {
                Text::AttachSeveralRemovedChanged
            } else {
                Text::AttachRemovedChanged
            };
            assert!(matches!(
                image_of(&opened).blocked(),
                Some((
                    _,
                    Chip::Blocked {
                        why,
                        ..
                    }
                )) if *why == removed
            ));
            assert_eq!(kept(&opened.send("look")), [Text::AttachChoose]);
            assert_eq!(opened.turns(), []);
            assert_ne!(choose(&mut opened).unwrap(), id);
        }
    }

    #[test]
    fn an_unsent_erase_keeps_the_current_image_sheet() {
        use kumochi_shell_core::runs::Models;

        let mut opened = attaching();
        opened.shell.link = LinkHandle::detached();
        let id = choose(&mut opened).unwrap();
        let shell = &mut opened.shell;
        shell.confirm_erase(shell.opening.unwrap(), Models::Keep);
        assert!(!shell.inert());
        assert_eq!(answered(&mut opened, id, a_file()), Some(id));
    }

    #[test]
    fn quit_discards_a_late_image_sheet_answer() {
        let mut picking = attaching();
        let id = choose(&mut picking).unwrap();
        assert!(picking.shell.ask_quit().is_some());
        assert_eq!(answered(&mut picking, id, a_file()), None);
    }

    #[test]
    fn quit_cancels_the_image_sheet_seal_and_discards_its_answer() {
        let mut sealing = attaching();
        let id = choose(&mut sealing).unwrap();
        let pick = NativeEvent::ImagePicked(id, a_file());
        assert!(sealing.shell.native(pick, Instant::now()).is_none());
        let cancel = sealing
            .shell
            .owed
            .iter()
            .find_map(|owed| match owed {
                Owed::Next(Next::SealImages(seals)) => Some(seals[0].cancel_for_tests()),
                _ => None,
            })
            .unwrap();
        drop(sealing.step());
        assert!(!cancel.cancelled());
        assert!(sealing.shell.ask_quit().is_some());
        assert!(cancel.cancelled());
        sealed(&mut sealing, id);
        assert_eq!(kumo_press(&mut sealing), Press::Plain);
    }

    /// From the button to a sent image: one file window, one seal, and the chip and Send's press at
    /// each step. Mutations: open a second window; make the chip before the file; drop the seal's
    /// answer.
    #[test]
    fn a_picked_file_is_sealed_then_goes_with_the_words() {
        let mut opened = attaching();
        drop(opened.step());
        let empty = ImageShown {
            chips: Vec::new(),
            stamp: None,
            cut: None,
            picking: false,
            off: None,
            press: Press::Plain,
        };
        assert_eq!(image_of(&opened), empty);

        let id = choose(&mut opened).expect("a file window");
        let picking = ImageShown {
            picking: true,
            press: Press::Kept(Text::AttachPicking),
            ..empty
        };
        assert_eq!(image_of(&opened), picking);
        assert_eq!(choose(&mut opened), None, "one window at a time");

        assert_eq!(answered(&mut opened, id, a_file()), Some(id));
        let shown = image_of(&opened);
        assert!(matches!(&shown.chips[..], [(at, Chip::Preparing(_))] if *at == id));
        assert_eq!((shown.stamp, shown.picking), (Some(id), false));
        assert_eq!(
            (shown.off, shown.press),
            (Some(NoPick::Preparing), NOT_READY)
        );
        assert_eq!(kept(&opened.send("look")), [Text::AttachNotReady]);

        sealed(&mut opened, id);
        let shown = image_of(&opened);
        let [(shown_id, Chip::Ready(name))] = &shown.chips[..] else {
            panic!("{shown:?}");
        };
        assert_eq!((*shown_id, name.as_str()), (id, "chart.png"));
        assert_eq!((shown.off, shown.press), (None, Press::Attached));
        assert_eq!(cleared(&opened.send("look")), ["look"]);
        drop(opened.step());
        assert_eq!(image_of(&opened).chips, []);
    }

    /// The window is told how many files there's room for, and those it gives are sealed by one job, in
    /// order, each file for the chip that names it. Mutations: tell it five each time; a job for each
    /// file; seal the last files under the first chips; drop the count.
    #[test]
    fn files_chosen_together_are_sealed_by_one_job_as_far_as_there_is_room() {
        let mut opened = attaching();
        let window = |opened: &mut Opened| {
            let (slot, over) = (SlotKey::Kumo, None);
            opened.ask(Input::Attach(AttachInput::Choose { slot, over }));
            let owed = opened.shell.owed.iter().find_map(|owed| match owed {
                Owed::Next(Next::PickImage { id, room }) => Some((*id, *room)),
                _ => None,
            });
            drop(opened.step());
            owed.expect("a file window")
        };
        let give = |opened: &mut Opened, id, count| {
            let files = (0..count).map(|at| format!("plans/{at}.png").into());
            let answer = NativeEvent::ImagePicked(id, FilePicked::Files(files.collect()));
            let _ = opened.shell.native(answer, Instant::now());
            let jobs: Vec<Vec<_>> = (opened.shell.owed.iter())
                .filter_map(|owed| match owed {
                    Owed::Next(Next::SealImages(seals)) => {
                        let each = |seal: &SealImage| (seal.id_for_tests(), seal.file_for_tests());
                        Some(seals.iter().map(each).collect())
                    }
                    _ => None,
                })
                .collect();
            drop(opened.step());
            let [job] = &jobs[..] else {
                panic!("one job, got {}", jobs.len());
            };
            let chips: Vec<_> = (image_of(opened).chips.into_iter())
                .filter_map(|(id, chip)| match chip {
                    Chip::Preparing(name) => Some((id, name.as_str().to_owned())),
                    _ => None,
                })
                .collect();
            assert_eq!(chips, *job);
            for (id, _) in job {
                assert_eq!(image_of(opened).off, Some(NoPick::Preparing));
                sealed(opened, *id);
            }
        };
        let (id, room) = window(&mut opened);
        assert_eq!(room, 5);
        give(&mut opened, id, 4);
        assert_eq!(image_of(&opened).cut, None);
        let (id, room) = window(&mut opened);
        assert_eq!(room, 1);
        give(&mut opened, id, 1);
        let last = image_of(&opened);
        assert_eq!((last.chips.len(), last.off), (5, Some(NoPick::Full)));

        let slot = SlotKey::Kumo;
        for (id, _) in &last.chips[3..] {
            opened.ask(Input::Attach(AttachInput::Remove { slot, id: *id }));
            drop(opened.step());
        }
        let (id, room) = window(&mut opened);
        assert_eq!(room, 2);
        give(&mut opened, id, 3);
        let shown = image_of(&opened);
        assert_eq!((shown.chips.len(), shown.cut), (5, Some(2)));
        assert_eq!(cleared(&opened.send("look")), ["look"]);
        drop(opened.step());
        assert_eq!(image_of(&opened).cut, None);
    }

    /// Closing the window keeps the image held; a failed one, a refused file and a model that changed
    /// meanwhile each leave their line, which only a press on that very chip clears. Mutations:
    /// clear the chip as the window closes; read a file picked for another model; ignore the id.
    #[test]
    fn the_file_windows_other_answers_leave_the_image_or_say_why() {
        let blocked = |opened: &Opened| match image_of(opened).blocked() {
            Some((id, Chip::Blocked { why, .. })) => (*id, *why),
            chip => panic!("{chip:?}"),
        };
        let mut opened = attaching();
        let id = choose(&mut opened).expect("a file window");
        assert_eq!(answered(&mut opened, id, a_file()), Some(id));
        let refused = NativeEvent::ImageSealed(id, Err(attach::SealError::Lost));
        let _ = opened.shell.native(refused, Instant::now());
        drop(opened.step());
        assert_eq!(blocked(&opened), (id, Text::AttachFailed));

        let next = choose(&mut opened).expect("Choose an image");
        assert_eq!(answered(&mut opened, next, FilePicked::Cancelled), None);
        assert_eq!(blocked(&opened), (id, Text::AttachFailed));

        let next = choose(&mut opened).expect("Choose an image");
        assert_eq!(answered(&mut opened, next, FilePicked::Failed), None);
        assert_eq!(blocked(&opened), (next, Text::AttachFailed));

        let last = choose(&mut opened).expect("Choose an image");
        let _ = opened.shell.apply(saved(choice("gpt-b", High, ChatGpt)));
        drop(opened.step());
        assert_eq!(answered(&mut opened, last, a_file()), None);
        assert_eq!(blocked(&opened), (last, Text::AttachRemovedChanged));

        let slot = SlotKey::Kumo;
        for (id, left) in [(next, true), (last, false)] {
            opened.ask(Input::Attach(AttachInput::Remove { slot, id }));
            drop(opened.step());
            assert_eq!(!image_of(&opened).chips.is_empty(), left);
        }
    }

    /// The file window belongs to the host it opened over, so the tray's toggle and the tray's
    /// Settings leave that host until it closes, and work again then. Mutation: let them through.
    #[test]
    fn a_host_stays_while_its_file_window_is_open() {
        let mut opened = attaching();
        let moved = |opened: &mut Opened| {
            let _ = (opened.shell).native(NativeEvent::TrayClicked, Instant::now());
            let moved = opened
                .shell
                .owed
                .iter()
                .any(|owed| matches!(owed, Owed::Next(Next::Typing(_) | Next::Window(_))));
            drop(opened.step());
            moved
        };
        let id = choose(&mut opened).expect("a file window");
        assert!(!moved(&mut opened));
        assert_eq!(answered(&mut opened, id, FilePicked::Cancelled), None);
        assert!(moved(&mut opened));
    }

    /// The words can't go while the user is choosing their image: neither alone nor with the image
    /// before it, also when they were pressed first and wait for speech. Closing the window lets them
    /// go. Mutations: let a press go under an open window; keep the waiting send.
    #[test]
    fn nothing_is_sent_while_its_file_window_is_open() {
        for held in [false, true] {
            let mut opened = attaching();
            if held {
                let id = choose(&mut opened).expect("a file window");
                assert_eq!(answered(&mut opened, id, a_file()), Some(id));
                sealed(&mut opened, id);
            }
            let id = choose(&mut opened).expect("a file window");
            assert_eq!(kept(&opened.send("look")), [Text::AttachPicking]);
            assert_eq!(answered(&mut opened, id, FilePicked::Cancelled), None);
            assert_eq!(opened.turns(), []);
            assert_eq!(cleared(&opened.send("look")), ["look"]);
            let sent = opened.turns();
            let [DataToBrain::TextSubmit { screen, .. }] = sent.as_slice() else {
                panic!("{sent:?}");
            };
            assert_eq!(matches!(screen, ScreenChoice::Attached(_)), held);
        }

        let t0 = Instant::now();
        let mut opened = attaching();
        speak(&opened.shell, Some((7, t0 + NEVER)));
        pair_reads(&opened, TurnBlock::Speech, Some(ActiveRun::Ended(RunId(7))));
        opened.press_at("look", t0);
        choose(&mut opened).expect("a file window");
        pair_reads(&opened, TurnBlock::Open, None);
        tick(&mut opened.shell, t0 + RECHECK);
        drop(opened.step());
        assert_eq!(opened.turns(), []);
    }

    /// A press sends only what its box showed: one made while the image was prepared stays refused
    /// though the seal ends first, and one on an image that went, or came, says so. Mutations: ask
    /// only what a press would be now; compare no id.
    #[test]
    fn a_press_sends_only_the_image_its_box_showed() {
        let mut opened = attaching();
        drop(opened.step());
        let none = image_of(&opened).seen();
        let id = choose(&mut opened).expect("a file window");
        assert_eq!(answered(&mut opened, id, a_file()), Some(id));
        let preparing = image_of(&opened).seen();
        sealed(&mut opened, id);
        let ready = image_of(&opened).seen();
        let told = |opened: &mut Opened, seen| {
            opened.press_on("look", seen, Instant::now());
            opened.box_told()
        };
        assert_eq!(kept(&told(&mut opened, preparing)), [Text::AttachNotReady]);
        assert_eq!(kept(&told(&mut opened, none)), [Text::AttachOther]);

        let slot = SlotKey::Kumo;
        opened.ask(Input::Attach(AttachInput::Remove { slot, id }));
        assert_eq!(kept(&told(&mut opened, ready)), [Text::AttachOther]);
        let id = choose(&mut opened).expect("a file window");
        assert_eq!(answered(&mut opened, id, a_file()), Some(id));
        sealed(&mut opened, id);
        assert_eq!(kept(&told(&mut opened, ready)), [Text::AttachOther]);
        assert_eq!(opened.turns(), []);
        let ready = image_of(&opened).seen();
        assert_eq!(cleared(&told(&mut opened, ready)), ["look"]);
        assert_eq!(opened.turns().len(), 1);
    }

    /// While images can't be attached the box is told of none and the button's press does nothing.
    /// Mutation: leave the switch out of the press.
    #[test]
    fn a_shell_that_attaches_no_image_opens_no_file_window() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        opened.shell.refuse_images_for_tests();
        drop(opened.step());
        let shown = opened.shell.composer_for_tests().expect("a box");
        assert_eq!(shown.image, None);
        let (slot, over) = (SlotKey::Kumo, None);
        opened.ask(Input::Attach(AttachInput::Choose { slot, over }));
        let window = |owed: &Owed| matches!(owed, Owed::Next(Next::PickImage { .. }));
        assert!(!opened.shell.owed.iter().any(window));
    }

    /// A message carries one picture, so the picture button's press opens no file window while the
    /// screen is included, even one made before the button went off. Mutation: leave the screen out
    /// of the press.
    #[test]
    fn a_message_that_includes_the_screen_opens_no_file_window() {
        let mut opened = attaching();
        drop(opened.step());
        let opens = |opened: &mut Opened| {
            let (slot, over) = (SlotKey::Kumo, None);
            opened.ask(Input::Attach(AttachInput::Choose { slot, over }));
            let window = |owed: &Owed| matches!(owed, Owed::Next(Next::PickImage { .. }));
            opened.shell.owed.iter().any(window)
        };
        let check = ScreenCheck {
            target: 1,
            clears: 0,
            pair: 1,
            choice: 0,
            notice: NoticeRevision::FIRST,
        };
        opened.shell.chat.check_screen_for_tests(Some(check));
        assert!(!opens(&mut opened));
        opened.shell.chat.check_screen_for_tests(None);
        assert!(opens(&mut opened), "the same press without the screen");
    }

    /// An image waits while the brain can't say whether its model takes one, and is removed once it's
    /// told the model takes none. Mutations: drop the answer; read an unsaid one as no.
    #[test]
    fn an_image_waits_for_word_that_its_model_takes_one() {
        let seeing = |images| {
            let models: [(&str, &str, &[Effort]); 2] =
                [("gpt-a", "Luna", &[High]), ("gpt-b", "Terra", &[High])];
            catalog_seeing(ChatGpt, &models, images)
        };
        let mut opened = kumo_with_image();
        let _ = opened.shell.apply(seeing(None));
        assert_eq!(kumo_press(&mut opened), NOT_READY);
        assert_eq!(kept(&opened.send("look")), [Text::AttachNotReady]);
        let _ = opened.shell.apply(seeing(Some(&["gpt-a"])));
        assert_eq!(kumo_press(&mut opened), Press::Attached);
        let _ = opened.shell.apply(seeing(Some(&["gpt-b"])));
        assert_eq!(kumo_press(&mut opened), CHOOSE);
        assert_eq!(opened.turns(), []);
    }

    /// Pressed over speech, the image stays shown until the pair takes turns, then goes with its
    /// words. Mutation: send a drained press as a plain turn.
    #[test]
    fn an_image_pressed_over_speech_goes_with_its_words_once_it_stops() {
        let t0 = Instant::now();
        let mut opened = kumo_with_image();
        speak(&opened.shell, Some((7, t0 + NEVER)));
        pair_reads(&opened, TurnBlock::Speech, Some(ActiveRun::Ended(RunId(7))));
        opened.press_at("look", t0);
        assert!(opened.box_told().is_empty(), "the words wait");
        assert_eq!(opened.turns(), []);
        assert_eq!(
            opened.shell.attached_for_tests(SlotKey::Kumo),
            Press::Attached
        );
        pair_reads(&opened, TurnBlock::Open, None);
        tick(&mut opened.shell, t0 + RECHECK);
        assert_eq!(cleared(&opened.box_told()), ["look"]);
        let sent = opened.turns();
        let [DataToBrain::TextSubmit { screen, .. }] = sent.as_slice() else {
            panic!("{sent:?}");
        };
        assert_eq!(*screen, ScreenChoice::Attached(on("gpt-a")));
        assert_eq!(kumo_press(&mut opened), Press::Plain);
    }

    /// Refused by the runs or by the link, the words and the image both stay. Mutation: let the
    /// image go with a refused send.
    #[test]
    fn a_refused_send_keeps_the_words_and_the_image() {
        let long = "x".repeat(kumochi_protocol::frame::Pipe::Data.max_payload());
        for (words, text) in [
            (long.as_str(), Text::TurnTooLong),
            ("look", Text::TurnOffline),
        ] {
            let mut opened = kumo_with_image();
            if text == Text::TurnOffline {
                opened.sent.close();
            }
            assert_eq!(kept(&opened.send(words)), [text]);
            assert_eq!(opened.turns(), []);
            assert_eq!(kumo_press(&mut opened), Press::Attached);
        }
    }

    /// Whatever state the image is in, a press of the box never sends the words without it.
    /// Mutation: take only a ready image into the press's kind.
    #[test]
    fn a_box_press_never_sends_the_words_without_the_image_it_shows() {
        for (result, text, stays) in [
            (None, Text::AttachNotReady, NOT_READY),
            (
                Some(Err(attach::SealError::Lost)),
                Text::AttachChoose,
                CHOOSE,
            ),
        ] {
            let mut opened = offered(choice("gpt-a", High, ChatGpt));
            let _ = opened.field();
            (opened.shell).attach_for_tests(SlotKey::Kumo, &on("gpt-a"), result);
            assert_eq!(kept(&opened.send("look")), [text]);
            assert_eq!(opened.turns(), []);
            assert_eq!(kumo_press(&mut opened), stays, "the image stays");
        }
    }

    /// The box asks about plain words, then an image comes: Send and stop it sends nothing.
    /// Mutation: leave the question open and confirm the kind it was asked under.
    #[test]
    fn an_image_attached_while_the_box_asks_ends_the_question() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        opened.asked("look");
        let offer = opened.offer();
        assert!(offer.is_some());
        (opened.shell).attach_for_tests(
            SlotKey::Kumo,
            &on("gpt-a"),
            Some(Ok(attach::sealed_for_tests())),
        );
        assert_eq!(opened.offer(), None);
        let source = opened.field();
        opened.ask(Input::Box(BoxInput::Confirm {
            source,
            words: "look".into(),
            offer,
        }));
        drop(opened.step());
        assert_eq!(opened.turns(), []);
        assert_eq!(
            kept(&opened.send("look")),
            [Text::AttachWorking],
            "a replacement can't carry the image"
        );
        assert_eq!(opened.offer(), None);
        assert_eq!(kumo_press(&mut opened), Press::Attached);
    }

    /// The image, then the app, then the words. Mutation: send the image's words without the app.
    #[test]
    fn a_linked_new_task_sends_its_image_then_its_app_then_its_words() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        assert!(opened.shell.chat.runs_mut().select_thread(None));
        let _ = opened.field();
        let (slot, _) = opened.shell.box_slot_for_tests().expect("a box");
        opened.link("Notes");
        let image = Some(Ok(attach::sealed_for_tests()));
        (opened.shell).attach_for_tests(slot, &on("gpt-a"), image);
        drop(opened.step());
        while opened.sent.try_recv().is_ok() {}
        let told = opened.send("look");
        assert_eq!(cleared(&told), ["look"], "{told:?}");
        let sent: Vec<_> = std::iter::from_fn(|| opened.sent.try_recv().ok()).collect();
        let [
            DataToBrain::ImageBegin { turn: 1, .. },
            DataToBrain::ImageChunk { turn: 1, .. },
            DataToBrain::TaskApp { turn: 1, app },
            DataToBrain::TextSubmit { turn: 1, .. },
        ] = sent.as_slice()
        else {
            panic!("{sent:?}");
        };
        assert_eq!(app.as_str(), "Notes");
    }

    /// A rolled-back New draft waits behind the one shown when that one holds only an image.
    /// Mutation: ask custody alone whether the shown draft is empty.
    #[test]
    fn a_new_draft_with_only_an_image_is_not_replaced_by_one_that_comes_back() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        assert!(opened.shell.chat.runs_mut().select_thread(None));
        assert_eq!(opened.send("first").len(), 1);
        let named = |phase, error| LinkEvent::RunState {
            generation: 1,
            run: RunId(5),
            thread: ThreadId(7),
            phase,
            error,
            origin: Some(RunOrigin::Typed { turn: 1 }),
        };
        let _ = opened.shell.apply(named(Phase::Thinking, None));
        drop(opened.step());
        assert!(opened.shell.chat.runs_mut().select_thread(None));
        let (source, words) = opened.mount(10);
        let (shown, _) = opened.shell.box_slot_for_tests().expect("a box");
        (opened.shell).attach_for_tests(shown, &on("gpt-a"), Some(Ok(attach::sealed_for_tests())));
        // An editor on the draft would keep it by itself.
        opened.ask(Input::Box(BoxInput::Leave {
            source,
            words: words.into(),
        }));
        let _ = opened.shell.apply(LinkEvent::TurnKept {
            generation: 1,
            run: RunId(5),
            kept: false,
        });
        let _ = opened
            .shell
            .apply(named(Phase::Failed, Some(ErrorKey::LocalOff.into())));
        drop(opened.step());
        let after = opened.shell.box_slot_for_tests().map(|(slot, _)| slot);
        assert_eq!(after, Some(shown), "the image's draft still shows");
        assert_eq!(opened.shell.attached_for_tests(shown), Press::Attached);
    }

    /// C1. Mutation: show the popover's pick on the chip while its write is unanswered.
    #[test]
    fn a_tasks_pick_shows_checking_then_only_what_the_brain_answered() {
        let mut opened = task_on(SavedChoice::Inherit);
        opened.ask(Input::Pick(PickInput::Open));
        let chip = opened.step().0.expect("open").chip;
        assert_eq!((&chip.model, chip.read_only), (&model("Luna", High), false));
        let picker = chip.picker.expect("open");
        assert_eq!(picker.default, Some((FOLLOWING, model("Luna", High))));
        assert_eq!(
            picker.groups[0],
            (ChatGpt, vec![row(0, "Luna"), row(1, "Terra")]),
            "no model is ticked while it follows the default"
        );

        opened.ask(Input::Pick(PickInput::Model(1, Click::Single)));
        assert_eq!(
            controls_of(&opened.controls),
            set(3, OWN, Some(choice("gpt-b", High, ChatGpt)))
        );
        let chip = opened.step().0.expect("checking").chip;
        assert_eq!((chip.model, chip.read_only), (ModelShown::Checking, true));

        let terra_low = choice("gpt-b", Low, ChatGpt);
        let _ = opened
            .shell
            .apply(written(3, OWN, found(SavedChoice::Chosen(terra_low), 2)));
        let chip = opened.step().0.expect("answered").chip;
        assert_eq!(
            (chip.model, chip.read_only),
            (model("Terra", Low), false),
            "the brain's level, not the picked one"
        );
        assert_eq!(
            chip.picker
                .map(|p| (p.groups[0].1.clone(), p.level, p.default)),
            Some((
                vec![row(0, "Luna"), picked(1, "Terra")],
                Some(Low),
                Some((OFFERED, model("Luna", High)))
            )),
            "the open popover follows it"
        );
    }

    /// C2. Mutation: send today's default as the task's choice instead of a Clear.
    #[test]
    fn use_the_default_clears_the_tasks_choice_and_the_chip_then_follows_the_default() {
        let mut opened = task_on(SavedChoice::Chosen(choice("opus", High, ClaudeCode)));
        opened.ask(Input::Pick(PickInput::Open));
        let chip = opened.step().0.expect("open").chip;
        assert_eq!(chip.model, model("Opus", High));
        assert_eq!(
            chip.picker.and_then(|p| p.default),
            Some((OFFERED, model("Luna", High)))
        );
        opened.ask(Input::Pick(PickInput::UseDefault));
        assert_eq!(controls_of(&opened.controls), set(3, OWN, None));
        let chip = opened.step().0.expect("checking").chip;
        assert_eq!((chip.model, chip.picker), (ModelShown::Checking, None));

        let _ = opened
            .shell
            .apply(written(3, OWN, found(SavedChoice::Inherit, 2)));
        assert_eq!(
            opened.step().0.map(|c| c.chip.model),
            Some(model("Luna", High))
        );
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-b", Low, ChatGpt)));
        assert_eq!(
            opened.step().0.map(|c| c.chip.model),
            Some(model("Terra", Low)),
            "the default moved, and the task with it"
        );
        assert_eq!(controls_of(&opened.controls), []);
    }

    /// C3. Mutation: leave a chat's open popover on its refused pick (drop `chip_settle`'s
    /// reopen).
    #[test]
    fn a_refused_write_rereads_and_the_chip_and_popover_return_to_the_saved_choice() {
        let opus = choice("opus", High, ClaudeCode);
        let mut opened = task_on(SavedChoice::Chosen(opus.clone()));
        opened.ask(Input::Pick(PickInput::Open));
        drop(opened.step());
        opened.ask(Input::Pick(PickInput::Model(1, Click::Single)));
        assert_eq!(
            controls_of(&opened.controls),
            set(3, OWN, Some(choice("gpt-b", High, ChatGpt)))
        );
        assert_eq!(
            opened.step().0.map(|c| c.chip.model),
            Some(ModelShown::Checking)
        );
        let _ = opened.shell.apply(written(3, OWN, ChoiceRead::Failed));
        assert_eq!(opened.step().0, None, "still checking");
        assert_eq!(
            controls_of(&opened.controls),
            [ControlToBrain::ReadModel {
                request: 4,
                thread: OWN
            }]
        );
        opened
            .shell
            .read_answered(4, found(SavedChoice::Chosen(opus), 1));
        let chip = opened.step().0.expect("settled").chip;
        assert_eq!(chip.model, model("Opus", High));
        assert_eq!(
            chip.picker.map(|p| (p.groups, p.level)),
            Some((
                vec![
                    (ChatGpt, vec![row(0, "Luna"), row(1, "Terra")]),
                    (ClaudeCode, vec![picked(2, "Opus")]),
                ],
                Some(High)
            )),
            "the popover is back on the saved choice"
        );
    }

    /// C4. Mutation: post no wake at an unanswered write's deadline.
    #[test]
    fn an_unanswered_write_rereads_at_its_deadline_and_a_late_answer_changes_nothing() {
        let mut opened = task_on(SavedChoice::Inherit);
        opened.ask(Input::Pick(PickInput::Open));
        drop(opened.step());
        let before = Instant::now();
        opened.ask(Input::Pick(PickInput::Model(1, Click::Double)));
        let after = Instant::now();
        let terra = choice("gpt-b", High, ChatGpt);
        assert_eq!(
            controls_of(&opened.controls),
            set(3, OWN, Some(terra.clone()))
        );
        opened.shell.chat_settle(after);
        let due = opened
            .shell
            .owed
            .drain(..)
            .find_map(|owed| match owed {
                Owed::Next(Next::Wake(at))
                    if before + MODEL_WRITE_TIME <= at && at <= after + MODEL_WRITE_TIME =>
                {
                    Some(at)
                }
                _ => None,
            })
            .expect("a wake at the write's deadline");
        opened.shell.chat_settle(due);
        assert_eq!(
            controls_of(&opened.controls),
            [ControlToBrain::ReadModel {
                request: 4,
                thread: OWN
            }]
        );
        let _ = opened
            .shell
            .apply(written(3, OWN, found(SavedChoice::Chosen(terra), 2)));
        assert_eq!(opened.step().0, None, "still checking");
        opened
            .shell
            .read_answered(4, found(SavedChoice::Inherit, 1));
        assert_eq!(
            opened.step().0.map(|c| c.chip.model),
            Some(model("Luna", High))
        );
    }

    /// C5. Mutations: route Kumo's chat to the default whatever it holds; route it to its own
    /// choice whatever it holds.
    #[test]
    fn kumos_chip_edits_the_default_unless_kumo_already_holds_its_own_choice() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        opened.ask(Input::Pick(PickInput::Open));
        assert_eq!(
            opened
                .step()
                .0
                .and_then(|c| c.chip.picker)
                .map(|p| p.default),
            Some(None)
        );
        opened.ask(Input::Pick(PickInput::Model(1, Click::Double)));
        assert_eq!(
            controls_of(&opened.controls),
            sets(choice("gpt-b", High, ChatGpt))
        );

        let opus = choice("opus", High, ClaudeCode);
        let mut opened = offered_to(
            choice("gpt-a", High, ChatGpt),
            SavedChoice::Chosen(opus.clone()),
        );
        assert_eq!(
            opened.step().0.map(|c| c.chip.model),
            Some(model("Opus", High)),
            "an earlier build's choice for Kumo"
        );
        opened.ask(Input::Pick(PickInput::Open));
        assert_eq!(
            opened
                .step()
                .0
                .and_then(|c| c.chip.picker)
                .map(|p| p.default),
            Some(Some((OFFERED, model("Luna", High))))
        );
        opened.ask(Input::Pick(PickInput::Model(1, Click::Double)));
        let terra = choice("gpt-b", High, ChatGpt);
        // Kumo's own choice is asked about before the write it edits.
        let (asked, writes): (Vec<_>, Vec<_>) = controls_of(&opened.controls)
            .into_iter()
            .partition(|control| matches!(control, ControlToBrain::ScreenOfferFor(_)));
        assert_eq!(
            asked,
            [ControlToBrain::ScreenOfferFor(Some(
                kumochi_protocol::message::ScreenRecipient {
                    connection: ClaudeCode,
                    slug: opus.model,
                }
            ))]
        );
        assert_eq!(writes, set(2, KUMO, Some(terra.clone())).to_vec());
        let _ = opened
            .shell
            .apply(written(2, KUMO, found(SavedChoice::Chosen(terra), 1)));
        opened.ask(Input::Pick(PickInput::Open));
        opened.ask(Input::Pick(PickInput::UseDefault));
        assert_eq!(controls_of(&opened.controls), set(3, KUMO, None));
        let _ = opened
            .shell
            .apply(written(3, KUMO, found(SavedChoice::Inherit, 2)));
        opened.ask(Input::Pick(PickInput::Open));
        let chip = opened.step().0.expect("open").chip;
        assert_eq!(
            (chip.model, chip.picker.map(|p| p.default)),
            (model("Luna", High), Some(None)),
            "Kumo follows the default again"
        );
    }

    /// C6. Mutation: give a New chat's chip nothing to edit (`NoThread` read as Unsettled).
    #[test]
    fn a_new_chats_pick_writes_the_default_and_no_chat() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        assert!(opened.shell.chat.runs_mut().select_thread(None));
        drop(opened.step());
        drop(controls_of(&opened.controls));
        opened.ask(Input::Pick(PickInput::Open));
        let chip = opened.step().0.expect("open").chip;
        assert_eq!(
            (chip.model, chip.read_only, chip.picker.map(|p| p.default)),
            (model("Luna", High), false, Some(None))
        );
        opened.ask(Input::Pick(PickInput::Model(1, Click::Double)));
        assert_eq!(
            controls_of(&opened.controls),
            sets(choice("gpt-b", High, ChatGpt))
        );
    }

    /// C7. Mutation: let a chip that takes no write now take presses.
    #[test]
    fn a_checking_chip_opens_nothing_and_its_open_popover_drops_presses() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        assert_eq!(
            opened.step().0.map(|c| c.chip.model),
            Some(model("Luna", High))
        );
        assert!(opened.shell.chat.runs_mut().select_thread(Some(OWN)));
        let chip = opened.step().0.expect("checking").chip;
        assert_eq!((chip.model, chip.read_only), (ModelShown::Checking, true));
        assert_eq!(
            controls_of(&opened.controls),
            [ControlToBrain::ReadModel {
                request: 2,
                thread: OWN
            }]
        );
        opened.ask(Input::Pick(PickInput::Open));
        assert_eq!(opened.step().0, None, "no popover");

        opened
            .shell
            .read_answered(2, found(SavedChoice::Inherit, 1));
        opened.ask(Input::Pick(PickInput::Open));
        drop(opened.step());
        opened.ask(Input::Pick(PickInput::Model(1, Click::Single)));
        assert_eq!(
            controls_of(&opened.controls),
            set(3, OWN, Some(choice("gpt-b", High, ChatGpt)))
        );
        drop(opened.step());
        opened.ask(Input::Pick(PickInput::Level(Low)));
        opened.ask(Input::Pick(PickInput::Key(Key::Down)));
        assert_eq!(controls_of(&opened.controls), []);
        assert_eq!(opened.step().0, None, "the popover stays as it was");
        opened.ask(Input::Pick(PickInput::Key(Key::Escape)));
        assert_eq!(
            opened.step().0.map(|c| (c.chip.model, c.chip.picker)),
            Some((ModelShown::Checking, None)),
            "Esc still closes it"
        );
        assert_eq!(controls_of(&opened.controls), []);
    }

    /// No chat is written while no default is read, nor one said to be kept, which no brain says now.
    /// A chat set to a local model may change it, and a local default leaves other chats alone. Mutations: read no default as writable; let a kept
    /// chat write; or hold every local choice.
    #[test]
    fn only_a_chat_the_brain_takes_no_write_for_shows_a_read_only_chip() {
        let local = ConnectionKind::LocalChat;
        let here = choice("here", Low, local);
        let opus = choice("opus", High, ClaudeCode);
        let cloud = || defaulting(choice("gpt-a", High, ChatGpt));
        let here_shown = ModelShown::Model {
            name: "Here".into(),
            effort: None,
        };
        for (default, own, shown, read_only) in [
            (
                settings_at(1, DockPosition::Center),
                SavedChoice::Chosen(opus.clone()),
                model("Opus", High),
                true,
            ),
            (
                cloud(),
                SavedChoice::Kept(here.clone()),
                here_shown.clone(),
                true,
            ),
            (
                cloud(),
                SavedChoice::Chosen(here.clone()),
                here_shown,
                false,
            ),
            (
                defaulting(here),
                SavedChoice::Chosen(opus),
                model("Opus", High),
                false,
            ),
        ] {
            let mut opened = task_on(own.clone());
            let _ = opened.shell.apply(catalog(local, &[("here", "Here", &[])]));
            let _ = opened.shell.apply(default);
            let shows = opened.step().0;
            opened.ask(Input::Pick(PickInput::Open));
            let opens = opened.step().0;
            assert_eq!(opens.is_none(), read_only, "{own:?}: a popover");
            let chip = opens.or(shows).expect("a chip").chip;
            assert_eq!(
                (&chip.model, chip.read_only),
                (&shown, read_only),
                "{own:?}"
            );
            assert_eq!(chip.picker.is_some(), !read_only, "{own:?}");
            // The screen ask for the chat's own model may go out; no write may.
            let sent = controls_of(&opened.controls);
            assert!(
                !sent
                    .iter()
                    .any(|sent| matches!(sent, ControlToBrain::ThreadOp(_))),
                "no write: {sent:?}"
            );
        }
    }

    /// Kumo's box after its turn 1, `mine`, went to a local default that refused it, with the
    /// words back in the field.
    fn refused_here() -> Opened {
        let local = ConnectionKind::LocalChat;
        let mut opened = offered(choice("here", Low, local));
        let _ = opened.shell.apply(catalog(local, &[("here", "Here", &[])]));
        assert!(matches!(opened.send("mine")[..], [BoxTold::Clear { .. }]));
        assert_eq!(opened.turns().len(), 1);
        let _ = opened.shell.apply(LinkEvent::TurnRefused {
            generation: 1,
            turn: 1,
            thread: Some(ThreadId(1)),
            reason: None,
        });
        let told = opened.box_told();
        let [BoxTold::Write(write)] = told.as_slice() else {
            panic!("the words come home: {told:?}");
        };
        assert_eq!(write.words.as_str(), "mine");
        opened.at = Some(opened.apply(write));
        opened
    }

    fn again(opened: &mut Opened, line: Reminder) -> Vec<BoxTold> {
        again_on(opened, line, Seen::default())
    }

    /// [`again`] on a box that showed `seen`.
    fn again_on(opened: &mut Opened, line: Reminder, seen: Seen) -> Vec<BoxTold> {
        let source = opened.field();
        opened.boxed(BoxInput::PressAgain {
            source,
            words: "mine".into(),
            line,
            seen,
        })
    }

    fn reminded(told: &[BoxTold]) -> (Reminder, &str) {
        match told {
            [BoxTold::Remind { line, model, .. }] => (*line, model),
            other => panic!("the line, naming the model: {other:?}"),
        }
    }

    /// Words a local model was sent go to the cloud default that replaced it only by a press under
    /// the line naming that model. Mutations: decide a press with no reader; name no model; or take
    /// any second press as an answer.
    #[test]
    fn local_words_reach_a_new_cloud_default_only_under_its_line() {
        let mut opened = refused_here();
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-a", High, ChatGpt)));
        let told = opened.send("mine");
        let (line, model) = reminded(&told);
        assert_eq!(model, "Luna");
        assert_eq!(opened.turns(), []);
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-b", High, ChatGpt)));
        let told = again(&mut opened, line);
        let (line, model) = reminded(&told);
        assert_eq!(model, "Terra", "another model has its own line");
        assert_eq!(opened.turns(), []);
        assert!(matches!(
            again(&mut opened, line)[..],
            [BoxTold::Clear { .. }]
        ));
        assert_eq!(
            opened.turns(),
            [DataToBrain::LocalText {
                turn: 2,
                thread: Some(KUMO),
                working: None,
                sent_on: Some(on("gpt-b")),
                text: "mine".into(),
            }],
            "only for the model the line named"
        );
    }

    /// Words held for the local model that a lost brain gives back say so, and are still its own:
    /// the cloud default that came with the next pair gets them only under its line. From then on
    /// the box never says again that they came back unsent; a press under the line that can't go
    /// says why. Mutations: bring them home as anyone's; say they came back once the line goes.
    #[test]
    fn a_lost_holds_words_for_the_local_model_stay_its_own() {
        let here = choice("here", Low, ConnectionKind::LocalChat);
        let mut opened = offered(here);
        let _ = opened.field();
        hold_tests::thinking_in_chat(&mut opened.shell);
        super::boxed::held_words(&mut opened, "mine");
        drop(opened.box_told());
        let _ = opened
            .shell
            .apply(LinkEvent::State(LinkState::Reconnecting));
        let told = opened.box_told();
        let [BoxTold::Fill(write)] = told.as_slice() else {
            panic!("the words come home as one fill: {told:?}");
        };
        assert_eq!(write.words.as_str(), "mine");
        let field = opened.apply(write);
        let _ = opened.shell.apply(LinkEvent::Connected(session(2)));
        let cloud = defaulting(choice("gpt-a", High, ChatGpt));
        for mut event in [cloud, catalog(ChatGpt, &[("gpt-a", "Luna", &[High])])] {
            if let LinkEvent::Settings { generation, .. } | LinkEvent::Data { generation, .. } =
                &mut event
            {
                *generation = 2;
            }
            let _ = opened.shell.apply(event);
        }
        drop(opened.step());
        answer_selected_model(&mut opened, KUMO, found(SavedChoice::Inherit, 0));
        let lost = (Some(Text::HoldLostRestored.into()), None);
        assert_eq!(opened.shell.box_says_for_tests(), lost);
        let told = opened.boxed(BoxInput::Press {
            source: field,
            words: "mine".into(),
            seen: Seen::default(),
        });
        let (line, model) = reminded(&told);
        assert_eq!(model, "Luna");
        assert_eq!(opened.turns(), [], "nothing goes on the first press");
        drop(opened.step());
        let nothing = (None, None);
        assert_eq!(opened.shell.box_says_for_tests(), nothing, "the line does");
        let _ = opened
            .shell
            .apply(LinkEvent::State(LinkState::Reconnecting));
        opened.at = Some(field);
        let told = again(&mut opened, line);
        assert_eq!(kept(&told), [Text::TurnOffline], "refused, it says why");
        drop(opened.step());
        assert_eq!(opened.shell.box_says_for_tests(), nothing, "and only that");
    }

    /// Pair 1's run 5 for turn 1 of Kumo's box, in `phase`.
    fn fifth(phase: Phase, error: Option<ErrorKey>) -> LinkEvent {
        LinkEvent::RunState {
            generation: 1,
            run: RunId(5),
            thread: KUMO,
            phase,
            error: error.map(Into::into),
            origin: (phase == Phase::Thinking).then_some(RunOrigin::Typed { turn: 1 }),
        }
    }

    fn refused(turn: u32, reason: Option<ErrorKey>) -> LinkEvent {
        LinkEvent::TurnRefused {
            generation: 1,
            turn,
            thread: Some(KUMO),
            reason: reason.map(Into::into),
        }
    }

    /// The words the box is told to take, applied.
    fn home(opened: &mut Opened) -> String {
        let told = opened.box_told();
        let [BoxTold::Write(write)] = told.as_slice() else {
            panic!("the words come home and nothing else is told: {told:?}");
        };
        opened.at = Some(opened.apply(write));
        write.words.as_str().to_owned()
    }

    /// How Kumo's last answer stands in the chat's rows.
    fn answered_by(opened: &Opened) -> Option<Answer> {
        opened.shell.chat.read(|_, rows, _| {
            rows.rows().iter().rev().find_map(|(_, row)| match row {
                Row::Kumo(answer) => Some(*answer),
                _ => None,
            })
        })
    }

    fn says(opened: &mut Opened) -> Option<Said> {
        drop(opened.step());
        opened.shell.box_says_for_tests().0
    }

    /// A message the brain turned down comes back with the brain's own reason beside it, or plainly
    /// not sent when it gave none, whether it was refused before a run or failed before it was kept.
    /// The reason goes with an edit, an emptied field or the next send, and the same refusal again
    /// says it again, once. Mutations: drop the reason of either answer; say it past an edit; leave
    /// it up through the next send.
    #[test]
    fn a_message_the_brain_turns_down_comes_back_with_its_reason() {
        let unsent = ErrorKey::LocalUnsent;
        let unreadable = ErrorKey::ConfigUnreadable;
        for (named, reason, line) in [
            (false, Some(unsent), Said::Error(unsent)),
            (false, None, Said::Text(Text::TurnNotSent)),
            (true, Some(unsent), Said::Error(unsent)),
            (true, Some(unreadable), Said::Error(unreadable)),
        ] {
            let back = || {
                let mut opened = offered(choice("gpt-a", High, ChatGpt));
                opened.stored(PageEventKind::User);
                assert_eq!(cleared(&opened.send("mine")), ["mine"]);
                if named {
                    let _ = opened.shell.apply(fifth(Phase::Thinking, None));
                    let _ = opened.shell.apply(LinkEvent::TurnKept {
                        generation: 1,
                        run: RunId(5),
                        kept: false,
                    });
                    let _ = opened.shell.apply(fifth(Phase::Failed, reason));
                } else {
                    let _ = opened.shell.apply(refused(1, reason));
                }
                assert_eq!(home(&mut opened), "mine");
                assert_eq!(says(&mut opened), Some(line));
                assert_eq!(
                    answered_by(&opened),
                    None,
                    "{line:?}: the chat claims no answer"
                );
                opened
            };
            let mut opened = back();
            let source = opened.field();
            let edited = BoxInput::Leave {
                source: Source { edits: 1, ..source },
                words: "mine too".into(),
            };
            assert!(opened.boxed(edited).is_empty());
            assert_eq!(says(&mut opened), None, "edited");

            let mut opened = back();
            let source = opened.field();
            assert!(
                opened
                    .boxed(BoxInput::Emptied {
                        source: Source { edits: 1, ..source }
                    })
                    .is_empty()
            );
            assert_eq!(says(&mut opened), None, "emptied");

            let mut opened = back();
            opened.at = opened.at.map(|at| Source { edits: 0, ..at });
            assert_eq!(cleared(&opened.send("mine")), ["mine"]);
            assert_eq!(says(&mut opened), None, "on its way again");
            let _ = opened.shell.apply(refused(2, Some(ErrorKey::LocalUnsent)));
            assert_eq!(home(&mut opened), "mine");
            assert_eq!(says(&mut opened), Some(Said::Error(ErrorKey::LocalUnsent)));
        }
    }

    /// A run that kept the message and then failed keeps its words and tells the box nothing: the
    /// chat says its answer broke off, which it never says of a message the brain didn't keep.
    /// Mutation: bring its words home, or drop what the chat says of it.
    #[test]
    fn a_kept_message_whose_answer_fails_says_so_in_the_chat_and_not_in_the_box() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        opened.stored(PageEventKind::User);
        assert_eq!(cleared(&opened.send("mine")), ["mine"]);
        let _ = opened.shell.apply(fifth(Phase::Thinking, None));
        let _ = opened.shell.apply(fifth(Phase::Answering, None));
        let _ = opened.shell.apply(LinkEvent::Data {
            generation: 1,
            message: DataToShell::AssistantText {
                run: RunId(5),
                delta: "Half".into(),
            },
            bytes: 4,
        });
        let _ = opened
            .shell
            .apply(fifth(Phase::Failed, Some(ErrorKey::AccountOffline)));
        assert!(opened.box_told().is_empty(), "the run keeps them");
        assert_eq!(says(&mut opened), None);
        assert_eq!(answered_by(&opened), Some(Answer::BrokeOff));
    }

    /// A message the brain never kept comes back whatever went wrong, with the brain's reason beside it
    /// or plainly not sent, and the chat claims no answer. The same failure of a message it kept brings
    /// nothing back. Mutations: read the error alone; bring back every failed message.
    #[test]
    fn a_message_the_brain_cant_store_comes_back_whatever_the_error() {
        for error in [
            None,
            Some(ErrorKey::ModelUnavailable),
            Some(ErrorKey::ScreenUnavailable),
            Some(ErrorKey::LocalMoved),
        ] {
            let line = error.map_or(Said::Text(Text::TurnNotSent), Said::Error);
            let mut opened = offered(choice("gpt-a", High, ChatGpt));
            opened.stored(PageEventKind::User);
            assert_eq!(cleared(&opened.send("mine")), ["mine"]);
            let _ = opened.shell.apply(fifth(Phase::Thinking, None));
            let _ = opened.shell.apply(LinkEvent::TurnKept {
                generation: 1,
                run: RunId(5),
                kept: false,
            });
            assert!(opened.box_told().is_empty(), "the failure says why");
            let _ = opened.shell.apply(fifth(Phase::Failed, error));
            assert_eq!(home(&mut opened), "mine");
            assert_eq!(says(&mut opened), Some(line));
            assert_eq!(answered_by(&opened), None, "{line:?}");
        }
        for error in [None, Some(ErrorKey::ModelUnavailable)] {
            let mut opened = offered(choice("gpt-a", High, ChatGpt));
            opened.stored(PageEventKind::User);
            assert_eq!(cleared(&opened.send("mine")), ["mine"]);
            let _ = opened.shell.apply(fifth(Phase::Thinking, None));
            let _ = opened.shell.apply(fifth(Phase::Failed, error));
            assert!(opened.box_told().is_empty(), "{error:?}: the brain kept it");
            assert_eq!(says(&mut opened), None);
        }
    }

    /// Words turned down while the box holds newer ones wait behind Restore, and the reason with
    /// them. Restored, they are the box's own again, still unsent for that reason. Mutation: say
    /// the reason of the newer words, or of nothing.
    #[test]
    fn words_that_wait_behind_restore_keep_the_reason() {
        use kumochi_shell_core::custody::Why;

        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        assert_eq!(cleared(&opened.send("mine")), ["mine"]);
        let cleared = opened.field();
        let typed = Source {
            edits: cleared.edits + 1,
            ..cleared
        };
        let _ = opened.shell.apply(refused(1, Some(ErrorKey::LocalUnsent)));
        let told = opened.box_told();
        let [BoxTold::Write(write)] = told.as_slice() else {
            panic!("the words are offered: {told:?}");
        };
        let declined = BoxInput::Answered {
            id: write.id,
            answer: kumochi_shell_core::custody::Answer::Declined(typed),
        };
        assert!(opened.boxed(declined).is_empty());
        let shown = opened.shell.composer_for_tests().expect("a box");
        assert_eq!(
            (shown.given_back, shown.held, shown.held_for),
            (None, Some(Why::NotSent), Some(ErrorKey::LocalUnsent))
        );
        opened.ask(Input::Box(BoxInput::Restore {
            source: typed,
            field: String::new(),
        }));
        assert_eq!(home(&mut opened), "mine");
        drop(opened.step());
        let shown = opened.shell.composer_for_tests().expect("a box");
        assert_eq!(
            (shown.given_back, shown.held, shown.held_for),
            (Some(Said::Error(ErrorKey::LocalUnsent)), None, None)
        );
    }

    /// A press under "Press Send again" that the brain turns down says why, never again that a lost
    /// hold's words came back. Mutation: drop the brain's reason, or keep the hold's line.
    #[test]
    fn a_refused_second_press_says_the_brains_reason() {
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        let source = opened.field();
        let here = Reader::Local;
        (opened.shell.chat).hold_home(Target::Kumo, "mine".into(), &here, Text::HoldLostRestored);
        let told = opened.box_told();
        let [BoxTold::Fill(write)] = told.as_slice() else {
            panic!("the hold's words come home: {told:?}");
        };
        assert_eq!(write.if_at, Some(source));
        opened.at = Some(opened.apply(write));
        assert_eq!(says(&mut opened), Some(Text::HoldLostRestored.into()));
        let source = opened.field();
        let told = opened.boxed(BoxInput::Press {
            source,
            words: "mine".into(),
            seen: Seen::default(),
        });
        let (line, _) = reminded(&told);
        assert_eq!(says(&mut opened), None, "Press Send again stands alone");
        let told = again(&mut opened, line);
        let [BoxTold::Clear { write, .. }] = told.as_slice() else {
            panic!("the second press sends: {told:?}");
        };
        opened.at = Some(opened.apply(write));
        let _ = opened.shell.apply(refused(1, Some(ErrorKey::LocalUnsent)));
        assert_eq!(home(&mut opened), "mine");
        assert_eq!(says(&mut opened), Some(Said::Error(ErrorKey::LocalUnsent)));
    }

    /// A press under the line, like any press, sends only the image its box showed: one that came
    /// since refuses it, and the words stay. They go with it as the local model's, sent on to the
    /// image's own model. Mutations: read the image of a press under the line as it is now; send the
    /// words as anyone's.
    #[test]
    fn a_press_under_the_line_sends_only_the_image_its_box_showed() {
        let mut opened = refused_here();
        opened.shell.offer_images_for_tests();
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-a", High, ChatGpt)));
        let told = opened.send("mine");
        let (line, _) = reminded(&told);
        let id = choose(&mut opened).expect("a file window");
        assert_eq!(answered(&mut opened, id, a_file()), Some(id));
        sealed(&mut opened, id);
        assert_eq!(kept(&again(&mut opened, line)), [Text::AttachOther]);
        assert_eq!(opened.turns(), []);
        let ready = image_of(&opened).seen();
        let told = again_on(&mut opened, line, ready);
        assert!(matches!(told[..], [BoxTold::Clear { .. }]), "{told:?}");
        assert!(matches!(
            opened.turns()[..],
            [DataToBrain::TextSubmit {
                screen: ScreenChoice::AttachedSentOn(ref to),
                ..
            }] if *to == on("gpt-a")
        ));
    }

    /// Try again on words that never reached the cloud model they were sent on to sends nothing
    /// before the row names the model that would get them now, and only a press under that name
    /// sends them, to it. A changed default gets a line of its own; the model on this computer
    /// needs none. Mutations: send any second press; take the line of another model; or ask for
    /// every failed message.
    #[test]
    fn local_words_are_tried_again_only_for_the_cloud_model_the_row_named() {
        let here = choice("here", Low, ConnectionKind::LocalChat);
        let local = PageEventKind::FailedLocal { failure: None };
        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        drop(opened.step());
        opened.stored(local.clone());
        let line = |opened: &Opened| {
            let asked = opened
                .shell
                .chat
                .repeat_line(EventId(1), &crate::words::catalog());
            asked.map(|(line, to)| (line, to.slug.as_str().to_owned()))
        };
        assert_eq!(line(&opened), None);
        opened.repeat_under(None);
        assert_eq!(opened.repeats(), []);
        let says = |model| {
            format!(
                "You wrote this for the model on this computer. Press Ask again to send it to \
                 {model}."
            )
        };
        assert_eq!(line(&opened), Some((says("Luna"), "gpt-a".to_owned())));
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-b", High, ChatGpt)));
        opened.repeat_under(Some(on("gpt-a")));
        assert_eq!(opened.repeats(), [], "another model has its own line");
        assert_eq!(line(&opened), Some((says("Terra"), "gpt-b".to_owned())));
        opened.repeat_under(None);
        assert_eq!(opened.repeats(), [], "not a press under the line");
        opened.repeat_under(Some(on("gpt-b")));
        let (turn, thread, event) = (1, KUMO, EventId(1));
        let (how, working) = (RepeatHow::AskAgain, None);
        assert_eq!(
            opened.repeats(),
            [DataToBrain::RepeatSentOn {
                turn,
                thread,
                event,
                how,
                working,
                sent_on: on("gpt-b"),
            }]
        );
        assert_eq!(line(&opened), None);
        for (kind, default) in [
            (PageEventKind::FailedUser, choice("gpt-a", High, ChatGpt)),
            (local, here),
        ] {
            let mut opened = offered(default);
            drop(opened.step());
            opened.stored(kind);
            opened.repeat_under(None);
            assert_eq!(
                opened.repeats(),
                [DataToBrain::Repeat {
                    turn,
                    thread,
                    event,
                    how,
                    working,
                }]
            );
            assert_eq!(line(&opened), None);
        }
    }

    /// A turn that fell back to the model on this computer was written for a cloud one, so the line
    /// its repeat waits under says it moved, not who it was written for. Mutation: say one line
    /// for both.
    #[test]
    fn a_turn_that_fell_back_says_it_moved_before_it_goes_to_a_cloud_model() {
        use kumochi_protocol::message::{
            DeliveryProof, FallbackReason, HistoryFailure, HistoryFailureCause,
        };

        let failure = |delivery| {
            Some(HistoryFailure {
                cause: HistoryFailureCause::Replaced,
                delivery,
            })
        };
        for (failure, how, press) in [
            (
                failure(DeliveryProof::NotSent),
                RepeatHow::TryAgain,
                "Try again",
            ),
            (
                failure(DeliveryProof::PartialAnswer),
                RepeatHow::AskAgain,
                "Ask again",
            ),
        ] {
            let mut opened = offered(choice("gpt-a", High, ChatGpt));
            drop(opened.step());
            let event = |id, kind| PageEvent {
                id: EventId(id),
                created_ms: 0,
                run: Some(RunId(1)),
                kind,
                text: String::new(),
                cut: false,
                written: false,
            };
            let line = PageEventKind::FellBack {
                why: FallbackReason::Outage,
                from: ChatGpt,
                model: ModelName::new("Qwen").expect("name"),
                without_screen: false,
            };
            opened.paged(vec![
                event(2, line),
                event(1, PageEventKind::FailedLocal { failure }),
            ]);
            opened.repeat_as(how, None);
            assert_eq!(opened.repeats(), []);
            let asked = opened
                .shell
                .chat
                .repeat_line(EventId(1), &crate::words::catalog());
            assert_eq!(
                asked.map(|(line, _)| line),
                Some(format!(
                    "I moved this one to the model on this computer. Press {press} to send it to Luna."
                ))
            );
        }
    }

    type End<'a> = &'a dyn Fn(&mut Opened);
    /// A turn the brain calls slow says so until its first word and however it ends, and a late message
    /// about an older run changes nothing. Mutations: keep it past any of these; show it for any run.
    #[test]
    fn a_slow_local_turn_says_so_until_it_answers_or_ends() {
        use kumochi_protocol::message::ClearChatOutcome;
        use kumochi_shell_core::link::LinkState;

        let run = RunId(5);
        let word = || LinkEvent::Data {
            generation: 1,
            message: DataToShell::AssistantText {
                run,
                delta: "Hi".into(),
            },
            bytes: 2,
        };
        let state = |phase| stop::typed_state(5, 1, phase);
        let clear = |opened: &mut Opened| {
            let sent = (opened.shell.chat.runs_mut()).confirm_clear_main_chat(|_| true);
            assert_eq!(sent, Ok(()));
            let _ = opened.shell.apply(LinkEvent::MainChatCleared {
                generation: 1,
                request: 1,
                thread: KUMO,
                outcome: ClearChatOutcome::CleanupPending {
                    last_run: Some(run),
                },
            });
        };
        let ends: [(&str, End<'_>); 8] = [
            ("word", &|o| drop(o.shell.apply(word()))),
            ("answering", &|o| {
                drop(o.shell.apply(state(Phase::Answering)));
            }),
            ("done", &|o| drop(o.shell.apply(state(Phase::Done)))),
            ("failed", &|o| drop(o.shell.apply(state(Phase::Failed)))),
            ("interrupted", &|o| {
                drop(o.shell.apply(state(Phase::Interrupted)));
            }),
            ("stop", &|o| {
                let stop = o.stop_press();
                o.ask(stop);
            }),
            ("lost", &|o| {
                drop(o.shell.apply(LinkEvent::State(LinkState::Reconnecting)));
            }),
            ("clear", &clear),
        ];
        for (name, end) in ends {
            let mut opened = chat_open();
            opened.stored(PageEventKind::User);
            let _ = opened.send("my words");
            let _ = opened.shell.apply(state(Phase::Thinking));
            for (of, slow) in [(4, false), (5, true)] {
                let _ = opened.shell.apply(LinkEvent::LocalSlow {
                    generation: 1,
                    run: RunId(of),
                });
                opened.shell.chat_settle(Instant::now());
                assert_eq!(opened.shell.chat.slow(), slow, "{name}: run {of}");
            }
            end(&mut opened);
            opened.shell.chat_settle(Instant::now());
            assert!(!opened.shell.chat.slow(), "{name}: over");
        }
    }

    /// A send let go for the local model waits for speech to end, and the default moves to a cloud
    /// one meanwhile: it isn't written, and the next press gets the line. Mutation: write the frame
    /// whoever would read it now.
    #[test]
    fn a_drained_local_send_never_goes_to_the_cloud_default_that_came_meanwhile() {
        let t0 = Instant::now();
        let here = choice("here", Low, ConnectionKind::LocalChat);
        let mut opened = offer_in(speaking_box(t0), here, SavedChoice::Inherit);
        opened.press_at("mine", t0);
        assert_eq!(opened.box_told().len(), 0, "the words wait in the field");
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-a", High, ChatGpt)));
        pair_reads(&opened, TurnBlock::Open, None);
        tick(&mut opened.shell, t0 + RECHECK);
        let told = opened.box_told();
        assert!(matches!(told[..], [BoxTold::Kept { .. }]), "{told:?}");
        assert_eq!(opened.turns(), []);
        let source = opened.field();
        let (words, seen) = ("mine".into(), Seen::default());
        let told = opened.boxed(BoxInput::Press {
            source,
            words,
            seen,
        });
        assert_eq!(reminded(&told).1, "Luna");
        assert_eq!(opened.turns(), []);
    }

    /// The field emptied while that send waits lets go of the draft only: the words waiting to go
    /// are still the local model's. Mutation: ask the draft, not the permit, whose they were.
    #[test]
    fn emptying_the_field_never_frees_a_waiting_local_send_for_a_cloud_model() {
        let t0 = Instant::now();
        let here = choice("here", Low, ConnectionKind::LocalChat);
        let mut opened = offer_in(speaking_box(t0), here, SavedChoice::Inherit);
        opened.press_at("mine", t0);
        let field = opened.field();
        let source = Source {
            edits: field.edits + 1,
            ..field
        };
        drop(opened.boxed(BoxInput::Emptied { source }));
        let _ = opened
            .shell
            .apply(defaulting(choice("gpt-a", High, ChatGpt)));
        pair_reads(&opened, TurnBlock::Open, None);
        tick(&mut opened.shell, t0 + RECHECK);
        assert_eq!(opened.turns(), []);
    }

    /// While Carry on lends input to a stopped task, Kumo's box is told nothing about that task's
    /// model. Mutation: read the lent task's choice for the box.
    #[test]
    fn a_lent_tasks_model_is_never_named_over_kumos_box() {
        let mut opened = refused_here();
        opened.noted();
        assert!(opened.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
        opened.carry_on();
        assert_eq!(opened.target(), Target::Task(STOPPED.0));
        let theirs = SavedChoice::Chosen(choice("gpt-b", High, ChatGpt));
        answer_selected_model(&mut opened, STOPPED.0, found(theirs, 1));
        let source = opened.field();
        let (words, seen) = ("mine".into(), Seen::default());
        let told = opened.boxed(BoxInput::Press {
            source,
            words,
            seen,
        });
        assert!(matches!(told[..], [BoxTold::Kept { .. }]), "{told:?}");
    }

    /// The same words go to the local model again with no line, and wait while a default just picked
    /// has no answer. Mutation: read the default the shell shows while its write is unanswered.
    #[test]
    fn local_words_go_back_to_a_local_model_and_wait_for_an_unsettled_default() {
        let mut opened = refused_here();
        assert!(matches!(opened.send("mine")[..], [BoxTold::Clear { .. }]));
        assert!(matches!(
            opened.turns()[..],
            [DataToBrain::LocalText { turn: 2, .. }]
        ));

        let mut opened = refused_here();
        opened.ask(Input::Pick(PickInput::Open));
        opened.ask(Input::Pick(PickInput::Model(1, Click::Double)));
        let told = opened.send("mine");
        assert!(matches!(told[..], [BoxTold::Kept { .. }]), "{told:?}");
        assert_eq!(opened.turns(), []);
    }

    /// Words sent right after picking the model on this computer, or a local default again, say they're its own, before the
    /// pick is saved, so the brain can't give them to the cloud model still saved. Refused, they
    /// come back as local words: the next press gets the line. Mutation: say so only once saved.
    #[test]
    fn words_sent_while_a_local_pick_is_saving_are_marked_for_it() {
        for (thread, own) in [(Some(KUMO), false), (None, false), (Some(OWN), true)] {
            let local = ConnectionKind::LocalChat;
            let here = choice("here", Low, local);
            let cloud = choice("gpt-a", High, ChatGpt);
            let mut opened = offered(if own { here.clone() } else { cloud });
            let _ = opened
                .shell
                .apply(catalog(local, &[("here", "Here", &[Low])]));
            assert!(thread == Some(KUMO) || opened.shell.chat.runs_mut().select_thread(thread));
            if own {
                drop(opened.step());
                let theirs = SavedChoice::Chosen(choice("gpt-b", High, ChatGpt));
                answer_selected_model(&mut opened, OWN, found(theirs, 1));
            }
            drop(opened.step());
            drop(controls_of(&opened.controls));
            opened.ask(Input::Pick(PickInput::Open));
            if own {
                opened.ask(Input::Pick(PickInput::UseDefault));
                assert_eq!(controls_of(&opened.controls), set(3, OWN, None));
            } else {
                opened.ask(Input::Pick(PickInput::Model(3, Click::Double)));
                assert_eq!(controls_of(&opened.controls), sets(here));
            }
            assert!(matches!(opened.send("mine")[..], [BoxTold::Clear { .. }]));
            assert_eq!(
                opened.turns(),
                [DataToBrain::LocalText {
                    turn: 1,
                    thread,
                    working: None,
                    sent_on: None,
                    text: "mine".into(),
                }]
            );
            if thread != Some(KUMO) {
                continue;
            }
            let _ = opened.shell.apply(LinkEvent::Error {
                generation: 1,
                error: ErrorKey::SettingsRefused.into(),
            });
            let _ = opened.shell.apply(saved(choice("gpt-a", High, ChatGpt)));
            for (phase, error) in [
                (Phase::Thinking, None),
                (Phase::Failed, Some(ErrorKey::LocalUnsent.into())),
            ] {
                if phase == Phase::Failed {
                    let _ = opened.shell.apply(LinkEvent::TurnKept {
                        generation: 1,
                        run: RunId(5),
                        kept: false,
                    });
                }
                let _ = opened.shell.apply(LinkEvent::RunState {
                    generation: 1,
                    run: RunId(5),
                    thread: KUMO,
                    phase,
                    error,
                    origin: (phase == Phase::Thinking).then_some(RunOrigin::Typed { turn: 1 }),
                });
            }
            let told = opened.box_told();
            let Some(BoxTold::Write(write)) = told.iter().find(|t| matches!(t, BoxTold::Write(_)))
            else {
                panic!("the words come home: {told:?}");
            };
            assert_eq!(write.words.as_str(), "mine");
            opened.at = Some(opened.apply(write));
            let told = opened.send("mine");
            assert_eq!(reminded(&told).1, "Luna");
            assert_eq!(opened.turns(), []);
        }
    }

    /// Mutation: keep a chat's popover through any Checking, not only its own chat's.
    #[test]
    fn the_popover_closes_when_the_box_moves_to_another_chat() {
        for other in [KUMO, ThreadId(7)] {
            let mut opened = task_on(SavedChoice::Inherit);
            opened.ask(Input::Pick(PickInput::Open));
            assert!(opened.step().0.is_some_and(|c| c.chip.picker.is_some()));
            assert!(opened.shell.chat.runs_mut().select_thread(Some(other)));
            assert_eq!(
                opened.step().0.map(|c| (c.chip.model, c.chip.picker)),
                Some((ModelShown::Checking, None)),
                "{other:?}"
            );
        }
    }

    /// C9. Mutations: keep the popover whatever its chip edits now; show a chat that is gone as
    /// Checking.
    #[test]
    fn the_popover_closes_when_its_chat_is_gone_or_a_new_chat_becomes_a_task() {
        let mut opened = task_on(SavedChoice::Inherit);
        opened.ask(Input::Pick(PickInput::Open));
        drop(opened.step());
        opened.ask(Input::Pick(PickInput::Model(1, Click::Single)));
        drop(controls_of(&opened.controls));
        let _ = opened.shell.apply(written(3, OWN, ChoiceRead::Missing));
        let chip = opened.step().0.expect("gone").chip;
        assert_eq!(
            (chip.model, chip.read_only, chip.picker),
            (model("Luna", High), true, None),
            "deleted elsewhere: read-only, never Checking"
        );

        let mut opened = offered(choice("gpt-a", High, ChatGpt));
        assert!(opened.shell.chat.runs_mut().select_thread(None));
        opened.ask(Input::Pick(PickInput::Open));
        assert!(opened.step().0.is_some_and(|c| c.chip.picker.is_some()));
        opened.press("hello");
        let _ = opened.shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RunId(2),
            thread: OWN,
            phase: Phase::Thinking,
            error: None,
            origin: Some(RunOrigin::Typed { turn: 1 }),
        });
        let chip = opened.step().0.expect("promoted").chip;
        assert_eq!((chip.model, chip.picker), (ModelShown::Checking, None));
    }
}

/// The question is up while Kumo speaks an ended run's tail, run 7, on pair 1.
fn asked_while_speaking() -> Opened {
    let mut chat = chat_open();
    chat.asked("hello");
    speak(&chat.shell, Some((7, Instant::now() + NEVER)));
    tick(&mut chat.shell, Instant::now());
    chat
}

/// Mutation: an outside press follows the panel's order.
#[test]
fn an_outside_press_stops_only_the_speech_and_leaves_the_question_open() {
    let mut chat = asked_while_speaking();
    press(&mut chat.shell, SpeechEscapeOwner::Outside);
    assert_eq!(speaker_stops(&chat.shell), [(RunId(7), true)]);
    assert!(chat.shell.asking(), "the question stays");
    assert_eq!(controls_of(&chat.controls), []);
}

#[test]
fn a_panel_press_closes_the_question_before_the_speech() {
    let mut chat = asked_while_speaking();
    press(&mut chat.shell, SpeechEscapeOwner::Panel);
    assert!(!chat.shell.asking());
    assert_eq!(speaker_stops(&chat.shell), [], "the speech plays on");
    press(&mut chat.shell, SpeechEscapeOwner::Panel);
    assert_eq!(
        speaker_stops(&chat.shell),
        [(RunId(7), true)],
        "the next press stops it"
    );
}

#[test]
fn the_peek_withholds_stop_while_the_box_asks() {
    let mut chat = asked_while_speaking();
    let now = Instant::now();
    let effect = KeyEffect::EscapeRefused(true);
    chat.shell
        .native(NativeEvent::Keys { stamp: 1, effect }, now);
    assert_eq!(
        chat.shell.escape_control(now),
        None,
        "the question takes Esc"
    );

    chat.shell
        .native(NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)), now);
    assert!(
        chat.shell.asking(),
        "an old Stop pick leaves the question open"
    );
    assert_eq!(speaker_stops(&chat.shell), []);
    assert_eq!(controls_of(&chat.controls), []);

    chat.shell
        .native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
    assert!(!chat.shell.asking(), "the panel's Esc closes the question");
    assert_eq!(chat.shell.escape_control(now), Some((Escape::Stop, 1)));
}

#[test]
fn a_press_on_a_closed_pairs_speech_does_nothing() {
    let mut chat = asked_while_speaking();
    chat.shell.session.as_ref().expect("pair 1 is up").close();
    press(&mut chat.shell, SpeechEscapeOwner::Panel);
    assert!(chat.shell.asking(), "the question stays");
    assert_eq!(speaker_stops(&chat.shell), []);
    assert_eq!(controls_of(&chat.controls), []);
}

/// Run 7's speech on pair 1 keeps a turn out as `active` says the queue holds it: only that
/// speech while `block` is `Speech`, nothing once it is `Open`, and the pair takes turns then.
fn pair_reads(chat: &Opened, block: TurnBlock, active: Option<ActiveRun>) {
    let pair = PairForTests {
        session: 1,
        block,
        active,
        ready: matches!(block, TurnBlock::Open),
        turns: matches!(block, TurnBlock::Open),
    };
    (chat.shell.link.output()).speech_for_tests(|speech| speech.pair = Some(pair));
    let presented = matches!(block, TurnBlock::Speech).then_some(RunId(7));
    let session = chat.shell.session.as_ref().expect("connected");
    session.present_for_tests(presented);
}

/// The box's open chat while run 7's tail speaks on pair 1, its run already ended.
fn speaking_box(t0: Instant) -> Opened {
    let chat = chat_open();
    speak(&chat.shell, Some((7, t0 + NEVER)));
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Ended(RunId(7))));
    chat
}

/// The typed words written so far.
fn written(chat: &Opened) -> Vec<String> {
    (chat.turns().into_iter())
        .map(|frame| match frame {
            DataToBrain::TextSubmit { text, .. }
            | DataToBrain::ReplaceTask { text, .. }
            | DataToBrain::LocalText { text, .. } => text.as_str().to_owned(),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// The pump wakes owed so far.
fn wakes_owed(chat: &Opened) -> usize {
    (chat.shell.owed.iter())
        .filter(|owed| matches!(owed, Owed::Next(Next::Wake(_))))
        .count()
}

/// A send the pair keeps out with no speech to cut and no drain on its pair has nothing to wait
/// on: it is refused busy at once the ordinary way, its words in the box, nothing stopped and no
/// deadline woken for. Mutation: let the drain's drop of a send with no run carry a notice, which
/// refuses it a second time.
#[test]
fn a_send_kept_out_with_no_speech_or_drain_is_refused_busy_at_once() {
    let t0 = Instant::now();
    let mut chat = chat_open();
    let _ = chat.field();
    pair_reads(&chat, TurnBlock::Other, None);
    chat.press("nothing to cut");
    assert_eq!(
        wakes_owed(&chat),
        0,
        "no drain is waited on, so no wake is owed"
    );
    assert_eq!(kept(&chat.box_told()), [Text::TurnBusy]);
    assert_eq!(speaker_stops(&chat.shell), []);
    assert_eq!(chat.turns(), []);
    tick(&mut chat.shell, t0 + WAIT);
    assert_eq!(kept(&chat.box_told()), [], "nothing is refused again later");
}

/// A send over queued speech stops exactly that run's tail once and waits, unsent and still in
/// its box; once the pair takes turns the box is told to send it again. On today's main it goes
/// out over the speech, or is refused busy on a real queued pair. Mutations: no typed cut; no
/// stop; never wake the drain.
#[test]
fn a_send_over_queued_speech_stops_that_run_and_goes_back_to_its_box_once_the_pair_takes_it() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    chat.press("over speech");
    assert_eq!(chat.step().1.len(), 0, "the words wait in the box");
    assert_eq!(chat.turns(), []);
    assert_eq!(speaker_stops(&chat.shell), [(RunId(7), true)]);
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(chat.step().1.len(), 0, "its speech still keeps it out");
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK * 2);
    assert_eq!(cleared(&chat.box_told()), ["over speech"]);
    assert_eq!(written(&chat), ["over speech"]);
    assert_eq!(speaker_stops(&chat.shell), [], "stopped once");
}

/// Speech that never lets the send in refuses it busy at exactly its deadline, its words kept.
/// Mutations: never wake the pump for the drain's deadline; no refusal at the deadline.
#[test]
fn a_send_kept_out_is_refused_busy_at_its_deadline() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    chat.press_at("over speech", t0);
    tick(&mut chat.shell, t0 + Duration::from_millis(2_999));
    let mut wakes = chat.shell.owed.iter().filter_map(|owed| match owed {
        Owed::Next(Next::Wake(at)) => Some(*at),
        _ => None,
    });
    assert_eq!(
        wakes.next_back(),
        Some(t0 + WAIT),
        "the pump wakes at the deadline"
    );
    assert!(chat.box_told().is_empty());
    tick(&mut chat.shell, t0 + WAIT);
    assert_eq!(kept(&chat.box_told()), [Text::TurnBusy]);
}

/// A send the pair takes while another waits gives that one's place up: the waiting words are
/// never sent, even back on their own target. A second box press is accepted only on another
/// slot, so on this path the give-way and the drain's target check are redundant: the press's
/// own step already drops the waiting one. Mutation: drop both; either alone keeps the words
/// unsent, so neither is killed alone.
#[test]
fn an_accepted_send_gives_the_waiting_one_s_place_up() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    chat.press("first");
    drop(chat.step());
    let session = chat.shell.session.as_ref().expect("connected");
    session.present_for_tests(None);
    pair_reads(&chat, TurnBlock::Open, None);
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let (second, _) = chat.mount(2);
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..second },
        words: "second".into(),
        seen: Seen::default(),
    });
    assert_eq!(cleared(&told), ["second"]);
    assert_eq!(written(&chat), ["second"]);
    // Back on Kumo's chat: the first was dropped in the press's own step.
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    tick(&mut chat.shell, t0 + RECHECK);
    assert!(
        chat.box_told().is_empty(),
        "the first gave its place up quietly"
    );
    assert_eq!(chat.turns(), []);
}

/// A send whose box left the chat before its stop could go out gives way at the next wake, so
/// that stop is never sent for it. Mutation: read a waiting send as its box's whatever it shows.
/// (The stop a wake decides goes out in that wake's turn.)
#[test]
fn a_send_its_box_left_stops_nothing() {
    let t0 = Instant::now();
    let mut chat = chat_open();
    speak(&chat.shell, Some((7, t0 + NEVER)));
    // Run 7's state hasn't reached the chat, so its stop waits.
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Live(RunId(7))));
    chat.press("over speech");
    assert_eq!(speaker_stops(&chat.shell), []);
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let leave = NativeEvent::Chat(chat.visit.clone(), chat::Input::Leave);
    assert!(chat.shell.native(leave, t0).is_none());
    tick(&mut chat.shell, t0 + RECHECK);
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Ended(RunId(7))));
    tick(&mut chat.shell, t0 + RECHECK * 2);
    assert_eq!(speaker_stops(&chat.shell), []);
    assert_eq!(chat.step().1.len(), 0);
}

/// A send whose pair holds another run's speech by the time it is read is refused as not sent,
/// not as busy: its words stay in the box and the drain ends. Mutation: map the drain's failure
/// notice back to the busy one.
#[test]
fn a_send_whose_speech_was_succeeded_is_refused_not_sent() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    chat.press("over speech");
    drop(chat.step());
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Ended(RunId(8))));
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(kept(&chat.box_told()), [Text::TurnNotSent]);
    assert_eq!(chat.turns(), []);
}

/// A task that starts working while the send waits refuses it with that notice, its words kept.
/// Mutation: skip the task check in the wake's read.
#[test]
fn a_task_working_meanwhile_refuses_the_waiting_send() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    chat.press("over speech");
    drop(chat.step());
    let _ = (chat.shell).apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(kept(&chat.box_told()), [Text::AnotherTaskWorking]);
}

/// A waiting send goes on when its pair takes turns, not when it would take only a hold.
/// Mutation: read either kind's readiness for a waiting send.
#[test]
fn a_waiting_send_goes_on_only_once_its_pair_takes_turns() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    chat.press("over speech");
    pair_reads(&chat, TurnBlock::Open, None);
    let holds_only = PairForTests {
        session: 1,
        block: TurnBlock::Open,
        active: None,
        ready: true,
        turns: false,
    };
    (chat.shell.link.output()).speech_for_tests(|speech| speech.pair = Some(holds_only));
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(written(&chat), Vec::<String>::new());
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK * 2);
    assert_eq!(written(&chat), ["over speech"]);
}

/// A stop a wake decides, once the run's state lets it, goes out in that wake's turn. Mutation:
/// leave it for the stops' next turn.
#[test]
fn a_stop_a_wake_decides_goes_out_in_that_turn() {
    let t0 = Instant::now();
    let mut chat = chat_open();
    speak(&chat.shell, Some((7, t0 + NEVER)));
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Live(RunId(7))));
    chat.press("over speech");
    assert_eq!(
        speaker_stops(&chat.shell),
        [],
        "run 7's state hasn't reached the chat"
    );
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Ended(RunId(7))));
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(speaker_stops(&chat.shell), [(RunId(7), true)]);
}

/// A question typed while Kumo reads out a fully written answer ends that answer's drawing as well
/// as its voice: the question goes once the pair is quiet, and neither before nor after its own run
/// starts does the old answer's waiting step show. Mutation: stop a typed question's speech as a
/// hold's, by its voice alone.
#[test]
fn a_question_over_a_written_answer_ends_its_drawing_too() {
    use kumochi_shell_core::presenter::fixture::{activated, rect};
    use kumochi_shell_core::presenter::owner::Port as _;

    const OLD: SceneId = SceneId(10);
    let t0 = Instant::now();
    let jobs = crate::drawing::tests::Jobs::default();
    let (painter, _stage) = stage::painter();
    let mut chat = chat_open_with(|link| {
        let queued = crate::drawing::tests::queued(&jobs);
        Shell::drawing(link, Drawings::new(staged(), painter, queued, system_dark))
    });
    chat.shell.apply(LinkEvent::ScenesV1 {
        generation: 1,
        scenes: Bounded::default(),
    });
    chat.shell.apply(run_state(1, 7, Phase::Answering));
    chat.shell.apply(begin(1, OLD, 10));
    let waiting = DataToShell::SceneStepCommit {
        run: RunId(7),
        scene: OLD,
        index: 0,
        step: rect("a"),
        speech: None,
    };
    chat.shell.apply(scene(1, waiting, 20));
    chat.shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::ReplyWritten { run: RunId(7) },
        bytes: 2,
    });
    speak(&chat.shell, Some((7, t0 + NEVER)));
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Live(RunId(7))));
    chat.press("something else");
    assert_eq!(speaker_stops(&chat.shell), [(RunId(7), false)]);
    assert_eq!(
        written(&chat),
        Vec::<String>::new(),
        "it waits for the quiet"
    );
    assert_eq!(chat.shell.chat.runs().stoppable(), None, "run 7 is fenced");
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(written(&chat), ["something else"]);
    chat.shell
        .apply(accepted_turn(1, 8, RunOrigin::Typed { turn: 1 }));
    super::super::drawing_tests::prepare(&mut chat.shell, &jobs);
    let shown = (chat.shell).drive(|driver| activated(driver.presenter(), OLD));
    assert_eq!(shown, Some(0), "the old answer's waiting step never shows");
}

/// The task Kumo's note says stopped, and its stopped run.
const STOPPED: (ThreadId, RunId) = (ThreadId(5), RunId(4));

/// The stopped task as Kumo's list reads it, titled `title`, its latest run `latest`, interrupted.
fn stopped_row(title: &str, latest: RunId) -> ThreadRow {
    ThreadRow {
        id: STOPPED.0,
        title: title.into(),
        updated_ms: 5,
        kind: ThreadKind::Thread,
        choice: None,
        task: Some(TaskFact {
            latest_run: Some(TaskRun {
                id: latest,
                outcome: TaskRunOutcome::Interrupted,
            }),
            last_activity_ms: 5,
            state: TaskState::NeedsYou,
        }),
        last_line: String::new(),
        app: None,
    }
}

impl Opened {
    /// Kumo's history reads its note, event 1, that the user's turn stopped the task's run.
    fn noted(&mut self) {
        self.stored(PageEventKind::TaskStopped {
            thread: STOPPED.0,
            run: STOPPED.1,
        });
    }

    /// Answers each list read Kumo's chat asks for with `rows`; false when it asked for none.
    fn listed(&mut self, rows: &[ThreadRow]) -> bool {
        let mut asked = false;
        loop {
            self.step();
            let Some(request) =
                std::iter::from_fn(|| self.sent.try_recv().ok()).find_map(|frame| match frame {
                    DataToBrain::PageRequest {
                        request,
                        page: PageOf::Threads { .. },
                    } => Some(request),
                    _ => None,
                })
            else {
                return asked;
            };
            asked = true;
            let _ = self.shell.apply(LinkEvent::Data {
                generation: 1,
                bytes: 40,
                message: DataToShell::ThreadList {
                    request,
                    threads: rows.to_vec(),
                    next: None,
                },
            });
        }
    }

    /// The note as the conversation reads it now: its line, and whether Carry on shows.
    fn note(&self) -> (String, bool) {
        let row = self.shell.chat.stopped_row(EventId(1), &catalog());
        (row.line, row.waiting)
    }

    /// Why the note's last Carry on wasn't sent, as the note reads it.
    fn note_refused(&self) -> Option<String> {
        (self.shell.chat.stopped_row(EventId(1), &catalog())).refused
    }

    /// Presses the note's Carry on, then settles the pump.
    fn carry_on(&mut self) -> (Option<Composer>, Vec<Told>) {
        let input = chat::Input::CarryOn(EventId(1));
        let _ = self
            .shell
            .native(NativeEvent::Chat(self.visit.clone(), input), Instant::now());
        self.step()
    }

    fn target(&self) -> Target {
        self.shell.chat.runs_mut().target()
    }
}

const UNNAMED: &str = "A task stopped so I could answer.";

/// Kumo's chat reads no list until its history holds a stopped task's note, then names the task
/// from its own list. While the task waits on that stop, Carry on lends it input's target, sends
/// "Carry on." there once, and returns input to Kumo once the brain names the run; the second
/// press's refusal leaves the note with it. Mutation: drop `carry_on_named`.
#[test]
fn carry_on_from_kumos_note_lends_the_task_once_and_returns_input_when_named() {
    let mut chat = chat_open();
    assert!(!chat.listed(&[]), "no note, no list read");
    chat.noted();
    assert_eq!(
        chat.note(),
        (UNNAMED.into(), false),
        "before its row is read"
    );
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    assert_eq!(
        chat.note(),
        ("Pricing notes stopped so I could answer.".into(), true)
    );
    chat.carry_on();
    chat.carry_on();
    assert_eq!(
        chat.turns(),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(STOPPED.0),
            text: "Carry on.".into(),
        }],
        "the second press sends nothing"
    );
    assert_eq!(
        chat.note_refused().as_deref(),
        Some("Still answering earlier messages. Try again in a moment.")
    );
    assert_eq!(
        chat.target(),
        Target::Task(STOPPED.0),
        "a hold before the brain answers goes to the task"
    );
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(6),
        thread: STOPPED.0,
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    chat.step();
    assert_eq!(chat.target(), Target::Kumo);
    assert_eq!(
        chat.note(),
        ("Pricing notes stopped so I could answer.".into(), false),
        "carried on, only the first sentence stays"
    );
    assert_eq!(chat.note_refused(), None, "the press it refused went");
}

/// Carry on from Kumo's note while a hold of Kumo's box thinks: the selection retires the hold
/// once, through Voice, before the turn is sent, so the turn goes in the same event.
#[test]
fn carry_on_from_kumos_note_retires_the_thinking_hold_before_submitting() {
    let mut chat = chat_open();
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    hold_tests::thinking_in_chat(&mut chat.shell);
    assert!(chat.note().1);
    chat.carry_on();
    assert_eq!(
        chat.turns(),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(STOPPED.0),
            text: "Carry on.".into(),
        }]
    );
    assert_eq!(chat.target(), Target::Task(STOPPED.0));
    hold_tests::assert_chat_hold_retired(&chat.shell, &chat.controls);
}

/// Carry on whose task holds a delete slot is refused: the thinking hold stays Voice's with no
/// cancel, until its run answers.
#[test]
fn a_refused_carry_on_preserves_the_thinking_hold_until_answering() {
    let mut chat = chat_open();
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    assert!(chat.shell.chat.runs_mut().confirm_delete(STOPPED.0));
    hold_tests::thinking_in_chat(&mut chat.shell);
    chat.carry_on();
    assert_eq!(chat.turns(), []);
    assert!(chat.shell.hold.state.owns(GestureId(1)));
    assert_eq!(hold_tests::gesture_cancels(&chat.controls), []);
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(1),
        phase: Phase::Answering,
        error: None,
        origin: Some(RunOrigin::Hold {
            gesture: GestureId(1),
        }),
    });
    assert!(!chat.shell.hold.state.owns(GestureId(1)));
    assert_eq!(hold_tests::gesture_cancels(&chat.controls), []);
}

/// A Carry on from Kumo's note that can't go, pressed again while the first goes, says why on
/// that note in its own words and tells no box, until the note stops offering Carry on.
/// Mutations: keep the refusal for another control than the note that pressed; show it once the
/// note no longer waits.
#[test]
fn a_refused_carry_on_from_kumos_note_says_so_on_the_note_alone() {
    let mut chat = chat_open();
    let _ = chat.field();
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    let (_, told) = chat.carry_on();
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(chat.note_refused(), None);
    let (_, told) = chat.carry_on();
    assert!(told.is_empty(), "no box is told: {told:?}");
    assert_eq!(
        chat.note_refused().as_deref(),
        Some("Still answering earlier messages. Try again in a moment.")
    );
    assert_eq!(chat.turns().len(), 1);
    // The task moves on by a run no press named: the refusal goes with the note's Carry on.
    let _ = chat.shell.apply(run_state(STOPPED.0.0, 9, Phase::Thinking));
    chat.step();
    assert!(!chat.note().1);
    assert_eq!(chat.note_refused(), None);
}

/// With another task working, the note's Carry on asks first: Not now sends nothing and returns
/// input to Kumo, and Send and stop it replaces that task's run with "Carry on.".
#[test]
fn carry_on_from_kumos_note_asks_first_while_another_task_works() {
    let mut chat = chat_open();
    let _ = chat.field();
    chat.noted();
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    let (composer, told) = chat.carry_on();
    assert_eq!(composer.and_then(|c| c.asking).map(|a| a.task), Some(None));
    assert!(told.is_empty());
    assert_eq!(chat.target(), Target::Task(STOPPED.0));
    chat.not_now();
    chat.step();
    assert_eq!(chat.target(), Target::Kumo);
    assert_eq!(chat.turns(), []);
    assert_eq!(controls_of(&chat.controls), []);

    chat.carry_on();
    chat.confirm("");
    chat.step();
    assert_eq!(
        chat.turns(),
        [DataToBrain::ReplaceTask {
            turn: 1,
            target: Some(STOPPED.0),
            working: TASK,
            text: "Carry on.".into(),
        }]
    );
}

/// The note reads the task's title as it is now: a rename shows the new name, and once the task
/// is deleted the note keeps no title and offers nothing.
#[test]
fn kumos_note_follows_a_rename_and_keeps_no_title_once_the_task_is_deleted() {
    let mut chat = chat_open();
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    let _ = chat.shell.apply(LinkEvent::ThreadsChanged);
    assert!(chat.listed(&[stopped_row("Pricing, final", STOPPED.1)]));
    assert_eq!(
        chat.note(),
        ("Pricing, final stopped so I could answer.".into(), true)
    );
    let _ = chat.shell.apply(LinkEvent::ThreadDeleted {
        generation: 1,
        thread: STOPPED.0,
        outcome: Deleted::Hidden,
        last_run: Some(STOPPED.1),
    });
    chat.step();
    assert_eq!(chat.note(), (UNNAMED.into(), false));
    chat.carry_on();
    assert_eq!(chat.turns(), []);
}

/// A row a run state may have moved never offers Carry on: the task ran again and finished since
/// its row was read, so only the first sentence shows and a press sends nothing.
#[test]
fn a_row_a_run_state_moved_never_offers_carry_on() {
    let mut chat = chat_open();
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    let _ = chat.shell.apply(run_state(STOPPED.0.0, 6, Phase::Done));
    chat.step();
    assert_eq!(
        chat.note(),
        ("Pricing notes stopped so I could answer.".into(), false)
    );
    let (_, told) = chat.carry_on();
    assert!(told.is_empty(), "nothing is lent, so nothing is refused");
    assert_eq!(chat.turns(), []);
    assert_eq!(chat.target(), Target::Kumo);
}

/// Kumo's own answer moves only Kumo's row, so the note keeps its second sentence and Carry on
/// while the list is read again.
#[test]
fn kumos_own_answer_keeps_the_note_waiting() {
    let mut chat = chat_open();
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    let _ = chat.shell.apply(run_state(1, 9, Phase::Thinking));
    chat.step();
    assert_eq!(
        chat.note(),
        ("Pricing notes stopped so I could answer.".into(), true)
    );
}

/// A task left open in Tasks doesn't take over Kumo's chat when the note's Carry on lends it the
/// target: Kumo's conversation stays shown while the question is open and while the turn is owed.
#[test]
fn a_task_left_open_in_tasks_keeps_kumos_conversation_while_lent() {
    let mut chat = chat_open();
    let _ = chat.field();
    let tasks = Visit::new(Host::Panel(1));
    for input in [
        chat::TasksInput::Enter(String::new()),
        chat::TasksInput::Open(Open::Task(STOPPED.0)),
        chat::TasksInput::Leave,
    ] {
        let _ = chat
            .shell
            .native(NativeEvent::Tasks(tasks.clone(), input), Instant::now());
        chat.step();
    }
    chat.noted();
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    let shown = |chat: &Opened| chat.shell.chat.read(|threads, _, _| threads.open);
    let (composer, _) = chat.carry_on();
    assert!(composer.and_then(|c| c.asking).is_some());
    assert_eq!(chat.target(), Target::Task(STOPPED.0));
    assert_eq!(
        shown(&chat),
        Some(ThreadId(1)),
        "while the question is open"
    );
    chat.confirm("");
    chat.step();
    assert_eq!(chat.turns().len(), 1);
    assert_eq!(chat.target(), Target::Task(STOPPED.0));
    assert_eq!(shown(&chat), Some(ThreadId(1)), "while the turn is owed");
}
