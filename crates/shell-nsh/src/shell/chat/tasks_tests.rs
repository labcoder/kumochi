//! The Tasks tab's reads through the pump: Browse lists tasks only while a tab shows them.

use kumochi_protocol::message::{
    DataToBrain, DockPosition, PageOf, TaskCounts, TaskEdge, TaskResult, TaskSeek, TaskTotals,
    ThreadCursor, ThreadKind, ThreadRow,
};
use kumochi_shell_core::tasks::{self, Group, List, Open, Pending, Sleeping};
use kumochi_shell_core::threads::Turn;

use kumochi_protocol::message::{RunOrigin, ScreenChoice};
use kumochi_shell_core::attach::{self, Press};
use kumochi_shell_core::custody::{Answer, EditorId, Entered, SlotKey, Source, Write};
use kumochi_shell_core::presence::typing::{Admission, Submission};
use kumochi_shell_core::presence::wanted::{Landing, Tab};
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::Text;

use super::*;
use crate::platform::shell::chat::attach::Seen;
use crate::platform::shell::chat::boxed::{BoxInput, BoxTold};
use crate::platform::shell::chat::compose::{self, Told};
use crate::platform::shell::chat::tasks::{
    Card, CardLine, CardQuestion, Cards, Opened, Pager, SEARCH_DELAY, Stopped, StoppedBy, Turned,
};
use crate::platform::shell::chat::{self, Host, TasksInput, Visit};
use crate::words::catalog;

pub(super) fn reads(sent: &Receiver<DataToBrain>) -> Vec<DataToBrain> {
    std::iter::from_fn(|| sent.try_recv().ok()).collect()
}

pub(super) fn list(request: u32) -> DataToBrain {
    DataToBrain::PageRequest {
        request,
        page: PageOf::Tasks {
            search: None,
            seek: TaskSeek::First,
        },
    }
}

/// The Tasks page reads `sent` holds, as (request, words searched, seek): the page redacts its
/// words in Debug, so tests read them out here.
fn task_reads(sent: &Receiver<DataToBrain>) -> Vec<(u32, Option<String>, TaskSeek)> {
    (reads(sent).into_iter())
        .map(|frame| match frame {
            DataToBrain::PageRequest {
                request,
                page: PageOf::Tasks { search, seek },
            } => (request, search, seek),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn the_tasks_tab_reads_the_list_while_shown_and_its_replies_are_credited() {
    let (link, sent) = LinkHandle::recording();
    let (mut shell, _) = placed(link, Instant::now());
    let pair = session(1);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [],
        "nothing reads the list before the tab shows"
    );

    let visit = Visit::new(Host::Panel(1));
    let tasks = |input| NativeEvent::Tasks(visit.clone(), input);
    assert!(
        shell
            .native(tasks(TasksInput::Enter(String::new())), Instant::now())
            .is_none()
    );
    shell.chat_settle(Instant::now());
    assert_eq!(reads(&sent), [list(1)]);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: tasks::task_page_for_tests(
            1,
            vec![ThreadRow {
                id: ThreadId(2),
                title: "A task".into(),
                updated_ms: 5,
                kind: ThreadKind::Thread,
                choice: None,
                task: None,
                last_line: String::new(),
                app: None,
            }],
        ),
        bytes: 30,
    });
    assert_eq!(pair.granted(), 30);
    assert_eq!(
        shell.chat.listed_for_tests(),
        [ThreadId(2)],
        "Browse holds the reply"
    );

    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [list(2)],
        "a committed change reads the list again"
    );

    assert!(
        shell
            .native(tasks(TasksInput::Leave), Instant::now())
            .is_none()
    );
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: tasks::task_page_for_tests(2, Vec::new()),
        bytes: 40,
    });
    assert_eq!(
        pair.granted(),
        70,
        "a reply after leaving is still credited"
    );
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(reads(&sent), [], "a hidden list reads nothing");
}

#[test]
fn a_reconnect_reads_the_shown_list_again_and_a_stale_leave_keeps_it_shown() {
    let (link, sent) = LinkHandle::recording();
    let (mut shell, _) = placed(link, Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let tasks = |visit: &Visit, input| NativeEvent::Tasks(visit.clone(), input);
    let shown = Visit::new(Host::Panel(1));
    assert!(
        shell
            .native(
                tasks(&shown, TasksInput::Enter(String::new())),
                Instant::now()
            )
            .is_none()
    );
    shell.chat_settle(Instant::now());
    assert_eq!(reads(&sent), [list(1)]);

    let pair = session(2);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [list(2)],
        "the new pair reads the list from the start"
    );

    let stale = Visit::new(Host::Panel(1));
    assert!(
        shell
            .native(tasks(&stale, TasksInput::Leave), Instant::now())
            .is_none()
    );
    let _ = shell.apply(LinkEvent::Data {
        generation: 2,
        message: tasks::task_page_for_tests(2, Vec::new()),
        bytes: 25,
    });
    assert_eq!(pair.granted(), 25);
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [list(3)],
        "another visit's Leave kept the list shown"
    );
}

pub(super) fn cards_posted(shell: &mut Shell, at: Instant) -> Vec<Cards> {
    shell.chat_settle(at);
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Tasks(cards)) => Some(cards),
            _ => None,
        })
        .collect()
}

fn ids(cards: &Cards) -> Vec<(Group, Vec<u64>)> {
    cards
        .groups
        .iter()
        .map(|(group, cards)| (*group, cards.iter().map(|card| card.id.0).collect()))
        .collect()
}

pub(super) fn wall_ms() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970");
    i64::try_from(since.as_millis()).expect("fits")
}

fn app(name: &str) -> kumochi_protocol::message::AppName {
    kumochi_protocol::message::AppName::new(name).expect("a name")
}

pub(super) fn task(id: u64, state: TaskState, activity: i64) -> ThreadRow {
    ThreadRow {
        id: ThreadId(id),
        title: format!("task {id}"),
        updated_ms: activity,
        kind: ThreadKind::Thread,
        choice: None,
        task: Some(TaskFact {
            latest_run: Some(TaskRun {
                id: RunId(id),
                outcome: TaskRunOutcome::Done,
            }),
            last_activity_ms: activity,
            state,
        }),
        last_line: String::new(),
        app: None,
    }
}

/// A connected, opened shell whose Tasks tab shows, after its first list read went out.
fn tasks_shown() -> (Shell, Visit, Receiver<DataToBrain>) {
    shown_on(LinkHandle::recording())
}

pub(super) fn shown_on(
    (link, sent): (LinkHandle, Receiver<DataToBrain>),
) -> (Shell, Visit, Receiver<DataToBrain>) {
    let (mut shell, _) = placed(link, Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let visit = Visit::new(Host::Panel(1));
    assert!(
        shell
            .native(
                NativeEvent::Tasks(visit.clone(), TasksInput::Enter(String::new())),
                Instant::now()
            )
            .is_none()
    );
    shell.chat_settle(Instant::now());
    assert_eq!(reads(&sent), [list(1)]);
    shell.owed.clear();
    (shell, visit, sent)
}

pub(super) fn listed(shell: &mut Shell, request: u32, threads: Vec<ThreadRow>) {
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: tasks::task_page_for_tests(request, threads),
        bytes: 10,
    });
}

#[test]
fn the_overview_posts_its_groups_in_order_and_sleeping_only_once_shown() {
    let (mut shell, visit, _sent) = tasks_shown();
    let now = wall_ms();
    let six_days = 6 * 24 * 60 * 60 * 1000;
    listed(
        &mut shell,
        1,
        vec![
            task(2, TaskState::Done, now - 10),
            task(3, TaskState::NeedsYou, now - 20),
            task(4, TaskState::Done, now - 30),
            task(5, TaskState::Earlier, now - 40),
            task(6, TaskState::Done, now - six_days),
        ],
    );
    let counts = TaskCounts {
        needs_you: 1,
        sleeping: 1,
    };
    let _ = shell.apply(LinkEvent::TaskCounts {
        generation: 1,
        counts,
    });
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(4),
        phase: Phase::Thinking,
        origin: None,
        error: None,
    });
    let posted = cards_posted(&mut shell, Instant::now());
    let shown = posted.last().expect("the overview was posted");
    assert_eq!(
        ids(shown),
        [
            (Group::NeedsYou, vec![3]),
            (Group::Working, vec![4]),
            (Group::Done, vec![2]),
            (Group::Earlier, vec![5]),
        ]
    );
    assert_eq!(shown.counts, Some(counts));
    assert_eq!(shown.list, List::Ready);

    let shown_sleeping = TasksInput::Sleeping(Sleeping::Shown);
    let _ = shell.native(NativeEvent::Tasks(visit, shown_sleeping), Instant::now());
    let posted = cards_posted(&mut shell, Instant::now());
    let shown = posted.last().expect("the choice was posted");
    assert_eq!(
        ids(shown).last(),
        Some(&(Group::Sleeping, vec![6])),
        "Sleeping joins as the last group"
    );
    assert_eq!(shown.sleeping, Sleeping::Shown);
}

#[test]
fn the_tabs_count_is_posted_while_no_tasks_tab_shows() {
    let (link, _sent) = LinkHandle::recording();
    let (mut shell, _) = placed(link, Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let counts = TaskCounts {
        needs_you: 2,
        sleeping: 0,
    };
    let _ = shell.apply(LinkEvent::TaskCounts {
        generation: 1,
        counts,
    });
    let posted = cards_posted(&mut shell, Instant::now());
    assert_eq!(posted.last().and_then(|cards| cards.counts), Some(counts));
}

#[test]
fn streamed_text_never_projects_the_overview_again() {
    let (mut shell, _visit, _sent) = tasks_shown();
    let now = wall_ms();
    listed(&mut shell, 1, vec![task(2, TaskState::Done, now)]);
    assert_eq!(cards_posted(&mut shell, Instant::now()).len(), 1);

    shell.chat.fixture_list(vec![
        task(3, TaskState::Done, now),
        task(2, TaskState::Done, now),
    ]);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::AssistantText {
            run: RunId(7),
            delta: "a streamed chunk".into(),
        },
        bytes: 16,
    });
    assert!(
        cards_posted(&mut shell, Instant::now()).is_empty(),
        "a chunk projects nothing"
    );
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    let posted = cards_posted(&mut shell, Instant::now());
    assert_eq!(
        posted.iter().map(ids).collect::<Vec<_>>(),
        [vec![(Group::Done, vec![3, 2])]],
        "the next link event projects what changed meanwhile"
    );
}

#[test]
fn a_search_is_read_once_typing_rests_and_its_results_say_they_are_a_search() {
    let (mut shell, visit, sent) = tasks_shown();
    listed(&mut shell, 1, vec![task(2, TaskState::Done, wall_ms())]);
    drop(cards_posted(&mut shell, Instant::now()));
    let at = Instant::now();
    let _ = shell.native(
        NativeEvent::Tasks(visit, TasksInput::Search(" lisbon ".into())),
        at,
    );
    let rest = at
        + SEARCH_DELAY
            .checked_sub(Duration::from_millis(1))
            .expect("a delay over a millisecond");
    for now in [at, rest] {
        assert_eq!(
            cards_posted(&mut shell, now),
            [],
            "the list stays as it was while typing rests"
        );
    }
    assert_eq!(reads(&sent), [], "nothing is read while typing rests");
    let posted = cards_posted(&mut shell, at + SEARCH_DELAY);
    assert_eq!(
        posted.last().and_then(|cards| cards.searched.as_deref()),
        Some("lisbon"),
        "the cards carry the words searched, trimmed"
    );
    assert_eq!(
        reads(&sent),
        [DataToBrain::PageRequest {
            request: 2,
            page: PageOf::Tasks {
                search: Some("lisbon".into()),
                seek: TaskSeek::First,
            },
        }]
    );
}

#[test]
fn the_overview_and_a_search_carry_no_words_into_debug() {
    const MARK: &str = "private-task-sentinel";
    let cards = Cards {
        groups: vec![(
            Group::NeedsYou,
            vec![Card {
                id: ThreadId(2),
                title: MARK.into(),
                line: Some(CardLine::Said(MARK.into())),
                moved_ms: 0,
                pending: Pending::None,
            }],
        )],
        searched: Some(MARK.into()),
        asking: Some(CardQuestion {
            thread: ThreadId(2),
            working: Some(MARK.into()),
        }),
        open: Opened::Task {
            id: ThreadId(2),
            title: MARK.into(),
            group: Some(Group::NeedsYou),
            stopped: None,
            app: None,
        },
        ..Cards::default()
    };
    let mut custody = kumochi_shell_core::custody::Custody::default();
    let pane = custody.pane();
    let field = kumochi_shell_core::custody::Field::Box;
    let host = kumochi_shell_core::custody::Host(0);
    let Entered::Took { source, .. } = custody.enter(EditorId(1), host, field, SlotKey::Kumo, pane)
    else {
        panic!("an idle slot takes a box");
    };
    let answer = || {
        let words = MARK.into();
        replied(ThreadId(2), source, words)
    };
    let shown = [
        format!("{:?}", answer()),
        format!("{:?}", Next::Tasks(cards)),
        format!("{:?}", TasksInput::Search(MARK.into())),
        format!("{:?}", TasksInput::Enter(MARK.into())),
        format!(
            "{:?}",
            NativeEvent::Tasks(Visit::new(Host::Panel(1)), answer())
        ),
    ];
    for shown in shown {
        assert!(!shown.contains(MARK), "{shown}");
        assert!(
            !shown
                .as_bytes()
                .windows(MARK.len())
                .any(|w| w == MARK.as_bytes())
        );
        assert!(!shown.contains(&format!("{:?}", MARK.as_bytes())[1..20]));
    }
}

#[test]
fn a_return_to_the_tab_posts_the_overview_again_so_its_times_are_read_then() {
    let (mut shell, visit, _sent) = tasks_shown();
    listed(&mut shell, 1, vec![task(2, TaskState::Done, wall_ms())]);
    let first = cards_posted(&mut shell, Instant::now());
    assert_eq!(first.len(), 1);
    let _ = shell.native(NativeEvent::Tasks(visit, TasksInput::Leave), Instant::now());
    assert_eq!(
        cards_posted(&mut shell, Instant::now()),
        [],
        "leaving shows nothing new"
    );
    let back = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Tasks(back, TasksInput::Enter(String::new())),
        Instant::now(),
    );
    let again = cards_posted(&mut shell, Instant::now());
    assert_eq!(
        again.iter().map(ids).collect::<Vec<_>>(),
        [vec![(Group::Done, vec![2])]],
        "the same list, posted again"
    );
    assert!(again[0].shown_ms >= first[0].shown_ms);
}

#[cfg(windows)]
#[test]
fn an_unchanged_page_is_compared_without_copying_it() {
    use crate::platform::counting;
    let (mut shell, _visit, _sent) = tasks_shown();
    let now = wall_ms();
    let rows: Vec<ThreadRow> = (2..10)
        .map(|id| task(id, TaskState::Done, now - 10))
        .collect();
    listed(&mut shell, 1, rows.clone());
    let posted = cards_posted(&mut shell, Instant::now());
    assert_eq!(posted.len(), 1, "the visit posts the page");
    let before = counting::made();
    std::hint::black_box(posted[0].clone());
    let copy = counting::made() - before;

    // The same page read again: nothing changed, so nothing posts and nothing is copied. The
    // projection costs a little over one copy, so a second copy would push it past two.
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    listed(&mut shell, 2, rows.clone());
    let before = counting::made();
    assert_eq!(
        cards_posted(&mut shell, Instant::now()),
        [],
        "nothing changed"
    );
    let unchanged = counting::made() - before;
    assert!(
        unchanged < copy * 2,
        "an unchanged page skips the whole-page copy: unchanged {unchanged}, one copy {copy}"
    );

    // One card moves: the page posts, stamped now rather than with the time last told.
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    let mut moved = rows;
    moved[0] = task(2, TaskState::Done, now - 1000);
    listed(&mut shell, 3, moved);
    let at = wall_ms();
    let posted = cards_posted(&mut shell, Instant::now());
    assert_eq!(posted.len(), 1, "a change posts");
    assert!(posted[0].shown_ms >= at, "a changed page is stamped now");
}

#[test]
fn show_sleeping_counts_the_sleeping_tasks_this_page_holds() {
    let (mut shell, _visit, _sent) = tasks_shown();
    let now = wall_ms();
    let six_days = 6 * 24 * 60 * 60 * 1000;
    listed(
        &mut shell,
        1,
        vec![
            task(2, TaskState::Done, now),
            task(6, TaskState::Done, now - six_days),
        ],
    );
    let counts = TaskCounts {
        needs_you: 0,
        sleeping: 5,
    };
    let _ = shell.apply(LinkEvent::TaskCounts {
        generation: 1,
        counts,
    });
    let posted = cards_posted(&mut shell, Instant::now());
    let shown = posted.last().expect("the overview was posted");
    assert_eq!((shown.hidden, shown.counts), (1, Some(counts)));
}

/// The Tasks tab shows task 3 under Needs you and task 4 under Done.
fn answerable() -> (Shell, Visit, Receiver<DataToBrain>) {
    let (mut shell, visit, sent) = tasks_shown();
    let now = wall_ms();
    listed(
        &mut shell,
        1,
        vec![
            task(3, TaskState::NeedsYou, now - 20),
            task(4, TaskState::Done, now - 30),
        ],
    );
    drop(cards_posted(&mut shell, Instant::now()));
    (shell, visit, sent)
}

/// A card's reply of `words` to `thread`, and what the pump told the card: `Sent` for its clear,
/// `Refused` for a kept press.
fn answer(
    shell: &mut Shell,
    visit: &Visit,
    thread: u64,
    words: &str,
) -> Vec<(ThreadId, Submission)> {
    card_told(shell, visit, Does::Press(thread, words)).0
}

fn typed(sent: &Receiver<DataToBrain>) -> Vec<DataToBrain> {
    reads(sent)
        .into_iter()
        .filter(|frame| matches!(frame, DataToBrain::TextSubmit { .. }))
        .collect()
}

pub(super) fn target(shell: &Shell) -> Target {
    shell.chat.runs_mut().target()
}

#[test]
fn a_reply_in_place_goes_to_its_task_which_keeps_input_until_its_run_is_named() {
    let (mut shell, visit, sent) = answerable();
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(3)),
            text: "21 to 25".into(),
        }]
    );
    assert_eq!(
        target(&shell),
        Target::Task(ThreadId(3)),
        "a hold before the brain answers goes to the task"
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(7),
        thread: ThreadId(3),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    shell.chat_settle(Instant::now());
    assert_eq!(target(&shell), Target::Kumo);
}

#[test]
fn a_refused_or_blank_reply_returns_input_to_kumo() {
    let (mut shell, visit, _sent) = answerable();
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(3)),
        reason: None,
    });
    assert_eq!(card_told(&mut shell, &visit, Does::Settle).0, [unsent()]);
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(answer(&mut shell, &visit, 3, "  "), []);
    assert_eq!(target(&shell), Target::Kumo, "nothing sent holds nothing");
}

fn text_submit(turn: u32, thread: u64, words: &str) -> DataToBrain {
    DataToBrain::TextSubmit {
        turn,
        screen: ScreenChoice::None,
        thread: Some(ThreadId(thread)),
        text: words.into(),
    }
}

fn first_turn_on(thread: u64, phase: Phase) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RunId(7),
        thread: ThreadId(thread),
        phase,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    }
}

#[test]
fn a_peer_refusal_keeps_the_cards_exact_words_without_resending() {
    let (mut shell, visit, sent, _heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    typed_in_box(&mut shell, "first");
    shell.chat_settle(Instant::now());
    assert_eq!(
        intend(&mut shell, &visit, TasksInput::Open(Open::Overview)),
        Some(Opened::Overview)
    );

    let words = "  keep café  ";
    assert_eq!(
        answer(&mut shell, &visit, 3, words),
        [(ThreadId(3), Submission::Sent)]
    );
    assert_eq!(
        typed(&sent),
        [text_submit(1, 4, "first"), text_submit(2, 3, words)]
    );
    let _ = shell.apply(first_turn_on(4, Phase::Thinking));
    assert_eq!(card_told(&mut shell, &visit, Does::Settle).0, []);
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 2,
        thread: Some(ThreadId(3)),
        reason: None,
    });
    assert_eq!(
        card_told(&mut shell, &visit, Does::Settle).0,
        [unsent()],
        "the refilled card says its reply wasn't sent"
    );
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(typed(&sent), []);
    assert_eq!(
        card_words(3),
        words,
        "the untouched card gets its words back"
    );
}

/// `thread`'s card field leaves, handing custody the words it shows, which it returns.
fn card_leaves(shell: &mut Shell, visit: &Visit, thread: ThreadId) -> String {
    let (source, words) = card_field(shell, visit, thread).expect("the card writes");
    let leave = BoxInput::Leave {
        source,
        words: words.as_str().into(),
    };
    let event = NativeEvent::Tasks(visit.clone(), TasksInput::Card(thread, leave));
    let _ = shell.native(event, Instant::now());
    FIELDS.with_borrow_mut(|all| all.retain(|(t, ..)| *t != thread));
    words
}

/// What a card says of its reply that came back unsent.
fn unsent() -> (ThreadId, Submission) {
    (ThreadId(3), Submission::Refused(Text::TurnUnsentKept))
}

/// A card's reply the brain refuses after its sent field closed comes home through custody and
/// says so under the card, whose field, opened again, shows the words; nothing is sent again.
/// Mutations: don't hear a refused turn into custody, or tell a card nothing once its field
/// closed.
#[test]
fn a_refused_card_turn_whose_field_closed_comes_home_through_custody() {
    let (mut shell, visit, sent) = answerable();
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    assert_eq!(
        card_leaves(&mut shell, &visit, ThreadId(3)),
        "",
        "the sent words left the field"
    );
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(3)),
        reason: None,
    });
    assert_eq!(card_told(&mut shell, &visit, Does::Settle).0, [unsent()]);
    assert_eq!(target(&shell), Target::Kumo);
    let (_, words) = card_field(&mut shell, &visit, ThreadId(3)).expect("the card writes again");
    assert_eq!(words, "21 to 25");
    assert_eq!(typed(&sent), [text_submit(1, 3, "21 to 25")]);
}

/// A card says the brain's own reason for a reply it turned down, and so does the task's box once
/// it shows the words. Mutation: tell the card only that the reply is kept.
#[test]
fn a_refused_card_turn_says_the_brains_reason() {
    let (mut shell, visit, _sent) = answerable();
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    drop(card_leaves(&mut shell, &visit, ThreadId(3)));
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(3)),
        reason: Some(ErrorKey::LocalUnsent.into()),
    });
    shell.chat_settle(Instant::now());
    let told = shell.owed.drain(..).find_map(|owed| match owed {
        Owed::Next(Next::Compose(Told::Box(BoxTold::Unsent {
            thread,
            text,
            reason,
        }))) => Some((thread, text, reason)),
        _ => None,
    });
    assert_eq!(
        told,
        Some((
            ThreadId(3),
            Text::TurnUnsentKept,
            Some(ErrorKey::LocalUnsent)
        ))
    );
}

/// A card's reply holds its task until the brain names the run, so the task's own box, opened
/// meanwhile, waits too: Busy, and nothing more is sent. The lent target and custody's claim on
/// the task each hold it, so the mutation is both: let a box press while a card lends the target,
/// and drop custody's reservation of a claimed slot.
#[test]
fn a_card_reply_holds_its_task_so_the_tasks_box_is_busy() {
    let (mut shell, visit, sent, _) = openable();
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    // The overview's card hands the task's slot over to the task's box.
    drop(card_leaves(&mut shell, &visit, ThreadId(3)));
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    let composer = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(composer.clone(), chat::Input::Enter),
        Instant::now(),
    );
    shell.enter_shown_pane(&composer);
    box_press(&mut shell, &composer, "and a seat");
    assert_eq!(
        box_told(&mut shell).0,
        [Submission::Refused(Text::TurnBusy)]
    );
    assert_eq!(typed(&sent), [text_submit(1, 3, "21 to 25")]);
}

#[test]
fn two_posted_replies_to_one_draft_send_once_even_if_the_run_finishes_between_them() {
    let (mut shell, visit, sent) = answerable();
    let (native, natives) = async_channel::unbounded();
    let (link, links) = async_channel::unbounded();
    let source = card_typed(&mut shell, &visit, ThreadId(3), "21 to 25").expect("the card writes");
    for _ in 0..2 {
        let words = "21 to 25".into();
        let reply = replied(ThreadId(3), source, words);
        native
            .try_send(NativeEvent::Tasks(visit.clone(), reply))
            .expect("unbounded");
    }
    let mut pump = pin!(run(
        shell,
        links,
        natives,
        None::<NoStage>,
        WIRED,
        |_| {},
        |next| {
            if matches!(next, Next::Compose(Told::Box(BoxTold::Clear { .. }))) && native.len() == 1
            {
                for phase in [Phase::Thinking, Phase::Answering, Phase::Done] {
                    link.try_send(first_turn_on(3, phase)).expect("unbounded");
                }
            }
        },
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(pump.as_mut().poll(&mut cx).is_pending());
    assert_eq!(
        native.len(),
        1,
        "the second reply waited for the link batch"
    );
    assert!(link.is_empty());
    assert!(pump.as_mut().poll(&mut cx).is_pending());
    assert!(native.is_empty());
    assert_eq!(typed(&sent), [text_submit(1, 3, "21 to 25")]);
}

fn revision(shell: &Shell) -> u64 {
    shell.chat.runs_mut().revision()
}

#[test]
fn a_blank_reply_never_moves_the_target() {
    let (mut shell, visit, sent) = answerable();
    let before = revision(&shell);
    assert_eq!(answer(&mut shell, &visit, 3, "  "), []);
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(revision(&shell), before, "no switch to the task and back");
}

/// A card's reply is told whose its words were by its task's own model, whatever the box's is.
/// Mutation: read the box's reader for a card, or take a row with no choice for a cloud one.
#[test]
fn a_cards_local_reply_gets_the_line_before_a_cloud_model_gets_it() {
    use kumochi_protocol::message::ConnectionKind;

    let (mut shell, visit, sent) = answerable();
    let _ = shell.apply(default("here", ConnectionKind::LocalChat));
    assert_eq!(
        answer(&mut shell, &visit, 3, "mine"),
        [(ThreadId(3), Submission::Sent)]
    );
    assert!(
        reads(&sent).contains(&DataToBrain::LocalText {
            turn: 1,
            thread: Some(ThreadId(3)),
            working: None,
            sent_on: None,
            text: "mine".into(),
        }),
        "marked for the local model"
    );
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(3)),
        reason: None,
    });
    assert_eq!(card_told(&mut shell, &visit, Does::Settle).0, [unsent()]);
    let _ = shell.apply(default("gpt-a", ConnectionKind::ChatGpt));
    let (source, words) = card_field(&mut shell, &visit, ThreadId(3)).expect("the card writes");
    assert_eq!(words, "mine");
    let mut press = |input| {
        let input = TasksInput::Card(ThreadId(3), input);
        let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
        shell.chat_settle(Instant::now());
        std::mem::take(&mut shell.owed)
            .into_iter()
            .find_map(|owed| match owed {
                Owed::Next(Next::Compose(Told::Box(BoxTold::Remind { line, model, .. }))) => {
                    Some((line, model))
                }
                _ => None,
            })
    };
    let (line, model) = press(BoxInput::Press {
        source,
        words: words.clone(),
        seen: Seen::default(),
    })
    .expect("the line");
    assert_eq!(model, "gpt-a");
    assert_eq!(typed(&sent), []);
    let told = press(BoxInput::PressAgain {
        source,
        words,
        line,
        seen: Seen::default(),
    });
    assert_eq!(told, None);
    assert_eq!(
        reads(&sent),
        [DataToBrain::LocalText {
            turn: 2,
            thread: Some(ThreadId(3)),
            working: None,
            sent_on: Some(kumochi_protocol::message::ScreenRecipient {
                connection: ConnectionKind::ChatGpt,
                slug: kumochi_protocol::message::ModelSlug::new("gpt-a").expect("a slug"),
            }),
            text: "mine".into(),
        }],
        "only for the model the line named"
    );
}

/// Settings whose default model is `slug` on `connection`.
fn default(slug: &str, connection: kumochi_protocol::message::ConnectionKind) -> LinkEvent {
    use kumochi_protocol::message::{Effort, ModelChoice, ModelSlug};

    let mut event = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut event else {
        unreachable!("settings_at gives settings");
    };
    view.default_model = Some(ModelChoice {
        model: ModelSlug::new(slug).expect("a slug"),
        effort: Effort::Low,
        connection,
    });
    event
}

/// The card whose reply asks the one-task question, with what it asks.
type Question = Option<CardQuestion>;

thread_local! {
    /// The card reply fields a test mounted, by task: the source custody knows each at, and its
    /// words.
    static FIELDS: std::cell::RefCell<Vec<(ThreadId, Source, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The card that pressed last, whose field a `Resume` answers as the view's editors do.
    static PRESSED: std::cell::Cell<Option<ThreadId>> = const { std::cell::Cell::new(None) };
}

/// What a card's reply field does, or another input of the tab.
enum Does<'a> {
    /// Its words, typed if they changed, then Enter.
    Press(u64, &'a str),
    NotNow(u64),
    /// Send and stop it, with the field's words now.
    Confirm(u64, &'a str),
    Tasks(TasksInput),
    /// Nothing more: what the last link events told.
    Settle,
}

/// `thread`'s card reply field on `visit`: entered on first use and given its takeover, at its
/// source and words; none while custody refuses it.
fn card_field(shell: &mut Shell, visit: &Visit, thread: ThreadId) -> Option<(Source, String)> {
    let known = FIELDS.with_borrow(|all| {
        (all.iter().find(|(t, ..)| *t == thread)).map(|(_, at, words)| (*at, words.clone()))
    });
    if known.is_some() {
        return known;
    }
    let editor = EditorId(100 + thread.0);
    let pane = shell.chat.box_pane_for_tests();
    let slot = SlotKey::Task(thread);
    let enter = BoxInput::Enter { editor, slot, pane };
    let event = NativeEvent::Tasks(visit.clone(), TasksInput::Card(thread, enter));
    let _ = shell.native(event, Instant::now());
    shell.chat_settle(Instant::now());
    let mut took = None;
    shell.owed.retain(|owed| match owed {
        Owed::Next(Next::Compose(Told::Box(BoxTold::Entered { editor: e, entered })))
            if *e == editor =>
        {
            if let Entered::Took { write, .. } = entered {
                took = Some(write.clone());
            }
            false
        }
        _ => true,
    });
    let write = took?;
    Some((
        card_applied(shell, visit, thread, &write),
        write.words.as_str().to_owned(),
    ))
}

/// `thread`'s field answers custody's `write` as its editor does: applied, standing at its fresh
/// source, unless the write is conditional on a source the field was typed on since.
fn card_applied(shell: &mut Shell, visit: &Visit, thread: ThreadId, write: &Write) -> Source {
    let now = FIELDS.with_borrow(|all| {
        (all.iter().find(|(t, ..)| *t == thread)).map(|(_, at, words)| (*at, words.clone()))
    });
    if let (Some(cond), Some((at, _))) = (write.if_at, &now)
        && cond != *at
    {
        let answered = BoxInput::Answered {
            id: write.id,
            answer: Answer::Declined(*at),
        };
        let event = NativeEvent::Tasks(visit.clone(), TasksInput::Card(thread, answered));
        let _ = shell.native(event, Instant::now());
        return *at;
    }
    let at = Source {
        editor: write.editor,
        basis: write.generation,
        edits: 0,
    };
    let answered = BoxInput::Answered {
        id: write.id,
        answer: Answer::Applied(at),
    };
    let event = NativeEvent::Tasks(visit.clone(), TasksInput::Card(thread, answered));
    let _ = shell.native(event, Instant::now());
    card_stands(thread, at, write.words.as_str());
    at
}

fn card_stands(thread: ThreadId, at: Source, words: &str) {
    FIELDS.with_borrow_mut(|all| {
        all.retain(|(t, ..)| *t != thread);
        all.push((thread, at, words.to_owned()));
    });
}

/// `thread`'s field typed to `words`, at the source the typing left it at.
fn card_typed(shell: &mut Shell, visit: &Visit, thread: ThreadId, words: &str) -> Option<Source> {
    let (at, now) = card_field(shell, visit, thread)?;
    let at = if now == words {
        at
    } else {
        Source {
            edits: at.edits + 1,
            ..at
        }
    };
    card_stands(thread, at, words);
    Some(at)
}

/// The words `thread`'s card field shows.
fn card_words(thread: u64) -> String {
    FIELDS.with_borrow(|all| {
        (all.iter().find(|(t, ..)| *t == ThreadId(thread)))
            .map_or_else(String::new, |(.., w)| w.clone())
    })
}

/// A reply's press on `words` from `thread`'s card.
fn replied(
    thread: ThreadId,
    source: kumochi_shell_core::custody::Source,
    words: String,
) -> TasksInput {
    let seen = Seen::default();
    let press = BoxInput::Press {
        source,
        words,
        seen,
    };
    TasksInput::Card(thread, press)
}

/// What the pump told card replies after `does`, each field applying custody's writes, and the
/// question the overview, if posted again, shows.
fn card_told(
    shell: &mut Shell,
    visit: &Visit,
    does: Does<'_>,
) -> (Vec<(ThreadId, Submission)>, Option<Question>) {
    let input = match does {
        Does::Press(thread, words) => {
            let thread = ThreadId(thread);
            PRESSED.set(Some(thread));
            card_typed(shell, visit, thread, words).map(|source| {
                let words = words.into();
                replied(thread, source, words)
            })
        }
        Does::NotNow(thread) => {
            let thread = ThreadId(thread);
            card_field(shell, visit, thread).map(|(source, _)| {
                TasksInput::Card(
                    thread,
                    BoxInput::NotNow {
                        source,
                        offer: None,
                    },
                )
            })
        }
        Does::Confirm(thread, words) => {
            let thread = ThreadId(thread);
            PRESSED.set(Some(thread));
            card_typed(shell, visit, thread, words).map(|source| {
                let words = words.into();
                TasksInput::Card(
                    thread,
                    BoxInput::Confirm {
                        source,
                        words,
                        offer: None,
                    },
                )
            })
        }
        Does::Tasks(input) => Some(input),
        Does::Settle => None,
    };
    if let Some(input) = input {
        let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
    }
    shell.chat_settle(Instant::now());
    let mut asking = None;
    let mut told = Vec::new();
    let mut writes = Vec::new();
    let mut resumed = Vec::new();
    for owed in std::mem::take(&mut shell.owed) {
        match owed {
            Owed::Next(Next::Compose(Told::Box(BoxTold::Clear { write, .. })))
                if write.editor.0 > 100 =>
            {
                let thread = ThreadId(write.editor.0 - 100);
                told.push((thread, Submission::Sent));
                writes.push((thread, write));
            }
            Owed::Next(Next::Compose(Told::Box(BoxTold::Write(write)))) if write.editor.0 > 100 => {
                writes.push((ThreadId(write.editor.0 - 100), write));
            }
            Owed::Next(Next::Compose(Told::Box(BoxTold::Kept { editor, .. })))
                if editor.0 > 100 =>
            {
                panic!("a card's refusal is told by its task, not its field");
            }
            Owed::Next(Next::Compose(Told::Box(BoxTold::Unsent { thread, text, .. }))) => {
                told.push((thread, Submission::Refused(text)));
            }
            Owed::Next(Next::Compose(Told::Box(BoxTold::Resume(ticket))))
                if PRESSED.get().is_some() =>
            {
                resumed.push(ticket);
            }
            Owed::Next(Next::Tasks(cards)) => asking = Some(cards.asking),
            owed => shell.owed.push(owed),
        }
    }
    for (thread, write) in writes {
        let _ = card_applied(shell, visit, thread, &write);
    }
    shell.chat_settle(Instant::now());
    shell
        .owed
        .retain(|owed| !matches!(owed, Owed::Next(Next::Compose(Told::Box(_)))));
    for ticket in resumed {
        let thread = PRESSED.get().expect("a card pressed");
        let (source, words) = card_field(shell, visit, thread).expect("the pressed card writes");
        let resume = BoxInput::Resume {
            source,
            ticket,
            words,
        };
        let event = NativeEvent::Tasks(visit.clone(), TasksInput::Card(thread, resume));
        let _ = shell.native(event, Instant::now());
        let (more, asked) = card_told(shell, visit, Does::Settle);
        told.extend(more);
        asking = asked.or(asking);
    }
    (told, asking)
}

/// Task 3's and task 5's cards while task 4's run 4 works.
fn answerable_over_task_4() -> (Shell, Visit, Receiver<DataToBrain>) {
    let (shell, visit, sent, _) = answerable_over_task_4_recorded();
    (shell, visit, sent)
}

/// [`answerable_over_task_4`], with the controls recorded from before the first settle, so the
/// chat's model read is queued once instead of refused and retried.
fn answerable_over_task_4_recorded() -> (
    Shell,
    Visit,
    Receiver<DataToBrain>,
    Receiver<ControlToBrain>,
) {
    let (mut link, sent) = LinkHandle::recording();
    let controls = link.record_controls();
    let (mut shell, visit, sent) = shown_on((link, sent));
    let now = wall_ms();
    listed(
        &mut shell,
        1,
        vec![
            task(3, TaskState::NeedsYou, now - 20),
            task(4, TaskState::Done, now - 30),
            task(5, TaskState::NeedsYou, now - 40),
        ],
    );
    drop(cards_posted(&mut shell, Instant::now()));
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(4),
        thread: ThreadId(4),
        phase: Phase::Thinking,
        error: None,
        origin: None,
    });
    shell.chat_settle(Instant::now());
    shell.owed.clear();
    (shell, visit, sent, controls)
}

impl Shell {
    pub(crate) fn card_panel() -> (Self, Receiver<DataToBrain>, Receiver<ControlToBrain>) {
        let (shell, _, sent, controls) = answerable_over_task_4_recorded();
        (shell, sent, controls)
    }

    pub(crate) fn card_panel_input(&mut self, event: NativeEvent, mut post: impl FnMut(Next)) {
        assert!(self.native(event, Instant::now()).is_none());
        settle(self, &mut |_| {}, &mut post);
    }
}

/// While another task works, a card's reply asks the box's question, naming that task, and keeps
/// its own task the target meanwhile; Not now sends nothing and gives input back to Kumo.
/// Mutations: refuse the reply as before, or release the target while the question is open.
#[test]
fn a_reply_while_another_task_works_asks_first_and_not_now_sends_nothing() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    let asking = CardQuestion {
        thread: ThreadId(3),
        working: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, Does::Press(3, "21 to 25")),
        (vec![], Some(Some(asking)))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    assert_eq!(
        card_told(&mut shell, &visit, Does::NotNow(3)),
        (vec![], Some(None))
    );
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
}

/// A card's question that outlived its field closes as another card replies, whose reply then asks
/// for itself, and only that card's field closing answers it. Mutation: keep the old question and
/// drop the other card's reply.
#[test]
fn another_cards_reply_closes_a_question_its_field_left() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    let asking = CardQuestion {
        thread: ThreadId(5),
        working: Some("task 4".into()),
    };
    drop(card_told(&mut shell, &visit, Does::Press(3, "21 to 25")));
    assert_eq!(
        card_told(&mut shell, &visit, Does::Press(5, "yes")),
        (vec![], Some(Some(asking)))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(5)));
    assert_eq!(
        card_told(&mut shell, &visit, Does::NotNow(3)),
        (vec![], None),
        "card 3's closing leaves card 5's question"
    );
    assert_eq!(
        card_told(&mut shell, &visit, Does::NotNow(5)),
        (vec![], Some(None))
    );
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
}

/// A card's field that leaves while its question shows closes the question as Not now does, so
/// the pump keeps no question no field answers, and the words stay the task's. Mutation: drop the
/// leave's close.
#[test]
fn a_card_field_leaving_on_its_question_closes_it() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    drop(card_told(&mut shell, &visit, Does::Press(3, "21 to 25")));
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    assert_eq!(card_leaves(&mut shell, &visit, ThreadId(3)), "21 to 25");
    assert_eq!(
        card_told(&mut shell, &visit, Does::Settle),
        (vec![], Some(None))
    );
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(typed(&sent), []);
    let (_, words) = card_field(&mut shell, &visit, ThreadId(3)).expect("the card writes again");
    assert_eq!(words, "21 to 25");
}

/// Send and stop it spends the card's question once: the reply as it reads now replaces the
/// working task and answers the card, and a second press sends nothing. Mutation: tell the card
/// Sent whatever the replacement answered.
#[test]
fn a_cards_send_and_stop_it_replaces_the_working_task_once() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    drop(card_told(&mut shell, &visit, Does::Press(3, "21 to 25")));
    let replace = || Does::Confirm(3, "21 to 26");
    assert_eq!(
        card_told(&mut shell, &visit, replace()),
        (vec![], Some(None)),
        "consent was given to other words"
    );
    drop(card_told(&mut shell, &visit, Does::Press(3, "21 to 26")));
    assert_eq!(
        card_told(&mut shell, &visit, replace()),
        (vec![(ThreadId(3), Submission::Sent)], Some(None))
    );
    assert_eq!(card_told(&mut shell, &visit, replace()), (vec![], None));
    assert_eq!(
        reads(&sent)
            .into_iter()
            .filter(|frame| matches!(
                frame,
                DataToBrain::ReplaceTask { .. } | DataToBrain::TextSubmit { .. }
            ))
            .collect::<Vec<_>>(),
        [DataToBrain::ReplaceTask {
            turn: 1,
            target: Some(ThreadId(3)),
            working: kumochi_protocol::message::WorkingTask {
                thread: ThreadId(4),
                run: RunId(4),
            },
            text: "21 to 26".into(),
        }]
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
}

/// A card's reply never goes while its task's image waits in its own box, whatever the image's
/// state, and never takes it. Mutation: choose the press's kind for the box only.
#[test]
fn a_cards_reply_waits_while_its_task_holds_an_image() {
    const TASK: SlotKey = SlotKey::Task(ThreadId(3));
    let (mut shell, visit, sent) = answerable();
    drop(card_field(&mut shell, &visit, ThreadId(3)));
    for result in [
        None,
        Some(Err(attach::SealError::Lost)),
        Some(Ok(attach::sealed_for_tests())),
    ] {
        shell.attach_for_tests(TASK, &an_image_model(), result);
        assert_eq!(
            answer(&mut shell, &visit, 3, "21 to 25"),
            [(ThreadId(3), Submission::Refused(Text::AttachInTask))]
        );
        assert_eq!(typed(&sent), []);
        assert_eq!(target(&shell), Target::Kumo, "input was lent to no task");
        assert_ne!(shell.attached_for_tests(TASK), Press::Plain, "it stays");
    }
}

/// A card asks about its plain reply, then its task gets an image: Send and stop it sends nothing.
/// Mutation: answer the question with the kind it was asked under, and leave it open.
#[test]
fn a_cards_send_and_stop_it_sends_nothing_once_its_task_holds_an_image() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    drop(card_told(&mut shell, &visit, Does::Press(3, "21 to 25")));
    let image = Some(Ok(attach::sealed_for_tests()));
    shell.attach_for_tests(SlotKey::Task(ThreadId(3)), &an_image_model(), image);
    let (_, asking) = card_told(&mut shell, &visit, Does::Settle);
    assert_eq!(asking, Some(None), "the question closed at once");
    let replace = Does::Confirm(3, "21 to 25");
    let (told, _) = card_told(&mut shell, &visit, replace);
    assert_eq!(
        told,
        [(ThreadId(3), Submission::Refused(Text::AttachInTask))]
    );
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
}

fn an_image_model() -> kumochi_protocol::message::ScreenRecipient {
    kumochi_protocol::message::ScreenRecipient {
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("a").expect("a slug"),
    }
}

/// A card's question closes once the task it would stop no longer works, input returns to Kumo,
/// and the reply then goes as any other. Mutation: keep a question that no longer stands.
#[test]
fn a_cards_question_closes_once_the_working_task_ends() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    let asking = CardQuestion {
        thread: ThreadId(3),
        working: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, Does::Press(3, "21 to 25")),
        (vec![], Some(Some(asking)))
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(4),
        thread: ThreadId(4),
        phase: Phase::Interrupted,
        error: None,
        origin: None,
    });
    assert_eq!(
        cards_posted(&mut shell, Instant::now())
            .last()
            .map(|cards| cards.asking.clone()),
        Some(None)
    );
    assert_eq!(target(&shell), Target::Kumo);
    let replace = Does::Confirm(3, "21 to 25");
    assert_eq!(card_told(&mut shell, &visit, replace), (vec![], None));
    assert_eq!(typed(&sent), []);
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
}

#[test]
fn a_reply_returns_input_to_kumo_when_its_pair_drops() {
    let (mut shell, visit, _sent) = answerable();
    let before = revision(&shell);
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    assert_eq!(revision(&shell), before + 1, "the reply selected its task");
    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.chat_settle(Instant::now());
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(revision(&shell), before + 2, "one switch back");
}

#[test]
fn a_reply_whose_task_is_deleted_switches_back_to_kumo_once() {
    let (mut shell, visit, _sent) = answerable();
    let before = revision(&shell);
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    assert!(shell.chat.runs_mut().confirm_delete(ThreadId(3)));
    shell.chat_settle(Instant::now());
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(
        revision(&shell),
        before + 2,
        "the delete moved input, so the release doesn't move it again"
    );
}

/// Only a Needs you card's press on the shown overview answers: a Done card's, or one posted
/// under an ended visit, sends nothing and leaves card 3's question and its lend alone. Both fields
/// took their slots, so each press is posted. Mutation: drop `card_ready`'s Needs you check.
#[test]
fn only_a_needs_you_card_on_the_shown_tab_answers_in_place() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    for card in [4, 3] {
        drop(card_field(&mut shell, &visit, ThreadId(card)).expect("the card writes"));
    }
    let asking = CardQuestion {
        thread: ThreadId(3),
        working: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, Does::Press(3, "21 to 25")),
        (vec![], Some(Some(asking)))
    );
    let selected = revision(&shell);
    assert_eq!(
        answer(&mut shell, &visit, 4, "more"),
        [],
        "a Done card has no reply field"
    );
    let stale = Visit::new(Host::Panel(1));
    assert_eq!(answer(&mut shell, &stale, 3, "more"), []);
    assert_eq!(revision(&shell), selected);
    assert_eq!(
        target(&shell),
        Target::Task(ThreadId(3)),
        "card 3 still asks"
    );
    assert_eq!(typed(&sent), []);
}

#[test]
fn kumos_box_and_other_replies_wait_while_a_reply_holds_input() {
    let (mut shell, visit, sent) = answerable();
    let kumo = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(kumo.clone(), chat::Input::Enter),
        Instant::now(),
    );
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    assert_eq!(typed(&sent).len(), 1);
    let busy = Submission::Refused(Text::TurnBusy);
    assert_eq!(
        answer(&mut shell, &visit, 3, "and a seat"),
        [(ThreadId(3), busy)]
    );
    // Kumo's box shows on Chat, so the Tasks tab left.
    let _ = shell.native(NativeEvent::Tasks(visit, TasksInput::Leave), Instant::now());
    box_press(&mut shell, &kumo, "hello");
    assert_eq!(box_told(&mut shell).0, [busy]);
    assert_eq!(typed(&sent), [], "nothing more goes to the task");
}

fn search_wakes(shell: &mut Shell) -> usize {
    shell
        .owed
        .drain(..)
        .filter(|owed| matches!(owed, Owed::Next(Next::Wake(_))))
        .count()
}

#[test]
fn words_committed_while_no_visit_was_current_are_searched_once_the_tab_is_entered() {
    let (mut shell, visit, sent) = tasks_shown();
    listed(&mut shell, 1, vec![task(2, TaskState::Done, wall_ms())]);
    let _ = shell.native(NativeEvent::Tasks(visit, TasksInput::Leave), Instant::now());
    let at = Instant::now();
    let back = Visit::new(Host::Panel(1));
    let entered = TasksInput::Enter(" lisbon ".into());
    let _ = shell.native(NativeEvent::Tasks(back, entered), at);
    shell.chat_settle(at);
    assert_eq!(
        task_reads(&sent),
        [(2, Some("lisbon".into()), TaskSeek::First)],
        "the visit reads the list it shows, for the words it carries, trimmed"
    );
    listed(&mut shell, 2, vec![task(2, TaskState::Done, wall_ms())]);
    let _ = cards_posted(&mut shell, at + SEARCH_DELAY);
    assert_eq!(task_reads(&sent), [], "nothing searches again at the delay");
}

#[test]
fn an_enter_with_the_words_searched_or_pending_searches_nothing_again() {
    let (mut shell, visit, _sent) = tasks_shown();
    let at = Instant::now();
    let typed = TasksInput::Search("lisbon".into());
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), typed), at);
    let _ = cards_posted(&mut shell, at + SEARCH_DELAY);
    let _ = shell.native(NativeEvent::Tasks(visit, TasksInput::Leave), at);
    let back = Visit::new(Host::Panel(1));
    shell.owed.clear();
    let entered = TasksInput::Enter(" lisbon ".into());
    let _ = shell.native(NativeEvent::Tasks(back.clone(), entered), at);
    assert_eq!(search_wakes(&mut shell), 0, "already searched");

    let typed = TasksInput::Search("porto".into());
    let _ = shell.native(NativeEvent::Tasks(back.clone(), typed), at);
    let _ = shell.native(NativeEvent::Tasks(back, TasksInput::Leave), at);
    shell.owed.clear();
    let again = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Tasks(again, TasksInput::Enter("porto".into())),
        at,
    );
    assert_eq!(search_wakes(&mut shell), 0, "already pending");
}

/// Enter carries the field's words: a search still pending from typing is read at once for the
/// entered words, so the visit never reads the old list, and nothing searches again at the delay.
/// Mutation: show the old list and let the pending search win later.
#[test]
fn an_enter_carries_its_words_so_the_old_list_is_never_read() {
    let (mut shell, visit, sent) = tasks_shown();
    listed(&mut shell, 1, vec![task(2, TaskState::Done, wall_ms())]);
    drop(cards_posted(&mut shell, Instant::now()));
    let at = Instant::now();
    let typed = TasksInput::Search("porto".into());
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), typed), at);
    let entered = TasksInput::Enter("porto".into());
    let _ = shell.native(NativeEvent::Tasks(visit, entered), at);
    shell.chat_settle(at);
    assert_eq!(
        task_reads(&sent),
        [(2, Some("porto".into()), TaskSeek::First)],
        "the one read is for the entered words"
    );
    let _ = cards_posted(&mut shell, at + SEARCH_DELAY);
    assert_eq!(task_reads(&sent), [], "nothing searches again at the delay");
}

/// The tab listing task 3 (Needs you) and task 4 (Done just now), whose controls the test reads.
pub(super) fn openable() -> (
    Shell,
    Visit,
    Receiver<DataToBrain>,
    Receiver<kumochi_protocol::message::ControlToBrain>,
) {
    let (mut link, sent) = LinkHandle::recording();
    let heard = link.record_controls();
    let (mut shell, visit, sent) = shown_on((link, sent));
    let now = wall_ms();
    listed(
        &mut shell,
        1,
        vec![
            task(3, TaskState::NeedsYou, now - 20),
            task(4, TaskState::Done, now - 30),
        ],
    );
    drop(cards_posted(&mut shell, Instant::now()));
    drop(reads(&sent));
    (shell, visit, sent, heard)
}

#[test]
fn an_open_task_says_the_app_its_row_is_linked_to() {
    let (mut shell, visit, _sent) = shown_on(LinkHandle::recording());
    let mut linked = task(4, TaskState::Done, wall_ms());
    linked.app = Some(app("Notes"));
    listed(&mut shell, 1, vec![linked]);
    let opened = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert!(matches!(opened, Some(Opened::Task { app: Some(said), .. }) if *said == app("Notes")));
}

/// Sends the tab's intent, and returns what the overview last said is open.
pub(super) fn intend(shell: &mut Shell, visit: &Visit, input: TasksInput) -> Option<Opened> {
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
    cards_posted(shell, Instant::now())
        .pop()
        .map(|cards| cards.open)
}

fn events_read(sent: &Receiver<DataToBrain>, thread: u64) -> usize {
    reads(sent)
        .iter()
        .filter(|frame| {
            matches!(
                frame,
                DataToBrain::PageRequest {
                    page: PageOf::Events { thread: read, .. },
                    ..
                } if *read == ThreadId(thread)
            )
        })
        .count()
}

/// Each Done acknowledged, as its task and run.
fn acknowledged(heard: &Receiver<kumochi_protocol::message::ControlToBrain>) -> Vec<(u64, u64)> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|control| match control {
            kumochi_protocol::message::ControlToBrain::ThreadOp(
                kumochi_protocol::message::ThreadOp::AcknowledgeDone { thread, run },
            ) => Some((thread.0, run.0)),
            _ => None,
        })
        .collect()
}

/// Task 4, Done with run `run`.
fn done_with(run: u64) -> ThreadRow {
    let mut row = task(4, TaskState::Done, wall_ms());
    row.task.as_mut().expect("a task").latest_run = Some(TaskRun {
        id: RunId(run),
        outcome: TaskRunOutcome::Done,
    });
    row
}

/// Task 4's run `run` completing.
fn completed(run: u64) -> LinkEvent {
    LinkEvent::TaskAttention {
        generation: 1,
        task: None,
        completed: Some(Box::new(done_with(run))),
    }
}

#[test]
fn a_card_opens_its_task_once_and_leaving_the_tab_returns_input_to_kumo() {
    let (mut shell, visit, sent, _) = openable();
    let before = revision(&shell);
    assert_eq!(
        intend(
            &mut shell,
            &visit,
            TasksInput::Open(Open::Task(ThreadId(4)))
        ),
        Some(Opened::Task {
            id: ThreadId(4),
            title: "task 4".into(),
            group: Some(Group::Done),
            stopped: None,
            app: None,
        })
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(4)));
    assert_eq!(revision(&shell), before + 1);
    let request = reads(&sent)
        .into_iter()
        .find_map(|frame| match frame {
            DataToBrain::PageRequest {
                request,
                page:
                    PageOf::Events {
                        thread: ThreadId(4),
                        ..
                    },
            } => Some(request),
            _ => None,
        })
        .expect("Browse reads the task's history");
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::Page {
            request,
            thread: ThreadId(4),
            events: vec![kumochi_protocol::message::PageEvent {
                id: kumochi_protocol::message::EventId(1),
                created_ms: 0,
                run: None,
                kind: kumochi_protocol::message::PageEventKind::User,
                text: "Make the deck".into(),
                cut: false,
                written: false,
            }],
            next: None,
        },
        bytes: 10,
    });
    shell.chat_settle(Instant::now());

    let _ = shell.native(
        NativeEvent::Tasks(visit.clone(), TasksInput::Leave),
        Instant::now(),
    );
    shell.chat_settle(Instant::now());
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(revision(&shell), before + 2);

    let back = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Tasks(back, TasksInput::Enter(String::new())),
        Instant::now(),
    );
    shell.chat_settle(Instant::now());
    assert_eq!(
        target(&shell),
        Target::Task(ThreadId(4)),
        "the intent stays"
    );
    assert_eq!(revision(&shell), before + 3);
    assert_eq!(events_read(&sent, 4), 0, "Browse kept the task's history");
    assert_eq!(
        shell.chat.read(|threads, _, _| threads.open),
        Some(ThreadId(4)),
        "the conversation reads the task again"
    );
}

#[test]
fn the_conversation_shows_the_open_task_and_kumo_on_chat() {
    let (mut shell, visit, _sent, _) = openable();
    let open = |shell: &Shell| shell.chat.read(|threads, _, _| threads.open);
    assert_eq!(open(&shell), Some(ThreadId(1)), "Kumo's thread");
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(open(&shell), Some(ThreadId(4)));
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    assert_eq!(
        open(&shell),
        Some(ThreadId(1)),
        "Kumo's thread kept its place"
    );
}

#[test]
fn a_done_task_open_on_the_tab_is_acknowledged_as_it_opens_and_as_it_completes() {
    let (mut shell, visit, _sent, heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(acknowledged(&heard), [(4, 4)]);
    let _ = shell.apply(completed(4));
    shell.chat_settle(Instant::now());
    assert_eq!(acknowledged(&heard), [], "each completed run once");
    let _ = shell.apply(completed(40));
    shell.chat_settle(Instant::now());
    assert_eq!(
        acknowledged(&heard),
        [(4, 40)],
        "a completion while it shows"
    );

    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    assert_eq!(acknowledged(&heard), [], "a task that needs you isn't done");
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::Overview));
    let _ = shell.apply(completed(41));
    shell.chat_settle(Instant::now());
    assert_eq!(
        acknowledged(&heard),
        [],
        "the overview acknowledges nothing"
    );
}

#[test]
fn a_completion_while_the_tab_is_away_is_acknowledged_once_its_list_returns() {
    let (mut shell, visit, sent, heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(acknowledged(&heard), [(4, 4)]);
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let _ = shell.apply(completed(40));
    shell.chat_settle(Instant::now());
    let back = Visit::new(Host::Panel(1));
    let _ = intend(&mut shell, &back, TasksInput::Enter(String::new()));
    assert_eq!(
        acknowledged(&heard),
        [(4, 4)],
        "the return tries the cached row again"
    );
    let request = reads(&sent)
        .into_iter()
        .find_map(|frame| match frame {
            DataToBrain::PageRequest {
                request,
                page: PageOf::Tasks { .. },
            } => Some(request),
            _ => None,
        })
        .expect("the return reads the list");
    let now = wall_ms();
    listed(
        &mut shell,
        request,
        vec![task(3, TaskState::NeedsYou, now - 20), done_with(40)],
    );
    drop(cards_posted(&mut shell, Instant::now()));
    assert_eq!(acknowledged(&heard), [(4, 40)]);
    shell.chat.tasks_changed();
    drop(cards_posted(&mut shell, Instant::now()));
    assert_eq!(acknowledged(&heard), [], "each run once");
}

/// A queued acknowledgment can be lost before the store applies it, so only the same visit,
/// pane and session suppress a repeat; a refresh doesn't, and a newer run still goes.
#[test]
fn a_lost_acknowledgment_is_tried_again_on_a_new_session_or_reopen_but_not_a_refresh() {
    use kumochi_shell_core::link::LinkState;

    let (mut shell, visit, _sent, heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(acknowledged(&heard), [(4, 4)]);

    // Queued, then the pair dropped before the brain applied it.
    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let _ = shell.apply(LinkEvent::Connected(session(2)));
    shell.chat.tasks_changed();
    drop(cards_posted(&mut shell, Instant::now()));
    assert_eq!(acknowledged(&heard), [(4, 4)], "the new pair tries again");

    // The same visit and pair showing it again is a refresh, not a retry.
    shell.chat.tasks_changed();
    drop(cards_posted(&mut shell, Instant::now()));
    assert_eq!(acknowledged(&heard), []);

    // Reopening the task independently tries the exact pair again; the store matches it
    // idempotently.
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::Overview));
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(acknowledged(&heard), [(4, 4)], "a fresh open tries again");

    // Leaving the tab and coming back is a new visit, which tries again too.
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let back = Visit::new(Host::Panel(1));
    let _ = intend(&mut shell, &back, TasksInput::Enter(String::new()));
    assert_eq!(acknowledged(&heard), [(4, 4)], "a new visit tries again");

    // A newer run is acknowledged after the older one, and an older one after that sends nothing.
    let _ = shell.apply(completed(40));
    shell.chat_settle(Instant::now());
    assert_eq!(acknowledged(&heard), [(4, 40)]);
    let _ = shell.apply(completed(4));
    shell.chat_settle(Instant::now());
    assert_eq!(acknowledged(&heard), []);
}

/// A refused send isn't remembered, so the next attempt on the same pane still tries.
#[test]
fn a_refused_acknowledgment_is_not_remembered() {
    use kumochi_protocol::message::{ControlToBrain, ThreadOp, ThreadTitle};

    let (mut link, sent) = LinkHandle::recording();
    let heard = link.record_controls_bounded();
    let (mut shell, visit, _sent) = shown_on((link, sent));
    listed(
        &mut shell,
        1,
        vec![task(4, TaskState::Done, wall_ms() - 30)],
    );
    drop(cards_posted(&mut shell, Instant::now()));
    let pair = shell.session.clone().expect("connected");
    let filler = || {
        ControlToBrain::ThreadOp(ThreadOp::Rename {
            thread: ThreadId(99),
            title: ThreadTitle::new("filler").expect("a valid title"),
        })
    };
    while shell.link.send_control(&pair, filler()) {}

    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(acknowledged(&heard), [], "the full queue refused it");
    while heard.try_recv().is_ok() {}
    shell.chat.tasks_changed();
    drop(cards_posted(&mut shell, Instant::now()));
    assert_eq!(acknowledged(&heard), [(4, 4)], "a refusal isn't remembered");
}

#[test]
fn a_completion_while_the_tab_is_hidden_is_not_acknowledged() {
    let (mut shell, visit, _sent, heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(acknowledged(&heard), [(4, 4)]);
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let _ = shell.apply(completed(40));
    shell.chat_settle(Instant::now());
    assert_eq!(acknowledged(&heard), [], "the tab is hidden");
}

#[test]
fn a_queued_card_reply_cannot_reselect_its_open_task() {
    use kumochi_shell_core::presence::typing;

    let (mut shell, visit, sent, heard) = openable();
    let task = ThreadId(3);
    let words = "21 to 25";
    // The card's field took its slot while the overview showed, so its later press is posted.
    drop(card_field(&mut shell, &visit, task).expect("the card writes on the overview"));
    let open = NativeEvent::Tasks(visit.clone(), TasksInput::Open(Open::Task(task)));
    let _ = shell.native(open, Instant::now());
    let mut opened = None;
    settle(&mut shell, &mut |_| {}, &mut |next| {
        if let Next::Tasks(cards) = next {
            opened = Some(cards.open);
        }
    });
    assert!(matches!(
        opened,
        Some(Opened::Task { id, group: Some(Group::NeedsYou), .. }) if id == task
    ));
    assert_eq!(target(&shell), Target::Task(task));
    let session = shell.open_session().expect("the recording pair is open");
    assert_eq!(
        typing::admit(&shell.link, Some(&session)),
        Admission::Proceed
    );
    let selected = revision(&shell);
    drop(controls(&heard));
    drop(reads(&sent));

    let answered = !card_told(&mut shell, &visit, Does::Press(3, words))
        .0
        .is_empty();
    assert_eq!(shell.chat.runs_mut().take_hold_cancel(), None);
    assert_eq!(
        revision(&shell),
        selected,
        "Open already selected this task"
    );
    assert_eq!(target(&shell), Target::Task(task));
    assert_eq!(shell.chat.read(|threads, _, _| threads.open), Some(task));
    assert!(
        !answered,
        "no draft settlement or notice for the hidden card"
    );
    assert_eq!(controls(&heard), []);
    assert_eq!(reads(&sent), []);
    assert!(!shell.chat.runs().turn_owed());

    assert_eq!(
        intend(&mut shell, &visit, TasksInput::Open(Open::Overview)),
        Some(Opened::Overview)
    );
    assert_eq!(typed(&sent), []);
    assert_eq!(
        answer(&mut shell, &visit, 3, words),
        [(task, Submission::Sent)]
    );
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            thread: Some(task),
            screen: ScreenChoice::None,
            text: words.into(),
        }]
    );
}

#[test]
fn a_hidden_card_reply_leaves_the_detail_composer_its_target() {
    for (open, thread) in [
        (Open::Task(ThreadId(3)), Some(ThreadId(3))),
        (Open::Task(ThreadId(4)), Some(ThreadId(4))),
        (Open::New, None),
    ] {
        FIELDS.with_borrow_mut(Vec::clear);
        let (mut shell, visit, sent, _) = openable();
        drop(card_field(&mut shell, &visit, ThreadId(3)).expect("the card writes"));
        let _ = intend(&mut shell, &visit, TasksInput::Open(open));
        assert_eq!(shell.chat.runs().thread(), thread);
        let selected = revision(&shell);
        assert_eq!(answer(&mut shell, &visit, 3, "old reply"), []);
        assert_eq!(revision(&shell), selected);
        assert_eq!(typed(&sent), []);
        // The hidden card hands its slot over as the detail's box enters, as the view's does.
        drop(card_leaves(&mut shell, &visit, ThreadId(3)));
        typed_in_box(&mut shell, "fresh message");
        assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
        assert_eq!(
            typed(&sent),
            [DataToBrain::TextSubmit {
                turn: 1,
                thread,
                screen: ScreenChoice::None,
                text: "fresh message".into(),
            }]
        );
    }
}

#[test]
fn a_hidden_card_reply_cannot_take_another_cards_question() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    // Card 5's field took its slot while the overview showed, so its later press is posted.
    drop(card_field(&mut shell, &visit, ThreadId(5)).expect("card 5 writes"));
    let question = CardQuestion {
        thread: ThreadId(3),
        working: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, Does::Press(3, "21 to 25")),
        (vec![], Some(Some(question)))
    );
    let selected = revision(&shell);
    let opened = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(5))),
    );
    assert!(matches!(
        opened,
        Some(Opened::Task {
            id: ThreadId(5),
            ..
        })
    ));
    assert_eq!(answer(&mut shell, &visit, 5, "old reply"), []);
    assert_eq!(revision(&shell), selected);
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    assert_eq!(
        card_told(&mut shell, &visit, Does::NotNow(3)),
        (vec![], Some(None))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(5)));
    assert_eq!(typed(&sent), []);
}

/// A detail entry closes a card's unanswered question only for the pane and composer current now:
/// task 5 again after the overview is another pane, and an older pane's entry or another box's
/// leaves the question. The current one hands input to task 5, and the old confirmation then sends
/// nothing. Mutations: drop the pane or the composer check.
#[test]
fn only_an_entry_into_the_current_pane_closes_a_cards_question() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    drop(card_told(&mut shell, &visit, Does::Press(3, "21 to 25")));
    let selected = revision(&shell);
    let pane = |shell: &mut Shell, open| {
        let _ = shell.native(
            NativeEvent::Tasks(visit.clone(), TasksInput::Open(open)),
            Instant::now(),
        );
        let posted = cards_posted(shell, Instant::now()).pop();
        posted.expect("the open changed").pane
    };
    let old = pane(&mut shell, Open::Task(ThreadId(5)));
    let _ = pane(&mut shell, Open::Overview);
    let current = pane(&mut shell, Open::Task(ThreadId(5)));
    assert_ne!(old, current, "the same task again is another pane");
    let composer = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(composer.clone(), chat::Input::Enter),
        Instant::now(),
    );
    drop(cards_posted(&mut shell, Instant::now()));
    let entered = |composer: &Visit, pane| TasksInput::DetailEntered {
        composer: composer.clone(),
        pane,
    };
    for late in [
        entered(&composer, old),
        entered(&Visit::new(Host::Panel(1)), current),
    ] {
        assert_eq!(
            card_told(&mut shell, &visit, Does::Tasks(late)),
            (vec![], None)
        );
        assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    }
    assert_eq!(
        card_told(&mut shell, &visit, Does::Tasks(entered(&composer, current))),
        (vec![], Some(None))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(5)));
    assert_eq!(revision(&shell), selected + 1, "one switch, to the detail");
    let replace = Does::Confirm(3, "21 to 25");
    assert_eq!(card_told(&mut shell, &visit, replace), (vec![], None));
    assert_eq!(typed(&sent), []);
}

#[test]
fn a_reply_whose_task_is_opened_meanwhile_keeps_it_the_target_once_answered() {
    let (mut shell, visit, _sent, _) = openable();
    let before = revision(&shell);
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(7),
        thread: ThreadId(3),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    let opened = cards_posted(&mut shell, Instant::now())
        .pop()
        .map(|cards| cards.open.task());
    assert_eq!(opened, Some(Some(ThreadId(3))));
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    assert_eq!(revision(&shell), before + 1, "the reply's one switch");
}

/// Sends words from the message box, as Enter in a box Chat or a task shows.
fn typed_in_box(shell: &mut Shell, words: &str) {
    let visit = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(visit.clone(), chat::Input::Enter),
        Instant::now(),
    );
    box_press(shell, &visit, words);
}

/// The box at `source` unmounts holding `words`.
fn leave_box(shell: &mut Shell, visit: &Visit, source: Source, words: &str) {
    let words = words.into();
    let left = compose::Input::Box(BoxInput::Leave { source, words });
    let _ = shell.native(NativeEvent::Compose(visit.clone(), left), Instant::now());
}

/// A fresh box editor mounted on the slot the pump shows `visit` now, its takeover applied.
fn box_field(shell: &mut Shell, visit: &Visit) -> kumochi_shell_core::custody::Source {
    box_took(shell, visit).0
}

/// [`box_field`], with the words its takeover wrote.
fn box_took(shell: &mut Shell, visit: &Visit) -> (kumochi_shell_core::custody::Source, String) {
    use kumochi_shell_core::custody::{Answer, EditorId, Entered, Source};
    thread_local!(static EDITORS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    let editor = EditorId(EDITORS.with(|next| {
        next.set(next.get() + 1);
        next.get()
    }));
    let ask = |shell: &mut Shell, input| {
        let event = NativeEvent::Compose(visit.clone(), compose::Input::Box(input));
        let _ = shell.native(event, Instant::now());
        shell.chat_settle(Instant::now());
    };
    shell.chat_settle(Instant::now());
    let (slot, pane) = shell.box_slot_for_tests().expect("a box shows");
    ask(shell, BoxInput::Enter { editor, slot, pane });
    let took = shell.owed.iter().position(|owed| {
        matches!(
            owed,
            Owed::Next(Next::Compose(Told::Box(BoxTold::Entered {
                entered: Entered::Took { .. },
                ..
            })))
        )
    });
    let Some(Owed::Next(Next::Compose(Told::Box(BoxTold::Entered {
        entered: Entered::Took { write, .. },
        ..
    })))) = took.map(|at| shell.owed.remove(at))
    else {
        panic!("the box takes its slot");
    };
    let at = Source {
        editor,
        basis: write.generation,
        edits: 0,
    };
    let answer = Answer::Applied(at);
    ask(
        shell,
        BoxInput::Answered {
            id: write.id,
            answer,
        },
    );
    (at, write.words.into_string())
}

/// `words` typed into a fresh box on the slot `visit` shows, and Enter pressed.
fn box_press(shell: &mut Shell, visit: &Visit, words: &str) {
    let at = box_field(shell, visit);
    box_press_at(shell, visit, at, words);
}

/// `words` typed into the box at `at`, and Enter pressed.
fn box_press_at(
    shell: &mut Shell,
    visit: &Visit,
    at: kumochi_shell_core::custody::Source,
    words: &str,
) {
    let source = kumochi_shell_core::custody::Source { edits: 1, ..at };
    let press = BoxInput::Press {
        seen: Seen::default(),
        source,
        words: words.into(),
    };
    let event = NativeEvent::Compose(visit.clone(), compose::Input::Box(press));
    let _ = shell.native(event, Instant::now());
}

/// Task 3's box and the task its view shows.
fn box_on_task_3() -> (Shell, Visit, Visit, Receiver<DataToBrain>) {
    let (mut shell, visit, sent, _) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    let composer = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(composer.clone(), chat::Input::Enter),
        Instant::now(),
    );
    shell.enter_shown_pane(&composer);
    (shell, visit, composer, sent)
}

fn sent_to_4(words: &str) -> [DataToBrain; 1] {
    [DataToBrain::TextSubmit {
        turn: 1,
        screen: ScreenChoice::None,
        thread: Some(ThreadId(4)),
        text: words.into(),
    }]
}

/// Task 3's words, pressed after task 4's Open was queued and before task 4 showed, go nowhere:
/// task 3's box keeps them and says they weren't sent, and task 4's box sends from its own slot.
/// Mutation: write a permit whatever input targets now.
#[test]
fn a_send_queued_behind_another_tasks_open_waits_for_its_pane() {
    let (mut shell, visit, composer, sent) = box_on_task_3();
    let three = box_field(&mut shell, &composer);
    let open = TasksInput::Open(Open::Task(ThreadId(4)));
    let _ = shell.native(NativeEvent::Tasks(visit, open), Instant::now());
    box_press_at(&mut shell, &composer, three, "for task 3");
    assert_eq!(
        box_told(&mut shell).0,
        [Submission::Refused(Text::TurnNotSent)]
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(4)));
    assert_eq!(typed(&sent), []);

    box_press(&mut shell, &composer, "for task 4");
    assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
    assert_eq!(typed(&sent), sent_to_4("for task 4"));
}

#[test]
fn a_new_task_becomes_its_task_when_named_and_one_left_unnamed_returns_to_the_overview() {
    let (mut shell, visit, sent, _) = openable();
    assert_eq!(
        intend(&mut shell, &visit, TasksInput::Open(Open::New)),
        Some(Opened::New)
    );
    assert_eq!(target(&shell), Target::New);
    typed_in_box(&mut shell, "plan the trip");
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: None,
            text: "plan the trip".into(),
        }]
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    let named = cards_posted(&mut shell, Instant::now())
        .pop()
        .map(|cards| cards.open.task());
    assert_eq!(named, Some(Some(ThreadId(9))));
    assert_eq!(target(&shell), Target::Task(ThreadId(9)));
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase: Phase::Done,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });

    assert_eq!(
        intend(&mut shell, &visit, TasksInput::Open(Open::New)),
        Some(Opened::New)
    );
    typed_in_box(&mut shell, "another");
    assert_eq!(
        typed(&sent).len(),
        1,
        "the second task's first message went"
    );
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let back = Visit::new(Host::Panel(1));
    assert_eq!(
        intend(&mut shell, &back, TasksInput::Enter(String::new())),
        Some(Opened::Overview),
        "its card shows on the overview once it is named"
    );
    assert_eq!(target(&shell), Target::Kumo);
}

/// A new task's first turn the brain named and then failed unkept comes back to New: the box
/// shows New again, holding the words as not sent. Mutation: home an unkept end as delivered.
#[test]
fn a_new_task_s_refused_first_turn_gives_its_words_back_to_new() {
    use kumochi_shell_core::custody::Why;
    let (mut shell, visit, _sent, _) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    typed_in_box(&mut shell, "plan the trip");
    shell.chat_settle(Instant::now());
    let state = |phase, error| LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase,
        error,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    };
    let _ = shell.apply(state(Phase::Thinking, None));
    shell.chat_settle(Instant::now());
    shell.owed.clear();
    let off = Some(kumochi_protocol::message::ErrorKey::LocalOff.into());
    let _ = shell.apply(LinkEvent::TurnKept {
        generation: 1,
        run: RunId(9),
        kept: false,
    });
    let _ = shell.apply(state(Phase::Failed, off));
    assert_eq!(new_again(&mut shell), Some(Why::NotSent));
}

/// The box shows New again: why it holds an unsent item.
fn new_again(shell: &mut Shell) -> Option<kumochi_shell_core::custody::Why> {
    use kumochi_shell_core::custody::SlotKey;
    shell.chat_settle(Instant::now());
    let shown = shell.owed.iter().rev().find_map(|owed| match owed {
        Owed::Next(Next::Composer(shown)) => Some((shown.slot, shown.held)),
        _ => None,
    });
    let Some((Some((SlotKey::New(_), _)), held)) = shown else {
        panic!("the box shows New again: {shown:?}");
    };
    held
}

/// A new task whose first turn the brain never kept was never made, whatever the error: the box is
/// New's again, not a task's nobody can open. Mutation: return New only for the known refusals.
#[test]
fn a_new_task_the_brain_never_kept_gives_its_words_back_to_new() {
    use kumochi_protocol::message::ErrorKey;
    use kumochi_shell_core::custody::Why;
    for error in [
        None,
        Some(ErrorKey::ModelUnavailable),
        Some(ErrorKey::LocalMoved),
    ] {
        let (mut shell, visit, _sent, _) = openable();
        let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
        typed_in_box(&mut shell, "plan the trip");
        shell.chat_settle(Instant::now());
        let state = |phase, error: Option<ErrorKey>| LinkEvent::RunState {
            generation: 1,
            run: RunId(9),
            thread: ThreadId(9),
            phase,
            error: error.map(Into::into),
            origin: Some(RunOrigin::Typed { turn: 1 }),
        };
        let _ = shell.apply(state(Phase::Thinking, None));
        shell.chat_settle(Instant::now());
        shell.owed.clear();
        let _ = shell.apply(LinkEvent::TurnKept {
            generation: 1,
            run: RunId(9),
            kept: false,
        });
        let _ = shell.apply(state(Phase::Failed, error));
        assert_eq!(new_again(&mut shell), Some(Why::NotSent), "{error:?}");
    }
}

/// A new task whose first turn the brain kept stays open, even when that turn then fails with an error
/// that otherwise comes before the turn is kept. Mutation: go by the error.
#[test]
fn a_new_task_the_brain_kept_stays_open_whatever_the_error() {
    use kumochi_protocol::message::ErrorKey;
    use kumochi_shell_core::custody::SlotKey;
    let (mut shell, visit, _sent, _) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    typed_in_box(&mut shell, "plan the trip");
    shell.chat_settle(Instant::now());
    let state = |phase, error: Option<ErrorKey>| LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase,
        error: error.map(Into::into),
        origin: Some(RunOrigin::Typed { turn: 1 }),
    };
    let _ = shell.apply(state(Phase::Thinking, None));
    let _ = shell.apply(LinkEvent::TurnKept {
        generation: 1,
        run: RunId(9),
        kept: true,
    });
    let _ = shell.apply(state(Phase::Failed, Some(ErrorKey::LocalOff)));
    shell.chat_settle(Instant::now());
    let slot = shell.box_slot_for_tests().map(|(slot, _)| slot);
    assert_eq!(slot, Some(SlotKey::Task(ThreadId(9))));
}

/// A task its brain named and was lost before saving was never made: Tasks opens New, where its
/// words wait once, whether it is opened while the brain is away or after, and nothing is sent. One
/// the brain kept is still the task. Mutations: keep the tab on the lost task; forget a kept one;
/// follow it only while the tab is away, or only while it shows.
#[test]
fn a_task_lost_before_it_was_saved_opens_as_new_with_its_words() {
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;
    for (kept, away, back) in [
        (false, true, true),
        (false, true, false),
        (false, false, false),
        (true, true, true),
        (true, true, false),
    ] {
        let case = format!("kept {kept}, away {away}, back {back}");
        let (mut shell, visit, sent, _) = openable();
        let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
        typed_in_box(&mut shell, "plan the trip");
        shell.chat_settle(Instant::now());
        assert_eq!(typed(&sent).len(), 1, "{case}");
        let _ = shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RunId(9),
            thread: ThreadId(9),
            phase: Phase::Thinking,
            error: None,
            origin: Some(RunOrigin::Typed { turn: 1 }),
        });
        shell.chat_settle(Instant::now());
        assert_eq!(target(&shell), Target::Task(ThreadId(9)), "{case}");
        if kept {
            let _ = shell.apply(LinkEvent::TurnKept {
                generation: 1,
                run: RunId(9),
                kept: true,
            });
        }
        if away {
            let _ = intend(&mut shell, &visit, TasksInput::Leave);
        }
        shell.owed.clear();
        let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
        shell.chat_settle(Instant::now());
        if back {
            let next = Session::detached(2, Incarnation(2));
            let _ = shell.apply(LinkEvent::Connected(next));
            let _ = shell.apply(settings_at(2, DockPosition::Center));
            shell.chat_settle(Instant::now());
        }
        let opened = if away {
            let again = Visit::new(Host::Panel(1));
            let opened = intend(&mut shell, &again, TasksInput::Enter(String::new()));
            opened.expect("the tab shows")
        } else {
            (shell.owed.iter().rev())
                .find_map(|owed| match owed {
                    Owed::Next(Next::Tasks(cards)) => Some(cards.open.clone()),
                    _ => None,
                })
                .expect("the page changes")
        };
        let slot = shell.box_slot_for_tests().map(|(slot, _)| slot);
        if kept {
            let task = matches!(
                opened,
                Opened::Task {
                    id: ThreadId(9),
                    ..
                }
            );
            assert!(task, "{case}: {opened:?}");
            assert_eq!(slot, Some(SlotKey::Task(ThreadId(9))), "{case}");
        } else {
            assert_eq!(opened, Opened::New, "{case}");
            let Some(slot @ SlotKey::New(_)) = slot else {
                panic!("{case}: New's box shows: {slot:?}");
            };
            let custody = |shell: &Shell, slot| shell.chat.custody(|c| c.held(slot));
            let lost = Some(kumochi_shell_core::custody::Why::DeliveryUnknown);
            assert_eq!(custody(&shell, slot), lost, "{case}");
            assert_eq!(custody(&shell, SlotKey::Kumo), None, "{case}");
            let task = SlotKey::Task(ThreadId(9));
            assert_eq!(custody(&shell, task), None, "{case}");
        }
        assert_eq!(typed(&sent), [], "{case}: nothing is sent by itself");
    }
}

/// A new task the brain lists is stored with the message that made it, so its row queued behind the
/// close settles that message though the receipt was lost, whether the task was named before the close or
/// behind it. Another task's row settles nothing. Mutation: hear only a receipt.
#[test]
fn a_new_task_listed_behind_the_pairs_close_keeps_its_message() {
    use kumochi_shell_core::custody::Why;
    for named in [true, false] {
        for (listed, stored) in [(9, true), (4, false)] {
            let case = format!("named {named}, listed {listed}");
            let (mut shell, visit, sent, _) = openable();
            let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
            typed_in_box(&mut shell, "plan the trip");
            shell.chat_settle(Instant::now());
            assert_eq!(typed(&sent).len(), 1, "{case}");
            let drafted = shell.box_slot_for_tests().map(|(slot, _)| slot);
            let name = |shell: &mut Shell| {
                let _ = shell.apply(LinkEvent::RunState {
                    generation: 1,
                    run: RunId(9),
                    thread: ThreadId(9),
                    phase: Phase::Thinking,
                    error: None,
                    origin: Some(RunOrigin::Typed { turn: 1 }),
                });
                shell.chat_settle(Instant::now());
            };
            if named {
                name(&mut shell);
            }
            shell.session.as_ref().expect("pair 1 is up").close();
            let _ = shell.native(NativeEvent::Tick, Instant::now());
            if !named {
                name(&mut shell);
            }
            let row = task(listed, TaskState::NeedsYou, wall_ms());
            let _ = shell.apply(LinkEvent::TaskAttention {
                generation: 1,
                task: Some(Box::new(row)),
                completed: None,
            });
            let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
            shell.chat_settle(Instant::now());
            let slot = shell.box_slot_for_tests().map(|(slot, _)| slot);
            let made = SlotKey::Task(ThreadId(9));
            let shown = if named && stored { Some(made) } else { drafted };
            assert_eq!(slot, shown, "{case}");
            let held = |slot| shell.chat.custody(|custody| custody.held(slot));
            let waits = (!stored).then_some(Why::DeliveryUnknown);
            assert_eq!(held(slot.expect("a box shows")), waits, "{case}");
            assert_eq!(typed(&sent), [], "{case}: nothing is sent by itself");
        }
    }
}

/// A new task saved just before its pair closed is saved, though its receipt is read behind the
/// close: its words come home nowhere, and the tab stays on it if its name was read before. With no
/// receipt they wait in New once. Mutations: hear a receipt only on an open pair; make New the task
/// a closed pair names.
#[test]
fn a_new_tasks_receipt_queued_behind_the_pairs_close_keeps_it_made() {
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::custody::Why;
    use kumochi_shell_core::link::Session;
    for (named, kept) in [(true, true), (false, true), (true, false), (false, false)] {
        let case = format!("named {named}, kept {kept}");
        let (mut shell, visit, sent, _) = openable();
        let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
        typed_in_box(&mut shell, "plan the trip");
        shell.chat_settle(Instant::now());
        assert_eq!(typed(&sent).len(), 1, "{case}");
        let drafted = shell.box_slot_for_tests().map(|(slot, _)| slot);
        let name = |shell: &mut Shell| {
            let _ = shell.apply(LinkEvent::RunState {
                generation: 1,
                run: RunId(9),
                thread: ThreadId(9),
                phase: Phase::Thinking,
                error: None,
                origin: Some(RunOrigin::Typed { turn: 1 }),
            });
            shell.chat_settle(Instant::now());
        };
        if named {
            name(&mut shell);
        }
        shell.session.as_ref().expect("pair 1 is up").close();
        let _ = shell.native(NativeEvent::Tick, Instant::now());
        shell.chat_settle(Instant::now());
        if !named {
            name(&mut shell);
        }
        if kept {
            let _ = shell.apply(LinkEvent::TurnKept {
                generation: 1,
                run: RunId(9),
                kept: true,
            });
            shell.chat_settle(Instant::now());
        }
        let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
        shell.chat_settle(Instant::now());
        let slot = shell.box_slot_for_tests().map(|(slot, _)| slot);
        let made = SlotKey::Task(ThreadId(9));
        let shown = if named && kept { Some(made) } else { drafted };
        assert_eq!(slot, shown, "{case}");
        let held = |slot| shell.chat.custody(|custody| custody.held(slot));
        let waits = (!kept).then_some(Why::DeliveryUnknown);
        assert_eq!(held(slot.expect("a box shows")), waits, "{case}");
        assert_eq!(held(made).filter(|_| slot != Some(made)), None, "{case}");
        let next = Session::detached(2, Incarnation(2));
        let _ = shell.apply(LinkEvent::Connected(next));
        let _ = shell.apply(settings_at(2, DockPosition::Center));
        shell.chat_settle(Instant::now());
        let after = if named && kept {
            Target::Task(ThreadId(9))
        } else {
            Target::Kumo
        };
        assert_eq!(target(&shell), after, "{case}: with the next brain");
        assert_eq!(typed(&sent), [], "{case}: nothing is sent by itself");
    }
}

/// A pair that closes while its run's name is read makes the tab and its draft the task together, so
/// the loss takes both back to New. Mutation: ask again whether the pair is open for the draft.
#[test]
fn a_pair_closing_as_a_name_is_read_moves_the_tab_and_its_draft_together() {
    use kumochi_shell_core::custody::Why;
    let (mut shell, visit, sent, _) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    typed_in_box(&mut shell, "plan the trip");
    shell.chat_settle(Instant::now());
    assert_eq!(typed(&sent).len(), 1);
    let drafted = shell.box_slot_for_tests().map(|(slot, _)| slot);
    let name = LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    };
    let applied = shell.chat_heard(&name);
    shell.session.as_ref().expect("pair 1 is up").close();
    shell.compose_heard(&name, applied.as_ref());
    shell.chat_settle(Instant::now());
    let slot = |shell: &Shell| shell.box_slot_for_tests().map(|(slot, _)| slot);
    assert_eq!(slot(&shell), Some(SlotKey::Task(ThreadId(9))));
    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.chat_settle(Instant::now());
    assert_eq!(slot(&shell), drafted, "back in New");
    let held = |slot| shell.chat.custody(|custody| custody.held(slot));
    assert_eq!(
        held(drafted.expect("a box shows")),
        Some(Why::DeliveryUnknown)
    );
}

/// The same for a spoken new task left for Chat before the loss: Tasks opens New, and its box has
/// the words once. Mutation: keep the tab on the lost task.
#[test]
fn a_spoken_task_lost_before_it_was_saved_opens_as_new_with_its_words() {
    use kumochi_protocol::message::{DataToShell, GestureId, Incarnation};
    const WORDS: &str = "plan the trip";
    let (mut shell, visit, sent, _heard) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    let chat = Visit::new(Host::Panel(1));
    let enter = NativeEvent::Chat(chat.clone(), chat::Input::Enter);
    let _ = shell.native(enter, Instant::now());
    let source = box_field(&mut shell, &chat);
    hold_tests::thinking_in(&mut shell, ThreadId(9));
    shell.chat_settle(Instant::now());
    assert_eq!(target(&shell), Target::Task(ThreadId(9)));
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::HoldWords {
            gesture: GestureId(1),
            words: WORDS.into(),
        },
        bytes: 40,
    });
    leave_box(&mut shell, &chat, source, "");
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.chat_settle(Instant::now());
    let next = kumochi_shell_core::link::Session::detached(2, Incarnation(2));
    let _ = shell.apply(LinkEvent::Connected(next));
    let _ = shell.apply(settings_at(2, DockPosition::Center));
    drop(reads(&sent));
    let again = Visit::new(Host::Panel(1));
    assert_eq!(
        intend(&mut shell, &again, TasksInput::Enter(String::new())),
        Some(Opened::New)
    );
    let (source, words) = box_took(&mut shell, &chat);
    assert_eq!(words, WORDS);
    let (slot, _) = shell.box_slot_for_tests().expect("New's box");
    let waits = shell.chat.custody(|custody| custody.held(slot));
    assert_eq!(waits, None, "no second copy waits behind Restore");
    leave_box(&mut shell, &chat, source, WORDS);
    let _ = intend(&mut shell, &again, TasksInput::Leave);
    assert_eq!(box_took(&mut shell, &chat).1, "", "and not in Kumo's");
    assert_eq!(typed(&sent), [], "nothing is sent by itself");
}

/// A spoken task the brain saved stays the tab's, though its receipt came before its name and the
/// brain was then lost with the tab away. Mutation: forget the early receipt.
#[test]
fn a_spoken_task_saved_before_it_was_named_stays_the_tab_s_when_the_brain_is_lost() {
    use kumochi_protocol::message::{DataToShell, GestureId, Incarnation};
    let gesture = GestureId(1);
    let (mut shell, visit, _sent, _heard) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    let chat = Visit::new(Host::Panel(1));
    let enter = NativeEvent::Chat(chat.clone(), chat::Input::Enter);
    let _ = shell.native(enter, Instant::now());
    let source = box_field(&mut shell, &chat);
    hold_tests::sent(&mut shell);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::HoldStored { gesture },
        bytes: 40,
    });
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(9),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Hold { gesture }),
    });
    shell.chat_settle(Instant::now());
    assert_eq!(target(&shell), Target::Task(ThreadId(9)));
    leave_box(&mut shell, &chat, source, "");
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.chat_settle(Instant::now());
    let next = kumochi_shell_core::link::Session::detached(2, Incarnation(2));
    let _ = shell.apply(LinkEvent::Connected(next));
    let _ = shell.apply(settings_at(2, DockPosition::Center));
    let again = Visit::new(Host::Panel(1));
    let opened = intend(&mut shell, &again, TasksInput::Enter(String::new()));
    let kept = matches!(opened, Some(Opened::Task { id, .. }) if id == ThreadId(9));
    assert!(kept, "{opened:?}");
}

/// The tab that shows a lost task goes from New to the list once another brain is up, as New always
/// does, and never back to the task. Mutation: leave input's target on the lost task.
#[test]
fn a_tab_showing_a_lost_task_ends_on_the_list_with_the_next_brain() {
    let (mut shell, visit, _sent, _) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    typed_in_box(&mut shell, "plan the trip");
    shell.chat_settle(Instant::now());
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    shell.chat_settle(Instant::now());
    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let opened = |shell: &mut Shell| cards_posted(shell, Instant::now()).pop().map(|c| c.open);
    assert_eq!(opened(&mut shell), Some(Opened::New));
    assert_eq!(target(&shell), Target::New);
    let next =
        kumochi_shell_core::link::Session::detached(2, kumochi_protocol::message::Incarnation(2));
    let _ = shell.apply(LinkEvent::Connected(next));
    let _ = shell.apply(settings_at(2, DockPosition::Center));
    assert_eq!(opened(&mut shell), Some(Opened::Overview));
    assert_eq!(target(&shell), Target::Kumo);
}

/// A new task whose turn the brain turned down while the tab was away opens as New again.
/// Mutation: keep the tab on the task that was never made.
#[test]
fn a_new_task_turned_down_while_the_tab_is_away_opens_as_new() {
    let (mut shell, visit, _sent, _) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    typed_in_box(&mut shell, "plan the trip");
    shell.chat_settle(Instant::now());
    let state = |phase| LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    };
    let _ = shell.apply(state(Phase::Thinking));
    shell.chat_settle(Instant::now());
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let _ = shell.apply(LinkEvent::TurnKept {
        generation: 1,
        run: RunId(9),
        kept: false,
    });
    let _ = shell.apply(state(Phase::Failed));
    shell.chat_settle(Instant::now());
    let again = Visit::new(Host::Panel(1));
    assert_eq!(
        intend(&mut shell, &again, TasksInput::Enter(String::new())),
        Some(Opened::New)
    );
}

#[test]
fn a_task_deleted_while_the_tab_is_away_returns_to_the_overview() {
    let (mut shell, visit, _sent, _) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    let _ = shell.apply(LinkEvent::ThreadDeleted {
        generation: 1,
        thread: ThreadId(4),
        outcome: kumochi_protocol::message::Deleted::Removed,
        last_run: None,
    });
    let back = Visit::new(Host::Panel(1));
    assert_eq!(
        intend(&mut shell, &back, TasksInput::Enter(String::new())),
        Some(Opened::Overview)
    );
    assert_eq!(target(&shell), Target::Kumo);
}

/// Task 3, its latest run `run` stopped.
fn stopped_task(run: u64) -> ThreadRow {
    let mut row = task(3, TaskState::NeedsYou, wall_ms());
    row.task.as_mut().expect("a task").latest_run = Some(TaskRun {
        id: RunId(run),
        outcome: TaskRunOutcome::Interrupted,
    });
    row
}

/// The newest list read among `frames`.
fn list_read(frames: &[DataToBrain]) -> Option<u32> {
    frames.iter().rev().find_map(|frame| match frame {
        DataToBrain::PageRequest {
            request,
            page: PageOf::Tasks { .. },
        } => Some(*request),
        _ => None,
    })
}

/// Browse's list read again after a change, or the read already out, answered with `threads`.
fn relist(
    shell: &mut Shell,
    sent: &Receiver<DataToBrain>,
    out: Option<u32>,
    threads: Vec<ThreadRow>,
) {
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    let request = list_read(&reads(sent))
        .or(out)
        .expect("the list is read again");
    listed(shell, request, threads);
}

/// The Tasks tab with stopped task 3 open and its conversation's box shown.
fn stopped_open() -> (Shell, Visit, Receiver<DataToBrain>) {
    let (mut shell, visit, sent) = tasks_shown();
    listed(
        &mut shell,
        1,
        vec![stopped_task(5), task(4, TaskState::Done, wall_ms())],
    );
    let _ = shell.native(
        NativeEvent::Chat(visit.clone(), chat::Input::Enter),
        Instant::now(),
    );
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    drop(reads(&sent));
    (shell, visit, sent)
}

/// What the box was told, and whether its question is open when that changed, after one settle.
fn box_told(shell: &mut Shell) -> (Vec<Submission>, Option<bool>) {
    shell.chat_settle(Instant::now());
    let (mut told, mut asking) = (Vec::new(), None);
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Compose(Told::Box(BoxTold::Clear { .. }))) => {
                told.push(Submission::Sent);
            }
            Owed::Next(Next::Compose(Told::Box(BoxTold::Kept { text, .. }))) => {
                told.push(Submission::Refused(text));
            }
            Owed::Next(Next::Composer(shown)) => asking = Some(shown.asking.is_some()),
            _ => {}
        }
    }
    (told, asking)
}

/// What one settle told the open task's head and the boxes: the head's Carry on refusal as last
/// posted, and how many tells any box got.
fn carry_on_told(shell: &mut Shell) -> (Option<Text>, usize) {
    shell.chat_settle(Instant::now());
    let (mut head, mut boxed) = (None, 0);
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Tasks(cards)) => {
                if let Opened::Task { stopped, .. } = cards.open {
                    head = stopped.and_then(|stopped| stopped.refused);
                }
            }
            Owed::Next(Next::Compose(Told::Box(_))) => boxed += 1,
            _ => {}
        }
    }
    (head, boxed)
}

/// Carry on sends one new turn into the stopped task and tells no box; pressed again before the
/// brain answers, nothing more goes and its head says why until the brain names the run.
/// Mutation: skip `offer_carry_on`'s check, or send to Kumo's thread.
#[test]
fn carry_on_sends_one_turn_into_the_stopped_task() {
    let (mut shell, visit, sent) = stopped_open();
    for _ in 0..2 {
        let _ = shell.native(
            NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
            Instant::now(),
        );
    }
    assert_eq!(carry_on_told(&mut shell), (Some(Text::TurnBusy), 0));
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(3)),
            text: "Carry on.".into(),
        }]
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(3),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    assert_eq!(carry_on_told(&mut shell), (None, 0));
}

/// A Carry on whose task the model on this computer answers says so, as a typed send does.
/// Mutation: send it with no reader.
#[test]
fn carry_on_for_a_local_model_is_marked_for_it() {
    let (mut shell, visit, sent) = stopped_open();
    let local = kumochi_protocol::message::ConnectionKind::LocalChat;
    let _ = shell.apply(default("here", local));
    let _ = shell.native(
        NativeEvent::Tasks(visit, TasksInput::CarryOn),
        Instant::now(),
    );
    assert_eq!(
        reads(&sent)
            .into_iter()
            .filter(|frame| matches!(
                frame,
                DataToBrain::LocalText { .. } | DataToBrain::TextSubmit { .. }
            ))
            .collect::<Vec<_>>(),
        [DataToBrain::LocalText {
            turn: 1,
            thread: Some(ThreadId(3)),
            working: None,
            sent_on: None,
            text: "Carry on.".into(),
        }]
    );
}

/// A Carry on holds its task's slot as a send does: the task's box pressed right after is kept
/// busy, and goes once the brain names the carry-on's run. Mutation: give the Carry on's permit
/// back unsent instead of `sent`.
#[test]
fn a_carry_on_holds_its_tasks_slot_until_its_run_is_named() {
    let (mut shell, visit, sent) = stopped_open();
    let field = box_field(&mut shell, &visit);
    let _ = shell.native(
        NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
        Instant::now(),
    );
    assert_eq!(carry_on_told(&mut shell), (None, 0));
    box_press_at(&mut shell, &visit, field, "more");
    assert_eq!(
        box_told(&mut shell).0,
        [Submission::Refused(Text::TurnBusy)]
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(3),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    box_press_at(&mut shell, &visit, field, "more");
    assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
    assert_eq!(typed(&sent).len(), 2);
}

/// A head's Carry on refusal goes with the head's task: another task's head never shows it, and
/// coming back shows nothing. Mutation: keep a head's refusal across tasks.
#[test]
fn a_heads_carry_on_refusal_goes_with_its_task() {
    let (mut shell, visit, _sent) = stopped_open();
    for _ in 0..2 {
        let _ = shell.native(
            NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
            Instant::now(),
        );
    }
    assert_eq!(carry_on_told(&mut shell), (Some(Text::TurnBusy), 0));
    let refused = |opened: Option<Opened>| match opened {
        Some(Opened::Task { stopped, .. }) => stopped.and_then(|stopped| stopped.refused),
        _ => panic!("a task opens"),
    };
    let four = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(refused(four), None);
    let three = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    assert_eq!(refused(three), None);
}

/// A head's Carry on refusal goes with the stopped run whose Carry on it refused: once the task
/// stops on another run, its head says nothing. Mutation: key a head's refusal by its task alone.
#[test]
fn a_heads_carry_on_refusal_goes_with_its_stopped_run() {
    let (mut shell, visit, sent) = stopped_open();
    for _ in 0..2 {
        let _ = shell.native(
            NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
            Instant::now(),
        );
    }
    assert_eq!(carry_on_told(&mut shell), (Some(Text::TurnBusy), 0));
    relist(&mut shell, &sent, None, vec![stopped_task(7)]);
    assert_eq!(carry_on_told(&mut shell), (None, 0));
}

/// A task whose latest run wasn't stopped has nothing to carry on, and with its stopped line
/// gone nothing says so. Mutation: offer Carry on for any latest run.
#[test]
fn carry_on_for_a_run_that_wasnt_stopped_is_refused() {
    let (mut shell, visit, sent) = stopped_open();
    relist(
        &mut shell,
        &sent,
        None,
        vec![task(3, TaskState::Done, wall_ms())],
    );
    let _ = shell.native(
        NativeEvent::Tasks(visit, TasksInput::CarryOn),
        Instant::now(),
    );
    assert_eq!(carry_on_told(&mut shell), (None, 0));
    assert_eq!(typed(&sent), []);
}

/// Task 4's run 2 interrupted and listed so, then opened: what its stopped line says stopped it.
fn task_4_stopped(
    shell: &mut Shell,
    visit: &Visit,
    sent: &Receiver<DataToBrain>,
    out: Option<u32>,
) -> Option<StoppedBy> {
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(2),
        thread: ThreadId(4),
        phase: Phase::Interrupted,
        error: None,
        origin: None,
    });
    let mut four = task(4, TaskState::NeedsYou, wall_ms());
    four.task.as_mut().expect("a task").latest_run = Some(TaskRun {
        id: RunId(2),
        outcome: TaskRunOutcome::Interrupted,
    });
    relist(shell, sent, out, vec![stopped_task(5), four]);
    match intend(shell, visit, TasksInput::Open(Open::Task(ThreadId(4)))) {
        Some(Opened::Task {
            stopped: Some(Stopped {
                run: RunId(2), by, ..
            }),
            ..
        }) => Some(by),
        _ => None,
    }
}

/// Task 3's Carry on, confirmed over working task 4 and sent; the frames sent since.
fn carried_on_over_task_4() -> (Shell, Visit, Receiver<DataToBrain>, Vec<DataToBrain>) {
    let (mut shell, visit, sent) = stopped_open();
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(2),
        thread: ThreadId(4),
        phase: Phase::Thinking,
        error: None,
        origin: None,
    });
    let field = box_field(&mut shell, &visit);
    let _ = shell.native(
        NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
        Instant::now(),
    );
    let confirm = BoxInput::Confirm {
        source: field,
        words: "box words".into(),
        offer: shell.asking_offer_for_tests(),
    };
    let _ = shell.native(
        NativeEvent::Compose(visit.clone(), compose::Input::Box(confirm)),
        Instant::now(),
    );
    assert_eq!(carry_on_told(&mut shell), (None, 0));
    let frames = reads(&sent);
    (shell, visit, sent, frames)
}

/// A Carry on the brain refuses gives nothing back to any box and says so on its head, and the
/// task it would have stopped, stopped later some other way, says only that it stopped.
/// Mutations: drop the forget in `Runs::carry_on`, record the replacement when it's sent, or
/// drop `carry_on_refused`.
#[test]
fn a_refused_carry_on_gives_nothing_back_and_records_no_stop() {
    let (mut shell, visit, sent, frames) = carried_on_over_task_4();
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(3)),
        reason: None,
    });
    assert_eq!(carry_on_told(&mut shell), (Some(Text::TurnNotSent), 0));
    // StoppedBy carries a title, so it has no Debug to compare with.
    assert!(
        task_4_stopped(&mut shell, &visit, &sent, list_read(&frames)) == Some(StoppedBy::Unknown)
    );
}

/// A hold's warning names the working task only while it still works. Mutation: drop the
/// `hold_warning` filter in `Chat::hold_stops`.
#[test]
fn the_hold_warning_goes_once_the_task_it_names_ends() {
    let (shell, _visit, _sent) = tasks_shown();
    let working = kumochi_protocol::message::WorkingTask {
        thread: ThreadId(2),
        run: RunId(7),
    };
    {
        let mut runs = shell.chat.runs_mut();
        runs.apply_state(working.run, working.thread, Phase::Thinking, None);
        runs.begin_warned_screen_hold(
            kumochi_protocol::message::GestureId(1),
            0,
            kumochi_shell_core::runs::ScreenTarget::Unsettled,
            None,
            working,
        )
        .expect("a warned hold");
    }
    assert_eq!(shell.chat.hold_stops(), Some(String::new()));
    shell
        .chat
        .runs_mut()
        .apply_state(working.run, working.thread, Phase::Done, None);
    assert_eq!(shell.chat.hold_stops(), None);
}

/// While another task works, Carry on asks the box's question first: Not now sends nothing, and
/// Send and stop it replaces that task with the carry-on turn, which the stopped task's line then
/// names. Mutations: send Carry on without the question, or spend the box's words instead.
#[test]
fn carry_on_while_another_task_works_asks_first_and_names_the_task_it_stopped() {
    let (mut shell, visit, sent) = stopped_open();
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(2),
        thread: ThreadId(4),
        phase: Phase::Thinking,
        error: None,
        origin: None,
    });
    let field = box_field(&mut shell, &visit);
    let press = |shell: &mut Shell| {
        let _ = shell.native(
            NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
            Instant::now(),
        );
        box_told(shell)
    };
    let answer = |shell: &mut Shell, input| {
        let event = NativeEvent::Compose(visit.clone(), compose::Input::Box(input));
        let _ = shell.native(event, Instant::now());
    };
    assert_eq!(press(&mut shell), (vec![], Some(true)));
    let offer = shell.asking_offer_for_tests();
    answer(
        &mut shell,
        BoxInput::NotNow {
            source: field,
            offer,
        },
    );
    assert_eq!(box_told(&mut shell), (vec![], Some(false)));
    assert_eq!(press(&mut shell), (vec![], Some(true)));
    let words = "box words".into();
    let offer = shell.asking_offer_for_tests();
    answer(
        &mut shell,
        BoxInput::Confirm {
            source: field,
            words,
            offer,
        },
    );
    assert_eq!(carry_on_told(&mut shell), (None, 0));
    let frames = reads(&sent);
    assert_eq!(
        frames
            .iter()
            .filter(|frame| matches!(frame, DataToBrain::ReplaceTask { .. }))
            .cloned()
            .collect::<Vec<_>>(),
        [DataToBrain::ReplaceTask {
            turn: 1,
            target: Some(ThreadId(3)),
            working: kumochi_protocol::message::WorkingTask {
                thread: ThreadId(4),
                run: RunId(2),
            },
            text: "Carry on.".into(),
        }]
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(3),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    // StoppedBy carries a title, so it has no Debug to compare with.
    assert!(
        task_4_stopped(&mut shell, &visit, &sent, list_read(&frames))
            == Some(StoppedBy::Task("task 3".into()))
    );
    let debug = format!(
        "{:?}",
        Opened::Task {
            id: ThreadId(4),
            title: "sentinel title".into(),
            group: None,
            stopped: Some(Stopped {
                run: RunId(2),
                by: StoppedBy::Task("sentinel name".into()),
                refused: Some(Text::TurnBusy),
            }),
            app: Some(Box::new(app("sentinel app"))),
        }
    );
    assert!(!debug.contains("sentinel"), "{debug}");
}

#[test]
fn a_task_card_reply_is_applied_and_frees_its_slot() {
    use kumochi_protocol::message::{
        ActionState, ContentHash, DraftId, EventId, IssueBody, IssueCard, IssueCardsStatus,
        IssueTitle, PageEvent, PageEventKind, StateVersion,
    };

    let (mut shell, visit, sent, _) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    let page = reads(&sent)
        .into_iter()
        .find_map(|frame| match frame {
            DataToBrain::PageRequest {
                request,
                page:
                    PageOf::Events {
                        thread: ThreadId(4),
                        ..
                    },
            } => Some(request),
            _ => None,
        })
        .expect("Browse reads the task's history");
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 10,
    };
    let _ = shell.apply(data(DataToShell::Page {
        request: page,
        thread: ThreadId(4),
        events: vec![PageEvent {
            id: EventId(1),
            created_ms: 0,
            run: None,
            kind: PageEventKind::Issue { draft: DraftId(7) },
            text: "Saved title".into(),
            cut: false,
            written: false,
        }],
        next: None,
    }));
    shell.chat_settle(Instant::now());
    let cards = page + 1;
    assert_eq!(
        reads(&sent),
        [DataToBrain::IssueCardsRequest {
            request: cards,
            drafts: Bounded::new(vec![DraftId(7)]).expect("one card"),
        }]
    );
    let _ = shell.apply(data(DataToShell::IssueCardRead {
        request: cards,
        card: IssueCard {
            draft: DraftId(7),
            thread: ThreadId(4),
            repo: None,
            account: None,
            title: IssueTitle::new("Read title").expect("fixture title"),
            body: IssueBody::new("Steps").expect("fixture body"),
            hash: ContentHash([3; 32]),
            approval: None,
            version: StateVersion(2),
            state: ActionState::Draft,
        },
    }));
    let _ = shell.apply(data(DataToShell::IssueCardsDone {
        request: cards,
        status: IssueCardsStatus::Complete,
    }));
    let strings = catalog();
    let row = shell.chat.issue_row(EventId(1), DraftId(7), &strings);
    assert_eq!(row.text.title, "Issue: Read title");
    assert_eq!(row.text.status, "Draft");
    assert!(
        !shell.chat.read(|threads, _, _| threads.owns_request(cards)),
        "the card's read slot is free"
    );
}

/// A card's field that leaves after its host lost the Tasks tab, and then its admission, still
/// hands custody the words it shows, so the task's own box takes them, writable, and sends them
/// once. Mutation: admit a card's events with the tab's other asks.
#[test]
fn a_card_leaving_from_a_host_that_went_hands_its_words_to_the_tasks_box() {
    let (mut shell, visit, sent) = answerable();
    let (at, _) = card_field(&mut shell, &visit, ThreadId(3)).expect("the card writes");
    let left = NativeEvent::Tasks(visit.clone(), TasksInput::Leave);
    let _ = shell.native(left, Instant::now());
    let gone = NativeEvent::Typing(crate::platform::shell::TypingEvent::Refused(1));
    assert!(shell.native(gone, Instant::now()).is_none());
    let leave = BoxInput::Leave {
        source: Source { edits: 1, ..at },
        words: "draft words".into(),
    };
    let leave = NativeEvent::Tasks(visit, TasksInput::Card(ThreadId(3), leave));
    let _ = shell.native(leave, Instant::now());
    open(&mut shell);
    active(&mut shell, 2);
    let tasks = Visit::new(Host::Panel(2));
    let entered = NativeEvent::Tasks(tasks.clone(), TasksInput::Enter(String::new()));
    let _ = shell.native(entered, Instant::now());
    let _ = intend(
        &mut shell,
        &tasks,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    let composer = Visit::new(Host::Panel(2));
    let _ = shell.native(
        NativeEvent::Chat(composer.clone(), chat::Input::Enter),
        Instant::now(),
    );
    shell.enter_shown_pane(&composer);
    let (at, words) = box_took(&mut shell, &composer);
    assert_eq!(words, "draft words");
    box_press_at(&mut shell, &composer, at, "draft words");
    assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
    assert_eq!(typed(&sent), [text_submit(1, 3, "draft words")]);
}

/// Holds the recording pair before its registration receipt, so a press waits for `TextReady`;
/// `None` lets it go.
fn registering(shell: &Shell, pair: Option<u64>) {
    (shell.link.output()).speech_for_tests(|speech| speech.registering = pair);
}

/// How a test takes back a card's reply waiting for its pair.
#[derive(Clone, Copy, Debug)]
enum TakeBack {
    /// Esc with nothing moving, before the pair's ready.
    Esc,
    /// Esc after the ready issued its ticket, ahead of the card's resume.
    EscAfterReady,
    /// A committed clear of Kumo's chat.
    Clear,
}

/// Esc with nothing moving, before or after the pair's ready, or a committed clear of Kumo's
/// chat, takes back a card's reply waiting for its pair, which lent nothing meanwhile: nothing is
/// sent, and the same words send once when pressed again. Mutation: leave custody's waiting press
/// to Esc's decision.
#[test]
fn esc_or_a_clear_takes_back_a_card_reply_waiting_for_its_pair() {
    use kumochi_protocol::message::ClearChatOutcome;

    for how in [TakeBack::Esc, TakeBack::EscAfterReady, TakeBack::Clear] {
        FIELDS.with_borrow_mut(Vec::clear);
        let (mut shell, visit, sent) = answerable();
        let before = revision(&shell);
        registering(&shell, Some(1));
        assert_eq!(answer(&mut shell, &visit, 3, "21 to 25"), [], "{how:?}");
        assert_eq!(
            revision(&shell),
            before,
            "{how:?}: a waiting reply lends nothing"
        );
        let esc = |shell: &mut Shell| {
            let closed = kumochi_shell_core::escape::Panel::Closed;
            assert!(!shell.escape(closed, Instant::now()));
        };
        match how {
            TakeBack::Esc => esc(&mut shell),
            TakeBack::Clear => {
                let asked = (shell.chat.runs_mut()).confirm_clear_main_chat(|message| {
                    matches!(message, ControlToBrain::ClearMainChat { .. })
                });
                assert_eq!(asked, Ok(()));
                let _ = shell.apply(LinkEvent::MainChatCleared {
                    generation: 1,
                    request: 1,
                    thread: ThreadId(1),
                    outcome: ClearChatOutcome::CleanupPending { last_run: None },
                });
            }
            TakeBack::EscAfterReady => {}
        }
        registering(&shell, None);
        let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
        if let TakeBack::EscAfterReady = how {
            esc(&mut shell);
        }
        assert_eq!(card_told(&mut shell, &visit, Does::Settle).0, [], "{how:?}");
        assert_eq!(typed(&sent), [], "{how:?}: nothing goes after the cancel");
        assert_eq!(
            answer(&mut shell, &visit, 3, "21 to 25"),
            [(ThreadId(3), Submission::Sent)],
            "{how:?}: the words stayed the card's"
        );
        assert_eq!(typed(&sent), [text_submit(1, 3, "21 to 25")], "{how:?}");
    }
}

/// The shown task's rename editor opened, as the view reports it.
fn rename_started(shell: &mut Shell, visit: &Visit, thread: ThreadId) {
    let event = NativeEvent::Tasks(visit.clone(), TasksInput::RenameStarted { thread });
    let _ = shell.native(event, Instant::now());
    shell.owed.clear();
}

/// The tasks the pump answered a rename for in what it owes, draining it.
fn renames_closed(shell: &mut Shell) -> Vec<ThreadId> {
    std::mem::take(&mut shell.owed)
        .into_iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Renamed(thread, None)) => Some(thread),
            _ => None,
        })
        .collect()
}

/// Esc in the rename editor is one layer of the pump's order, whether or not the field has the
/// focus: a moving answer takes the press first and the editor keeps its draft, only a press
/// that reaches the editor closes it, and the panel dismisses after. Mutation: close the editor
/// ahead of the order, or leave the editor out of the order once the field is unfocused.
#[test]
fn esc_in_the_rename_editor_follows_the_pumps_order() {
    let (mut shell, visit, _sent, heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    typed_in_box(&mut shell, "first");
    shell.chat_settle(Instant::now());
    let _ = shell.apply(first_turn_on(4, Phase::Thinking));
    rename_started(&mut shell, &visit, ThreadId(4));
    // The first press goes to the moving answer: the editor keeps its draft.
    assert!(!shell.escape(kumochi_shell_core::escape::Panel::Open, Instant::now()));
    assert_eq!(renames_closed(&mut shell), []);
    assert!(
        std::iter::from_fn(|| heard.try_recv().ok())
            .any(|control| matches!(control, ControlToBrain::Stop { .. })),
        "the press stops the answer"
    );
    // The answer ends; the next press reaches the editor and closes it, not the panel.
    let _ = shell.apply(first_turn_on(4, Phase::Done));
    assert!(!shell.escape(kumochi_shell_core::escape::Panel::Open, Instant::now()));
    assert_eq!(renames_closed(&mut shell), [ThreadId(4)]);
    assert!(
        shell.escape(kumochi_shell_core::escape::Panel::Open, Instant::now()),
        "with the editor closed, the panel dismisses"
    );
}

/// A rename hidden with the Tasks tab is not Esc's layer: the press dismisses Chat instead of
/// discarding the draft, which is still in the editor on return. Mutation: keep the rename layer
/// while the visit is not current.
#[test]
fn a_hidden_rename_is_not_escs_layer() {
    let (mut shell, visit, _sent, _heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    rename_started(&mut shell, &visit, ThreadId(4));
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    assert!(
        shell.escape(kumochi_shell_core::escape::Panel::Open, Instant::now()),
        "Chat dismisses"
    );
    assert_eq!(renames_closed(&mut shell), [], "the draft stays");
}

/// Settings text that never saved is out of view on Tasks, so Esc in a rename closes that rename and
/// the text stays; an Esc from another app cancels neither. Mutations: put any unsaved Settings text
/// ahead of the rename; route the other app's Esc as the host's.
#[test]
fn esc_in_a_rename_leaves_an_unsaved_settings_draft() {
    let (mut shell, visit, _sent, _heard) = openable();
    shell.prefs.change_help("Answer in Spanish.");
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    rename_started(&mut shell, &visit, ThreadId(4));
    shell.key_escape(
        kumochi_shell_core::escape::SpeechEscapeOwner::Outside,
        Instant::now(),
    );
    assert_eq!(renames_closed(&mut shell), [], "nobody is in it there");
    assert!(!shell.escape(kumochi_shell_core::escape::Panel::Open, Instant::now()));
    assert_eq!(renames_closed(&mut shell), [ThreadId(4)]);
    assert_eq!(shell.prefs.help_value(), "Answer in Spanish.");
}

/// A recovering drawing is still a drawing for Esc while a rename is open: the press clears it
/// and keeps the editor, as the typing panel's own order has it. Mutation: decide the press as
/// the rename layer alone, as passing Rename to the decision did.
#[test]
fn a_recovering_drawing_clears_before_the_rename_cancels() {
    use kumochi_render::fixture as scenes;
    use kumochi_shell_core::presenter::owner::Port;
    use kumochi_shell_core::presenter::{fixture as present, owner};

    let (mut shell, visit, _sent, _heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    let jobs = crate::drawing::tests::Jobs::default();
    let (painter, _stage) = scenes::painter();
    let drawings = Drawings::new(
        crate::drawing::tests::staged(),
        painter,
        crate::drawing::tests::queued(&jobs),
        crate::drawing::tests::system_dark,
    );
    shell.scenes = Scenes::Drawn(Box::new(drawings));
    let now = Instant::now();
    let held = shell
        .drive(|driver| {
            let result = present::arrive(
                driver.presenter(),
                present::snapshot(SceneId(1), present::rect("held")),
                now,
            );
            owner::scene_effects_at(driver, result, now);
            driver.presenter().holds_recovery()
        })
        .unwrap_or(false);
    assert!(held, "the snapshot's chunks are held");
    rename_started(&mut shell, &visit, ThreadId(4));
    assert!(!shell.escape(kumochi_shell_core::escape::Panel::Open, now));
    assert_eq!(renames_closed(&mut shell), [], "the editor keeps its draft");
    assert!(
        shell
            .drive(|driver| !driver.presenter().holds_recovery())
            .unwrap_or(false),
        "the recovering drawing cleared"
    );
}

/// Esc on a card's question closes it as its Not now does: task 4 keeps working, nothing is sent,
/// the words stay, input returns to Kumo, and a late Send and stop it sends nothing. Only the next
/// Esc stops task 4. Mutation: leave a card's question out of Esc's order.
#[test]
fn esc_declines_a_cards_question_and_stops_only_on_the_next_press() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    let controls = shell.link.record_controls();
    drop(card_told(&mut shell, &visit, Does::Press(3, "21 to 25")));
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    let esc = |shell: &mut Shell| {
        let open = kumochi_shell_core::escape::Panel::Open;
        assert!(!shell.escape(open, Instant::now()));
    };
    esc(&mut shell);
    assert_eq!(
        card_told(&mut shell, &visit, Does::Settle),
        (vec![], Some(None))
    );
    let stops = || {
        std::iter::from_fn(|| controls.try_recv().ok())
            .filter(|control| matches!(control, ControlToBrain::Stop { .. }))
            .collect::<Vec<_>>()
    };
    assert_eq!(stops(), [], "task 4 keeps working");
    assert_eq!(target(&shell), Target::Kumo);
    let late = Does::Confirm(3, "21 to 25");
    assert_eq!(card_told(&mut shell, &visit, late).0, []);
    assert_eq!(typed(&sent), []);
    assert_eq!(card_words(3), "21 to 25", "the words stay");
    esc(&mut shell);
    assert!(matches!(
        stops().as_slice(),
        [ControlToBrain::Stop { run: RunId(4), .. }]
    ));
}

/// A reply custody keeps moves nothing: once a refusal, after the card was typed on, left the
/// task's words as its unsent item, the card says so, keeps the newer edit, and its next press is
/// kept as held without a switch to the task and back. Mutation: lend before custody decides.
#[test]
fn a_reply_custody_keeps_lends_nothing() {
    let (mut shell, visit, sent) = answerable();
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Sent)]
    );
    let typed_on = card_typed(&mut shell, &visit, ThreadId(3), "more");
    assert!(typed_on.is_some(), "the card writes");
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(3)),
        reason: None,
    });
    assert_eq!(card_told(&mut shell, &visit, Does::Settle).0, [unsent()]);
    assert_eq!(card_words(3), "more", "the newer edit stays");
    assert_eq!(target(&shell), Target::Kumo);
    let selected = revision(&shell);
    assert_eq!(
        answer(&mut shell, &visit, 3, "more"),
        [(ThreadId(3), Submission::Refused(Text::TurnUnsentHeld))]
    );
    assert_eq!(revision(&shell), selected, "no switch to the task and back");
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(typed(&sent), [text_submit(1, 3, "21 to 25")]);
}

/// Esc, or the task's delete once the brain confirms it, ends a card's turn the brain hasn't
/// named: the lend goes back to Kumo once, and the delete goes once. A late refusal brings the
/// words home after Esc, never after the delete. Mutation: keep a lend while its card's vetoed turn
/// is owed.
#[test]
fn esc_or_a_delete_ends_an_unnamed_card_turn_and_its_lend() {
    for delete in [false, true] {
        FIELDS.with_borrow_mut(Vec::clear);
        let (mut shell, visit, sent) = answerable();
        let controls = shell.link.record_controls();
        // A drawing shell, whose Esc stops what moves.
        let _ = shell.apply(LinkEvent::ScenesV1 {
            generation: 1,
            scenes: Bounded::default(),
        });
        let before = revision(&shell);
        assert_eq!(
            answer(&mut shell, &visit, 3, "21 to 25"),
            [(ThreadId(3), Submission::Sent)]
        );
        assert_eq!(target(&shell), Target::Task(ThreadId(3)));
        let cancel = if delete {
            NativeEvent::Tasks(visit.clone(), TasksInput::Delete(ThreadId(3)))
        } else {
            NativeEvent::Typing(crate::platform::shell::TypingEvent::Escape(1))
        };
        assert!(shell.native(cancel, Instant::now()).is_none());
        if delete {
            let _ = shell.apply(LinkEvent::ThreadDeleted {
                generation: 1,
                thread: ThreadId(3),
                outcome: kumochi_protocol::message::Deleted::Hidden,
                last_run: None,
            });
        }
        assert_eq!(card_told(&mut shell, &visit, Does::Settle).0, []);
        let _ = shell.apply(LinkEvent::TurnRefused {
            generation: 1,
            turn: 1,
            thread: Some(ThreadId(3)),
            reason: None,
        });
        let refused = (ThreadId(3), Submission::Refused(Text::TurnUnsentKept));
        assert_eq!(
            card_told(&mut shell, &visit, Does::Settle).0,
            Vec::from_iter((!delete).then_some(refused)),
            "delete {delete}"
        );
        assert!(!shell.chat.runs_mut().turn_owed(), "delete {delete}");
        assert_eq!(target(&shell), Target::Kumo, "delete {delete}");
        assert_eq!(
            revision(&shell),
            before + 2,
            "delete {delete}: one switch back"
        );
        assert_eq!(typed(&sent), [text_submit(1, 3, "21 to 25")]);
        let deletes = std::iter::from_fn(|| controls.try_recv().ok())
            .filter(|control| matches!(control, ControlToBrain::DeleteThread { .. }))
            .count();
        assert_eq!(deletes, usize::from(delete));
    }
}

/// A turn the task's box sent and the brain hasn't named holds the task, so its card's reply is
/// kept busy and moves nothing. Mutation: drop custody's hold on a slot with an unnamed claim.
#[test]
fn a_tasks_unnamed_box_turn_keeps_its_cards_reply_busy() {
    let (mut shell, visit, composer, sent) = box_on_task_3();
    let at = box_field(&mut shell, &composer);
    box_press_at(&mut shell, &composer, at, "from the box");
    assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
    let leave = BoxInput::Leave {
        source: Source { edits: 1, ..at },
        words: "".into(),
    };
    let leave = NativeEvent::Compose(composer, compose::Input::Box(leave));
    let _ = shell.native(leave, Instant::now());
    assert_eq!(
        intend(&mut shell, &visit, TasksInput::Open(Open::Overview)),
        Some(Opened::Overview)
    );
    drop(card_field(&mut shell, &visit, ThreadId(3)).expect("the card writes"));
    let selected = revision(&shell);
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Refused(Text::TurnBusy))]
    );
    assert_eq!(revision(&shell), selected);
    assert_eq!(typed(&sent), [text_submit(1, 3, "from the box")]);
}

/// A card's reply made before the pair takes turns waits, lending nothing, and its pair's ready
/// sends it once, lending then. Mutation: lend before custody decides.
#[test]
fn a_card_reply_waiting_for_its_pair_lends_only_as_it_goes() {
    let (mut shell, visit, sent) = answerable();
    let before = revision(&shell);
    registering(&shell, Some(1));
    assert_eq!(answer(&mut shell, &visit, 3, "21 to 25"), []);
    assert_eq!((revision(&shell), target(&shell)), (before, Target::Kumo));
    registering(&shell, None);
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    assert_eq!(
        card_told(&mut shell, &visit, Does::Settle).0,
        [(ThreadId(3), Submission::Sent)]
    );
    assert_eq!(
        (revision(&shell), target(&shell)),
        (before + 1, Target::Task(ThreadId(3)))
    );
    assert_eq!(typed(&sent), [text_submit(1, 3, "21 to 25")]);
}

/// Custody decides a card's reply with the working task read as if the card's task were already
/// the target, so a reply made while input still targets task 4's run asks before stopping it,
/// rather than lending its task only to be refused. Mutation: read the working task beside
/// today's target.
#[test]
fn a_card_reply_reads_the_working_task_beside_its_own_task() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    drop(card_field(&mut shell, &visit, ThreadId(3)).expect("the card writes"));
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(4))));
    let asking = CardQuestion {
        thread: ThreadId(3),
        working: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, Does::Press(3, "21 to 25")),
        (vec![], Some(Some(asking)))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    assert_eq!(typed(&sent), []);
}

pub(super) fn edge(id: u64) -> TaskEdge {
    TaskEdge {
        key: ThreadCursor {
            updated_ms: 5,
            id: ThreadId(id),
            rank_bits: 0,
        },
        revision: 9,
    }
}

pub(super) fn paged(
    shell: &mut Shell,
    request: u32,
    id: u64,
    (previous, next): (Option<TaskEdge>, Option<TaskEdge>),
) {
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::TaskPage {
            request,
            result: TaskResult::Window {
                tasks: vec![task(id, TaskState::Done, wall_ms())],
                previous,
                next,
                totals: TaskTotals::default(),
            },
        },
        bytes: 10,
    });
}

fn offered(shell: &mut Shell) -> Option<Box<Pager>> {
    cards_posted(shell, Instant::now())
        .pop()
        .expect("the overview changed")
        .pager
}

fn turn(shell: &mut Shell, visit: &Visit, pager: &Pager, turn: Turn) {
    let input = TasksInput::Page(Box::new(pager.clone()), turn);
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
    shell.chat_settle(Instant::now());
}

/// The reader's own turn, as its scroll sends it.
fn scrolled(shell: &mut Shell, visit: &Visit, pager: &Pager, turn: Turn) {
    let input = TasksInput::Scrolled(Box::new(pager.clone()), turn);
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
    shell.chat_settle(Instant::now());
}

fn seek(request: u32, seek: TaskSeek) -> DataToBrain {
    DataToBrain::PageRequest {
        request,
        page: PageOf::Tasks { search: None, seek },
    }
}

/// Mutations: let a turn through while its read is out; take a turn offered on an older page;
/// take a press made while typed words wait.
#[test]
fn a_turn_reads_once_and_only_from_the_page_and_visit_it_was_offered_on() {
    let (mut shell, visit, sent) = tasks_shown();
    paged(&mut shell, 1, 4, (None, Some(edge(4))));
    let first = offered(&mut shell).expect("More tasks on the first page");
    assert_eq!(
        (
            first.open,
            first.paging.previous,
            first.paging.next,
            first.loading
        ),
        (Open::Overview, false, true, false)
    );
    turn(&mut shell, &visit, &first, Turn::More);
    assert_eq!(reads(&sent), [seek(2, TaskSeek::After(edge(4)))]);
    let reading = offered(&mut shell).expect("the turns wait");
    assert!(reading.loading);
    turn(&mut shell, &visit, &first, Turn::More);
    turn(&mut shell, &visit, &reading, Turn::More);
    assert_eq!(
        reads(&sent),
        Vec::new(),
        "one read per press until it lands"
    );
    paged(&mut shell, 2, 3, (Some(edge(3)), None));
    let second = offered(&mut shell).expect("Previous tasks on the last page");
    assert_eq!(
        (second.paging.previous, second.paging.next, second.loading),
        (true, false, false)
    );
    turn(&mut shell, &visit, &first, Turn::Previous);
    turn(
        &mut shell,
        &Visit::new(Host::Panel(1)),
        &second,
        Turn::Previous,
    );
    assert_eq!(
        reads(&sent),
        Vec::new(),
        "the first page's control and another visit turn nothing"
    );
    turn(&mut shell, &visit, &second, Turn::Previous);
    assert_eq!(reads(&sent), [seek(3, TaskSeek::Before(edge(3)))]);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::PageFailed { request: 3 },
        bytes: 10,
    });
    let cards = cards_posted(&mut shell, Instant::now())
        .pop()
        .expect("the overview changed");
    let shown: Vec<ThreadId> = cards
        .groups
        .iter()
        .flat_map(|(_, cards)| cards.iter().map(|card| card.id))
        .collect();
    assert_eq!(shown, [ThreadId(3)], "a failed turn keeps the shown page");
    let failed = cards.pager.expect("Retry");
    assert!(failed.paging.retry);
    turn(&mut shell, &visit, &failed, Turn::Retry);
    assert_eq!(reads(&sent), [seek(4, TaskSeek::Before(edge(3)))]);
    paged(&mut shell, 4, 4, (None, Some(edge(4))));
    let last = offered(&mut shell).expect("More tasks on page 4");
    let at = Instant::now();
    let typed = TasksInput::Search("trip".into());
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), typed), at);
    let pressed = TasksInput::Page(last, Turn::More);
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), pressed), at);
    let waiting = cards_posted(&mut shell, at)
        .pop()
        .expect("the overview changed");
    assert_eq!(waiting.pager, None, "no turn while typed words wait");
    assert_eq!(
        reads(&sent),
        [],
        "a press made before the pager went turns nothing"
    );
    drop(cards_posted(&mut shell, at + SEARCH_DELAY));
    assert_eq!(
        reads(&sent),
        [DataToBrain::PageRequest {
            request: 5,
            page: PageOf::Tasks {
                search: Some("trip".into()),
                seek: TaskSeek::First,
            },
        }]
    );
}

/// Mutation: keep a landed turn forever, or reveal it before it lands.
#[test]
fn a_readers_turn_is_revealed_once_its_own_read_lands() {
    let (mut shell, visit, sent) = tasks_shown();
    paged(&mut shell, 1, 4, (None, Some(edge(4))));
    let first = offered(&mut shell).expect("More tasks on the first page");
    scrolled(&mut shell, &visit, &first, Turn::More);
    assert_eq!(reads(&sent), [seek(2, TaskSeek::After(edge(4)))]);
    let out = offered(&mut shell).expect("the turns wait");
    assert_eq!(
        out.turned,
        Some(Turned {
            turn: Turn::More,
            landed: false,
            open: Open::Overview,
        })
    );
    paged(&mut shell, 2, 3, (Some(edge(3)), None));
    let landed = offered(&mut shell).expect("the second page");
    assert_eq!(
        landed.turned,
        Some(Turned {
            turn: Turn::More,
            landed: true,
            open: Open::Overview,
        })
    );
    // A turn from a page that is gone reads nothing, so it records nothing.
    scrolled(&mut shell, &visit, &first, Turn::More);
    assert_eq!(reads(&sent), []);
    // The reveal is spent: the next turn starts with no token of its own yet.
    scrolled(&mut shell, &visit, &landed, Turn::Previous);
    let next = offered(&mut shell).expect("the turns wait");
    assert_eq!(
        next.turned,
        Some(Turned {
            turn: Turn::Previous,
            landed: false,
            open: Open::Overview,
        })
    );
}

/// A turn still out when the tab is left is never revealed on return: neither the away page
/// landing after it nor the return's own read projects it as landed.
#[test]
fn leaving_the_tab_keeps_no_readers_turn_to_reveal() {
    let (mut shell, visit, _sent) = tasks_shown();
    paged(&mut shell, 1, 4, (None, Some(edge(4))));
    let first = offered(&mut shell).expect("More tasks on the first page");
    scrolled(&mut shell, &visit, &first, Turn::More);
    let out = offered(&mut shell).expect("the turns wait");
    assert!(out.turned.is_some());
    let at = Instant::now();
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), TasksInput::Leave), at);
    shell.chat_settle(at);
    let _ = shell.native(
        NativeEvent::Tasks(visit, TasksInput::Enter(String::new())),
        at,
    );
    shell.chat_settle(at);
    // The turn's read lands after the return, at the seek the turn asked for.
    paged(&mut shell, 2, 3, (Some(edge(3)), None));
    paged(&mut shell, 3, 4, (None, Some(edge(4))));
    let landed: Vec<_> = cards_posted(&mut shell, at)
        .into_iter()
        .filter_map(|cards| cards.pager)
        .filter_map(|pager| pager.turned)
        .filter(|turned| turned.landed)
        .collect();
    assert_eq!(landed, [], "a turn left behind is not revealed on return");
}

/// Mutation: reveal a page another read landed, or keep the reader's turn after its read failed.
#[test]
fn a_readers_failed_turn_is_dropped_and_another_pages_landing_reveals_nothing() {
    let (mut shell, visit, sent) = tasks_shown();
    paged(&mut shell, 1, 4, (None, Some(edge(4))));
    let first = offered(&mut shell).expect("More tasks on the first page");
    scrolled(&mut shell, &visit, &first, Turn::More);
    assert_eq!(reads(&sent), [seek(2, TaskSeek::After(edge(4)))]);
    let out = offered(&mut shell).expect("the turns wait");
    assert_eq!(
        out.turned,
        Some(Turned {
            turn: Turn::More,
            landed: false,
            open: Open::Overview,
        })
    );
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::PageFailed { request: 2 },
        bytes: 10,
    });
    let failed = cards_posted(&mut shell, Instant::now())
        .pop()
        .expect("the failure shows")
        .pager
        .expect("Retry");
    assert_eq!(
        failed.turned, None,
        "a failed turn is dropped, not revealed"
    );
    assert!(failed.paging.retry);
    turn(&mut shell, &visit, &failed, Turn::Retry);
    // The retry reads the failed turn's seek: a landing there is still not the reader's turn.
    assert_eq!(reads(&sent), [seek(3, TaskSeek::After(edge(4)))]);
    paged(&mut shell, 3, 4, (None, Some(edge(4))));
    let retried = offered(&mut shell).expect("the retried page");
    assert_eq!(retried.turned, None);
}

/// A confirmed delete retires only a hold for the deleted task: deleting another task leaves a
/// live hold in task 3's box untouched, and deleting task 3 cancels it once. Mutation: retire any
/// hold at a delete.
#[test]
fn a_delete_retires_only_a_hold_for_its_own_task() {
    use kumochi_protocol::message::{ControlToBrain, GestureId};

    use crate::platform::shell::hold::tests::listening;

    const HOLD: GestureId = GestureId(1);
    for (deleted, retired) in [(4, false), (3, true)] {
        let (mut shell, visit, _sent) = stopped_open();
        let now = Instant::now();
        let controls = shell.link.record_controls();
        let _join = listening(&mut shell, HOLD, now);
        while controls.try_recv().is_ok() {}
        let delete = TasksInput::Delete(ThreadId(deleted));
        assert!(
            shell
                .native(NativeEvent::Tasks(visit, delete), now)
                .is_none()
        );
        shell.chat_settle(now);
        let sent: Vec<_> = std::iter::from_fn(|| controls.try_recv().ok()).collect();
        let cancels = (sent.iter())
            .filter(|sent| **sent == ControlToBrain::GestureCancel { gesture: HOLD })
            .count();
        assert_eq!(
            (shell.hold.state.live(HOLD), cancels),
            (!retired, usize::from(retired)),
            "deleting task {deleted}"
        );
    }
}

/// Losing the Tasks host while a hold listens in its task's box retires the hold in that same
/// settle: one cancel, and the hold is over. Mutation: follow the box before the host's loss.
#[test]
fn losing_the_tasks_host_cancels_its_listening_hold_in_the_same_settle() {
    use kumochi_protocol::message::{ControlToBrain, GestureId};

    use crate::platform::shell::hold::tests::listening;

    const HOLD: GestureId = GestureId(1);
    let (mut shell, _visit, _sent) = stopped_open();
    let now = Instant::now();
    let controls = shell.link.record_controls();
    let _join = listening(&mut shell, HOLD, now);
    while controls.try_recv().is_ok() {}
    let lost = kumochi_shell_core::presence::wanted::Front::Other;
    let lost = NativeEvent::Typing(crate::platform::shell::TypingEvent::Deactivated(1, lost));
    let _ = shell.native(lost, now);
    shell.chat_settle(now);
    let cancels = std::iter::from_fn(|| controls.try_recv().ok())
        .filter(|sent| *sent == ControlToBrain::GestureCancel { gesture: HOLD })
        .count();
    assert_eq!((shell.hold.state.live(HOLD), cancels), (false, 1));
}

/// Answers the newest control read on `heard` with `choice`, and settles.
fn answer_read(
    shell: &mut Shell,
    heard: &Receiver<kumochi_protocol::message::ControlToBrain>,
    choice: kumochi_protocol::message::SavedChoice,
) {
    use kumochi_protocol::message::{ChoiceRead, ChoiceRev, ControlToShell};
    let (request, thread) = std::iter::from_fn(|| heard.try_recv().ok())
        .find_map(|sent| match sent {
            kumochi_protocol::message::ControlToBrain::ReadModel { request, thread } => {
                Some((request, thread))
            }
            _ => None,
        })
        .expect("a model read");
    let generation = shell.session.as_ref().expect("connected").generation();
    let reply = ControlToShell::ThreadModelRead {
        request,
        thread,
        result: ChoiceRead::Found {
            choice,
            revision: ChoiceRev(1),
        },
    };
    let _ = shell.apply(LinkEvent::ModelChoice { generation, reply });
    shell.chat_settle(Instant::now());
}

/// Closing the Tasks panel retargets inside the settle, and the request for the chat it
/// returns to goes out in that same settle, not only at the next hold.
/// Mutation: schedule the request before the retarget.
#[test]
fn leaving_the_tasks_panel_schedules_the_chat_request_in_the_same_settle() {
    let (mut shell, visit, _sent, heard) = openable();
    answer_read(
        &mut shell,
        &heard,
        kumochi_protocol::message::SavedChoice::Inherit,
    );
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(3))),
    );
    shell.chat_settle(Instant::now());
    answer_read(
        &mut shell,
        &heard,
        kumochi_protocol::message::SavedChoice::Inherit,
    );
    assert!(
        shell
            .native(
                NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
                Instant::now()
            )
            .is_none()
    );
    shell.chat_settle(Instant::now());
    assert_eq!(shell.chat.runs().target(), Target::Kumo, "the panel left");
    let read = std::iter::from_fn(|| heard.try_recv().ok()).any(|sent| {
        matches!(
            sent,
            kumochi_protocol::message::ControlToBrain::ReadModel { thread, .. }
                if thread == ThreadId(1)
        )
    });
    assert!(read, "the returned chat is read in this settle");
}

/// A finished answer whose task is left and opened again gives way to the saved one, which puts a
/// card drafted during it in its place, whether or not the saved page had landed before. Mutation:
/// don't tell the reopened conversation its answer ended.
#[test]
fn a_reopened_tasks_finished_answer_gives_way_to_the_saved_one() {
    use kumochi_protocol::message::{DraftId, EventId, PageEvent, PageEventKind};
    use kumochi_shell_core::threads::chat::{Notice, RowKey};

    let event = |id, run, kind, text: &str| PageEvent {
        id: EventId(id),
        created_ms: 0,
        run,
        kind,
        text: text.into(),
        cut: false,
        written: false,
    };
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 10,
    };
    let run = RunId(7);
    let said = Some(run);
    let asked = vec![event(1, None, PageEventKind::User, "Make the deck")];
    let saved = vec![
        event(4, said, PageEventKind::AssistantText, "Second."),
        event(
            3,
            said,
            PageEventKind::Issue { draft: DraftId(7) },
            "A title",
        ),
        event(2, said, PageEventKind::AssistantText, "First."),
        asked[0].clone(),
    ];
    for landed in [false, true] {
        let (mut shell, visit, sent, _) = openable();
        let answer = |shell: &mut Shell, events: &[PageEvent]| {
            shell.chat_settle(Instant::now());
            for frame in reads(&sent) {
                if let DataToBrain::PageRequest {
                    request,
                    page: PageOf::Events { thread, .. },
                } = frame
                    && thread == ThreadId(4)
                {
                    let _ = shell.apply(data(DataToShell::Page {
                        request,
                        thread,
                        events: events.to_vec(),
                        next: None,
                    }));
                }
            }
        };
        let open = |shell: &mut Shell, open| {
            let _ = intend(shell, &visit, TasksInput::Open(open));
        };
        open(&mut shell, Open::Task(ThreadId(4)));
        answer(&mut shell, &asked);
        let _ = shell.apply(first_turn_on(4, Phase::Answering));
        let _ = shell.apply(data(DataToShell::AssistantText {
            run,
            delta: "First.Second.".into(),
        }));
        let _ = shell.apply(data(DataToShell::RunEnd { run }));
        let _ = shell.apply(first_turn_on(4, Phase::Done));
        if landed {
            answer(&mut shell, &saved);
        }
        open(&mut shell, Open::Overview);
        open(&mut shell, Open::Task(ThreadId(4)));
        answer(&mut shell, &saved);
        answer(&mut shell, &saved);
        let keys: Vec<RowKey> = shell
            .chat
            .read(|_, rows, _| rows.rows().iter().map(|(key, _)| *key).collect());
        assert_eq!(
            keys[1..],
            [
                RowKey::Event(EventId(1)),
                RowKey::Event(EventId(2)),
                RowKey::Notice(Notice::Issue, Some(EventId(3))),
                RowKey::Event(EventId(4)),
            ],
            "{landed}"
        );
    }
}

/// Drops Kumo on an app as the seat `revision`, off any other, and finds its name to be `app`.
fn drop_kumo(shell: &mut Shell, revision: u64, app: Option<&str>) {
    use crate::platform::shell::pointer::PullInput;
    use crate::platform::shell::{pull, seat::Perched};
    use kumochi_shell_core::presence::geometry::{Position, peek::Visibility};

    let now = Instant::now();
    let peek = crate::platform::shell::DockGeometry::new(
        Position::Center,
        [0, 0, 800, 600],
        1.0,
        Some(Visibility::Open),
    );
    shell.native(NativeEvent::Perched(None), now);
    shell.pulls = pull::KumoPull::enabled();
    shell.pulls.placed(peek, now);
    assert!(
        shell
            .pulls
            .grab(revision, pull::Origin::Dock, [400, 60], now)
    );
    let body = kumochi_shell_core::presence::kumo::Body {
        floor: [300.0, 200.0],
        width: 32.0,
    };
    let landed = PullInput::Landed(Perched { revision, body });
    shell.native(NativeEvent::Pull(revision, landed), now);
    if let Some(app) = app {
        let app = kumochi_protocol::message::AppName::new(app).expect("a name");
        shell.native(NativeEvent::KumoApp(revision, app), now);
    }
    owed(shell);
}

/// Mutations: open Kumo's chat; link before the panel is asked for; keep an older app's link; let one
/// drop start two tasks.
#[test]
fn a_double_tap_while_kumo_sits_on_an_app_opens_a_new_task_linked_to_it_once() {
    let (mut shell, visit, _sent) = shown_on(LinkHandle::recording());
    let now = Instant::now();
    let tap = |shell: &mut Shell| {
        let keys = NativeEvent::Keys {
            stamp: 1,
            effect: KeyEffect::OpenInput,
        };
        assert!(shell.native(keys, now).is_none());
        owed(shell)
    };
    let close = |shell: &mut Shell, visit: &Visit, opening| {
        shell.native(NativeEvent::Tasks(visit.clone(), TasksInput::Leave), now);
        shell.native(NativeEvent::Typing(TypingEvent::Escape(opening)), now);
        shell.chat_settle(now);
        owed(shell);
    };
    let arrive = |shell: &mut Shell, opening| {
        active(shell, opening);
        let visit = Visit::new(Host::Panel(opening));
        let enter = TasksInput::Enter(String::new());
        shell.native(NativeEvent::Tasks(visit.clone(), enter), now);
        shell.native(
            NativeEvent::Chat(visit.clone(), crate::platform::shell::chat::Input::Enter),
            now,
        );
        shell.chat_settle(now);
        let shown = shell.composer_for_tests().expect("the box shows");
        assert!(matches!(shown.slot, Some((SlotKey::New(_), _))));
        (visit, shown.app.map(String::from))
    };
    close(&mut shell, &visit, 1);

    drop_kumo(&mut shell, 4, Some("Notes"));
    shell.native(NativeEvent::Fullscreen(Primary::Fullscreen), now);
    assert_eq!(tap(&mut shell), Vec::<String>::new(), "nothing opens");
    shell.native(NativeEvent::Fullscreen(Primary::Clear), now);
    owed(&mut shell);
    assert_eq!(
        tap(&mut shell),
        ["Task { opening: 2, position: Center, shortcut: None }"]
    );
    let (visit, app) = arrive(&mut shell, 2);
    assert_eq!(app.as_deref(), Some("Notes"));
    close(&mut shell, &visit, 2);
    assert_eq!(tap(&mut shell), ["Open { opening: 3, position: Center }"]);
    shell.native(NativeEvent::Typing(TypingEvent::Escape(3)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Refused(3)), now);

    drop_kumo(&mut shell, 9, None);
    assert_eq!(
        tap(&mut shell),
        ["Task { opening: 4, position: Center, shortcut: None }"]
    );
    assert_eq!(arrive(&mut shell, 4).1, None, "no name, and not Notes");
}

/// Run 5 answers turn 1 on `thread` and asks to move input `to` another.
fn asks_to_go(shell: &mut Shell, thread: u64, to: u64) {
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(thread),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    let _ = shell.apply(LinkEvent::Focus {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(to),
    });
}

fn lands(shell: &Shell) -> Vec<Landing> {
    (shell.owed.iter())
        .filter_map(|owed| match owed {
            Owed::Next(Next::Land(landing)) => Some(*landing),
            _ => None,
        })
        .collect()
}

/// Kumo's chat shown in panel 1, with its box asked "take me to task 3" as turn 1.
fn asked_in_chat() -> (
    Shell,
    Receiver<DataToBrain>,
    Receiver<kumochi_protocol::message::ControlToBrain>,
) {
    let (mut shell, visit, sent, heard) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Leave);
    shell.native(NativeEvent::Tab(Host::Panel(1), Tab::Chat), Instant::now());
    let chat = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(chat.clone(), chat::Input::Enter),
        Instant::now(),
    );
    let at = box_field(&mut shell, &chat);
    box_press_at(&mut shell, &chat, at, "take me to task 3");
    assert_eq!(typed(&sent).len(), 1);
    leave_box(&mut shell, &chat, Source { edits: 2, ..at }, "");
    (shell, sent, heard)
}

/// Mutation: ignore the brain's `Focus`, move input without showing where, or carry the draft.
#[test]
fn a_typed_request_to_go_to_a_task_opens_it_and_leaves_the_draft_behind() {
    let (mut shell, sent, _heard) = asked_in_chat();
    let chat = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(chat.clone(), chat::Input::Enter),
        Instant::now(),
    );
    let (at, _) = box_took(&mut shell, &chat);
    asks_to_go(&mut shell, 1, 3);
    assert_eq!(lands(&shell), [Landing::Task]);
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));

    leave_box(
        &mut shell,
        &chat,
        Source { edits: 1, ..at },
        "half a thought",
    );
    let tasks = Visit::new(Host::Panel(1));
    assert_eq!(
        intend(&mut shell, &tasks, TasksInput::Enter(String::new())),
        Some(Opened::Task {
            id: ThreadId(3),
            title: "task 3".into(),
            group: Some(Group::NeedsYou),
            stopped: None,
            app: None,
        })
    );
    let _ = shell.native(
        NativeEvent::Chat(chat.clone(), chat::Input::Enter),
        Instant::now(),
    );
    shell.enter_shown_pane(&chat);
    let (at, words) = box_took(&mut shell, &chat);
    assert_eq!(words, "", "the draft stays in Kumo's chat");
    box_press_at(&mut shell, &chat, at, "for the task");
    assert!(matches!(
        typed(&sent).as_slice(),
        [DataToBrain::TextSubmit {
            thread: Some(ThreadId(3)),
            ..
        }]
    ));

    let _ = intend(&mut shell, &tasks, TasksInput::Leave);
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(box_took(&mut shell, &chat).1, "half a thought");
}

/// Mutation: land on Tasks whatever the run asked for.
#[test]
fn a_request_to_go_back_to_kumo_from_a_task_opens_chat() {
    let (mut shell, _visit, composer, _sent) = box_on_task_3();
    box_press(&mut shell, &composer, "back to Kumo");
    asks_to_go(&mut shell, 3, 1);
    assert_eq!(lands(&shell), [Landing::Tab(Tab::Chat)]);
    assert_eq!(target(&shell), Target::Kumo);
}

/// Mutation: hear no tab change, or count the opening of a host as one.
#[test]
fn a_tab_changed_since_the_request_keeps_input_where_it_is() {
    let (mut shell, _sent, _heard) = asked_in_chat();
    shell.native(
        NativeEvent::Tab(Host::Panel(1), Tab::Settings),
        Instant::now(),
    );
    asks_to_go(&mut shell, 1, 3);
    assert_eq!(lands(&shell), []);
    assert_eq!(target(&shell), Target::Kumo);

    let (mut shell, _sent, _heard) = asked_in_chat();
    shell.native(NativeEvent::Tab(Host::Panel(1), Tab::Chat), Instant::now());
    asks_to_go(&mut shell, 1, 3);
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
}

/// With no host open nothing opens, the next opening lands on the task, and one that shows
/// another tab instead addresses Kumo. Mutation: open Chat, or leave Chat's box on the task.
#[test]
fn input_moved_with_nothing_open_waits_on_the_task_for_the_next_opening() {
    let now = Instant::now();
    for tab in [Tab::Tasks, Tab::Settings] {
        let (mut shell, _sent, _heard) = asked_in_chat();
        let left = TypingEvent::Deactivated(1, Front::Other);
        shell.native(NativeEvent::Typing(left), now);
        shell.chat_settle(now);
        asks_to_go(&mut shell, 1, 3);
        assert_eq!(target(&shell), Target::Task(ThreadId(3)));
        assert!(shell.panel().is_none(), "nothing opens");
        owed(&mut shell);
        let keys = NativeEvent::Keys {
            stamp: 1,
            effect: KeyEffect::OpenInput,
        };
        assert!(shell.native(keys, now).is_none());
        assert_eq!(
            owed(&mut shell),
            ["Task { opening: 2, position: Center, shortcut: None }"]
        );
        active(&mut shell, 2);
        shell.native(NativeEvent::Tab(Host::Panel(2), tab), now);
        let stays = tab == Tab::Tasks;
        let to = if stays {
            Target::Task(ThreadId(3))
        } else {
            Target::Kumo
        };
        assert_eq!(target(&shell), to, "{tab:?}");
    }
}
