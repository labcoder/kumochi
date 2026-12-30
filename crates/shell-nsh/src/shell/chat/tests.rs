use kumochi_protocol::message::{DockPosition, EraseState, Incarnation, RunId, ThreadId};
use kumochi_shell_core::link::{LinkHandle, Session};

use super::super::tests::settings_at;
use super::*;

impl Chat {
    pub(crate) fn card_route(&self) -> (Option<Visit>, Option<Visit>, task_intent::Open) {
        let m = self.0.borrow();
        (m.tasks.clone(), m.visit.clone(), m.overview.open())
    }

    pub(crate) fn card_owner(&self) -> (Target, u64, Option<ThreadId>, bool) {
        let m = self.0.borrow();
        (
            m.runs.target(),
            m.runs.revision(),
            m.lent,
            m.runs.turn_owed(),
        )
    }
}

/// Carry on and Repeat send the button's own words, so the draft still there keeps the line that its
/// screen came off. Mutation: drop the line with any send from its conversation.
#[test]
fn a_canned_send_leaves_the_drafts_dropped_screen_line() {
    use kumochi_shell_core::custody::{Pressed, Reader, SlotKey};
    use kumochi_shell_core::presence::typing::Admission;

    let mut shell = Shell::new(LinkHandle::detached());
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let mut m = shell.chat.0.borrow_mut();
    m.compose.screen_gone = vec![SlotKey::Kumo];
    let to = Reader::Unknown { local: false };
    let facts = (m.runs).facts(Admission::Proceed, &[], to, m.connected);
    let pressed = (m.compose.boxes.custody).press_canned(SlotKey::Kumo, &facts);
    let Pressed::Send(permit) = pressed else {
        panic!("nothing keeps it: {pressed:?}");
    };
    let _ = m.sent(permit, 1, "Carry on.".into());
    assert_eq!(m.compose.screen_gone, [SlotKey::Kumo]);
}

#[test]
fn maintenance_as_the_first_control_report_repays_early_data_once() {
    let mut shell = Shell::new(LinkHandle::detached());
    let pair = Session::detached(1, Incarnation(1));
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    shell.chat_data(
        1,
        DataToShell::AssistantText {
            run: RunId(7),
            delta: "private-held-sentinel".into(),
        },
        17,
    );
    assert_eq!(pair.granted(), 0);
    for _ in 0..2 {
        let _ = shell.apply(LinkEvent::ProfileErase {
            generation: 1,
            request: None,
            state: EraseState::Erasing,
            maintenance: true,
        });
        assert!(shell.chat.runs().maintenance_connection());
        assert_eq!(pair.granted(), 17);
    }
}

#[test]
fn replacing_the_main_thread_releases_unclassified_text_only_to_its_pair() {
    let mut shell = Shell::new(LinkHandle::detached());
    let pair = Session::detached(1, Incarnation(1));
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let delta = |run, words: &str, bytes| LinkEvent::Data {
        generation: 1,
        message: DataToShell::AssistantText {
            run: RunId(run),
            delta: words.into(),
        },
        bytes,
    };
    let _ = shell.apply(delta(7, "old-held-sentinel", 11));
    assert_eq!(pair.granted(), 0);
    let mut settings = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!();
    };
    view.main_thread = ThreadId(2);
    let _ = shell.apply(settings);
    assert_eq!(pair.granted(), 11);
    let _ = shell.apply(delta(7, "late-old-sentinel", 13));
    assert_eq!(pair.granted(), 24);
    let state = |run| LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(2),
        phase: Phase::Answering,
        origin: None,
        error: None,
    };
    let _ = shell.apply(state(7));
    assert_eq!(pair.granted(), 24);
    assert_eq!(shell.chat.runs().shown(), None);
    let _ = shell.apply(state(8));
    let _ = shell.apply(delta(8, "new profile", 17));
    assert_eq!(pair.granted(), 41);
    assert_eq!(shell.chat.runs().shown().unwrap().text, "new profile");
}

#[test]
fn a_spoken_reply_waits_for_speech_then_opens_at_its_deadline_or_end() {
    use kumochi_protocol::message::SegmentId;

    for ending in ["deadline", "run end"] {
        let mut shell = Shell::new(LinkHandle::detached());
        let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        let _ = shell.apply(settings_at(1, DockPosition::Center));
        let data = |message| LinkEvent::Data {
            generation: 1,
            message,
            bytes: 8,
        };
        let run = RunId(7);
        for event in [
            LinkEvent::RunState {
                generation: 1,
                run,
                thread: ThreadId(1),
                phase: Phase::Answering,
                origin: None,
                error: None,
            },
            data(DataToShell::ReplySpeech { run, spoken: true }),
            data(DataToShell::AssistantText {
                run,
                delta: "One. ".into(),
            }),
            data(DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            }),
        ] {
            let _ = shell.apply(event);
        }
        let shown = |shell: &Shell| shell.chat.read(|_, _, s| s.unwrap().part(0).0.to_owned());
        assert_eq!(shown(&shell), "");
        shell.chat_settle(Instant::now());
        let deadline = shell
            .chat
            .runs()
            .pace_deadline()
            .expect("a hidden sentence waits");
        assert!(
            shell
                .owed
                .iter()
                .any(|owed| matches!(owed, Owed::Next(Next::Wake(at)) if *at == deadline)),
            "the pump is woken at the deadline"
        );
        if ending == "run end" {
            let _ = shell.apply(data(DataToShell::RunEnd { run }));
        } else {
            shell.chat_settle(deadline);
        }
        assert_eq!(shown(&shell), "One. ", "{ending}");
        assert_eq!(shell.chat.runs().pace_deadline(), None, "{ending}");
    }
}

#[test]
fn a_stop_that_reveals_a_paced_reply_publishes_it_at_the_next_settle() {
    use kumochi_protocol::message::SegmentId;

    // The brain takes the stop: one refused on the open pair would seal it.
    let mut link = LinkHandle::detached();
    let _stops = link.record_controls();
    let mut shell = Shell::new(link);
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    };
    let run = RunId(7);
    for event in [
        LinkEvent::RunState {
            generation: 1,
            run,
            thread: ThreadId(1),
            phase: Phase::Answering,
            origin: None,
            error: None,
        },
        data(DataToShell::ReplySpeech { run, spoken: true }),
        data(DataToShell::AssistantText {
            run,
            delta: "One. ".into(),
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(0),
            text_end: 5,
        }),
    ] {
        let _ = shell.apply(event);
    }
    shell.chat_settle(Instant::now());
    let version = |shell: &Shell| shell.chat.0.borrow().version;
    let hidden = version(&shell);
    assert!(shell.stop_moving(), "the run was working");
    shell.chat_settle(Instant::now());
    assert_eq!(
        shell.chat.read(|_, _, s| s.map(|s| s.part(0).0.to_owned())),
        Some("One. ".to_owned())
    );
    assert_eq!(
        version(&shell),
        hidden.wrapping_add(1),
        "the stop's reveal is projected"
    );
}

#[test]
fn a_first_sentence_speech_reaches_after_its_work_arrived_changes_the_rows() {
    use kumochi_protocol::message::{SegmentId, Tool, Work};
    use kumochi_shell_core::speaker::Frontier;

    let mut shell = Shell::new(LinkHandle::detached());
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    };
    let run = RunId(7);
    for event in [
        LinkEvent::RunState {
            generation: 1,
            run,
            thread: ThreadId(1),
            phase: Phase::Answering,
            origin: None,
            error: None,
        },
        data(DataToShell::ReplySpeech { run, spoken: true }),
        data(DataToShell::AssistantText {
            run,
            delta: "Here's a soft background.".into(),
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(0),
            text_end: 25,
        }),
        data(DataToShell::Work {
            run,
            work: Work::CallStarted {
                call: 0,
                tool: Tool::Draw,
            },
        }),
    ] {
        let _ = shell.apply(event);
    }
    let seen = |shell: &Shell| {
        let m = shell.chat.0.borrow();
        let shown = m.runs.shown().unwrap();
        (shown.part(0).0.to_owned(), rows(shown).1, m.version)
    };
    shell.chat_settle(Instant::now());
    let (text, parts, hidden) = seen(&shell);
    assert_eq!((text.as_str(), parts), ("", Some(0)), "the sentence waits");
    let level = Frontier {
        run,
        started: Some(SegmentId(0)),
        finished: None,
        silent: false,
        heard: false,
        unspoken: [0; kumochi_shell_core::speaker::SEGMENT_WORDS],
    };
    shell
        .chat
        .0
        .borrow_mut()
        .runs
        .frontier(level, Instant::now());
    shell.chat_settle(Instant::now());
    assert_eq!(
        seen(&shell),
        (
            "Here's a soft background.".to_owned(),
            Some(1),
            hidden.wrapping_add(1)
        ),
        "speech reached the first part, so its row is projected once"
    );
}

#[test]
fn a_fully_shown_paced_reply_keeps_its_name_until_speech_opens_it() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::Frontier;

    let mut shell = Shell::new(LinkHandle::detached());
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    };
    let run = RunId(7);
    for event in [
        LinkEvent::RunState {
            generation: 1,
            run,
            thread: ThreadId(1),
            phase: Phase::Answering,
            origin: None,
            error: None,
        },
        data(DataToShell::ReplySpeech { run, spoken: true }),
        data(DataToShell::AssistantText {
            run,
            delta: "One. Two.".into(),
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(0),
            text_end: 5,
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(1),
            text_end: 9,
        }),
    ] {
        let _ = shell.apply(event);
    }
    let seen = |shell: &Shell| {
        let m = shell.chat.0.borrow();
        let shown = m.runs.shown().unwrap();
        (
            shown.part(0).0.to_owned(),
            shown.pacing.paced(),
            shown.pacing.unspoken().collect::<Vec<_>>(),
        )
    };
    let level = |started: Option<u32>, finished: Option<u32>, silent, unspoken: &[u32]| {
        let mut bits = [0; kumochi_shell_core::speaker::SEGMENT_WORDS];
        for &id in unspoken {
            let id = usize::try_from(id).expect("test segment id");
            bits[id / 64] |= 1_u64 << (id % 64);
        }
        Frontier {
            run,
            started: started.map(SegmentId),
            finished: finished.map(SegmentId),
            silent,
            heard: false,
            unspoken: bits,
        }
    };
    shell
        .chat
        .0
        .borrow_mut()
        .runs
        .frontier(level(Some(0), None, false, &[]), Instant::now());
    shell.chat_settle(Instant::now());
    assert_eq!(seen(&shell), ("One. ".to_owned(), true, vec![]));
    shell
        .chat
        .0
        .borrow_mut()
        .runs
        .frontier(level(Some(1), Some(0), false, &[]), Instant::now());
    shell.chat_settle(Instant::now());
    assert_eq!(
        seen(&shell),
        ("One. Two.".to_owned(), true, vec![]),
        "every word shows, and the run still paces"
    );
    shell
        .chat
        .0
        .borrow_mut()
        .runs
        .frontier(level(None, None, true, &[]), Instant::now());
    shell.chat_settle(Instant::now());
    assert_eq!(
        seen(&shell),
        ("One. Two.".to_owned(), false, vec![]),
        "a silent voice opens the run with no new text"
    );
}

#[test]
fn a_skip_only_frontier_change_marks_the_chat_changed() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::{Frontier, SEGMENT_WORDS};

    let mut shell = Shell::new(LinkHandle::detached());
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    };
    let run = RunId(7);
    for event in [
        LinkEvent::RunState {
            generation: 1,
            run,
            thread: ThreadId(1),
            phase: Phase::Answering,
            origin: None,
            error: None,
        },
        data(DataToShell::ReplySpeech { run, spoken: true }),
        data(DataToShell::AssistantText {
            run,
            delta: "One. Two.".into(),
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(0),
            text_end: 5,
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(1),
            text_end: 9,
        }),
    ] {
        let _ = shell.apply(event);
    }
    let level = |unspoken: &[u32]| {
        let mut bits = [0; SEGMENT_WORDS];
        for &id in unspoken {
            let id = usize::try_from(id).expect("test segment id");
            bits[id / 64] |= 1_u64 << (id % 64);
        }
        Frontier {
            run,
            started: Some(SegmentId(1)),
            finished: Some(SegmentId(1)),
            silent: false,
            heard: false,
            unspoken: bits,
        }
    };
    let now = Instant::now();
    shell.chat.0.borrow_mut().runs.frontier(level(&[]), now);
    shell.chat_settle(now);
    let mut m = shell.chat.0.borrow_mut();
    m.visit = Some(Visit::new(Host::Panel(1)));
    m.changed = false;
    drop(m);
    // The same high-water marks and reveal, but segment 0 is now known to have had no audio.
    shell.chat.0.borrow_mut().runs.frontier(level(&[0]), now);
    shell.settle_answer(now);
    let mut m = shell.chat.0.borrow_mut();
    assert!(m.changed, "a skip-only change refreshes the name");
    assert_eq!(
        m.runs
            .shown()
            .unwrap()
            .pacing
            .unspoken()
            .collect::<Vec<_>>(),
        vec![0..5]
    );
    m.changed = false;
    drop(m);
    shell.settle_answer(now);
    assert!(
        !shell.chat.0.borrow().changed,
        "an unchanged frontier leaves the name alone"
    );
}

#[test]
fn a_cut_preview_publishes_its_caption_once_and_credits_later_text() {
    use kumochi_protocol::message::MAX_PAGE_BYTES;

    let mut shell = Shell::new(LinkHandle::detached());
    let pair = Session::detached(1, Incarnation(1));
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(7),
        thread: ThreadId(1),
        phase: Phase::Answering,
        origin: None,
        error: None,
    });
    shell.chat.input(Visit::new(Host::Panel(1)), &Input::Enter);
    let delta = |text: &str| {
        shell.chat_data(
            1,
            DataToShell::AssistantText {
                run: RunId(7),
                delta: text.into(),
            },
            16 + u32::try_from(text.len()).unwrap(),
        );
    };
    delta(&"x".repeat(MAX_PAGE_BYTES));
    assert!(shell.chat.take_change());
    shell.chat.read(|_, _, shown| assert!(!shown.unwrap().cut));
    delta("!");
    assert!(
        shell.chat.take_change(),
        "the prefix stayed still but acquired a caption"
    );
    shell.chat.read(|_, _, shown| {
        let shown = shown.unwrap();
        assert_eq!((shown.text.len(), shown.cut), (MAX_PAGE_BYTES, true));
    });
    let before = pair.granted();
    delta("hidden");
    assert_eq!(pair.granted(), before + 22);
    assert!(
        !shell.chat.take_change(),
        "the retained prefix and caption are unchanged"
    );
}

#[test]
fn hidden_history_retires_its_owned_text_without_reopening_a_maintenance_pair() {
    let mut shell = Shell::new(LinkHandle::detached());
    let session = Session::detached(1, Incarnation(1));
    let _ = shell.apply(LinkEvent::Connected(session.clone()));
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    shell
        .chat
        .read(|threads, _, _| assert_eq!(threads.open, Some(ThreadId(1))));
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(7),
        thread: ThreadId(1),
        phase: Phase::Answering,
        origin: None,
        error: None,
    });
    let delta = || LinkEvent::Data {
        generation: 1,
        message: DataToShell::AssistantText {
            run: RunId(7),
            delta: "private-maintenance-sentinel".into(),
        },
        bytes: 8,
    };
    let _ = shell.apply(delta());
    shell.chat.read(|_, _, shown| {
        assert_eq!(shown.unwrap().text, "private-maintenance-sentinel");
    });
    assert!(!shell.chat.take_change());
    let _ = shell.apply(LinkEvent::ProfileErase {
        generation: 1,
        request: None,
        state: EraseState::Erasing,
        maintenance: true,
    });
    assert!(shell.chat.take_change());
    let _ = shell.apply(delta());
    assert_eq!(session.granted(), 16);
    assert_eq!(shell.chat.runs().shown(), None);
    assert!(shell.chat.runs().maintenance_connection());
    shell.chat.read(|threads, _, _| {
        assert_eq!(threads.events, []);
        assert_eq!(threads.settings, None);
    });
}

/// A committed Clear returns the bytes the cleared answer held to its pair and reads Kumo's chat
/// again from the start.
#[test]
fn a_committed_clear_repays_the_held_answer_and_rereads_the_chat() {
    use kumochi_protocol::message::{ClearChatOutcome, ControlToBrain};
    let mut shell = Shell::new(LinkHandle::detached());
    let pair = Session::detached(1, Incarnation(1));
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::AssistantText {
            run: RunId(7),
            delta: "cleared-sentinel".into(),
        },
        bytes: 11,
    });
    shell
        .chat
        .fixture_update(|threads, _| threads.select(Some(ThreadId(1))));
    let read = |shell: &Shell| shell.chat.read(|threads, _, _| threads.history_revision());
    let before = read(&shell);
    let sent = shell.chat.runs_mut().confirm_clear_main_chat(|message| {
        message
            == ControlToBrain::ClearMainChat {
                request: 1,
                after_turns: 0,
            }
    });
    assert_eq!(sent, Ok(()));
    assert_eq!(pair.granted(), 0);

    let _ = shell.apply(LinkEvent::MainChatCleared {
        generation: 1,
        request: 1,
        thread: ThreadId(1),
        outcome: ClearChatOutcome::CleanupPending {
            last_run: Some(RunId(7)),
        },
    });
    assert_eq!(pair.granted(), 11);
    assert_ne!(read(&shell), before, "the chat is read again");
}

/// Both histories name a stored step's scene as shown while the presenter shows it, and the
/// conversation's row says so, projected again when that changes. Mutations: leave
/// `Shell::follow_drawn` out of `chat_settle`; skip either history; don't project again.
#[test]
fn the_histories_follow_the_scene_the_presenter_has_on_screen() {
    use kumochi_protocol::message::{
        DataToBrain, EventId, PageEvent, PageEventKind, PageOf, SceneId, ThreadKind, ThreadRow,
    };
    use kumochi_shell_core::strings::Text;
    use kumochi_shell_core::threads::chat::Row;

    use super::super::drawing_tests::{OUTSIDE, key_escape, presented};
    use crate::drawing::tests::Jobs;

    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = presented(&jobs);
    let scene = SceneId(1);
    let main = ThreadId(2);
    let step = PageEvent {
        id: EventId(1),
        created_ms: 0,
        run: Some(RunId(1)),
        kind: PageEventKind::NoVisual { scene },
        text: String::new(),
        cut: false,
        written: false,
    };
    let replies: Vec<DataToShell> = {
        let mut m = shell.chat.0.borrow_mut();
        m.browse.events = vec![step.clone()];
        m.threads.connected();
        m.threads.show_for(Some(main));
        m.threads
            .requests()
            .into_iter()
            .map(|message| {
                let DataToBrain::PageRequest { request, page } = message else {
                    panic!("only reads");
                };
                match page {
                    PageOf::Threads { .. } => DataToShell::ThreadList {
                        request,
                        threads: vec![ThreadRow {
                            id: main,
                            title: String::new(),
                            updated_ms: 0,
                            kind: ThreadKind::Main,
                            choice: None,
                            task: None,
                            last_line: String::new(),
                            app: None,
                        }],
                        next: None,
                    },
                    PageOf::Events { .. } | PageOf::EventsAfter { .. } => DataToShell::Page {
                        request,
                        thread: main,
                        events: vec![step.clone()],
                        next: None,
                    },
                    PageOf::Tasks { .. } => panic!("chat reads no task page"),
                }
            })
            .collect()
    };
    for reply in replies {
        shell.chat_data(1, reply, 0);
    }
    let labels = |shell: &Shell| {
        let m = shell.chat.0.borrow();
        [&m.threads, &m.browse].map(|threads| threads.drawing_label(scene))
    };
    let on_screen = |shell: &Shell| {
        shell.chat.read(|_, rows, _| {
            rows.rows().iter().find_map(|(_, row)| match row {
                Row::Work(work) => Some(work.tally.on_screen),
                _ => None,
            })
        })
    };
    let settle = |shell: &mut Shell| {
        let before = shell.chat.version();
        shell.chat_settle(Instant::now());
        shell.chat.version() != before
    };
    assert_eq!(on_screen(&shell), Some(false));
    assert_eq!(labels(&shell), [Text::ThreadNoVisual; 2]);
    assert!(settle(&mut shell), "the shown scene projects again");
    assert_eq!(labels(&shell), [Text::ThreadDrawingShown; 2]);
    assert_eq!(on_screen(&shell), Some(true));
    assert!(!settle(&mut shell), "nothing moved");
    key_escape(&mut shell, OUTSIDE);
    key_escape(&mut shell, OUTSIDE);
    shell.drawn();
    assert!(settle(&mut shell), "the cleared scene projects again");
    assert_eq!(labels(&shell), [Text::ThreadNoVisual; 2]);
    assert_eq!(on_screen(&shell), Some(false));
}
