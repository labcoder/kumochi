//! A stored drawing from history through the pump: the real press, the request its history
//! sends, the replay, the picture the host is given, and each end of the owner's right to show it.

use async_channel::Receiver;
use kumochi_protocol::message::{
    ControlToBrain, DataToBrain, EventId, PageEvent, PageEventKind, PageOf, SceneDescriptorV1,
    ScenePreviewChunk, ScenePreviewPart, SceneSnapshotChunk, TaskState,
};
use kumochi_render::fixture::{self as stage, Asked};
use kumochi_render::{HostId, Outcome};
use kumochi_scene::SceneEvent;
use kumochi_shell_core::escape::SpeechEscapeOwner;
use kumochi_shell_core::runs::Models;
use kumochi_shell_core::tasks::Open;

use super::tasks::{intend, listed, task, wall_ms};
use super::*;
use crate::drawing::Drawings;
use crate::drawing::tests::{Jobs, queued, staged, system_dark};
use crate::platform::shell::chat::{self, Host, TasksInput, Visit};
use crate::platform::shell::drawing_tests::{answered_paint, key_escape, opens, prepare};

const SCENE: SceneId = SceneId(7);
/// A second stored drawing in the same history.
const OTHER: SceneId = SceneId(8);
const KUMO: ThreadId = ThreadId(1);

struct Drawn {
    shell: Shell,
    sent: Receiver<DataToBrain>,
    heard: Receiver<ControlToBrain>,
    stage: stage::Stage,
    jobs: Jobs,
    visit: Visit,
}

/// A drawing shell on pair 1 with the typing panel open on Kumo's chat, whose history names
/// `SCENE`'s stored drawing.
fn kumo_named() -> Drawn {
    let mut drawn = drawing_shell();
    let read = drawn.events_read(KUMO);
    drawn.page(read, KUMO);
    drawn
}

fn drawing_shell() -> Drawn {
    let (mut link, sent) = LinkHandle::recording();
    let heard = link.record_controls();
    let jobs = Jobs::default();
    let (painter, stage) = stage::painter();
    let drawings = Drawings::new(staged(), painter, queued(&jobs), system_dark);
    let (mut shell, _) = place(Shell::drawing(link, drawings), Instant::now());
    shell.delete_everything = true;
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(LinkEvent::ScenesV1 {
        generation: 1,
        scenes: Bounded::default(),
    });
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let visit = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(visit.clone(), chat::Input::Enter),
        Instant::now(),
    );
    shell.chat_settle(Instant::now());
    drop(controls(&heard));
    Drawn {
        shell,
        sent,
        heard,
        stage,
        jobs,
        visit,
    }
}

impl Drawn {
    /// The events read the pump sent for `thread`.
    fn events_read(&self, thread: ThreadId) -> u32 {
        std::iter::from_fn(|| self.sent.try_recv().ok())
            .find_map(|frame| match frame {
                DataToBrain::PageRequest {
                    request,
                    page: PageOf::Events { thread: read, .. },
                } if read == thread => Some(request),
                _ => None,
            })
            .expect("the history is read")
    }

    /// `thread`'s history, a stored step of `SCENE` and one of `OTHER`.
    fn page(&mut self, request: u32, thread: ThreadId) {
        let step = |id, scene| PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: Some(RunId(1)),
            kind: PageEventKind::NoVisual { scene },
            text: String::new(),
            cut: false,
            written: false,
        };
        let _ = self.shell.apply(LinkEvent::Data {
            generation: 1,
            bytes: 40,
            message: DataToShell::Page {
                request,
                thread,
                next: None,
                events: vec![step(2, OTHER), step(1, SCENE)],
            },
        });
        self.shell.chat_settle(Instant::now());
    }

    /// The row's Show drawing for `SCENE`, as the view sends it, and the preview requests the
    /// pump sent.
    fn press(&mut self) -> Vec<(u32, ThreadId, SceneId)> {
        self.press_on(SCENE)
    }

    fn press_on(&mut self, scene: SceneId) -> Vec<(u32, ThreadId, SceneId)> {
        let input = chat::Input::ShowDrawing(scene);
        let _ = (self.shell).native(NativeEvent::Chat(self.visit.clone(), input), Instant::now());
        self.shell.chat_settle(Instant::now());
        self.sent_previews()
    }

    /// The preview requests the pump sent since the last read.
    fn sent_previews(&self) -> Vec<(u32, ThreadId, SceneId)> {
        std::iter::from_fn(|| self.sent.try_recv().ok())
            .filter_map(|frame| match frame {
                DataToBrain::ScenePreviewRequest {
                    request,
                    thread,
                    scene,
                } => Some((request, thread, scene)),
                _ => None,
            })
            .collect()
    }

    /// [`Drawn::opened`] and its first paint, one picture.
    fn shown(&mut self, thread: ThreadId) -> HostId {
        let host = self.opened(thread);
        let painted = answered_paint(&self.stage, None, (host, 1));
        self.shell.stage(painted);
        self.shell.drawn();
        assert!(self.preview().1, "its still is installed");
        host
    }

    /// The press, its whole log arriving for `thread`, its replay and the host opened for it,
    /// its first paint out.
    fn opened(&mut self, thread: ThreadId) -> HostId {
        let [(request, asked, SCENE)] = self.press()[..] else {
            panic!("one request");
        };
        assert_eq!(asked, thread);
        self.reply(request, thread);
        assert_eq!(prepare(&mut self.shell, &self.jobs), 1, "the replay");
        self.shell.drawn();
        let [(host, opened)] = opens(&self.stage)[..] else {
            panic!("the still opens the host once");
        };
        self.shell.stage(self.stage.opened(host, opened));
        self.shell.drawn();
        assert_eq!(self.preview(), (Some(request), true));
        host
    }

    fn reply(&mut self, request: u32, thread: ThreadId) {
        self.answer(whole(request, thread, SCENE));
    }

    fn answer(&mut self, message: DataToShell) {
        let _ = self.shell.apply(LinkEvent::Data {
            generation: 1,
            bytes: 200,
            message,
        });
        self.shell.drawn();
        self.shell.chat_settle(Instant::now());
    }

    /// The presenter's stored drawing, and whether its still is installed.
    fn preview(&mut self) -> (Option<u32>, bool) {
        self.shell
            .drive(|driver| (driver.preview(), driver.preview_shown()))
            .expect("a drawing owner")
    }

    /// The pump's settle and the host's after it, as its loop runs them.
    fn settle(&mut self) {
        self.shell.chat_settle(Instant::now());
        self.shell.drawn();
    }

    /// The active ask's id.
    fn ask(&self) -> Option<u32> {
        self.shell.chat.read(|threads, _, _| threads.drawing_ask())
    }

    fn retired(&self, host: HostId) -> bool {
        self.stage
            .controls()
            .iter()
            .any(|asked| matches!(asked, Asked::Retire { host: retired, .. } if *retired == host))
    }
}

fn refused(request: u32) -> DataToShell {
    DataToShell::ScenePreview {
        request,
        thread: KUMO,
        part: ScenePreviewPart::Refused,
    }
}

fn whole(request: u32, thread: ThreadId, scene: SceneId) -> DataToShell {
    DataToShell::ScenePreview {
        request,
        thread,
        part: ScenePreviewPart::Chunk(ScenePreviewChunk {
            descriptor: Some(SceneDescriptorV1::new(scene, 1, 1, 1).expect("one step")),
            chunk: SceneSnapshotChunk {
                scene,
                revision: 1,
                ordinal: 0,
                header: Some(header()),
                events: Bounded::new(vec![SceneEvent::Step {
                    revision: 1,
                    step: std::sync::Arc::new(rect("stored")),
                }])
                .expect("one event"),
                last: true,
            },
        }),
    }
}

/// Show drawing in Kumo's chat asks Kumo's history, replays the log, gives the host one picture,
/// and Esc takes only the drawing down, though an answer is running: the panel stays, nothing is
/// told to the brain, and the host retires. Mutations: drop `show_drawing`'s ask; let Esc go on
/// to the running answer.
#[test]
fn a_press_in_kumos_chat_paints_one_picture_and_esc_takes_only_it_down() {
    let mut drawn = kumo_named();
    let host = drawn.shown(KUMO);
    let _ = drawn.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: KUMO,
        phase: kumochi_protocol::message::Phase::Thinking,
        error: None,
        origin: None,
    });
    key_escape(&mut drawn.shell, SpeechEscapeOwner::Panel);
    drawn.settle();
    assert_eq!(drawn.preview(), (None, false));
    assert!(drawn.shell.panel().is_some(), "the panel stays");
    assert!(drawn.retired(host));
    assert_eq!(controls(&drawn.heard), []);
}

/// Another app in front takes a shown drawing down as Hide does: the brain hears nothing, the row
/// offers it again and it shows again. One that hasn't painted yet shows over the new app.
#[test]
fn an_app_switch_takes_a_shown_drawing_down_and_it_can_be_shown_again() {
    let front = |drawn: &mut Drawn, process| {
        let next =
            (drawn.shell).native(NativeEvent::Front(process, Instant::now()), Instant::now());
        assert!(next.is_none());
        drawn.settle();
    };
    let mut drawn = kumo_named();
    front(&mut drawn, u32::MAX);
    let host = drawn.shown(KUMO);
    front(&mut drawn, std::process::id());
    front(&mut drawn, u32::MAX);
    assert!(
        drawn.preview().1,
        "the panel took the front and gave it back"
    );
    front(&mut drawn, u32::MAX - 1);
    assert_eq!(drawn.preview(), (None, false));
    assert_eq!(drawn.ask(), None, "taken down, not failed");
    assert!(drawn.retired(host));
    assert_eq!(controls(&drawn.heard), []);
    drop(drawn.stage.controls());
    assert_eq!(drawn.press().len(), 1, "History still offers it");

    let mut drawn = kumo_named();
    front(&mut drawn, u32::MAX);
    let host = drawn.opened(KUMO);
    front(&mut drawn, u32::MAX - 1);
    assert!(drawn.preview().1, "its first paint is still out");
    let painted = answered_paint(&drawn.stage, None, (host, 1));
    drawn.shell.stage(painted);
    drawn.settle();
    assert!(drawn.preview().1, "first presented over the new app");
    front(&mut drawn, u32::MAX);
    assert_eq!(drawn.preview(), (None, false), "shown over the last app");

    // Presented over the last app, with its receipt still queued behind the switch.
    let mut drawn = kumo_named();
    front(&mut drawn, u32::MAX);
    let host = drawn.opened(KUMO);
    let painted = answered_paint(&drawn.stage, None, (host, 1));
    front(&mut drawn, u32::MAX - 1);
    drawn.shell.stage(painted);
    drawn.settle();
    assert_eq!(drawn.preview(), (None, false));
    assert_eq!(drawn.ask(), None, "taken down, not failed");
    assert_eq!(controls(&drawn.heard), []);
}

/// Leaving the conversation that asked takes its drawing down, and a Hide from another visit
/// takes nothing; a replay that answers after the visit left never reaches the host.
/// Mutations: skip the visit check; let any visit's Hide count; follow the owner only in
/// `chat_settle`.
#[test]
fn leaving_the_asking_visit_takes_its_drawing_down() {
    let mut drawn = kumo_named();
    let [(request, ..)] = drawn.press()[..] else {
        panic!("one request");
    };
    drawn.reply(request, KUMO);
    let _ = (drawn.shell).native(
        NativeEvent::Chat(drawn.visit.clone(), chat::Input::Leave),
        Instant::now(),
    );
    assert_eq!(
        prepare(&mut drawn.shell, &drawn.jobs),
        1,
        "the replay answers"
    );
    drawn.shell.drawn();
    assert_eq!(opens(&drawn.stage), [], "the host never opens");
    assert_eq!(drawn.preview(), (None, false));

    let mut drawn = kumo_named();
    let host = drawn.shown(KUMO);
    let stale = Visit::new(Host::Panel(1));
    let ask = drawn.ask().expect("the shown drawing's ask");
    let _ = (drawn.shell).native(
        NativeEvent::Chat(stale, chat::Input::HideDrawing(ask)),
        Instant::now(),
    );
    drawn.settle();
    assert!(drawn.preview().1, "another visit's Hide");
    let _ = (drawn.shell).native(
        NativeEvent::Chat(drawn.visit.clone(), chat::Input::Leave),
        Instant::now(),
    );
    drawn.settle();
    assert_eq!(drawn.preview(), (None, false));
    assert!(drawn.retired(host));
}

/// A task the conversation shows asks the task's history, for the task's thread. Mutation: ask
/// Kumo's history.
#[test]
fn a_press_in_a_task_asks_the_tasks_history() {
    let mut drawn = drawing_shell();
    let tasks = Visit::new(Host::Panel(1));
    let _ = drawn.shell.native(
        NativeEvent::Tasks(tasks.clone(), TasksInput::Enter(String::new())),
        Instant::now(),
    );
    drawn.shell.chat_settle(Instant::now());
    listed(
        &mut drawn.shell,
        2,
        vec![task(4, TaskState::Done, wall_ms() - 30)],
    );
    let _ = intend(
        &mut drawn.shell,
        &tasks,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    drawn.shell.chat_settle(Instant::now());
    let read = drawn.events_read(ThreadId(4));
    drawn.page(read, ThreadId(4));
    let [(_, ThreadId(4), SCENE)] = drawn.press()[..] else {
        panic!("the task's drawing is asked for");
    };
}

/// Esc while the parts are still arriving cancels the ask and takes nothing else: the panel
/// stays, and the parts that land after it show nothing. Mutation: leave Esc to the panel.
#[test]
fn esc_while_the_parts_arrive_cancels_the_ask_alone() {
    let mut drawn = kumo_named();
    let [(request, ..)] = drawn.press()[..] else {
        panic!("one request");
    };
    key_escape(&mut drawn.shell, SpeechEscapeOwner::Panel);
    assert!(drawn.shell.panel().is_some(), "the panel stays");
    drawn.reply(request, KUMO);
    assert_eq!(prepare(&mut drawn.shell, &drawn.jobs), 0, "nothing replays");
    assert_eq!(drawn.preview(), (None, false));
    assert_eq!(controls(&drawn.heard), []);
}

/// A Clear of Kumo's chat takes a shown drawing down once it is asked for, before its receipt,
/// and the pump wakes at once for the host; an erase once requested does the same. Mutations:
/// fence on the receipt only; no wake.
#[test]
fn a_pending_clear_or_erase_takes_the_drawing_down() {
    let mut drawn = kumo_named();
    let host = drawn.shown(KUMO);
    let sent = drawn
        .shell
        .chat
        .runs_mut()
        .confirm_clear_main_chat(|_| true);
    assert_eq!(sent, Ok(()));
    drawn.shell.owed.clear();
    drawn.shell.chat_settle(Instant::now());
    assert!(
        drawn
            .shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Wake(_)))),
        "the host follows at once"
    );
    drawn.shell.drawn();
    assert_eq!(drawn.preview(), (None, false));
    assert!(drawn.retired(host));

    let mut drawn = kumo_named();
    let host = drawn.shown(KUMO);
    let opening = drawn.shell.opening.expect("the open profile's opening");
    let confirm = SettingsPress::ConfirmErase {
        opening,
        models: Models::Keep,
    };
    drawn.shell.native(
        NativeEvent::Typing(TypingEvent::Settings(1, confirm)),
        Instant::now(),
    );
    assert!(drawn.shell.inert());
    drawn.settle();
    assert_eq!(drawn.preview(), (None, false));
    assert!(drawn.retired(host));
}

/// A stored drawing whose paint fails, with no tick after it, returns the host at once and tells
/// the brain nothing. Mutation: resample only on a failure's effects.
#[test]
fn a_failed_paint_of_the_stored_drawing_returns_the_host() {
    let mut drawn = kumo_named();
    let host = drawn.opened(KUMO);
    let failed = drawn
        .stage
        .answer(Outcome::Failed(kumochi_render::Failure::Build), None)
        .expect("a paint to fail");
    drawn.shell.stage(failed);
    drawn.shell.drawn();
    assert_eq!(drawn.preview(), (None, false));
    assert!(drawn.retired(host));
    assert_eq!(controls(&drawn.heard), []);
}

/// A refused ask leaves its row's retry but takes no Esc: plain Esc is let go and the next press
/// goes on, as does one after live drawing took the host from a shown drawing. Mutation: count
/// the retry notice as an active drawing.
#[test]
fn a_drawing_that_could_not_show_takes_no_esc() {
    let mut drawn = kumo_named();
    let [(request, ..)] = drawn.press()[..] else {
        panic!("one request");
    };
    assert!(
        drawn.shell.escape_held(Instant::now()),
        "held while it comes"
    );
    drawn.answer(DataToShell::ScenePreview {
        request,
        thread: KUMO,
        part: ScenePreviewPart::Refused,
    });
    drawn.settle();
    let unavailable = drawn
        .shell
        .chat
        .read(|threads, _, _| threads.drawing_preview(SCENE).map(|(preview, _)| preview));
    assert_eq!(
        unavailable,
        Some(kumochi_shell_core::threads::Preview::Unavailable)
    );
    assert!(!drawn.shell.preview_up());
    assert!(!drawn.shell.escape_held(Instant::now()), "Esc is let go");

    let mut drawn = kumo_named();
    let _ = drawn.shown(KUMO);
    let _ = drawn.shell.apply(LinkEvent::SceneData {
        generation: 1,
        frame: kumochi_scene::deferred::Deferred::new(
            DataToShell::SceneBegin {
                scene: SceneId(1),
                header: header(),
            },
            0,
        ),
        bytes: 40,
    });
    drawn.settle();
    assert_eq!(drawn.preview(), (None, false), "live drawing took the host");
    assert!(
        !drawn.shell.preview_up(),
        "the next Esc goes to the live drawing"
    );
}

/// A replay that answers after the pair closed, before its end reaches the pump, never opens the
/// host. Mutation: admit a drawing without an open pair.
#[test]
fn a_replay_after_the_pair_closed_never_opens_the_host() {
    let mut drawn = kumo_named();
    let [(request, ..)] = drawn.press()[..] else {
        panic!("one request");
    };
    drawn.reply(request, KUMO);
    drawn.shell.session.as_ref().expect("connected").close();
    assert_eq!(
        prepare(&mut drawn.shell, &drawn.jobs),
        1,
        "the replay answers"
    );
    drawn.shell.drawn();
    assert_eq!(opens(&drawn.stage), [], "the host never opens");
    assert_eq!(drawn.preview(), (None, false));
}

/// A row's Cancel for an ask since replaced takes nothing: the newer drawing still shows.
/// Mutation: let any Cancel or Hide at the visit count.
#[test]
fn a_stale_cancel_leaves_the_newer_drawing() {
    let mut drawn = kumo_named();
    let [_] = drawn.press()[..] else {
        panic!("one request");
    };
    let first = drawn.ask().expect("the first ask");
    let [(request, KUMO, OTHER)] = drawn.press_on(OTHER)[..] else {
        panic!("the second drawing is asked for");
    };
    let _ = (drawn.shell).native(
        NativeEvent::Chat(drawn.visit.clone(), chat::Input::HideDrawing(first)),
        Instant::now(),
    );
    drawn.settle();
    assert_ne!(drawn.ask(), None, "the newer ask stands");
    drawn.answer(whole(request, KUMO, OTHER));
    assert_eq!(
        prepare(&mut drawn.shell, &drawn.jobs),
        1,
        "the newer drawing replays"
    );
    drawn.shell.drawn();
    assert_eq!(drawn.preview(), (Some(request), true));
}

/// With plain Esc refused and an answer running, the peek offers no Stop while a stored drawing
/// takes the press, since a press would only hide it; the row's Hide does. Mutation: project the
/// ordinary decision.
#[test]
fn the_esc_fallback_offers_no_stop_it_would_not_do() {
    let mut drawn = kumo_named();
    let _ = drawn.shown(KUMO);
    let _ = drawn.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: KUMO,
        phase: kumochi_protocol::message::Phase::Thinking,
        error: None,
        origin: None,
    });
    drawn.shell.plain_escape.refused = true;
    assert_eq!(drawn.shell.escape_control(Instant::now()), None);
    let ask = drawn.ask().expect("the shown drawing's ask");
    let _ = (drawn.shell).native(
        NativeEvent::Chat(drawn.visit.clone(), chat::Input::HideDrawing(ask)),
        Instant::now(),
    );
    drawn.settle();
    assert_eq!(drawn.preview(), (None, false));
    assert!(drawn.shell.chat.runs().working(), "the answer still runs");
}

/// A press while all four read slots are busy keeps its ask, and sends it once a slot frees.
/// Mutations: drop an ask that found no slot; never retry it.
#[test]
fn an_ask_waits_for_a_read_slot_and_sends_when_one_frees() {
    let mut drawn = kumo_named();
    let mut requests = Vec::new();
    for scene in [SCENE, OTHER, SCENE, OTHER] {
        requests.extend(
            drawn
                .press_on(scene)
                .into_iter()
                .map(|(request, ..)| request),
        );
    }
    assert_eq!(requests.len(), 4, "each press took a slot");
    assert!(drawn.press_on(SCENE).is_empty(), "all four slots busy");
    assert!(drawn.ask().is_some(), "the ask stands");
    drawn.answer(refused(requests[0]));
    drawn.settle();
    let [(_, KUMO, SCENE)] = drawn.sent_previews()[..] else {
        panic!("the waiting ask goes");
    };
}
