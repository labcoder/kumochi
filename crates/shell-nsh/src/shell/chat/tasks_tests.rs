//! The Tasks tab's reads through the pump: Browse lists tasks only while a tab shows them.

use kumochi_protocol::message::{
    DataToBrain, DockPosition, PageOf, TaskCounts, ThreadKind, ThreadRow,
};
use kumochi_shell_core::tasks::{Group, List, Open, Pending, Sleeping};

use kumochi_protocol::message::{RunOrigin, ScreenChoice};
use kumochi_shell_core::presence::typing::{Admission, Submission};
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::Text;

use super::*;
use crate::platform::shell::chat::compose::{self, Told};
use crate::platform::shell::chat::tasks::{
    Card, CardLine, Cards, Draft, Opened, SEARCH_DELAY, Stopped, StoppedBy, answered_early,
};
use crate::platform::shell::chat::{self, Host, TasksInput, Visit};

pub(super) fn reads(sent: &Receiver<DataToBrain>) -> Vec<DataToBrain> {
    std::iter::from_fn(|| sent.try_recv().ok()).collect()
}

pub(super) fn list(request: u32) -> DataToBrain {
    DataToBrain::PageRequest {
        request,
        page: PageOf::Threads {
            search: None,
            after: None,
        },
    }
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
        message: DataToShell::ThreadList {
            request: 1,
            threads: vec![ThreadRow {
                id: ThreadId(2),
                title: "A task".into(),
                updated_ms: 5,
                kind: ThreadKind::Thread,
                choice: None,
                task: None,
                last_line: String::new(),
            }],
            next: None,
        },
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
        message: DataToShell::ThreadList {
            request: 2,
            threads: Vec::new(),
            next: None,
        },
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
        message: DataToShell::ThreadList {
            request: 2,
            threads: Vec::new(),
            next: None,
        },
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
        message: DataToShell::ThreadList {
            request,
            threads,
            next: None,
        },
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
            page: PageOf::Threads {
                search: Some("lisbon".into()),
                after: None,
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
        open: Opened::Task {
            id: ThreadId(2),
            title: MARK.into(),
            group: Some(Group::NeedsYou),
            stopped: None,
        },
        ..Cards::default()
    };
    let answered = Told::Answered {
        sent: MARK.into(),
        submission: Submission::Sent,
        to: Target::Task(ThreadId(2)),
    };
    let answer = TasksInput::Answer {
        thread: ThreadId(2),
        draft: Draft::default(),
        words: MARK.into(),
    };
    let shown = [
        format!("{answer:?}"),
        format!("{:?}", Next::Tasks(cards)),
        format!("{:?}", TasksInput::Search(MARK.into())),
        format!("{:?}", TasksInput::Enter(MARK.into())),
        format!(
            "{:?}",
            Next::Answered(ThreadId(2), Draft::default(), answered)
        ),
        format!(
            "{:?}",
            Next::Answered(
                ThreadId(2),
                Draft::default(),
                Told::Restore {
                    words: MARK.into(),
                    to: Target::Task(ThreadId(2)),
                }
            )
        ),
        format!(
            "{:?}",
            NativeEvent::Tasks(Visit::new(Host::Panel(1)), answer)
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

/// A card's reply of `words` to `thread`, and what the pump answered the card.
fn answer(
    shell: &mut Shell,
    visit: &Visit,
    thread: u64,
    words: &str,
) -> Vec<(ThreadId, Submission)> {
    let input = TasksInput::Answer {
        thread: ThreadId(thread),
        draft: Draft::default(),
        words: words.into(),
    };
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
    shell.chat_settle(Instant::now());
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Answered(thread, _, Told::Answered { submission, .. })) => {
                Some((thread, submission))
            }
            _ => None,
        })
        .collect()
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
    });
    shell.chat_settle(Instant::now());
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(
        answer(&mut shell, &visit, 3, "  "),
        [(ThreadId(3), Submission::Blank)]
    );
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

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let words = "  keep café  ";
    let state = crate::platform::tasks_view::TasksState::with_reply(ThreadId(3), words);
    let mut post = |next| {
        if let Next::Answered(thread, draft, told) = next {
            state.answered(thread, &draft, told);
        }
    };
    let input = state.answer(ThreadId(3), state.reply.get_untracked());
    let _ = shell.native(NativeEvent::Tasks(visit, input), Instant::now());
    settle(&mut shell, &mut |_| {}, &mut post);
    assert_eq!(
        typed(&sent),
        [text_submit(1, 4, "first"), text_submit(2, 3, words)]
    );
    for event in [
        first_turn_on(4, Phase::Thinking),
        LinkEvent::TurnRefused {
            generation: 1,
            turn: 2,
            thread: Some(ThreadId(3)),
        },
    ] {
        let _ = shell.apply(event);
        settle(&mut shell, &mut |_| {}, &mut post);
    }
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(typed(&sent), []);
    assert_eq!(state.reply.get_untracked(), words);
}

#[test]
fn two_posted_replies_to_one_draft_send_once_even_if_the_run_finishes_between_them() {
    let (shell, visit, sent) = answerable();
    let (native, natives) = async_channel::unbounded();
    let (link, links) = async_channel::unbounded();
    let reply = reply_to_3("21 to 25");
    for input in [reply.clone(), reply] {
        native
            .try_send(NativeEvent::Tasks(visit.clone(), input))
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
            if matches!(next, Next::Answered(..)) && native.len() == 1 {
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

mod draft {
    use super::*;
    use crate::platform::surface_view::ViewState;
    use kumochi_shell_core::presence::wanted::Tab;
    use nsh_core::element::Runtime;

    const CARD: ThreadId = ThreadId(3);
    const WORDS: &str = "  keep café  ";

    fn turns(sent: &Receiver<DataToBrain>) -> Vec<DataToBrain> {
        reads(sent)
            .into_iter()
            .filter(|frame| !matches!(frame, DataToBrain::PageRequest { .. }))
            .collect()
    }

    fn writes(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
        controls(heard)
            .into_iter()
            .filter(|frame| !matches!(frame, ControlToBrain::ReadModel { .. }))
            .collect()
    }

    fn draft() -> ViewState {
        let view = ViewState::new();
        view.edit(view.claim(), "composer");
        let _ = view.selected(Tab::Tasks);
        view.tasks().reopen_reply(CARD);
        view.tasks().edit_reply(WORDS);
        view
    }

    fn deliver(shell: &mut Shell, view: ViewState) -> usize {
        let mut restores = 0;
        settle(shell, &mut |_| {}, &mut |next| match next {
            Next::Tasks(cards) => view.show_tasks(cards),
            Next::Answered(thread, draft, told) => {
                restores += usize::from(matches!(told, Told::Restore { .. }));
                view.answered(thread, &draft, told);
            }
            Next::Compose(_) => panic!("a card response reached the composer"),
            _ => {}
        });
        assert_eq!(view.draft.get_untracked(), "composer");
        restores
    }

    fn send(shell: &mut Shell, visit: &Visit, view: ViewState) -> TasksInput {
        let card = view.tasks();
        assert_eq!(card.answering.get_untracked(), Some(CARD));
        let input = card.answer(CARD, card.reply.get_untracked());
        let event = NativeEvent::Tasks(visit.clone(), input.clone());
        assert!(shell.native(event, Instant::now()).is_none());
        assert!(shell.owed.iter().any(|owed| matches!(
            owed,
            Owed::Next(Next::Answered(CARD, _, Told::Answered {
                sent,
                submission: Submission::Sent,
                to: Target::Task(CARD),
            })) if *sent == card.reply.get_untracked()
        )));
        deliver(shell, view);
        assert_eq!(card.reply.get_untracked(), "");
        assert_eq!(card.answering.get_untracked(), None);
        assert_eq!(card.notice.get_untracked(), None);
        assert_eq!(target(shell), Target::Task(CARD));
        input
    }

    fn finish(shell: &mut Shell, view: ViewState) {
        for phase in [Phase::Thinking, Phase::Answering, Phase::Done] {
            let _ = shell.apply(first_turn_on(3, phase));
            deliver(shell, view);
        }
        assert_eq!(target(shell), Target::Kumo);
    }

    fn refusal(generation: u64, turn: u32, thread: ThreadId) -> LinkEvent {
        LinkEvent::TurnRefused {
            generation,
            turn,
            thread: Some(thread),
        }
    }

    #[test]
    fn a_refused_card_turn_stays_discarded_after_escape_or_delete() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        for deleting in [false, true] {
            let (mut shell, visit, sent, heard) = openable();
            let view = draft();
            let _ = shell.apply(LinkEvent::ScenesV1 {
                generation: 1,
                scenes: Bounded::default(),
            });
            send(&mut shell, &visit, view);
            assert_eq!(turns(&sent), [text_submit(1, 3, WORDS)]);
            let cancel = if deleting {
                NativeEvent::Tasks(visit, TasksInput::Delete(CARD))
            } else {
                NativeEvent::Typing(TypingEvent::Escape(1))
            };
            assert!(shell.native(cancel, Instant::now()).is_none());
            deliver(&mut shell, view);
            if deleting {
                assert_eq!(
                    view.tasks().cards.get_untracked().pending(CARD),
                    Pending::Deleting
                );
                assert!(matches!(
                    writes(&heard).as_slice(),
                    [ControlToBrain::DeleteThread {
                        thread: CARD,
                        resend: false,
                        ..
                    }]
                ));
            } else {
                assert!(
                    !shell.chat.runs_mut().working(),
                    "Escape cancelled the unnamed turn"
                );
                assert_eq!(writes(&heard), []);
            }

            let _ = shell.apply(refusal(1, 1, CARD));
            assert_eq!(deliver(&mut shell, view), 0);
            assert_eq!(target(&shell), Target::Kumo);
            assert!(!shell.chat.runs_mut().turn_owed());
            assert_eq!(turns(&sent), []);
            assert_eq!(writes(&heard), []);
            let card = view.tasks();
            assert_eq!(
                card.reply.get_untracked(),
                "",
                "the refused turn was discarded"
            );
            assert_eq!(card.answering.get_untracked(), None);
            assert_eq!(card.notice.get_untracked(), None);
        }
    }

    #[test]
    fn a_refused_confirmed_replacement_returns_only_to_its_card() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (mut shell, visit, sent) = answerable_over_task_4();
        let heard = shell.link.record_controls();
        let view = draft();
        let card = view.tasks();
        let answer = card.answer(CARD, card.reply.get_untracked());
        assert!(
            shell
                .native(NativeEvent::Tasks(visit.clone(), answer), Instant::now())
                .is_none()
        );
        deliver(&mut shell, view);
        assert_eq!(
            card.cards.get_untracked().asking,
            Some((
                CARD,
                compose::Asking {
                    task: Some("task 4".into())
                }
            ))
        );
        assert_eq!(turns(&sent), []);
        let confirmed = TasksInput::Replace {
            thread: CARD,
            words: card.reply.get_untracked(),
        };
        assert!(
            shell
                .native(NativeEvent::Tasks(visit, confirmed), Instant::now())
                .is_none()
        );
        deliver(&mut shell, view);
        assert_eq!(card.reply.get_untracked(), "");
        assert_eq!(card.answering.get_untracked(), None);
        assert_eq!(
            turns(&sent),
            [DataToBrain::ReplaceTask {
                turn: 1,
                target: Some(CARD),
                working: kumochi_protocol::message::WorkingTask {
                    thread: ThreadId(4),
                    run: RunId(4)
                },
                text: WORDS.into(),
            }]
        );
        let _ = shell.apply(refusal(1, 1, CARD));
        assert_eq!(deliver(&mut shell, view), 1);
        assert_eq!(card.reply.get_untracked(), WORDS);
        assert_eq!(card.answering.get_untracked(), Some(CARD));
        assert_eq!(card.notice.get_untracked(), Some(Text::TurnNotSent));
        assert_eq!(target(&shell), Target::Kumo);
        assert!(!shell.chat.runs_mut().turn_owed());
        let _ = shell.apply(refusal(1, 1, CARD));
        assert_eq!(deliver(&mut shell, view), 0);
        assert_eq!(turns(&sent), []);
        assert_eq!(writes(&heard), []);
    }

    #[test]
    fn a_new_draft_can_send_the_same_words_once_after_completion() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (mut shell, visit, sent, heard) = openable();
        let view = draft();
        send(&mut shell, &visit, view);
        assert_eq!(turns(&sent), [text_submit(1, 3, WORDS)]);
        finish(&mut shell, view);
        view.tasks().reopen_reply(CARD);
        view.tasks().edit_reply(WORDS);
        assert_eq!(turns(&sent), []);
        send(&mut shell, &visit, view);
        assert_eq!(turns(&sent), [text_submit(2, 3, WORDS)]);
        assert_eq!(writes(&heard), []);
    }

    #[test]
    fn only_a_fresh_press_can_retry_the_restored_reply() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (mut shell, visit, sent, heard) = openable();
        let view = draft();
        let old = send(&mut shell, &visit, view);
        assert_eq!(turns(&sent), [text_submit(1, 3, WORDS)]);
        let _ = shell.apply(refusal(1, 1, CARD));
        assert_eq!(deliver(&mut shell, view), 1);
        assert_eq!(target(&shell), Target::Kumo);
        assert_eq!(turns(&sent), []);
        let card = view.tasks();
        assert_eq!(card.reply.get_untracked(), WORDS);
        assert_eq!(card.answering.get_untracked(), Some(CARD));
        assert_eq!(card.notice.get_untracked(), Some(Text::TurnNotSent));
        let _ = shell.native(NativeEvent::Tasks(visit.clone(), old), Instant::now());
        assert_eq!(deliver(&mut shell, view), 0);
        assert_eq!(turns(&sent), []);
        assert_eq!(target(&shell), Target::Kumo);
        assert_eq!(card.reply.get_untracked(), WORDS);
        assert_eq!(card.answering.get_untracked(), Some(CARD));
        assert_eq!(card.notice.get_untracked(), Some(Text::TurnNotSent));
        send(&mut shell, &visit, view);
        assert_eq!(turns(&sent), [text_submit(2, 3, WORDS)]);
        assert_eq!(writes(&heard), []);
    }

    #[test]
    fn a_spent_callback_cannot_take_a_new_draft_even_when_the_words_match() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (mut shell, visit, sent, heard) = openable();
        let view = draft();
        let old = send(&mut shell, &visit, view);
        assert_eq!(turns(&sent), [text_submit(1, 3, WORDS)]);
        finish(&mut shell, view);
        let card = view.tasks();
        card.reopen_reply(CARD);
        card.edit_reply("another draft");
        card.edit_reply(WORDS);
        let _ = shell.native(NativeEvent::Tasks(visit, old), Instant::now());
        deliver(&mut shell, view);
        assert_eq!(card.reply.get_untracked(), WORDS);
        assert_eq!(card.answering.get_untracked(), Some(CARD));
        assert_eq!(card.notice.get_untracked(), None);
        assert_eq!(target(&shell), Target::Kumo);
        assert_eq!(turns(&sent), []);
        assert_eq!(writes(&heard), []);
    }

    #[test]
    fn an_old_refusal_cannot_mark_or_refill_a_reedited_card() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        for newer in [WORDS, ""] {
            let (mut shell, visit, sent, heard) = openable();
            let view = draft();
            send(&mut shell, &visit, view);
            let card = view.tasks();
            card.reopen_reply(CARD);
            card.edit_reply("edited");
            card.edit_reply(newer);
            let _ = shell.apply(refusal(1, 1, CARD));
            deliver(&mut shell, view);
            assert_eq!(card.answering.get_untracked(), Some(CARD));
            assert_eq!(card.reply.get_untracked(), newer);
            assert_eq!(card.notice.get_untracked(), None);
            assert_eq!(target(&shell), Target::Kumo);
            assert_eq!(turns(&sent), [text_submit(1, 3, WORDS)]);
            assert_eq!(writes(&heard), []);
        }
    }

    #[test]
    fn a_refusal_cannot_overwrite_an_edit_or_release_its_later_turn() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (mut shell, visit, sent, heard) = openable();
        let view = draft();
        send(&mut shell, &visit, view);
        assert_eq!(turns(&sent), [text_submit(1, 3, WORDS)]);
        let card = view.tasks();
        card.reopen_reply(CARD);
        card.edit_reply("new words");
        let _ = shell.apply(refusal(1, 1, CARD));
        deliver(&mut shell, view);
        assert_eq!(card.reply.get_untracked(), "new words");
        assert_eq!(card.notice.get_untracked(), None);
        assert_eq!(target(&shell), Target::Kumo);
        send(&mut shell, &visit, view);
        assert_eq!(turns(&sent), [text_submit(2, 3, "new words")]);
        for event in [
            refusal(1, 1, CARD),
            refusal(1, 2, ThreadId(4)),
            refusal(2, 2, CARD),
        ] {
            let _ = shell.apply(event);
            assert_eq!(deliver(&mut shell, view), 0);
            assert_eq!(target(&shell), Target::Task(CARD));
            assert!(shell.chat.runs_mut().turn_owed());
            assert_eq!(card.reply.get_untracked(), "");
            assert_eq!(card.notice.get_untracked(), None);
        }
        let _ = shell.apply(refusal(1, 2, CARD));
        assert_eq!(deliver(&mut shell, view), 1);
        assert_eq!(card.reply.get_untracked(), "new words");
        assert_eq!(card.answering.get_untracked(), Some(CARD));
        assert_eq!(card.notice.get_untracked(), Some(Text::TurnNotSent));
        assert_eq!(target(&shell), Target::Kumo);
        assert!(!shell.chat.runs_mut().turn_owed());
        assert_eq!(turns(&sent), []);
        assert_eq!(writes(&heard), []);
    }
}

fn revision(shell: &Shell) -> u64 {
    shell.chat.runs_mut().revision()
}

#[test]
fn a_blank_reply_never_moves_the_target() {
    let (mut shell, visit, sent) = answerable();
    let before = revision(&shell);
    assert_eq!(
        answer(&mut shell, &visit, 3, "  "),
        [(ThreadId(3), Submission::Blank)]
    );
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(revision(&shell), before, "no switch to the task and back");
}

#[test]
fn a_reply_the_pair_cant_take_is_answered_before_its_task_is_selected() {
    let early = |admission| answered_early(admission, "21 to 25");
    assert_eq!(early(Admission::Ignore), Some(Submission::Blank));
    assert_eq!(
        early(Admission::Wait),
        Some(Submission::Refused(Text::TurnBusy))
    );
    assert_eq!(
        early(Admission::Refused(Text::TurnOffline)),
        Some(Submission::Refused(Text::TurnOffline))
    );
    assert_eq!(
        early(Admission::Proceed),
        None,
        "only this selects the task"
    );
    assert_eq!(
        answered_early(Admission::Proceed, " "),
        Some(Submission::Blank)
    );
}

/// The card whose reply asks the one-task question, with what it asks.
type Question = Option<(ThreadId, compose::Asking)>;

/// What the pump told card replies after `input`, and the question the overview, if posted again,
/// shows.
fn card_told(
    shell: &mut Shell,
    visit: &Visit,
    input: TasksInput,
) -> (Vec<(ThreadId, Submission)>, Option<Question>) {
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
    shell.chat_settle(Instant::now());
    let mut asking = None;
    let told = shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Answered(thread, _, Told::Answered { submission, .. })) => {
                Some((thread, submission))
            }
            Owed::Next(Next::Tasks(cards)) => {
                asking = Some(cards.asking);
                None
            }
            _ => None,
        })
        .collect();
    (told, asking)
}

/// Task 3's and task 5's cards while task 4's run 4 works.
fn answerable_over_task_4() -> (Shell, Visit, Receiver<DataToBrain>) {
    let (mut shell, visit, sent) = tasks_shown();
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
    (shell, visit, sent)
}

fn reply_to_3(words: &str) -> TasksInput {
    TasksInput::Answer {
        thread: ThreadId(3),
        draft: Draft::default(),
        words: words.into(),
    }
}

impl Shell {
    pub(crate) fn card_panel() -> (Self, Receiver<DataToBrain>, Receiver<ControlToBrain>) {
        let (mut shell, _, sent) = answerable_over_task_4();
        let controls = shell.link.record_controls();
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
    let asking = compose::Asking {
        task: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, reply_to_3("21 to 25")),
        (vec![], Some(Some((ThreadId(3), asking))))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    assert_eq!(
        card_told(&mut shell, &visit, TasksInput::NotNow(ThreadId(3))),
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
    let asking = || compose::Asking {
        task: Some("task 4".into()),
    };
    drop(card_told(&mut shell, &visit, reply_to_3("21 to 25")));
    let reply_to_5 = TasksInput::Answer {
        thread: ThreadId(5),
        draft: Draft::default(),
        words: "yes".into(),
    };
    assert_eq!(
        card_told(&mut shell, &visit, reply_to_5),
        (vec![], Some(Some((ThreadId(5), asking()))))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(5)));
    assert_eq!(
        card_told(&mut shell, &visit, TasksInput::NotNow(ThreadId(3))),
        (vec![], None),
        "card 3's closing leaves card 5's question"
    );
    assert_eq!(
        card_told(&mut shell, &visit, TasksInput::NotNow(ThreadId(5))),
        (vec![], Some(None))
    );
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
}

/// Send and stop it spends the card's question once: the reply as it reads now replaces the
/// working task and answers the card, and a second press sends nothing. Mutation: tell the card
/// Sent whatever the replacement answered.
#[test]
fn a_cards_send_and_stop_it_replaces_the_working_task_once() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    drop(card_told(&mut shell, &visit, reply_to_3("21 to 25")));
    let replace = || TasksInput::Replace {
        thread: ThreadId(3),
        words: "21 to 26".into(),
    };
    assert_eq!(
        card_told(&mut shell, &visit, replace()),
        (
            vec![(ThreadId(3), Submission::Refused(Text::TurnBusy))],
            Some(None)
        ),
        "consent was given to other words"
    );
    drop(card_told(&mut shell, &visit, reply_to_3("21 to 26")));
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

/// A card's question closes once the task it would stop no longer works, input returns to Kumo,
/// and the reply then goes as any other. Mutation: keep a question that no longer stands.
#[test]
fn a_cards_question_closes_once_the_working_task_ends() {
    let (mut shell, visit, sent) = answerable_over_task_4();
    let asking = compose::Asking {
        task: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, reply_to_3("21 to 25")),
        (vec![], Some(Some((ThreadId(3), asking))))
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
    let replace = TasksInput::Replace {
        thread: ThreadId(3),
        words: "21 to 25".into(),
    };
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

#[test]
fn only_a_needs_you_card_on_the_shown_tab_answers_in_place() {
    let (mut shell, visit, sent) = answerable();
    assert_eq!(
        answer(&mut shell, &visit, 4, "more"),
        [],
        "a Done card has no reply field"
    );
    let stale = Visit::new(Host::Panel(1));
    assert_eq!(answer(&mut shell, &stale, 3, "more"), []);
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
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
    let hello = compose::Input::Send("hello".into());
    let _ = shell.native(NativeEvent::Compose(kumo, hello), Instant::now());
    shell.chat_settle(Instant::now());
    let told: Vec<_> = shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Compose(Told::Answered { submission, .. })) => Some(submission),
            _ => None,
        })
        .collect();
    assert_eq!(told, [busy]);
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
    assert_eq!(reads(&sent), [list(2)], "the visit reads the list it shows");
    listed(&mut shell, 2, vec![task(2, TaskState::Done, wall_ms())]);
    let _ = cards_posted(&mut shell, at + SEARCH_DELAY);
    assert_eq!(
        reads(&sent),
        [DataToBrain::PageRequest {
            request: 3,
            page: PageOf::Threads {
                search: Some("lisbon".into()),
                after: None,
            },
        }]
    );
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
    assert_eq!(acknowledged(&heard), [], "the cached row predates it");
    let request = reads(&sent)
        .into_iter()
        .find_map(|frame| match frame {
            DataToBrain::PageRequest {
                request,
                page: PageOf::Threads { .. },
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
    let open = NativeEvent::Tasks(visit.clone(), TasksInput::Open(Open::Task(task)));
    let reply = NativeEvent::Tasks(visit.clone(), reply_to_3(words));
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

    let _ = shell.native(reply, Instant::now());
    let mut answered = false;
    settle(&mut shell, &mut |_| {}, &mut |next| {
        answered |= matches!(next, Next::Answered(..));
    });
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
        let (mut shell, visit, sent, _) = openable();
        let _ = intend(&mut shell, &visit, TasksInput::Open(open));
        assert_eq!(shell.chat.runs().thread(), thread);
        let selected = revision(&shell);
        assert_eq!(answer(&mut shell, &visit, 3, "old reply"), []);
        assert_eq!(revision(&shell), selected);
        assert_eq!(typed(&sent), []);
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
    let question = compose::Asking {
        task: Some("task 4".into()),
    };
    assert_eq!(
        card_told(&mut shell, &visit, reply_to_3("21 to 25")),
        (vec![], Some(Some((ThreadId(3), question))))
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
        card_told(&mut shell, &visit, TasksInput::NotNow(ThreadId(3))),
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
    drop(card_told(&mut shell, &visit, reply_to_3("21 to 25")));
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
        assert_eq!(card_told(&mut shell, &visit, late), (vec![], None));
        assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    }
    assert_eq!(
        card_told(&mut shell, &visit, entered(&composer, current)),
        (vec![], Some(None))
    );
    assert_eq!(target(&shell), Target::Task(ThreadId(5)));
    assert_eq!(revision(&shell), selected + 1, "one switch, to the detail");
    let replace = TasksInput::Replace {
        thread: ThreadId(3),
        words: "21 to 25".into(),
    };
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
    shell.enter_shown_pane(&visit);
    let _ = shell.native(
        NativeEvent::Compose(visit, compose::Input::Send(words.into())),
        Instant::now(),
    );
}

fn hold_phase(thread: ThreadId, phase: Phase) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread,
        phase,
        error: None,
        origin: None,
    }
}

fn assert_next_to_task(sent: &Receiver<DataToBrain>) {
    assert_eq!(
        typed(sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(3)),
            text: "next".into(),
        }]
    );
}

#[test]
fn opening_a_task_retires_the_thinking_hold_before_the_next_enter() {
    let (mut shell, visit, sent, heard) = openable();
    hold_tests::thinking_hold(&mut shell, &heard, ThreadId(1));
    let input = TasksInput::Open(Open::Task(ThreadId(3)));
    let _ = shell.native(NativeEvent::Tasks(visit, input), Instant::now());
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    hold_tests::assert_hold_retired(&shell, &heard);

    let _ = shell.apply(hold_phase(ThreadId(1), Phase::Answering));
    let _ = shell.apply(hold_phase(ThreadId(1), Phase::Done));
    typed_in_box(&mut shell, "next");
    assert_next_to_task(&sent);
    assert_eq!(hold_tests::gesture_cancels(&heard), []);
}

/// A hold still collecting when a task opens: its input goes and its one cancel is told at the
/// switch, so its later key-up tells the brain nothing, and its receipt ends it. Mutation: drop the
/// retirement in `Shell::retarget`.
#[test]
fn opening_a_task_retires_a_collecting_hold_before_its_key_up() {
    let (mut shell, visit, _sent, heard) = openable();
    let now = Instant::now();
    let held = hold_tests::listening(&mut shell, GestureId(1), now);
    let input = TasksInput::Open(Open::Task(ThreadId(3)));
    let _ = shell.native(NativeEvent::Tasks(visit, input), now);
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    assert_eq!(hold_tests::gesture_cancels(&heard), [GestureId(1)]);
    assert!(!shell.link.input_is(GestureId(1)));

    hold_tests::release(&mut shell, held, now);
    let told: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|told| {
            matches!(
                told,
                ControlToBrain::KeyUp { .. } | ControlToBrain::GestureCancel { .. }
            )
        })
        .collect();
    assert_eq!(told, []);
    assert!(!shell.hold.state.owns(GestureId(1)));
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

/// Task 3's words, sent after task 4's Open was queued and before task 4 showed, stay in the box:
/// nothing goes until task 4's box sends from its own pane. Mutation: route a send by its visit
/// alone in `Model::route`.
#[test]
fn a_send_queued_behind_another_tasks_open_waits_for_its_pane() {
    let (mut shell, visit, composer, sent) = box_on_task_3();
    let pressed =
        |words: &str| NativeEvent::Compose(composer.clone(), compose::Input::Send(words.into()));
    let open = TasksInput::Open(Open::Task(ThreadId(4)));
    let _ = shell.native(NativeEvent::Tasks(visit, open), Instant::now());
    let _ = shell.native(pressed("for task 3"), Instant::now());
    assert_eq!(box_told(&mut shell).0, []);
    assert_eq!(target(&shell), Target::Task(ThreadId(4)));
    assert_eq!(typed(&sent), []);

    shell.enter_shown_pane(&composer);
    let _ = shell.native(pressed("for task 4"), Instant::now());
    assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
    assert_eq!(typed(&sent), sent_to_4("for task 4"));
}

/// A send held for its pair on task 3's pane comes back to no box once task 4 shows, even after
/// task 4's entry. Mutation: check `held` by its visit and pair alone.
#[test]
fn a_held_send_comes_back_only_to_the_pane_it_was_typed_on() {
    let (mut shell, visit, composer, sent) = box_on_task_3();
    shell.hold_send(composer.clone(), 1, "for task 3");
    let open = TasksInput::Open(Open::Task(ThreadId(4)));
    let _ = shell.native(NativeEvent::Tasks(visit, open), Instant::now());
    shell.enter_shown_pane(&composer);
    let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
    shell.chat_settle(Instant::now());
    let ready = shell
        .owed
        .drain(..)
        .filter(|owed| matches!(owed, Owed::Next(Next::Compose(Told::Ready(_)))))
        .count();
    assert_eq!(ready, 0);
    assert_eq!(typed(&sent), []);
}

/// Words the pair's readiness gave back to task 3's box go again only from there: resent after
/// the box moved to Kumo's chat, they go nowhere and stay in the box; resent on task 3's pane,
/// they go once. Mutation: route a resend by the pane the box shows now.
#[test]
fn a_resend_goes_only_where_its_words_were_first_sent() {
    for moved in [true, false] {
        let (mut shell, visit, composer, sent) = box_on_task_3();
        shell.hold_send(composer.clone(), 1, "yes");
        let _ = shell.apply(LinkEvent::TextReady { generation: 1 });
        if moved {
            let _ = shell.native(NativeEvent::Tasks(visit, TasksInput::Leave), Instant::now());
        }
        let resend = compose::Input::Resend("yes".into());
        let _ = shell.native(NativeEvent::Compose(composer, resend), Instant::now());
        let sent_now = typed(&sent);
        if moved {
            assert_eq!(box_told(&mut shell).0, []);
            assert_eq!(sent_now, []);
        } else {
            assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
            assert_eq!(
                sent_now,
                [DataToBrain::TextSubmit {
                    turn: 1,
                    screen: ScreenChoice::None,
                    thread: Some(ThreadId(3)),
                    text: "yes".into(),
                }]
            );
        }
    }
}

fn reply_now(shell: &mut Shell, visit: Visit) -> Vec<(ThreadId, Submission)> {
    let _ = shell.native(
        NativeEvent::Tasks(visit, reply_to_3("next")),
        Instant::now(),
    );
    shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Answered(thread, _, Told::Answered { submission, .. })) => {
                Some((*thread, *submission))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_needs_you_reply_retires_the_thinking_hold_before_submitting() {
    let (mut shell, visit, sent, heard) = openable();
    hold_tests::thinking_hold(&mut shell, &heard, ThreadId(1));
    assert_eq!(
        reply_now(&mut shell, visit),
        [(ThreadId(3), Submission::Sent)]
    );
    assert_next_to_task(&sent);
    assert_eq!(target(&shell), Target::Task(ThreadId(3)));
    hold_tests::assert_hold_retired(&shell, &heard);
    shell.chat_settle(Instant::now());
    assert_eq!(typed(&sent), []);
    assert_eq!(hold_tests::gesture_cancels(&heard), []);
}

#[test]
fn a_refused_thinking_hold_cancel_closes_the_pair_before_the_card_can_send() {
    let (mut shell, visit, sent, heard) = openable();
    hold_tests::thinking_hold(&mut shell, &heard, ThreadId(1));
    let pair = shell.open_session().expect("the original pair is open");
    drop(reads(&sent));
    assert!(heard.close());
    let _ = shell.native(
        NativeEvent::Tasks(visit, reply_to_3("next")),
        Instant::now(),
    );
    assert_eq!(reads(&sent), []);
    assert!(!pair.open());
    assert!(!shell.hold.state.owns(GestureId(1)));
    assert!(!shell.link.input_is(GestureId(1)));
}

fn assert_answering_ends_hold(
    shell: &mut Shell,
    heard: &Receiver<ControlToBrain>,
    thread: ThreadId,
) {
    assert_eq!(shell.chat.runs().stoppable(), Some(RunId(5)));
    assert_eq!(shell.hold.state.escape_owner(), Some(GestureId(1)));
    assert!(shell.link.input_is(GestureId(1)));
    let _ = shell.apply(hold_phase(thread, Phase::Answering));
    assert!(!shell.hold.state.owns(GestureId(1)));
    assert!(!shell.link.input_is(GestureId(1)));
    assert_eq!(hold_tests::gesture_cancels(heard), []);
}

#[test]
fn a_same_target_needs_you_reply_preserves_the_thinking_hold() {
    let (mut shell, visit, sent, heard) = openable();
    let thread = ThreadId(3);
    let opened = intend(&mut shell, &visit, TasksInput::Open(Open::Task(thread)));
    assert!(matches!(
        opened,
        Some(Opened::Task {
            id: ThreadId(3),
            group: Some(Group::NeedsYou),
            ..
        })
    ));
    hold_tests::thinking_hold(&mut shell, &heard, thread);
    let before = revision(&shell);
    let outcome = reply_now(&mut shell, visit);
    assert_eq!(target(&shell), Target::Task(thread));
    assert_eq!(revision(&shell), before);
    assert_eq!(typed(&sent), []);
    // The task's detail shows, so the overview is closed and its card's reply does nothing.
    assert_eq!(outcome, []);
    assert_answering_ends_hold(&mut shell, &heard, thread);
}

#[test]
fn a_refused_task_switch_preserves_the_thinking_hold_until_answering() {
    let (mut shell, visit, _sent, heard) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Delete(ThreadId(3)));
    assert_eq!(shell.chat.runs().deleting(), [ThreadId(3)]);
    hold_tests::thinking_hold(&mut shell, &heard, ThreadId(1));
    let before = revision(&shell);
    let input = TasksInput::Open(Open::Task(ThreadId(3)));
    let _ = shell.native(NativeEvent::Tasks(visit, input), Instant::now());
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(revision(&shell), before);
    assert_answering_ends_hold(&mut shell, &heard, ThreadId(1));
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

/// A new task's first turn the brain refused before keeping it gives its words back to New.
#[test]
fn a_new_task_s_refused_first_turn_gives_its_words_back_to_new() {
    let (mut shell, visit, _sent, _) = openable();
    let _ = intend(&mut shell, &visit, TasksInput::Open(Open::New));
    typed_in_box(&mut shell, "plan the trip");
    shell.chat_settle(Instant::now());
    shell.owed.clear();
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread: ThreadId(9),
        phase: Phase::Failed,
        error: Some(kumochi_protocol::message::ErrorKey::LocalOff.into()),
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    shell.chat_settle(Instant::now());
    let given: Vec<_> = shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Compose(Told::Restore { words, to })) => {
                Some((words.as_str().to_owned(), to))
            }
            _ => None,
        })
        .collect();
    assert_eq!(given, [("plan the trip".to_owned(), Target::New)]);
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
            page: PageOf::Threads { .. },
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
            Owed::Next(Next::Compose(Told::Answered { submission, .. })) => told.push(submission),
            Owed::Next(Next::Composer(shown)) => asking = Some(shown.asking.is_some()),
            _ => {}
        }
    }
    (told, asking)
}

/// Carry on sends one new turn into the stopped task; pressed again before the brain answers,
/// nothing more goes. Mutation: skip `offer_carry_on`'s check, or send to Kumo's thread.
#[test]
fn carry_on_sends_one_turn_into_the_stopped_task() {
    let (mut shell, visit, sent) = stopped_open();
    for _ in 0..2 {
        let _ = shell.native(
            NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
            Instant::now(),
        );
    }
    assert_eq!(
        box_told(&mut shell).0,
        [Submission::Sent, Submission::Refused(Text::TurnBusy)]
    );
    assert_eq!(
        typed(&sent),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::None,
            thread: Some(ThreadId(3)),
            text: "Carry on.".into(),
        }]
    );
}

/// A task whose latest run wasn't stopped has nothing to carry on. Mutation: offer Carry on
/// for any latest run.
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
    assert_eq!(
        box_told(&mut shell).0,
        [Submission::Refused(Text::TurnBusy)]
    );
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
            stopped: Some(Stopped { run: RunId(2), by }),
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
    let _ = shell.native(
        NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
        Instant::now(),
    );
    let _ = shell.native(
        NativeEvent::Compose(visit.clone(), compose::Input::Replace("box words".into())),
        Instant::now(),
    );
    assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
    let frames = reads(&sent);
    (shell, visit, sent, frames)
}

/// A Carry on the brain refuses gives nothing back to the box, and the task it would have
/// stopped, stopped later some other way, says only that it stopped. Mutations: drop the forget
/// in `Runs::carry_on`, or record the replacement when it's sent.
#[test]
fn a_refused_carry_on_gives_nothing_back_and_records_no_stop() {
    let (mut shell, visit, sent, frames) = carried_on_over_task_4();
    let _ = shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(3)),
    });
    shell.chat_settle(Instant::now());
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Compose(Told::Restore { .. })))),
        "no Carry on words in the box"
    );
    shell.owed.clear();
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
    let press = |shell: &mut Shell| {
        let _ = shell.native(
            NativeEvent::Tasks(visit.clone(), TasksInput::CarryOn),
            Instant::now(),
        );
        box_told(shell)
    };
    assert_eq!(press(&mut shell), (vec![], Some(true)));
    let _ = shell.native(
        NativeEvent::Compose(visit.clone(), compose::Input::NotNow),
        Instant::now(),
    );
    assert_eq!(box_told(&mut shell), (vec![], Some(false)));
    assert_eq!(press(&mut shell), (vec![], Some(true)));
    let _ = shell.native(
        NativeEvent::Compose(visit.clone(), compose::Input::Replace("box words".into())),
        Instant::now(),
    );
    assert_eq!(box_told(&mut shell).0, [Submission::Sent]);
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
            }),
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
    use kumochi_shell_core::strings::Strings;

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
    let strings = Strings::english();
    let row = shell.chat.issue_row(EventId(1), DraftId(7), &strings);
    assert_eq!(row.text.title, "Issue: Read title");
    assert_eq!(row.text.status, "Draft");
    assert!(
        !shell.chat.read(|threads, _, _| threads.owns_request(cards)),
        "the card's read slot is free"
    );
}
