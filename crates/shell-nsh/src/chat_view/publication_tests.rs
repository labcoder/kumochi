use kumochi_protocol::message::{
    AssistantName, DEFAULT_HOLD_TO_TALK, DEFAULT_SCREEN_HOLDS, DEFAULT_SHOW_SCREEN, DataToShell,
    DockPosition, Incarnation, MAX_PAGE_BYTES, MaxFrameRate, OnboardingStep, Phase, RunId,
    SettingsView, ShortcutView, SttUnload, ThreadId,
};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, LinkState, Session};
use nsh_core::element::{Runtime, computed, create_root};

use super::{Conversation, DEFAULT_ASSISTANT_NAME, RowKey};
use crate::platform::shell::Shell;
use crate::words::catalog;

#[test]
fn day_labels_use_the_events_offset_and_local_calendar_midnight() {
    use super::{Day, date_label_on, day_at, local_day};
    use time::{Month, UtcDateTime, UtcOffset};

    let date_at = |utc: UtcDateTime| {
        let hours = match utc.month() {
            Month::January => -8,
            Month::July => -7,
            _ => panic!("expected the event's instant"),
        };
        Some(
            utc.to_offset(UtcOffset::from_hms(hours, 0, 0).unwrap())
                .date(),
        )
    };
    // Both events are at 07:30 UTC, before local midnight in January but after it in July.
    assert_eq!(day_at(1_704_871_800_000, date_at), Day(19_731));
    assert_eq!(day_at(1_720_596_600_000, date_at), Day(19_914));
    assert_eq!(day_at(-1, |_| None), Day(-1));
    assert_eq!(local_day(i64::MIN), Day(-106_751_991_168));

    let strings = catalog();
    assert_eq!(date_label_on(Day(0), Day(0), &strings), "Today");
    assert_eq!(date_label_on(Day(-1), Day(0), &strings), "Yesterday");
    assert_eq!(date_label_on(Day(60), Day(0), &strings), "Mar 2, 1970");
    assert_eq!(date_label_on(Day(i64::MAX), Day(0), &strings), "");
}

fn settings(generation: u64, alias: &str) -> LinkEvent {
    LinkEvent::Settings {
        generation,
        view: SettingsView {
            assistant_name: AssistantName::new(alias).expect("valid name"),
            user_name: None,
            onboarded: true,
            onboarding_from: OnboardingStep::Welcome,
            main_thread: ThreadId(1),
            max_frame_rate: MaxFrameRate::AUTOMATIC,
            default_model: None,
            dock_position: DockPosition::Center,
            show_in_taskbar: false,
            talk_back: false,
            microphone: None,
            stt_unload: SttUnload::Kept,
            hold_to_talk: DEFAULT_HOLD_TO_TALK,
            screen_holds: DEFAULT_SCREEN_HOLDS,
            show_screen: DEFAULT_SHOW_SCREEN,
            shortcut: ShortcutView::Default,
            appearance: kumochi_protocol::message::AppearanceSettings::default(),
            warn_on_working_quit: true,
            help_instructions: None,
            spoken_language: kumochi_protocol::message::SpokenLanguage::English,
        },
        answer: false,
    }
}

#[test]
fn a_cut_body_and_hidden_profile_are_withdrawn_without_an_animation_frame() {
    let mut shell = Shell::new(LinkHandle::detached());
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings(1, "PrivateAlias"));
    let run = RunId(7);
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run,
        thread: ThreadId(1),
        phase: Phase::Answering,
        origin: None,
        error: None,
    });
    let prefix = "p".repeat(MAX_PAGE_BYTES);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        bytes: 23,
        message: DataToShell::AssistantText {
            run,
            delta: format!("{prefix}!").into(),
        },
    });
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (root, (view, body)) = create_root(|| {
        let view = Conversation::new(shell.chat.clone());
        (view, computed(move || view.body(RowKey::Answer(run))))
    });
    body.with(|(text, cut)| assert_eq!((text.as_str(), *cut), (prefix.as_str(), true)));
    view.page.with(|p| assert_eq!(p.assistant, "PrivateAlias"));

    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    view.changed();
    view.page
        .with(|p| assert_eq!(p.assistant, DEFAULT_ASSISTANT_NAME));
    body.with(|(text, cut)| assert_eq!((text.as_str(), *cut), ("", false)));
    root.dispose();
}

#[test]
fn text_after_work_that_arrives_after_the_terminal_state_reaches_its_part() {
    use nsh_core::element::Registry;
    use nsh_core::{ApproxTextEngine, Core, Points, Size};

    let mut core = Core::new(ApproxTextEngine, Size::new(Points(480.0), Points(240.0)));
    let mut registry = Registry::new();
    registry.setup(assert_late_text_after_work);
    core.set_components(registry);
}

fn assert_late_text_after_work() {
    use kumochi_protocol::message::{Tool, Work};

    let mut shell = Shell::new(LinkHandle::detached());
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings(1, "Kumo"));
    let run = RunId(7);
    let state = |phase| LinkEvent::RunState {
        generation: 1,
        run,
        thread: ThreadId(1),
        phase,
        origin: None,
        error: None,
    };
    let data = |message| LinkEvent::Data {
        generation: 1,
        bytes: 8,
        message,
    };
    let text = |delta: &str| {
        data(DataToShell::AssistantText {
            run,
            delta: delta.into(),
        })
    };
    let _ = shell.apply(state(Phase::Answering));
    let _ = shell.apply(text("Drawing it."));
    let _ = shell.apply(data(DataToShell::Work {
        run,
        work: Work::CallStarted {
            call: 0,
            tool: Tool::Draw,
        },
    }));
    let _ = shell.apply(text(" Done"));
    let (root, (view, body)) = create_root(|| {
        let view = Conversation::new(shell.chat.clone());
        (
            view,
            computed(move || view.body(RowKey::AnswerAfter(run, 0))),
        )
    });
    body.with(|(text, _)| assert_eq!(text.as_str(), " Done"));
    let _ = shell.apply(state(Phase::Interrupted));
    view.changed();
    let _ = shell.apply(text(" at last."));
    assert_eq!(
        shell
            .chat
            .read(|_, _, shown| shown.map(|s| s.part(1).0.to_owned())),
        Some(" Done at last.".to_owned())
    );
    view.publish();
    body.with(|(text, _)| assert_eq!(text.as_str(), " Done at last."));
    root.dispose();
}

#[test]
fn a_coalesced_replacement_retires_stored_text_even_when_the_row_key_is_reused() {
    use nsh_core::element::Registry;
    use nsh_core::{ApproxTextEngine, Core, Points, Size};

    let mut core = Core::new(ApproxTextEngine, Size::new(Points(480.0), Points(240.0)));
    let mut registry = Registry::new();
    registry.setup(assert_replacement_before_a_frame);
    core.set_components(registry);
}

fn assert_replacement_before_a_frame() {
    use crate::platform::shell::chat::PreviewShown;
    use kumochi_protocol::message::{DataToBrain, EventId, PageEvent, PageEventKind, PageOf};
    use kumochi_shell_core::link::PageSend;

    let (link, reads) = LinkHandle::recording();
    let mut shell = Shell::new(link.clone());
    let key = EventId(9);
    let replace = |shell: &mut Shell, generation, alias: &str, text: &str| {
        let pair = Session::detached(generation, Incarnation(generation));
        let _ = shell.apply(LinkEvent::Connected(pair.clone()));
        let _ = shell.apply(settings(generation, alias));
        shell.chat.fixture_update(|threads, _| {
            assert_eq!(link.try_send_pages(&pair, threads), PageSend::Queued);
        });
        let DataToBrain::PageRequest { request, page } = reads.try_recv().expect("one page read")
        else {
            panic!("expected a page request");
        };
        assert_eq!(
            page,
            PageOf::Events {
                thread: ThreadId(1),
                before: None
            }
        );
        let _ = shell.apply(LinkEvent::Data {
            generation,
            bytes: 40,
            message: DataToShell::Page {
                request,
                thread: ThreadId(1),
                next: None,
                events: vec![PageEvent {
                    id: key,
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::AssistantText,
                    text: text.into(),
                    cut: false,
                    written: false,
                }],
            },
        });
    };
    replace(&mut shell, 1, "PrivateAlias", "private stored answer");
    let (root, (view, body)) = create_root(|| {
        let view = Conversation::new(shell.chat.clone());
        (view, computed(move || view.body(RowKey::Event(key))))
    });
    view.page.with(|p| assert_eq!(p.assistant, "PrivateAlias"));
    body.with(|(s, cut)| assert_eq!((s.as_str(), *cut), ("private stored answer", false)));
    shell.chat.fixture_preview(
        RowKey::Event(key),
        "https://example.com/page",
        PreviewShown::Loaded(kumochi_protocol::preview::PreviewText {
            title: Some("an old card".into()),
            ..Default::default()
        }),
    );
    assert_eq!(view.previews(RowKey::Event(key)).len(), 1);

    let drawing = (RowKey::Event(key), 0);
    view.pictures.turn(drawing);
    assert!(view.pictures.reads_code(drawing));

    replace(&mut shell, 2, "AnotherAlias", "another stored answer");
    root.run(|| view.changed());
    assert!(
        !view.pictures.reads_code(drawing),
        "a replaced history keeps nothing of the old one's pictures"
    );
    view.page.with(|p| assert_eq!(p.assistant, "AnotherAlias"));
    body.with(|(s, cut)| assert_eq!((s.as_str(), *cut), ("another stored answer", false)));
    assert_eq!(
        view.previews(RowKey::Event(key)),
        Vec::new(),
        "a replaced history shows no old card under a reused key"
    );
    root.dispose();
}
