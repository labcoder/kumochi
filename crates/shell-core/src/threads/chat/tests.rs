use super::*;
use crate::runs::turn::Entry;
use crate::strings::Strings;
use crate::threads::MainHistoryInvalidation::{CommittedClear, UnconfirmedClear};
use crate::threads::ScreenNote;
use kumochi_protocol::message::{
    CallOutcome, ConnectionKind, DataToBrain, DataToShell, FallbackReason, HeldScreen,
    HistoryFailure, MAX_VISIBLE_SCENES, ModelName, PageOf, SceneId, ScreenClass, ThreadKind,
    ThreadRow, Work,
};

mod card;

const MAIN: ThreadId = ThreadId(2);
const DAY_MS: i64 = 86_400_000;

fn open() -> Threads {
    let (_, mut chat) = Threads::bounded_pair();
    chat.connected();
    chat.set_settings(kumochi_protocol::message::SettingsView {
        main_thread: MAIN,
        ..crate::threads::tests::settings("Kumo")
    });
    chat.show_for(Some(MAIN));
    chat
}

fn request(threads: &mut Threads) -> (u32, PageOf) {
    let mut history = None;
    for message in threads.requests() {
        let DataToBrain::PageRequest { request, page } = message else {
            panic!("only thread and event reads in this fixture");
        };
        if matches!(page, PageOf::Threads { .. }) {
            threads.apply(DataToShell::ThreadList {
                request,
                threads: vec![ThreadRow {
                    id: MAIN,
                    title: String::new(),
                    updated_ms: 0,
                    kind: ThreadKind::Main,
                    choice: None,
                    task: None,
                    last_line: String::new(),
                    app: None,
                }],
                next: None,
            });
        } else {
            assert_eq!(history.replace((request, page)), None);
        }
    }
    history.expect("one outstanding history request")
}

fn event(id: u64, bytes: usize) -> PageEvent {
    PageEvent {
        id: EventId(id),
        created_ms: DAY_MS,
        run: None,
        kind: PageEventKind::User,
        text: "x".repeat(bytes),
        cut: false,
        written: false,
    }
}

fn events(ids: std::ops::RangeInclusive<u64>) -> Vec<PageEvent> {
    ids.rev().map(|id| event(id, 1)).collect()
}

fn page(threads: &mut Threads, request: u32, events: Vec<PageEvent>, next: Option<u64>) {
    threads.apply(DataToShell::Page {
        request,
        thread: MAIN,
        events,
        next: next.map(EventId),
    });
}

fn update(chat: &mut ChatRows, threads: &Threads) {
    assert_eq!(
        chat.update(threads, RunPreview::default(), day, |_| MineFacts::default(
        )),
        None
    );
}

fn day(ms: i64) -> Day {
    Day(ms.div_euclid(DAY_MS))
}

fn keys(chat: &ChatRows) -> Vec<RowKey> {
    chat.rows().iter().map(|(key, _)| *key).collect()
}

fn message_keys(chat: &ChatRows) -> Vec<EventId> {
    keys(chat)
        .into_iter()
        .filter_map(|key| match key {
            RowKey::Event(event) => Some(event),
            _ => None,
        })
        .collect()
}

fn anchor(event: u64) -> HistoryAnchor {
    HistoryAnchor {
        event: EventId(event),
        offset: 16.0,
    }
}

#[test]
fn row_limit_evicts_either_edge_and_latest_rereads_the_real_tail() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    for start in [202, 152, 102, 52] {
        let (id, read) = request(&mut threads);
        assert_eq!(
            read,
            PageOf::Events {
                thread: MAIN,
                before: (start != 202).then_some(EventId(start + 50)),
            }
        );
        page(&mut threads, id, events(start..=start + 49), Some(start));
        if start != 52 {
            threads.older_events();
        }
    }
    update(&mut chat, &threads);
    assert_eq!(chat.rows().len(), 201);
    assert_eq!(
        message_keys(&chat),
        (52..=251).map(EventId).collect::<Vec<_>>()
    );
    let reading = Reading::At(anchor(150));
    assert_eq!(threads.chat_tail(), Tail::Newest);
    assert!(threads.chat_tail().follows(Reading::Following));
    assert!(!threads.chat_tail().follows(reading));

    assert!(threads.chat_scrolled(reading, HistoryEdge::Older));
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(51..=51), Some(51));
    update(&mut chat, &threads);
    assert_eq!(
        message_keys(&chat),
        (51..=250).map(EventId).collect::<Vec<_>>()
    );
    assert_eq!(threads.history_anchor(anchor(251)), None);
    assert_eq!(threads.history_anchor(anchor(150)), Some(anchor(150)));
    assert_eq!(threads.chat_tail(), Tail::Evicted);
    assert!(!threads.chat_tail().follows(Reading::Following));

    assert!(threads.chat_scrolled(reading, HistoryEdge::Newer));
    let (id, read) = request(&mut threads);
    assert_eq!(
        read,
        PageOf::EventsAfter {
            thread: MAIN,
            after: EventId(250)
        }
    );
    page(&mut threads, id, events(251..=251), None);
    update(&mut chat, &threads);
    assert_eq!(
        message_keys(&chat),
        (52..=251).map(EventId).collect::<Vec<_>>()
    );
    assert_eq!(threads.history_anchor(anchor(51)), None);
    assert!(!threads.chat_tail().follows(reading));

    assert!(!threads.chat_scrolled(Reading::At(anchor(52)), HistoryEdge::Newer));
    threads.run_state(MAIN);
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(252..=252), None);
    update(&mut chat, &threads);
    assert_eq!(
        message_keys(&chat),
        (52..=251).map(EventId).collect::<Vec<_>>()
    );
    assert_eq!(threads.chat_tail(), Tail::Evicted);

    assert!(threads.chat_scrolled(reading, HistoryEdge::Older));
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(51..=51), Some(51));
    assert_eq!(threads.chat_tail(), Tail::Evicted);
    assert!(threads.chat_scrolled(reading, HistoryEdge::Older));
    let (stale, _) = request(&mut threads);
    threads.latest_chat();
    let (id, read) = request(&mut threads);
    assert_eq!(
        read,
        PageOf::Events {
            thread: MAIN,
            before: None
        }
    );
    assert!(!threads.chat_scrolled(Reading::Following, HistoryEdge::Inside));
    page(&mut threads, id, events(203..=252), Some(203));
    page(&mut threads, stale, events(1..=50), Some(1));
    update(&mut chat, &threads);
    assert_eq!(
        message_keys(&chat),
        (203..=252).map(EventId).collect::<Vec<_>>()
    );
    assert_eq!(threads.history_anchor(anchor(150)), None);
    assert_eq!(threads.chat_tail(), Tail::Newest);
    assert!(threads.chat_tail().follows(Reading::Following));
    threads.run_state(MAIN);
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(253..=302), Some(253));
    update(&mut chat, &threads);
    assert_eq!(
        message_keys(&chat),
        (253..=302).map(EventId).collect::<Vec<_>>()
    );
}

#[test]
fn latest_keeps_the_loaded_tail_and_retires_an_earlier_page_in_flight() {
    let mut threads = open();
    let (first, _) = request(&mut threads);
    page(&mut threads, first, events(51..=100), Some(51));
    assert!(threads.chat_scrolled(Reading::At(anchor(60)), HistoryEdge::Older));
    let (stale, _) = request(&mut threads);
    threads.latest_chat();
    assert!(
        threads.requests().is_empty(),
        "the newest page is already loaded"
    );
    page(&mut threads, stale, events(1..=50), None);
    assert_eq!(threads.events.len(), 50);
    assert_eq!(threads.events.first().map(|e| e.id), Some(EventId(100)));
    assert_eq!(threads.before, Some(EventId(51)));
    assert_eq!(threads.chat_tail(), Tail::Newest);
}

#[test]
fn byte_limit_keeps_exactly_128_kib_and_one_more_byte_evicts_the_opposite_row() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    for input in [
        vec![event(7, 1), event(6, 25_999)],
        vec![event(5, 26_000)],
        vec![event(4, 26_000)],
        vec![event(3, 26_000)],
        vec![event(2, 27_072)],
    ] {
        let (id, _) = request(&mut threads);
        let cursor = input.last().unwrap().id.0;
        page(&mut threads, id, input, Some(cursor));
        threads.older_events();
    }
    update(&mut chat, &threads);
    assert_eq!(
        threads
            .events
            .iter()
            .map(|event| event.text.len())
            .sum::<usize>(),
        131_072
    );
    assert_eq!(message_keys(&chat), [2, 3, 4, 5, 6, 7].map(EventId));

    let (id, _) = request(&mut threads);
    page(&mut threads, id, vec![event(1, 1)], None);
    update(&mut chat, &threads);
    assert_eq!(
        threads
            .events
            .iter()
            .map(|event| event.text.len())
            .sum::<usize>(),
        131_072
    );
    assert_eq!(message_keys(&chat), [1, 2, 3, 4, 5, 6].map(EventId));
    assert_eq!(threads.chat_tail(), Tail::Evicted);
    assert_eq!(chat.rows().len(), 7);
}

#[test]
fn a_day_spans_pages_but_an_old_index_cannot_span_mappings() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(3..=4), Some(3));
    update(&mut chat, &threads);
    assert_eq!(
        keys(&chat),
        [
            RowKey::Day(Day(1)),
            RowKey::Event(EventId(3)),
            RowKey::Event(EventId(4))
        ]
    );
    let old = chat.mapping();
    let revision = threads.history_revision();
    assert_eq!(
        chat.measured_anchor(&threads, old, 1, 16.0),
        Some(anchor(3))
    );
    assert_eq!(
        chat.measured_anchor(&threads, old, 0, 16.0),
        Some(HistoryAnchor {
            event: EventId(3),
            offset: 0.0
        })
    );

    threads.older_events();
    let (id, _) = request(&mut threads);
    page(
        &mut threads,
        id,
        vec![
            event(2, 1),
            PageEvent {
                created_ms: -1,
                ..event(1, 1)
            },
        ],
        None,
    );
    update(&mut chat, &threads);
    assert_eq!(threads.history_revision(), revision);
    assert_eq!(chat.mapping(), Mapping(old.0 + 1));
    assert_eq!(
        keys(&chat),
        [
            RowKey::Day(Day(-1)),
            RowKey::Event(EventId(1)),
            RowKey::Day(Day(1)),
            RowKey::Event(EventId(2)),
            RowKey::Event(EventId(3)),
            RowKey::Event(EventId(4)),
        ]
    );
    assert_eq!(chat.measured_anchor(&threads, old, 1, 16.0), None);
    assert_eq!(
        chat.measured_anchor(&threads, chat.mapping(), 4, 16.0),
        Some(anchor(3))
    );
}

#[test]
fn loading_failure_retry_empty_and_unavailable_are_distinct() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    update(&mut chat, &threads);
    assert_eq!(threads.chat_tail(), Tail::Unknown);
    assert!(!threads.chat_tail().follows(Reading::Following));
    assert_eq!(
        chat.rows(),
        [(RowKey::Loading(HistoryEdge::Inside), Row::Loading)]
    );
    let (id, _) = request(&mut threads);
    threads.apply(DataToShell::PageFailed { request: id });
    let failed = (
        RowKey::Notice(Notice::ReadFailed(HistoryEdge::Inside), None),
        Row::Notice,
    );
    update(&mut chat, &threads);
    assert_eq!(chat.rows(), [failed]);

    threads.refresh();
    assert_eq!(threads.requests(), [], "list refresh does not retry Chat");
    update(&mut chat, &threads);
    assert_eq!(chat.rows(), [failed]);
    threads.retry_chat_history();
    let (id, read) = request(&mut threads);
    assert_eq!(
        read,
        PageOf::Events {
            thread: MAIN,
            before: None
        }
    );
    update(&mut chat, &threads);
    assert_eq!(
        chat.rows(),
        [(RowKey::Loading(HistoryEdge::Inside), Row::Loading)]
    );
    page(&mut threads, id, vec![], None);
    update(&mut chat, &threads);
    assert_eq!(threads.chat_tail(), Tail::Newest);
    assert_eq!(chat.rows(), [(RowKey::Greeting, Row::Greeting)]);

    threads.disconnected();
    update(&mut chat, &threads);
    assert_eq!(threads.chat_tail(), Tail::Unknown);
    assert_eq!(
        chat.rows(),
        [(RowKey::Notice(Notice::Unavailable, None), Row::Notice)]
    );
    threads.connected();
    update(&mut chat, &threads);
    assert_eq!(
        chat.rows(),
        [(RowKey::Loading(HistoryEdge::Inside), Row::Loading)]
    );
    let missing = ThreadId(404);
    threads.select(Some(missing));
    let (id, read) = request(&mut threads);
    assert_eq!(
        read,
        PageOf::Events {
            thread: missing,
            before: None
        }
    );
    threads.apply(DataToShell::Page {
        request: id,
        thread: missing,
        events: vec![],
        next: None,
    });
    update(&mut chat, &threads);
    assert_eq!(
        chat.rows(),
        [(RowKey::Notice(Notice::Unavailable, None), Row::Notice)]
    );
    assert_eq!(threads.chat_tail(), Tail::Unknown);
}

#[test]
fn failed_older_page_replaces_its_loading_row_without_hiding_history() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(4..=4), Some(4));
    threads.older_events();
    let (id, _) = request(&mut threads);
    update(&mut chat, &threads);
    assert_eq!(
        keys(&chat),
        [
            RowKey::Loading(HistoryEdge::Older),
            RowKey::Day(Day(1)),
            RowKey::Event(EventId(4))
        ]
    );
    threads.apply(DataToShell::PageFailed { request: id });
    update(&mut chat, &threads);
    assert_eq!(
        keys(&chat),
        [
            RowKey::Notice(Notice::ReadFailed(HistoryEdge::Older), None),
            RowKey::Day(Day(1)),
            RowKey::Event(EventId(4))
        ]
    );
    threads.retry_chat_history();
    let (_, read) = request(&mut threads);
    assert_eq!(
        read,
        PageOf::Events {
            thread: MAIN,
            before: Some(EventId(4))
        }
    );
}

/// A history stays open over a lost link, as a task's does, and its newest page then fails to load.
/// Nothing older is read until the newest is, by Try again or a change in the history, and that page
/// replaces the rows from before, which never pass for current ones, also after a scroll up
/// (OSC-2185). Mutations: keep the older cursor over the lost link; join the page to those rows.
#[test]
fn a_reconnected_history_reads_nothing_older_before_its_newest_page() {
    let recoveries: [fn(&mut Threads); 3] = [
        Threads::retry_chat_history,
        |threads| threads.events_changed(MAIN),
        |threads| threads.run_state(MAIN),
    ];
    for recover in recoveries {
        let mut threads = open();
        let (id, _) = request(&mut threads);
        page(&mut threads, id, events(51..=100), Some(51));
        threads.disconnected();
        threads.connected();
        let (id, _) = request(&mut threads);
        threads.apply(DataToShell::PageFailed { request: id });

        assert!(!threads.chat_scrolled(Reading::Paused, HistoryEdge::Older));
        assert_eq!(threads.requests(), []);
        assert_eq!(threads.chat_tail(), Tail::Unknown);

        recover(&mut threads);
        let (id, read) = request(&mut threads);
        assert_eq!(
            read,
            PageOf::Events {
                thread: MAIN,
                before: None
            }
        );
        page(&mut threads, id, events(52..=101), Some(52));
        assert_eq!(threads.events, events(52..=101));
        assert_eq!(threads.chat_tail(), Tail::Newest);
        assert!(threads.chat_scrolled(Reading::Paused, HistoryEdge::Older));
    }
}

/// A line with a message after it keeps its place and its model's name over a lost link, also when
/// the new default is known before the newest page (OSC-2185). Mutation: drop the events with the
/// link.
#[test]
fn a_line_with_a_message_after_it_outlives_a_reconnect() {
    let sol = ModelName::new("GPT-6 Sol").expect("valid");
    let line = ScreenNote {
        thread: MAIN,
        after: Some(EventId(1)),
        text: Text::ScreenNoteCan,
        model: ModelName::new("GPT-6 Luna").expect("valid"),
    };
    let mut threads = open();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(1..=2), None);
    threads.sees = Some(Text::ScreenNoteCan);
    threads.screen_note = Some(line.clone());
    threads.disconnected();
    threads.connected();
    assert!(!threads.screen_default(Some(MAIN), Some((Text::ScreenNoteCan, &sol)), None));
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(1..=2), None);
    assert_eq!(threads.visible_screen_note(), Some(&line));
}

#[test]
fn a_successful_repair_replaces_a_failed_first_read() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    threads.apply(DataToShell::PageFailed { request: id });
    threads.run_state(MAIN);
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(1..=1), None);
    let mut chat = ChatRows::default();
    update(&mut chat, &threads);
    assert_eq!(
        keys(&chat),
        [RowKey::Day(Day(1)), RowKey::Event(EventId(1))]
    );
}

#[test]
fn clear_commit_confirms_empty_and_retires_the_old_page_and_measurement() {
    for (reason, expected) in [
        (CommittedClear, (RowKey::Greeting, Row::Greeting)),
        (
            UnconfirmedClear,
            (RowKey::Loading(HistoryEdge::Inside), Row::Loading),
        ),
    ] {
        let mut threads = open();
        let mut chat = ChatRows::default();
        let (id, _) = request(&mut threads);
        page(&mut threads, id, events(5..=5), Some(5));
        update(&mut chat, &threads);
        let old = chat.mapping();
        threads.older_events();
        let (stale, _) = request(&mut threads);
        threads.invalidate_main_history(MAIN, reason);
        assert_eq!(chat.measured_anchor(&threads, old, 1, 16.0), None);
        update(&mut chat, &threads);
        assert_eq!(chat.rows(), [expected]);
        let cleared = chat.mapping();
        let (fresh, read) = request(&mut threads);
        assert_eq!(
            read,
            PageOf::Events {
                thread: MAIN,
                before: None
            }
        );
        page(&mut threads, stale, events(4..=4), None);
        update(&mut chat, &threads);
        assert_eq!(chat.rows(), [expected]);
        assert_eq!(chat.mapping(), cleared);
        page(&mut threads, fresh, vec![], None);
        update(&mut chat, &threads);
        assert_eq!(chat.rows(), [(RowKey::Greeting, Row::Greeting)]);
    }
}

#[test]
fn a_hidden_chat_reopens_confirmed_empty_only_after_clear_commits() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, vec![], None);
    let mut chat = ChatRows::default();
    assert_eq!(
        chat.update(
            &threads,
            RunPreview {
                answer: None,
                clearing: Some(MAIN),
                shown: None,
            },
            day,
            |_| MineFacts::default(),
        ),
        None
    );
    assert_eq!(
        chat.rows(),
        [(RowKey::Loading(HistoryEdge::Inside), Row::Loading)]
    );

    threads.hide();
    threads.invalidate_main_history(MAIN, CommittedClear);
    threads.show_for(Some(MAIN));
    update(&mut chat, &threads);
    assert_eq!(chat.rows(), [(RowKey::Greeting, Row::Greeting)]);

    threads.hide();
    threads.events_changed(MAIN);
    threads.show_for(Some(MAIN));
    update(&mut chat, &threads);
    assert_eq!(
        chat.rows(),
        [(RowKey::Loading(HistoryEdge::Inside), Row::Loading)]
    );
}

#[test]
fn a_preview_keeps_its_key_until_proven_storage_hands_it_to_one_event() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(1..=1), None);
    let run = RunId(9);
    let mut live = LiveAnswer {
        thread: MAIN,
        run,
        created_ms: DAY_MS,
        answer: Answer::Writing,
    };
    let facts = |_: &PageEvent| MineFacts::default();
    let preview = |answer| RunPreview {
        answer,
        clearing: None,
        shown: None,
    };
    assert_eq!(chat.update(&threads, preview(Some(live)), day, facts), None);
    let writing = chat.mapping();
    let reading = Reading::At(anchor(1));
    assert!(!threads.chat_scrolled(reading, HistoryEdge::Inside));
    let answer = |id| PageEvent {
        kind: PageEventKind::AssistantText,
        run: Some(run),
        ..event(id, 1)
    };
    threads.run_state(MAIN);
    let (early, _) = request(&mut threads);
    threads.settled(MAIN, run);
    page(&mut threads, early, vec![answer(2)], None);
    live.answer = Answer::Done;
    assert_eq!(chat.update(&threads, preview(Some(live)), day, facts), None);
    assert_eq!(chat.mapping(), writing);
    assert_eq!(threads.chat_tail(), Tail::Newest);
    assert!(!threads.chat_tail().follows(reading));
    assert_eq!(
        keys(&chat),
        [
            RowKey::Day(Day(1)),
            RowKey::Event(EventId(1)),
            RowKey::Answer(run)
        ]
    );
    assert_eq!(
        chat.rows()[2],
        (RowKey::Answer(run), Row::Kumo(Answer::Done))
    );

    threads.run_state(MAIN);
    let (proving, _) = request(&mut threads);
    page(&mut threads, proving, vec![answer(3), answer(2)], None);
    assert_eq!(
        chat.update(&threads, preview(None), day, facts),
        Some(AnswerHandoff {
            run,
            keys: [(RowKey::Answer(run), RowKey::Event(EventId(3)))].into()
        })
    );
    assert_eq!(
        keys(&chat),
        [
            RowKey::Day(Day(1)),
            RowKey::Event(EventId(1)),
            RowKey::Event(EventId(2)),
            RowKey::Event(EventId(3))
        ]
    );
    assert_eq!(chat.mapping(), Mapping(writing.0 + 1));
    assert_eq!(threads.chat_tail(), Tail::Newest);
    assert_eq!(threads.history_anchor(anchor(1)), Some(anchor(1)));
    assert_eq!(chat.update(&threads, preview(Some(live)), day, facts), None);
}

#[test]
fn the_first_answer_after_clear_looks_like_the_first_answer_on_a_new_profile() {
    for cleared in [false, true] {
        let mut threads = open();
        let (id, _) = request(&mut threads);
        page(&mut threads, id, vec![], None);
        if cleared {
            threads.invalidate_main_history(MAIN, CommittedClear);
            let (id, _) = request(&mut threads);
            page(&mut threads, id, vec![], None);
        }
        threads.run_state(MAIN);
        let mut chat = ChatRows::default();
        let answer = LiveAnswer {
            thread: MAIN,
            run: RunId(9),
            created_ms: DAY_MS,
            answer: Answer::Writing,
        };
        assert_eq!(
            chat.update(
                &threads,
                RunPreview {
                    answer: Some(answer),
                    clearing: None,
                    shown: None,
                },
                day,
                |_| MineFacts::default(),
            ),
            None
        );
        assert_eq!(
            chat.rows(),
            [
                (RowKey::Day(Day(1)), Row::Day),
                (RowKey::Answer(RunId(9)), Row::Kumo(Answer::Writing))
            ]
        );
    }
}

#[test]
fn a_full_window_replaces_the_preview_when_the_reader_survives_the_trim() {
    let mut threads = open();
    for start in [151, 101, 51, 1] {
        let (id, _) = request(&mut threads);
        page(
            &mut threads,
            id,
            events(start..=start + 49),
            (start != 1).then_some(start),
        );
        threads.older_events();
    }
    let mut chat = ChatRows::default();
    let run = RunId(9);
    let answer = LiveAnswer {
        thread: MAIN,
        run,
        answer: Answer::Writing,
        created_ms: DAY_MS,
    };
    let preview = RunPreview {
        answer: Some(answer),
        clearing: None,
        shown: None,
    };
    let facts = |_: &PageEvent| MineFacts::default();
    assert_eq!(chat.update(&threads, preview, day, facts), None);
    assert_eq!(keys(&chat).last(), Some(&RowKey::Answer(run)));

    let reading = Reading::At(anchor(199));
    assert!(!threads.chat_scrolled(reading, HistoryEdge::Inside));
    threads.settled(MAIN, run);
    threads.run_state(MAIN);
    let (id, _) = request(&mut threads);
    page(
        &mut threads,
        id,
        vec![PageEvent {
            run: Some(run),
            kind: PageEventKind::AssistantText,
            ..event(201, 1)
        }],
        None,
    );
    assert_eq!(
        chat.update(&threads, preview, day, facts),
        Some(AnswerHandoff {
            run,
            keys: [(RowKey::Answer(run), RowKey::Event(EventId(201)))].into()
        })
    );
    assert_eq!(
        message_keys(&chat),
        (2..=201).map(EventId).collect::<Vec<_>>()
    );
    assert_eq!(threads.history_anchor(anchor(199)), Some(anchor(199)));
    assert_eq!(threads.history_anchor(anchor(1)), None);
    assert_eq!(threads.chat_tail(), Tail::Newest);
    assert!(!threads.chat_tail().follows(reading));
}

#[test]
#[expect(clippy::too_many_lines, reason = "one row per delivery")]
fn delivery_cause_receipt_and_repeat_are_projected_independently_without_text() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    let cause = HistoryFailureCause::AnthropicCredit;
    let held = |delivery, screen| PageEventKind::ConnectionFailed {
        failure: HistoryFailure { cause, delivery },
        screen,
    };
    let marker = "projection-private-marker";
    let kinds = [
        PageEventKind::FailedUser,
        held(
            DeliveryProof::NotSent,
            Some(HeldScreen::NotIncluded(ScreenClass::NotReady)),
        ),
        held(DeliveryProof::NotAccepted, None),
        held(DeliveryProof::NotAccepted, Some(HeldScreen::Attached)),
        held(DeliveryProof::PartialAnswer, Some(HeldScreen::Screen)),
        PageEventKind::HeldTurn {
            screen: HeldScreen::Attached,
        },
    ];
    let events = (1..=6)
        .rev()
        .zip(kinds.into_iter().rev())
        .map(|(id, kind)| PageEvent {
            kind,
            text: marker.into(),
            ..event(id, 0)
        })
        .collect();
    page(&mut threads, id, events, None);
    assert_eq!(
        chat.update(&threads, RunPreview::default(), day, |event| {
            match event.id.0 {
                2 => MineFacts {
                    asking: Asking::Sending,
                    ..MineFacts::default()
                },
                5 => MineFacts {
                    asking: Asking::Refused(crate::runs::RepeatRefusal::Superseded),
                    ..MineFacts::default()
                },
                _ => MineFacts::default(),
            }
        }),
        None
    );
    let mine = |id, delivery, cause, screen, asking| {
        (
            RowKey::Event(EventId(id)),
            Row::Mine(Mine {
                delivery,
                cause,
                screen,
                repeat: None,
                asking,
                reason: None,
                for_local: false,
                asked_below: false,
                written: false,
            }),
        )
    };
    let attached = Some(HeldScreen::Attached);
    assert_eq!(
        chat.rows(),
        [
            (RowKey::Day(Day(1)), Row::Day),
            mine(1, Delivery::Failed(None), None, None, Asking::Idle),
            mine(
                2,
                Delivery::Failed(Some(DeliveryProof::NotSent)),
                Some(cause),
                Some(HeldScreen::NotIncluded(ScreenClass::NotReady)),
                Asking::Sending
            ),
            mine(
                3,
                Delivery::Failed(Some(DeliveryProof::NotAccepted)),
                Some(cause),
                None,
                Asking::Idle
            ),
            mine(
                4,
                Delivery::Failed(Some(DeliveryProof::NotAccepted)),
                Some(cause),
                attached,
                Asking::Idle
            ),
            mine(
                5,
                Delivery::Failed(Some(DeliveryProof::PartialAnswer)),
                Some(cause),
                Some(HeldScreen::Screen),
                Asking::Refused(crate::runs::RepeatRefusal::Superseded)
            ),
            mine(6, Delivery::Sent, None, attached, Asking::Idle),
        ]
    );
    let debug = format!("{chat:?}");
    assert!(!debug.contains(marker));
    assert!(!debug.contains(&format!("{:?}", marker.as_bytes())));
}

#[test]
#[expect(clippy::too_many_lines, reason = "one row per page kind")]
fn only_the_newest_message_offers_the_repeat_its_delivery_allows() {
    let failed = |delivery, screen| PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause: match delivery {
                DeliveryProof::NotSent | DeliveryProof::NotAccepted => {
                    HistoryFailureCause::AnthropicCredit
                }
                DeliveryProof::PartialAnswer | DeliveryProof::Unproven => {
                    HistoryFailureCause::AnthropicBusy
                }
            },
            delivery,
        },
        screen,
    };
    let repeated = |how, delivery| PageEventKind::Repeated {
        how,
        failure: Some(HistoryFailure {
            cause: HistoryFailureCause::AnthropicCredit,
            delivery,
        }),
        screen: None,
    };
    let changed = Some(HeldScreen::NotIncluded(ScreenClass::Changed));
    let unproven = failed(DeliveryProof::Unproven, None);
    let not_sent = [
        None,
        changed,
        Some(HeldScreen::Withdrawn),
        Some(HeldScreen::Attached),
        Some(HeldScreen::Screen),
    ]
    .map(|screen| {
        (
            failed(DeliveryProof::NotSent, screen),
            Some(RepeatHow::TryAgain),
            false,
        )
    });
    let cases = [
        (failed(DeliveryProof::NotAccepted, None), None, false),
        (
            PageEventKind::ConnectionFailed {
                failure: HistoryFailure {
                    cause: HistoryFailureCause::Refused,
                    delivery: DeliveryProof::NotAccepted,
                },
                screen: None,
            },
            Some(RepeatHow::TryAgain),
            false,
        ),
        (
            failed(DeliveryProof::PartialAnswer, changed),
            Some(RepeatHow::AskAgain),
            false,
        ),
        (unproven, Some(RepeatHow::AskAgain), false),
        (PageEventKind::FailedUser, Some(RepeatHow::AskAgain), false),
        (
            PageEventKind::FailedLocal { failure: None },
            Some(RepeatHow::AskAgain),
            false,
        ),
        (
            PageEventKind::FailedLocal {
                failure: Some(HistoryFailure {
                    cause: HistoryFailureCause::Refused,
                    delivery: DeliveryProof::NotSent,
                }),
            },
            Some(RepeatHow::TryAgain),
            false,
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::Withdrawn,
            },
            Some(RepeatHow::AskAgain),
            false,
        ),
        (
            repeated(RepeatHow::AskAgain, DeliveryProof::PartialAnswer),
            None,
            true,
        ),
        (
            repeated(RepeatHow::TryAgain, DeliveryProof::NotSent),
            None,
            true,
        ),
        (PageEventKind::User, None, false),
    ];
    for (kind, offered, asked_below) in not_sent.into_iter().chain(cases) {
        let mut threads = open();
        let mut chat = ChatRows::default();
        let (id, _) = request(&mut threads);
        let older = PageEvent {
            kind: failed(DeliveryProof::NotSent, None),
            ..event(1, 1)
        };
        page(
            &mut threads,
            id,
            vec![
                PageEvent {
                    kind: kind.clone(),
                    ..event(2, 1)
                },
                older,
            ],
            None,
        );
        update(&mut chat, &threads);
        let mine: Vec<_> = chat
            .rows()
            .iter()
            .filter_map(|(key, row)| match (key, row) {
                (RowKey::Event(id), Row::Mine(mine)) => Some((id.0, mine.repeat, mine.asked_below)),
                _ => None,
            })
            .collect();
        assert_eq!(
            mine,
            [(1, None, false), (2, offered, asked_below)],
            "{kind:?}"
        );
        assert_eq!(chat.offered(EventId(2)), offered, "{kind:?}");
        assert_eq!(chat.offered(EventId(1)), None);
    }
}

#[test]
#[expect(clippy::too_many_lines, reason = "one row per page kind")]
fn only_a_picture_the_page_reads_as_sent_marks_a_message_and_a_reload_keeps_it() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let failure = HistoryFailure {
        cause: HistoryFailureCause::AnthropicCredit,
        delivery: DeliveryProof::NotAccepted,
    };
    let kinds = [
        (PageEventKind::User, false),
        (PageEventKind::FailedUser, false),
        (
            PageEventKind::HeldTurn {
                screen: HeldScreen::Screen,
            },
            true,
        ),
        (
            PageEventKind::HeldTurn {
                screen: HeldScreen::Attached,
            },
            true,
        ),
        (
            PageEventKind::HeldTurn {
                screen: HeldScreen::NotIncluded(ScreenClass::ModelCantSee),
            },
            false,
        ),
        (
            PageEventKind::HeldTurn {
                screen: HeldScreen::Withdrawn,
            },
            false,
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::Screen,
            },
            true,
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::NotIncluded(ScreenClass::Changed),
            },
            false,
        ),
        (
            PageEventKind::ConnectionFailed {
                failure,
                screen: Some(HeldScreen::Attached),
            },
            true,
        ),
        (
            PageEventKind::ConnectionFailed {
                failure,
                screen: Some(HeldScreen::Withdrawn),
            },
            false,
        ),
        (
            PageEventKind::ConnectionFailed {
                failure,
                screen: None,
            },
            false,
        ),
        (
            PageEventKind::Repeated {
                how: kumochi_protocol::message::RepeatHow::AskAgain,
                failure: Some(failure),
                screen: Some(HeldScreen::Screen),
            },
            true,
        ),
        (
            PageEventKind::Repeated {
                how: kumochi_protocol::message::RepeatHow::TryAgain,
                failure: None,
                screen: Some(HeldScreen::NotIncluded(ScreenClass::Changed)),
            },
            false,
        ),
    ];
    let marks = |chat: &ChatRows| {
        chat.rows()
            .iter()
            .filter_map(|row| match row {
                (RowKey::Event(id), Row::Mine(mine)) => {
                    Some((id.0, mine.screen.is_some_and(HeldScreen::is_picture)))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let expected = (1..)
        .zip(kinds.clone().map(|(_, left)| left))
        .collect::<Vec<_>>();
    let mut stored = (1..)
        .zip(kinds)
        .map(|(id, (kind, _))| PageEvent {
            kind,
            ..event(id, 0)
        })
        .collect::<Vec<_>>();
    stored.reverse();
    for read in 0..2 {
        if read > 0 {
            threads.hide();
            threads.events_changed(MAIN);
            threads.show_for(Some(MAIN));
        }
        let (id, _) = request(&mut threads);
        page(&mut threads, id, stored.clone(), None);
        update(&mut chat, &threads);
        assert_eq!(marks(&chat), expected);
    }
}

fn turn(frames: Vec<Result<&str, Work>>) -> Shown {
    let mut shown = Shown {
        run: RunId(9),
        ..Shown::default()
    };
    for frame in frames {
        match frame {
            Ok(text) => {
                shown.text.push_str(text);
                shown.turn.text(text.len());
                shown
                    .pacing
                    .text(shown.turn.reply(), std::time::Instant::now());
            }
            Err(work) => shown.turn.work(work),
        }
    }
    shown
}

fn draw(call: u32) -> Work {
    Work::CallStarted {
        call,
        tool: Tool::Draw,
    }
}

fn ended(call: u32, outcome: CallOutcome) -> Work {
    Work::CallEnded { call, outcome }
}

const CLOSING: &str = "Done: the diagram sits on a soft background.";

/// The desk's background turn (renders/desk-2026-12-02, screenshot 2): an announcement, a draw
/// that failed, a repair note, a draw that worked, then the closing text.
fn background_turn(closing: Option<&str>) -> Shown {
    let mut frames = vec![
        Ok("Here's a soft background."),
        Err(draw(0)),
        Err(ended(0, CallOutcome::Error)),
        Err(Work::Note(
            "The shape was rejected; I'll add it first.".into(),
        )),
        Err(draw(1)),
        Err(ended(1, CallOutcome::Done)),
    ];
    frames.extend(closing.map(Ok));
    turn(frames)
}

#[test]
fn a_live_turn_puts_its_work_in_one_row_between_its_texts() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, vec![], None);
    threads.run_state(MAIN);
    let run = RunId(9);
    let live = |answer| LiveAnswer {
        thread: MAIN,
        run,
        created_ms: DAY_MS,
        answer,
    };
    let rows = |answer, shown: &Shown| {
        let mut chat = ChatRows::default();
        let preview = RunPreview {
            answer: Some(live(answer)),
            clearing: None,
            shown: Some(shown),
        };
        chat.update(&threads, preview, day, |_| MineFacts::default());
        chat.rows()[1..].to_vec()
    };
    let work = |now, opens| {
        Row::Work(WorkRow {
            run,
            tally: Tally {
                calls: 2,
                errors: 1,
                notes: 1,
                ..Tally::default()
            },
            now,
            opens,
            events: None,
            drawings: [None; MAX_VISIBLE_SCENES],
        })
    };

    let mut drawing = background_turn(None);
    drawing.turn.work(draw(2));
    assert_eq!(
        rows(Answer::Writing, &drawing)[1],
        (
            RowKey::Work(run, 0),
            Row::Work(WorkRow {
                run,
                tally: Tally {
                    calls: 3,
                    errors: 1,
                    notes: 1,
                    ..Tally::default()
                },
                now: Some(Tool::Draw),
                opens: false,
                events: None,
                drawings: [None; MAX_VISIBLE_SCENES],
            })
        )
    );
    assert_eq!(
        rows(Answer::Writing, &background_turn(Some(CLOSING))),
        [
            (RowKey::Answer(run), Row::Kumo(Answer::Stored)),
            (RowKey::Work(run, 0), work(None, false)),
            (RowKey::AnswerAfter(run, 0), Row::Kumo(Answer::Writing)),
        ]
    );
    assert_eq!(
        rows(Answer::Done, &background_turn(None)),
        [
            (RowKey::Answer(run), Row::Kumo(Answer::Stored)),
            (RowKey::Work(run, 0), work(None, false)),
        ]
    );
    for ended in [Answer::BrokeOff, Answer::Stopped] {
        assert_eq!(
            rows(ended, &background_turn(None)),
            [
                (RowKey::Answer(run), Row::Kumo(Answer::Stored)),
                (RowKey::Work(run, 0), work(None, true)),
                (RowKey::AnswerAfter(run, 0), Row::Kumo(ended)),
            ]
        );
        assert_eq!(
            rows(ended, &background_turn(Some(CLOSING)))[1],
            (RowKey::Work(run, 0), work(None, false)),
            "a turn that wrote after its work leaves the row closed"
        );
    }
}

#[test]
fn a_reopened_turn_folds_its_notes_calls_and_steps_into_one_row() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    let run = RunId(9);
    let of_run = |id, kind, text: &str| PageEvent {
        run: Some(run),
        kind,
        text: text.into(),
        ..event(id, 0)
    };
    let note = "The shape was rejected; I'll add it first.";
    let call = |call, outcome| PageEventKind::ToolCall {
        call,
        tool: Tool::Draw,
        outcome,
    };
    let stored = vec![
        of_run(8, PageEventKind::AssistantText, "Done."),
        of_run(7, call(1, CallOutcome::Done), ""),
        of_run(6, PageEventKind::SceneStep, ""),
        of_run(5, PageEventKind::SceneStep, ""),
        of_run(4, PageEventKind::Note, note),
        of_run(3, call(0, CallOutcome::Error), ""),
        of_run(2, PageEventKind::AssistantText, "Here's a soft background."),
        event(1, 4),
    ];
    page(&mut threads, id, stored, None);
    let mut chat = ChatRows::default();
    update(&mut chat, &threads);
    let row = WorkRow {
        run,
        tally: Tally {
            steps: 2,
            calls: 2,
            errors: 1,
            stopped: 0,
            notes: 1,
            drawing_unfinished: false,
            on_screen: false,
        },
        now: None,
        opens: false,
        events: Some((EventId(3), EventId(7))),
        drawings: [None; MAX_VISIBLE_SCENES],
    };
    assert_eq!(
        chat.rows()[2..],
        [
            (RowKey::Event(EventId(2)), Row::Kumo(Answer::Stored)),
            (RowKey::Event(EventId(7)), Row::Work(row)),
            (RowKey::Event(EventId(8)), Row::Kumo(Answer::Stored)),
        ]
    );
    assert_eq!(
        stored_work(&threads, run, (EventId(3), EventId(7))).entries(),
        [
            Entry::Call {
                call: 0,
                tool: Tool::Draw,
                outcome: Some(CallOutcome::Error)
            },
            Entry::Note(note.into()),
            Entry::Call {
                call: 1,
                tool: Tool::Draw,
                outcome: Some(CallOutcome::Done)
            },
        ]
    );
    assert!(row.tally.lists());
}

#[test]
fn a_row_of_drawing_steps_alone_says_them_once_and_has_nothing_to_open() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    let run = RunId(9);
    let stored = vec![
        of_run(run, 6, PageEventKind::AssistantText),
        of_run(run, 5, PageEventKind::SceneStep),
        of_run(run, 4, PageEventKind::SceneStep),
        of_run(run, 3, PageEventKind::SceneStep),
        of_run(run, 2, PageEventKind::AssistantText),
        event(1, 4),
    ];
    page(&mut threads, id, stored, None);
    let mut chat = ChatRows::default();
    update(&mut chat, &threads);
    let row = WorkRow {
        run,
        tally: Tally {
            steps: 3,
            ..Tally::default()
        },
        now: None,
        opens: false,
        events: Some((EventId(3), EventId(5))),
        drawings: [None; MAX_VISIBLE_SCENES],
    };
    assert_eq!(
        chat.rows()[2..],
        [
            (RowKey::Event(EventId(2)), Row::Kumo(Answer::Stored)),
            (RowKey::Event(EventId(5)), Row::Work(row)),
            (RowKey::Event(EventId(6)), Row::Kumo(Answer::Stored)),
        ]
    );
    assert!(!row.tally.lists());
    assert_eq!(
        stored_work(&threads, run, (EventId(3), EventId(5))).entries(),
        []
    );
}

/// A stored row of drawing steps says its drawing is on screen exactly while one of its steps'
/// scenes is, and follows the screen. Mutation: never mark the row.
#[test]
fn a_row_of_stored_steps_follows_whether_its_drawing_is_on_screen() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    let run = RunId(9);
    let step = |id, scene| {
        of_run(
            run,
            id,
            PageEventKind::NoVisual {
                scene: SceneId(scene),
            },
        )
    };
    let stored = vec![
        of_run(run, 6, PageEventKind::AssistantText),
        step(5, 7),
        step(4, 7),
        step(3, 8),
        of_run(run, 2, PageEventKind::AssistantText),
        event(1, 4),
    ];
    page(&mut threads, id, stored, None);
    let mut chat = ChatRows::default();
    let tally = |chat: &ChatRows| {
        chat.rows()
            .iter()
            .find_map(|(_, row)| match row {
                Row::Work(work) => Some(work.tally),
                _ => None,
            })
            .expect("one work row")
    };
    let shown = |scene| {
        let mut drawn = [None; MAX_VISIBLE_SCENES];
        drawn[0] = Some(SceneId(scene));
        drawn
    };
    update(&mut chat, &threads);
    assert_eq!((tally(&chat).steps, tally(&chat).on_screen), (3, false));
    for (scene, on_screen) in [(8, true), (9, false), (7, true)] {
        assert!(
            threads.follow_drawn(shown(scene)),
            "scene {scene} changes a label"
        );
        update(&mut chat, &threads);
        assert_eq!(
            (tally(&chat).steps, tally(&chat).on_screen),
            (3, on_screen),
            "scene {scene} on screen"
        );
    }
    assert!(
        !threads.follow_drawn(shown(7)),
        "the same scenes change nothing"
    );
}

/// A stored row offers each drawing its steps made once, oldest first, except one on screen now,
/// and reads how far the one asked for has got. Mutations: offer a drawing per step; offer the one
/// on screen; never read the ask.
#[test]
fn a_row_offers_each_stored_drawing_once_but_not_one_on_screen() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    let run = RunId(9);
    let step = |id, scene| PageEvent {
        text: String::new(),
        ..of_run(
            run,
            id,
            PageEventKind::NoVisual {
                scene: SceneId(scene),
            },
        )
    };
    let stored = vec![
        of_run(run, 6, PageEventKind::AssistantText),
        step(5, 7),
        step(4, 7),
        step(3, 8),
        of_run(run, 2, PageEventKind::AssistantText),
        event(1, 4),
    ];
    page(&mut threads, id, stored, None);
    let mut chat = ChatRows::default();
    let drawings = |chat: &ChatRows| {
        chat.rows()
            .iter()
            .find_map(|(_, row)| match row {
                Row::Work(work) => Some(work.drawings),
                _ => None,
            })
            .expect("one work row")
    };
    let offered = |scene, preview| {
        Some(RowDrawing {
            scene: SceneId(scene),
            preview,
        })
    };
    update(&mut chat, &threads);
    assert_eq!(
        drawings(&chat),
        [offered(8, None), offered(7, None), None, None]
    );
    assert!(
        threads.ask_drawing(SceneId(8)),
        "the row's drawing is asked for"
    );
    let mut drawn = [None; MAX_VISIBLE_SCENES];
    drawn[0] = Some(SceneId(7));
    assert!(threads.follow_drawn(drawn));
    update(&mut chat, &threads);
    assert_eq!(
        drawings(&chat),
        [
            offered(
                8,
                Some((
                    crate::threads::Preview::Asking,
                    threads.drawing_ask().expect("asked")
                ))
            ),
            None,
            None,
            None
        ]
    );
}

fn of_run(run: RunId, id: u64, kind: PageEventKind) -> PageEvent {
    PageEvent {
        run: Some(run),
        kind,
        ..event(id, 1)
    }
}

fn drawn(call: u32, outcome: CallOutcome) -> PageEventKind {
    PageEventKind::ToolCall {
        call,
        tool: Tool::Draw,
        outcome,
    }
}

/// Hands the background turn, ended as `answer`, over to its stored rows.
fn handed_off(answer: Answer, closing: Option<&str>) -> AnswerHandoff {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(1..=1), None);
    let run = RunId(9);
    let shown = background_turn(closing);
    let preview = |answer: Option<Answer>| RunPreview {
        answer: answer.map(|answer| LiveAnswer {
            thread: MAIN,
            run,
            created_ms: DAY_MS,
            answer,
        }),
        clearing: None,
        shown: Some(&shown),
    };
    let facts = |_: &PageEvent| MineFacts::default();
    threads.run_state(MAIN);
    let (early, _) = request(&mut threads);
    assert_eq!(
        chat.update(&threads, preview(Some(answer)), day, facts),
        None
    );
    // The first text was stored in two events, so its live part goes to the newer.
    let text = PageEventKind::AssistantText;
    let mut stored: Vec<_> = closing
        .map(|_| of_run(run, 7, text.clone()))
        .into_iter()
        .collect();
    stored.extend([
        of_run(run, 6, drawn(1, CallOutcome::Done)),
        of_run(run, 5, PageEventKind::Note),
        of_run(run, 4, drawn(0, CallOutcome::Error)),
        of_run(run, 3, text.clone()),
        of_run(run, 2, text),
    ]);
    threads.settled(MAIN, run);
    page(&mut threads, early, stored.clone(), None);
    threads.run_state(MAIN);
    let (proving, _) = request(&mut threads);
    page(&mut threads, proving, stored, None);
    chat.update(&threads, preview(None), day, facts)
        .expect("the proven run hands over")
}

#[test]
fn a_handed_off_turn_rekeys_each_live_row_to_the_stored_row_in_its_place() {
    let run = RunId(9);
    let handoff = handed_off(Answer::Done, Some(CLOSING));
    assert_eq!(
        *handoff.keys,
        [
            (RowKey::AnswerAfter(run, 0), RowKey::Event(EventId(7))),
            (RowKey::Work(run, 0), RowKey::Event(EventId(6))),
            (RowKey::Answer(run), RowKey::Event(EventId(3))),
        ]
    );
    assert_eq!(
        (
            handoff.stored(RowKey::Work(run, 0)),
            handoff.live(RowKey::Event(EventId(3))),
            handoff.live(RowKey::Event(EventId(2))),
        ),
        (
            RowKey::Event(EventId(6)),
            RowKey::Answer(run),
            RowKey::Event(EventId(2))
        )
    );
    for ended in [Answer::Stopped, Answer::BrokeOff] {
        assert_eq!(
            *handed_off(ended, None).keys,
            [
                (RowKey::Work(run, 0), RowKey::Event(EventId(6))),
                (RowKey::Answer(run), RowKey::Event(EventId(3))),
            ],
            "the status-only part stored nothing, and the work behind it still hands over"
        );
    }
}

fn draw_turn(a: &str, b: &str) -> Shown {
    turn(vec![
        Ok(a),
        Err(draw(0)),
        Ok(b),
        Err(ended(0, CallOutcome::Done)),
    ])
}

fn drawing_text(run: RunId, id: u64, text: &str) -> PageEvent {
    PageEvent {
        text: text.into(),
        ..of_run(run, id, PageEventKind::AssistantText)
    }
}

fn prove_drawing_turn(
    shown: &Shown,
    stored: Vec<PageEvent>,
    next: Option<u64>,
    stored_keys: &[u64],
) -> Option<AnswerHandoff> {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(1..=1), None);
    let run = shown.run;
    let preview = |answer| RunPreview {
        answer: Some(LiveAnswer {
            thread: MAIN,
            run,
            created_ms: DAY_MS,
            answer,
        }),
        clearing: None,
        shown: Some(shown),
    };
    let facts = |_: &PageEvent| MineFacts::default();
    assert_eq!(
        chat.update(&threads, preview(Answer::Writing), day, facts),
        None
    );
    assert_eq!(
        keys(&chat)[2..5],
        [
            RowKey::Answer(run),
            RowKey::Work(run, 0),
            RowKey::AnswerAfter(run, 0),
        ]
    );
    threads.settled(MAIN, run);
    threads.run_state(MAIN);
    let (proving, _) = request(&mut threads);
    page(&mut threads, proving, stored, next);
    let handoff = chat.update(&threads, preview(Answer::Done), day, facts);
    assert_eq!(threads.proven, Some(run));
    let stored_keys: Vec<_> = stored_keys
        .iter()
        .map(|&id| RowKey::Event(EventId(id)))
        .collect();
    assert_eq!(&keys(&chat)[1..], stored_keys.as_slice());
    handoff
}

/// The saved rows take the live rows' places one for one: the draw call's row keeps its place
/// between the texts and takes in the steps the store wrote before them, so nothing moves.
#[test]
fn a_drawing_turn_saved_rows_take_the_live_rows_places() {
    let shown = draw_turn("First.", "Look here.");
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            drawing_text(run, 6, "Look here."),
            of_run(run, 5, drawn(0, CallOutcome::Done)),
            drawing_text(run, 4, "First."),
            of_run(run, 3, PageEventKind::SceneStep),
        ],
        None,
        &[1, 4, 5, 6],
    )
    .expect("a stored counterpart for each live row");
    let event = |id| RowKey::Event(EventId(id));
    assert_eq!(
        *handoff.keys,
        [
            (RowKey::AnswerAfter(run, 0), event(6)),
            (RowKey::Work(run, 0), event(5)),
            (RowKey::Answer(run), event(4)),
        ]
    );
}

fn search(call: u32) -> Work {
    Work::CallStarted {
        call,
        tool: Tool::SearchHistory,
    }
}

const SEARCHED: PageEventKind = PageEventKind::ToolCall {
    call: 0,
    tool: Tool::SearchHistory,
    outcome: CallOutcome::Done,
};

/// A drawing call that joins the call before it still takes in the steps the store wrote ahead
/// of the text.
#[test]
fn a_drawing_call_joining_another_call_takes_the_steps_written_before_the_text() {
    let shown = turn(vec![
        Ok("First."),
        Err(search(0)),
        Err(ended(0, CallOutcome::Done)),
        Err(draw(1)),
        Ok("Look here."),
        Err(ended(1, CallOutcome::Done)),
    ]);
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            drawing_text(run, 7, "Look here."),
            of_run(run, 6, drawn(1, CallOutcome::Done)),
            of_run(run, 5, SEARCHED),
            drawing_text(run, 4, "First."),
            of_run(run, 3, PageEventKind::SceneStep),
        ],
        None,
        &[1, 4, 6, 7],
    )
    .expect("a stored counterpart for each live row");
    let event = |id| RowKey::Event(EventId(id));
    assert_eq!(
        *handoff.keys,
        [
            (RowKey::AnswerAfter(run, 0), event(7)),
            (RowKey::Work(run, 0), event(6)),
            (RowKey::Answer(run), event(4)),
        ]
    );
}

/// A drawing call heard after more text takes in the steps the store wrote ahead of all of it,
/// past the other call's row.
#[test]
fn a_drawing_call_after_more_text_takes_the_steps_written_before_it() {
    let shown = turn(vec![
        Ok("First."),
        Err(search(0)),
        Err(ended(0, CallOutcome::Done)),
        Ok("Then."),
        Err(draw(1)),
        Err(ended(1, CallOutcome::Done)),
    ]);
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            of_run(run, 7, drawn(1, CallOutcome::Done)),
            drawing_text(run, 6, "Then."),
            of_run(run, 5, SEARCHED),
            drawing_text(run, 4, "First."),
            of_run(run, 3, PageEventKind::SceneStep),
        ],
        None,
        &[1, 4, 5, 6, 7],
    )
    .expect("a stored counterpart for each live row");
    let event = |id| RowKey::Event(EventId(id));
    assert_eq!(
        *handoff.keys,
        [
            (RowKey::Work(run, 1), event(7)),
            (RowKey::AnswerAfter(run, 0), event(6)),
            (RowKey::Work(run, 0), event(5)),
            (RowKey::Answer(run), event(4)),
        ]
    );
}

// The `drawing_handoff_*` fixtures below store a drawing turn in the order written before
// OSC-1206 (steps, then every text, then the call), so they stand for that older history.
#[test]
fn drawing_handoff_keeps_equal_prose_at_distinct_event_ids() {
    let shown = draw_turn("Again.", "Again.");
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            of_run(run, 6, drawn(0, CallOutcome::Done)),
            drawing_text(run, 5, "Again."),
            drawing_text(run, 4, "Again."),
            of_run(run, 3, PageEventKind::SceneStep),
        ],
        None,
        &[1, 4, 5, 6],
    )
    .expect("a stored counterpart for each live row");
    let a = RowKey::Answer(run);
    let b = RowKey::AnswerAfter(run, 0);
    let work = RowKey::Work(run, 0);
    let event = |id| RowKey::Event(EventId(id));
    assert_eq!(
        [handoff.stored(a), handoff.stored(b), handoff.stored(work)],
        [event(4), event(5), event(6)]
    );
    assert_eq!(
        [
            handoff.live(event(4)),
            handoff.live(event(5)),
            handoff.live(event(6)),
        ],
        [a, b, work]
    );
}

#[test]
fn drawing_handoff_uses_the_last_visible_utf8_byte_not_the_unseen_event() {
    let mut shown = draw_turn("A", "\n\né猫");
    let kept = "A\n\né".len();
    shown
        .text
        .truncate(shown.text.floor_char_boundary(kept + 1));
    shown.cut = true;
    assert_eq!(shown.part(1), ("\n\né", true));
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            of_run(run, 7, drawn(0, CallOutcome::Done)),
            drawing_text(run, 6, "猫"),
            drawing_text(run, 5, "\n\né"),
            drawing_text(run, 4, "A"),
            of_run(run, 3, PageEventKind::SceneStep),
        ],
        None,
        &[1, 4, 5, 6, 7],
    )
    .expect("full stored history proves the visible prefix");
    let a = RowKey::Answer(run);
    let b = RowKey::AnswerAfter(run, 0);
    let event = |id| RowKey::Event(EventId(id));
    assert_eq!([handoff.stored(a), handoff.stored(b)], [event(4), event(5)]);
    assert_eq!(
        handoff.live(event(6)),
        event(6),
        "unseen narration has its own key"
    );
}

#[test]
fn drawing_handoff_does_not_guess_from_a_cut_utf8_tail() {
    let mut shown = draw_turn("café", "café猫");
    shown.text.truncate("cafécafé".len());
    shown.cut = true;
    assert_eq!(shown.part(1), ("café", true));
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![PageEvent {
            cut: true,
            written: false,
            ..drawing_text(run, 5, "café")
        }],
        Some(5),
        &[5],
    );
    assert_eq!(
        handoff, None,
        "a newest page can prove takeover without proving an alias"
    );
}

fn assert_draw_aliases(
    handoff: &AnswerHandoff,
    [a, b]: [Option<u64>; 2],
    call: u64,
    unaliased: &[u64],
) {
    let run = handoff.run;
    let event = |id| RowKey::Event(EventId(id));
    for (live, target) in [
        (RowKey::Answer(run), a),
        (RowKey::AnswerAfter(run, 0), b),
        (RowKey::Work(run, 0), Some(call)),
    ] {
        assert_eq!(handoff.stored(live), target.map_or(live, event), "{live:?}");
        if let Some(id) = target {
            assert_eq!(handoff.live(event(id)), live, "stored event {id}");
        }
    }
    for &id in unaliased {
        assert_eq!(handoff.live(event(id)), event(id), "stored event {id}");
    }
}

fn repeated_says_handoff(visible: &str, target: u64, unaliased: &[u64]) {
    const A: &str = "Look.";
    const SAY: &str = "\n\nMême.";
    const MIDDLE: &str = "\n\nBetween.";
    let mut shown = turn(vec![
        Ok(A),
        Err(draw(0)),
        Ok(SAY),
        Ok(MIDDLE),
        Ok(SAY),
        Err(ended(0, CallOutcome::Done)),
    ]);
    let kept = A.len() + visible.len();
    let cut = kept < shown.text.len();
    shown.text.truncate(kept);
    shown.cut = cut;
    assert_eq!(shown.part(1), (visible, cut));
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            of_run(run, 8, drawn(0, CallOutcome::Done)),
            drawing_text(run, 7, SAY),
            drawing_text(run, 6, MIDDLE),
            drawing_text(run, 5, SAY),
            drawing_text(run, 4, A),
            of_run(run, 3, PageEventKind::SceneStep),
        ],
        None,
        &[1, 4, 5, 6, 7, 8],
    )
    .expect("complete stored reply with a matching drawing call");
    assert_draw_aliases(&handoff, [Some(4), Some(target)], 8, unaliased);
}

#[test]
fn drawing_handoff_with_repeated_says_uses_the_last_visible_occurrence() {
    repeated_says_handoff("\n\nMême.\n\nBetween.\n\nMême.", 7, &[5, 6]);
}

#[test]
fn drawing_handoff_with_repeated_says_stops_at_the_visible_prefix() {
    repeated_says_handoff("\n\nMême.", 5, &[6, 7]);
}

#[test]
fn drawing_handoff_does_not_use_an_uncut_suffix_as_the_reply_origin() {
    let shown = draw_turn("Again.", "Again.");
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            of_run(run, 6, drawn(0, CallOutcome::Done)),
            drawing_text(run, 5, "Again."),
        ],
        Some(5),
        &[5, 6],
    )
    .expect("the call matches even without the missing prose");
    assert_draw_aliases(&handoff, [None, None], 6, &[5]);
}

#[test]
fn drawing_handoff_leaves_both_parts_unaliased_when_they_share_a_target() {
    let shown = draw_turn("Before.", " After.");
    let run = shown.run;
    let handoff = prove_drawing_turn(
        &shown,
        vec![
            of_run(run, 6, drawn(0, CallOutcome::Done)),
            drawing_text(run, 5, "Before. After."),
            of_run(run, 3, PageEventKind::SceneStep),
        ],
        None,
        &[1, 5, 6],
    )
    .expect("the call matches even when both prose endpoints share event 5");
    assert_draw_aliases(&handoff, [None, None], 6, &[5]);
}

#[test]
fn drawing_handoff_keeps_the_proven_prefix_before_a_later_cut() {
    const A: &str = "Start.";
    const B: &str = "βeta, continue.";
    const KEPT: &str = "βeta, ";
    let mut shown = turn(vec![
        Ok(A),
        Err(draw(0)),
        Err(ended(0, CallOutcome::Done)),
        Ok(B),
        Err(draw(1)),
        Err(ended(1, CallOutcome::Done)),
        Ok("Fin."),
    ]);
    shown.text.truncate(A.len() + KEPT.len());
    shown.cut = true;
    assert_eq!(shown.part(1), (KEPT, true));
    let run = shown.run;
    let mut threads = open();
    let (id, _) = request(&mut threads);
    let call = |id, call| of_run(run, id, drawn(call, CallOutcome::Done));
    page(&mut threads, id, vec![call(5, 1)], Some(5));
    threads.older_events();
    let (id, _) = request(&mut threads);
    page(
        &mut threads,
        id,
        vec![PageEvent {
            cut: true,
            written: false,
            ..drawing_text(run, 4, "βeta")
        }],
        Some(4),
    );
    threads.older_events();
    let (id, _) = request(&mut threads);
    page(
        &mut threads,
        id,
        vec![
            call(3, 0),
            drawing_text(run, 2, A),
            PageEvent {
                run: Some(run),
                ..event(1, 1)
            },
        ],
        None,
    );
    let mut chat = ChatRows::default();
    let preview = |answer| RunPreview {
        answer: Some(LiveAnswer {
            thread: MAIN,
            run,
            created_ms: DAY_MS,
            answer,
        }),
        clearing: None,
        shown: Some(&shown),
    };
    assert_eq!(
        chat.update(&threads, preview(Answer::Writing), day, |_| {
            MineFacts::default()
        }),
        None
    );
    let a = RowKey::Answer(run);
    let b = RowKey::AnswerAfter(run, 0);
    let work_a = RowKey::Work(run, 0);
    let work_b = RowKey::Work(run, 1);
    assert_eq!(keys(&chat)[2..], [a, work_a, b, work_b]);

    threads.settled(MAIN, run);
    threads.run_state(MAIN);
    let (id, _) = request(&mut threads);
    page(
        &mut threads,
        id,
        vec![drawing_text(run, 6, "Fin."), call(5, 1)],
        Some(5),
    );
    let handoff = chat
        .update(&threads, preview(Answer::Done), day, |_| {
            MineFacts::default()
        })
        .expect("both stored calls match");
    assert_eq!(threads.proven, Some(run));
    assert_eq!(
        message_keys(&chat),
        (1..=6).map(EventId).collect::<Vec<_>>()
    );
    let stored = |id| RowKey::Event(EventId(id));
    assert_eq!(handoff.stored(b), b, "B would cross the unknown bytes");
    assert_eq!(handoff.live(stored(4)), stored(4));
    assert_eq!(handoff.live(stored(6)), stored(6));
    assert_eq!(
        *handoff.keys,
        [(work_b, stored(5)), (work_a, stored(3)), (a, stored(2))]
    );
    assert_eq!(handoff.stored(a), stored(2));
    assert_eq!(handoff.live(stored(2)), a);
}

#[test]
fn an_older_page_never_rekeys_a_later_work_row() {
    let mut threads = open();
    let run = RunId(9);
    let text = PageEventKind::AssistantText;
    let (id, _) = request(&mut threads);
    page(
        &mut threads,
        id,
        vec![
            of_run(run, 10, text.clone()),
            of_run(run, 9, drawn(1, CallOutcome::Done)),
            of_run(run, 8, text.clone()),
        ],
        Some(8),
    );
    let mut chat = ChatRows::default();
    update(&mut chat, &threads);
    let later = [
        RowKey::Event(EventId(8)),
        RowKey::Event(EventId(9)),
        RowKey::Event(EventId(10)),
    ];
    assert_eq!(keys(&chat)[1..], later);

    threads.older_events();
    let (id, _) = request(&mut threads);
    page(
        &mut threads,
        id,
        vec![
            of_run(run, 7, drawn(0, CallOutcome::Error)),
            of_run(run, 6, text),
            event(5, 1),
        ],
        None,
    );
    update(&mut chat, &threads);
    assert_eq!(keys(&chat)[4..], later);
    assert_eq!(
        chat.rows()[3],
        (
            RowKey::Event(EventId(7)),
            Row::Work(WorkRow {
                run,
                tally: Tally {
                    calls: 1,
                    errors: 1,
                    drawing_unfinished: true,
                    ..Tally::default()
                },
                now: None,
                opens: false,
                events: Some((EventId(7), EventId(7))),
                drawings: [None; MAX_VISIBLE_SCENES],
            })
        )
    );
}

#[test]
fn a_live_turn_past_the_kept_prefix_shows_one_cut_part_and_its_work() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, vec![], None);
    threads.run_state(MAIN);
    let run = RunId(9);
    let mut shown = turn(vec![
        Ok("kept"),
        Err(draw(0)),
        Ok("straddles"),
        Err(draw(1)),
        Ok("past"),
    ]);
    // The retention kept "kept" and "str" of what arrived.
    shown.text.truncate("keptstr".len());
    shown.cut = true;
    let mut chat = ChatRows::default();
    let preview = RunPreview {
        answer: Some(LiveAnswer {
            thread: MAIN,
            run,
            created_ms: DAY_MS,
            answer: Answer::Writing,
        }),
        clearing: None,
        shown: Some(&shown),
    };
    chat.update(&threads, preview, day, |_| MineFacts::default());
    assert_eq!(
        keys(&chat)[1..],
        [
            RowKey::Answer(run),
            RowKey::Work(run, 0),
            RowKey::AnswerAfter(run, 0),
            RowKey::Work(run, 1),
        ]
    );
    assert_eq!(
        [shown.part(0), shown.part(1), shown.part(2)],
        [("kept", false), ("str", true), ("", true)]
    );
}

#[test]
fn a_model_change_and_a_left_out_line_are_their_own_notices_between_messages() {
    for (kind, notice) in [
        (
            PageEventKind::ModelChanged { choice: None },
            Notice::ModelChanged,
        ),
        (PageEventKind::TurnsLeftOut, Notice::TurnsLeftOut),
        (PageEventKind::OlderLeftOut, Notice::OlderLeftOut),
    ] {
        let mut threads = open();
        let mut chat = ChatRows::default();
        let (id, _) = request(&mut threads);
        let line = PageEvent {
            kind,
            text: String::new(),
            ..event(2, 0)
        };
        page(&mut threads, id, vec![event(3, 1), line, event(1, 1)], None);
        update(&mut chat, &threads);
        assert_eq!(
            keys(&chat),
            [
                RowKey::Day(Day(1)),
                RowKey::Event(EventId(1)),
                RowKey::Notice(notice, Some(EventId(2))),
                RowKey::Event(EventId(3)),
            ]
        );
    }
}

/// Kumo's note that the user's turn stopped a task is its own notice, keyed by its event, between
/// that turn and Kumo's answer.
#[test]
fn a_stopped_tasks_note_is_its_own_notice_between_the_turn_and_the_answer() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    let stopped = PageEvent {
        kind: PageEventKind::TaskStopped {
            thread: ThreadId(7),
            run: RunId(4),
        },
        text: String::new(),
        ..event(2, 0)
    };
    let mut answer = event(3, 1);
    answer.kind = PageEventKind::AssistantText;
    page(&mut threads, id, vec![answer, stopped, event(1, 1)], None);
    update(&mut chat, &threads);
    assert_eq!(
        keys(&chat),
        [
            RowKey::Day(Day(1)),
            RowKey::Event(EventId(1)),
            RowKey::Notice(Notice::TaskStopped, Some(EventId(2))),
            RowKey::Event(EventId(3)),
        ]
    );
    assert_eq!(chat.rows()[2].1, Row::Notice);
}

#[test]
fn an_issue_event_projects_its_own_draft() {
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    let mut issue = event(4, 5);
    issue.kind = PageEventKind::Issue { draft: DraftId(9) };
    page(&mut threads, id, vec![issue], None);
    update(&mut chat, &threads);
    assert_eq!(
        chat.rows().last(),
        Some(&(
            RowKey::Notice(Notice::Issue, Some(EventId(4))),
            Row::Issue(DraftId(9))
        ))
    );
}

/// A draft is told of while its run goes on, and its card is stored among text and work the live
/// answer still stands for as one piece. The card waits for the saved answer, so it never shows above
/// words that came before it, and the open chat ends as a reopened one. Mutation: show it at once.
#[test]
fn a_card_drafted_after_live_text_waits_for_the_saved_answer() {
    let drafted = |call| Work::CallStarted {
        call,
        tool: Tool::DraftIssue,
    };
    let mut said = vec![
        Ok("First."),
        Err(search(0)),
        Err(ended(0, CallOutcome::Done)),
        Err(drafted(0)),
        Err(ended(0, CallOutcome::Done)),
    ];
    let shown = turn(said.clone());
    let run = shown.run;
    let preview = |answer, shown| RunPreview {
        answer: Some(LiveAnswer {
            thread: MAIN,
            run,
            created_ms: DAY_MS,
            answer,
        }),
        clearing: None,
        shown: Some(shown),
    };
    let facts = |_: &PageEvent| MineFacts::default();
    let of = |id| RowKey::Event(EventId(id));
    let call = |id, tool| {
        let done = PageEventKind::ToolCall {
            call: 0,
            tool,
            outcome: CallOutcome::Done,
        };
        of_run(run, id, done)
    };
    let mut card = event(6, 5);
    card.kind = PageEventKind::Issue { draft: DraftId(9) };
    let mut stored = vec![
        call(7, Tool::DraftIssue),
        card,
        call(3, Tool::SearchHistory),
        drawing_text(run, 2, "First."),
        event(1, 1),
    ];

    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(1..=1), None);
    chat.update(&threads, preview(Answer::Writing, &shown), day, facts);
    let live = [
        RowKey::Day(Day(1)),
        of(1),
        RowKey::Answer(run),
        RowKey::Work(run, 0),
    ];
    assert_eq!(keys(&chat), live);

    threads.events_changed(MAIN);
    let (id, _) = request(&mut threads);
    page(&mut threads, id, stored.clone(), None);
    chat.update(&threads, preview(Answer::Writing, &shown), day, facts);
    assert_eq!(keys(&chat), live, "the card waits");
    assert!(matches!(
        threads.requests()[..],
        [DataToBrain::IssueCardsRequest { .. }]
    ));

    said.push(Ok("Drafted."));
    let shown = turn(said);
    threads.settled(MAIN, run);
    chat.update(&threads, preview(Answer::Done, &shown), day, facts);
    assert_eq!(keys(&chat)[..4], live);
    assert_eq!(keys(&chat)[4..], [RowKey::AnswerAfter(run, 0)]);

    stored.insert(0, drawing_text(run, 8, "Drafted."));
    threads.run_state(MAIN);
    let (id, _) = request(&mut threads);
    page(&mut threads, id, stored.clone(), None);
    let handoff = chat
        .update(&threads, preview(Answer::Done, &shown), day, facts)
        .expect("the saved answer takes over");
    assert_eq!(
        *handoff.keys,
        [
            (RowKey::AnswerAfter(run, 0), of(8)),
            (RowKey::Answer(run), of(2)),
        ]
    );
    let saved = [
        RowKey::Day(Day(1)),
        of(1),
        of(2),
        of(3),
        RowKey::Notice(Notice::Issue, Some(EventId(6))),
        of(7),
        of(8),
    ];
    assert_eq!(keys(&chat), saved);

    let mut threads = open();
    let mut reopened = ChatRows::default();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, stored, None);
    update(&mut reopened, &threads);
    assert_eq!(keys(&reopened), saved);
}

/// What was stored during an answer waits only while its preview is to hand over. One that was cut
/// short never does, nor a finished one this history wasn't told of, so it follows those. Mutation:
/// wait whatever became of the answer.
#[test]
fn what_was_stored_during_an_answer_follows_a_preview_that_never_hands_over() {
    let run = RunId(9);
    let shown = turn(vec![Ok("First.")]);
    let mut card = event(3, 1);
    card.kind = PageEventKind::Issue { draft: DraftId(9) };
    let mut deleted = event(4, 0);
    deleted.kind = PageEventKind::TaskDeleted;
    deleted.created_ms = 2 * DAY_MS;
    let stored = vec![deleted, card, drawing_text(run, 2, "First."), event(1, 1)];
    let mut threads = open();
    let live = [
        RowKey::Day(Day(1)),
        RowKey::Event(EventId(1)),
        RowKey::Answer(run),
    ];
    let later = [
        RowKey::Notice(Notice::Issue, Some(EventId(3))),
        RowKey::Day(Day(2)),
        RowKey::Notice(Notice::TaskDeleted, Some(EventId(4))),
    ];
    for (answer, settled, follows) in [
        (Answer::Writing, false, false),
        (Answer::Stopped, false, true),
        (Answer::BrokeOff, false, true),
        (Answer::Done, true, false),
        (Answer::Done, false, true),
    ] {
        threads.select(Some(MAIN));
        let (id, _) = request(&mut threads);
        page(&mut threads, id, stored.clone(), None);
        if settled {
            threads.settled(MAIN, run);
        }
        let preview = RunPreview {
            answer: Some(LiveAnswer {
                thread: MAIN,
                run,
                created_ms: DAY_MS,
                answer,
            }),
            clearing: None,
            shown: Some(&shown),
        };
        let mut chat = ChatRows::default();
        chat.update(&threads, preview, day, |_| MineFacts::default());
        let mut expected = live.to_vec();
        expected.extend(follows.then_some(later).into_iter().flatten());
        assert_eq!(keys(&chat), expected, "{answer:?} {settled}");
    }
}

#[test]
fn an_answers_rows_above_are_its_own_text_and_unknown_while_older_ones_may_be() {
    let said = |id, run: Option<u64>, kind| PageEvent {
        run: run.map(RunId),
        kind,
        ..event(id, 1)
    };
    let text = || PageEventKind::AssistantText;
    let work = PageEventKind::NoVisual { scene: SceneId(1) };
    let newest_first = vec![
        said(7, None, text()),
        said(6, Some(2), text()),
        said(5, Some(1), text()),
        said(4, Some(1), work),
        said(3, Some(1), text()),
        said(2, Some(1), PageEventKind::User),
        said(1, Some(2), text()),
    ];
    let above = |events: &[PageEvent], next, id| {
        let mut threads = open();
        let (asked, _) = request(&mut threads);
        page(&mut threads, asked, events.to_vec(), next);
        let mut chat = ChatRows::default();
        update(&mut chat, &threads);
        chat.answer_above(&threads, RowKey::Event(EventId(id)))
    };
    let row = |id| RowKey::Event(EventId(id));
    assert_eq!(above(&newest_first, None, 5), Some(vec![row(3)]));
    assert_eq!(above(&newest_first, None, 3), Some(vec![]));
    assert_eq!(above(&newest_first, None, 7), Some(vec![]));
    assert_eq!(above(&newest_first[..3], Some(5), 5), None);
    assert_eq!(above(&newest_first[..3], Some(5), 6), Some(vec![]));
    assert_eq!(above(&newest_first[..3], None, 5), Some(vec![]));
    assert_eq!(above(&newest_first, None, 9), None, "no such row");
}

fn fell_back(id: u64, run: u64) -> PageEvent {
    PageEvent {
        run: Some(RunId(run)),
        kind: PageEventKind::FellBack {
            why: FallbackReason::PlanUsedUp,
            from: ConnectionKind::ChatGpt,
            model: ModelName::new("Qwen3 8B").expect("name"),
            without_screen: false,
        },
        text: String::new(),
        ..event(id, 0)
    }
}

/// The line saying which model took a turn stands under that turn, above its live answer and above
/// the stored one. Mutation: leave the event out of the rows.
#[test]
fn a_fell_back_line_stands_between_its_turn_and_the_answer() {
    let run = RunId(4);
    let mut threads = open();
    let mut chat = ChatRows::default();
    let (id, _) = request(&mut threads);
    let asked = PageEvent {
        run: Some(run),
        ..event(1, 1)
    };
    page(&mut threads, id, vec![fell_back(2, 4), asked.clone()], None);
    let shown = Shown::replied(1);
    let preview = RunPreview {
        answer: Some(LiveAnswer {
            thread: MAIN,
            run,
            created_ms: DAY_MS,
            answer: Answer::Writing,
        }),
        clearing: None,
        shown: Some(&shown),
    };
    chat.update(&threads, preview, day, |_| MineFacts::default());
    let line = RowKey::Notice(Notice::FellBack, Some(EventId(2)));
    let above = [RowKey::Day(Day(1)), RowKey::Event(EventId(1)), line];
    assert_eq!(keys(&chat)[..3], above);
    assert_eq!(keys(&chat)[3..], [RowKey::Answer(run)]);

    let mut threads = open();
    let (id, _) = request(&mut threads);
    let answer = PageEvent {
        run: Some(run),
        kind: PageEventKind::AssistantText,
        ..event(3, 1)
    };
    page(&mut threads, id, vec![answer, fell_back(2, 4), asked], None);
    let mut chat = ChatRows::default();
    update(&mut chat, &threads);
    assert_eq!(keys(&chat)[..3], above);
    assert_eq!(keys(&chat)[3..], [RowKey::Event(EventId(3))]);
}

/// A turn's move can take away the left-out line above it, or leave it when it's another server's.
/// The open chat then shows what a reopened one does, even when Stop had it read the page again before
/// it heard of the move. Mutation: keep every row the open chat has.
#[test]
fn an_open_chat_drops_a_line_the_store_took_away_as_a_reopened_one_does() {
    let left_out = PageEvent {
        kind: PageEventKind::TurnsLeftOut,
        ..event(2, 0)
    };
    for kept in [false, true] {
        let mut stored = vec![fell_back(4, 4), event(3, 1), left_out.clone(), event(1, 1)];
        let was = stored[1..].to_vec();
        stored.retain(|event| kept || event.id != EventId(2));
        let above = [RowKey::Day(Day(1)), RowKey::Event(EventId(1))];
        let warning = kept.then_some(RowKey::Notice(Notice::TurnsLeftOut, Some(EventId(2))));
        let below = [
            RowKey::Event(EventId(3)),
            RowKey::Notice(Notice::FellBack, Some(EventId(4))),
        ];
        let expected: Vec<_> = above.into_iter().chain(warning).chain(below).collect();

        let mut reopened = open();
        let (id, _) = request(&mut reopened);
        page(&mut reopened, id, stored.clone(), None);
        let mut chat = ChatRows::default();
        update(&mut chat, &reopened);
        assert_eq!(keys(&chat), expected, "reopened, kept: {kept}");

        let mut threads = open();
        let (id, _) = request(&mut threads);
        page(&mut threads, id, was, None);
        let mut chat = ChatRows::default();
        update(&mut chat, &threads);
        for changed in [Threads::run_state, Threads::events_changed] {
            changed(&mut threads, MAIN);
            let (id, _) = request(&mut threads);
            page(&mut threads, id, stored.clone(), None);
            update(&mut chat, &threads);
        }
        assert_eq!(keys(&chat), expected, "open, kept: {kept}");
    }
}

/// A refresh reads the loaded rows page by page, and each page drops only rows it reaches down to.
/// Mutations: keep every row; leave out either end of what a page covers.
#[test]
fn each_page_of_a_refresh_drops_only_the_rows_it_would_hold() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(71..=120), Some(71));
    assert!(threads.history_scrolled(HistoryEdge::Older));
    let (id, _) = request(&mut threads);
    page(&mut threads, id, events(21..=70), Some(21));
    threads.events_changed(MAIN);
    let mut left: Vec<_> = (21..=120).rev().map(EventId).collect();
    for (before, rows, next, gone) in [(None, 71..=120, 71, 118), (Some(71), 21..=70, 21, 40)] {
        let (id, asked) = request(&mut threads);
        let before = before.map(EventId);
        assert_eq!(
            asked,
            PageOf::Events {
                thread: MAIN,
                before
            }
        );
        let mut rows = events(rows);
        rows.retain(|event| event.id != EventId(gone));
        page(&mut threads, id, rows, Some(next));
        left.retain(|event| *event != EventId(gone));
        let shown: Vec<_> = threads.events.iter().map(|event| event.id).collect();
        assert_eq!(shown, left);
    }
}

/// A turn fell back when a line of its own run says so. Mutations: take any run's line; or a
/// line and a turn with no run at all.
#[test]
fn only_a_turn_with_its_own_line_fell_back() {
    let mut threads = open();
    let (id, _) = request(&mut threads);
    let turn = |id, run| PageEvent {
        run,
        kind: PageEventKind::FailedLocal { failure: None },
        ..event(id, 1)
    };
    let mut stray = fell_back(4, 1);
    stray.run = None;
    let events = vec![
        turn(5, None),
        stray,
        turn(3, Some(RunId(5))),
        fell_back(2, 4),
        turn(1, Some(RunId(4))),
    ];
    page(&mut threads, id, events, None);
    let said = [1, 3, 5, 9].map(|id| threads.fell_back(EventId(id)));
    assert_eq!(said, [true, false, false, false]);
}

/// What the person reads for each reason and connection, written out by hand.
#[test]
fn a_fell_back_line_says_why_and_which_model_answered() {
    use ConnectionKind::{AnthropicKey, ChatGpt, ClaudeCode};
    use FallbackReason::{
        KeyRefused, NotWorking, OutOfCredit, Outage, PlanUnavailable, PlanUsedUp, SignedOut,
        Unavailable, Unreachable,
    };

    let strings = Strings::english();
    let model = ModelName::new("Qwen3 8B").expect("name");
    for (why, from, sentence) in [
        (SignedOut, ChatGpt, "I couldn't use my ChatGPT sign-in."),
        (SignedOut, ClaudeCode, "Claude Code is signed out."),
        (
            SignedOut,
            AnthropicKey,
            "I don't have an Anthropic key I can use.",
        ),
        (PlanUsedUp, ChatGpt, "Your ChatGPT plan is used up for now."),
        (
            PlanUnavailable,
            ChatGpt,
            "I can't use this ChatGPT plan right now.",
        ),
        (KeyRefused, AnthropicKey, "Anthropic turned my key down."),
        (
            OutOfCredit,
            AnthropicKey,
            "You're out of API credit. Check Billing in the Claude Console.",
        ),
        (
            FallbackReason::AnthropicSpendLimit,
            AnthropicKey,
            "You've reached your Anthropic spending limit. Check Spend limits in the Claude Console.",
        ),
        (
            FallbackReason::AnthropicBilling,
            AnthropicKey,
            "Check your billing details in the Claude Console.",
        ),
        (
            FallbackReason::AnthropicPermission,
            AnthropicKey,
            "This Anthropic key can't do that. Check its workspace in the Claude Console.",
        ),
        (
            FallbackReason::Unknown,
            AnthropicKey,
            "Anthropic wasn't available.",
        ),
        (Unreachable, ChatGpt, "I couldn't reach ChatGPT."),
        (Unreachable, AnthropicKey, "I couldn't reach Anthropic."),
        (Outage, ChatGpt, "ChatGPT didn't take this message."),
        (Outage, AnthropicKey, "Anthropic didn't take this message."),
        (
            NotWorking,
            ClaudeCode,
            "Claude Code isn't working right now.",
        ),
        (Unavailable, ChatGpt, "ChatGPT wasn't available."),
        (Unavailable, AnthropicKey, "Anthropic wasn't available."),
        (PlanUsedUp, ClaudeCode, "Claude Code wasn't available."),
    ] {
        for (without_screen, end) in [(false, "."), (true, ", without your screenshot.")] {
            let line = PageEventKind::FellBack {
                why,
                from,
                model: model.clone(),
                without_screen,
            };
            assert_eq!(
                fell_back_line(&strings, &line),
                Some(format!(
                    "{sentence} I moved this one to Qwen3 8B on this computer{end}"
                )),
                "{why:?} {from:?}"
            );
        }
    }
}
