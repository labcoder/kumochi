//! The Tasks tab's reads through the pump: Browse lists tasks only while a tab shows them.

use kumochi_protocol::message::{
    DataToBrain, DockPosition, PageOf, TaskCounts, ThreadKind, ThreadRow,
};
use kumochi_shell_core::tasks::{Group, List, Sleeping};

use kumochi_protocol::message::{RunOrigin, ScreenChoice};
use kumochi_shell_core::presence::typing::{Admission, Submission};
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::Text;

use super::*;
use crate::platform::shell::chat::compose::{self, Told};
use crate::platform::shell::chat::tasks::{Card, CardLine, Cards, SEARCH_DELAY, answered_early};
use crate::platform::shell::chat::{self, Host, TasksInput, Visit};

fn reads(sent: &Receiver<DataToBrain>) -> Vec<DataToBrain> {
    std::iter::from_fn(|| sent.try_recv().ok()).collect()
}

fn list(request: u32) -> DataToBrain {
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

fn cards_posted(shell: &mut Shell, at: Instant) -> Vec<Cards> {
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

fn wall_ms() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970");
    i64::try_from(since.as_millis()).expect("fits")
}

fn task(id: u64, state: TaskState, activity: i64) -> ThreadRow {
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
    let (link, sent) = LinkHandle::recording();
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

fn listed(shell: &mut Shell, request: u32, threads: Vec<ThreadRow>) {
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
            }],
        )],
        searched: Some(MARK.into()),
        ..Cards::default()
    };
    let answered = Told::Answered {
        sent: MARK.into(),
        submission: Submission::Sent,
    };
    let answer = TasksInput::Answer {
        thread: ThreadId(2),
        words: MARK.into(),
    };
    let shown = [
        format!("{answer:?}"),
        format!("{:?}", Next::Tasks(cards)),
        format!("{:?}", TasksInput::Search(MARK.into())),
        format!("{:?}", TasksInput::Enter(MARK.into())),
        format!("{:?}", Next::Answered(ThreadId(2), answered)),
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
        words: words.into(),
    };
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
    shell.chat_settle(Instant::now());
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Answered(thread, Told::Answered { submission, .. })) => {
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

fn target(shell: &Shell) -> Target {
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
    let busy = Some(Submission::Refused(Text::TurnBusy));
    let early = |admission| answered_early(false, admission, "21 to 25");
    assert_eq!(early(Admission::Ignore), Some(Submission::Blank));
    assert_eq!(early(Admission::Wait), busy);
    assert_eq!(
        early(Admission::Refused(Text::TurnOffline)),
        Some(Submission::Refused(Text::TurnOffline))
    );
    assert_eq!(
        early(Admission::Proceed),
        None,
        "only this selects the task"
    );
    assert_eq!(answered_early(true, Admission::Proceed, "21 to 25"), busy);
    assert_eq!(
        answered_early(false, Admission::Proceed, " "),
        Some(Submission::Blank)
    );
}

#[test]
fn a_reply_while_another_task_works_says_one_task_works_at_a_time() {
    let (mut shell, visit, sent) = answerable();
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(2),
        thread: ThreadId(4),
        phase: Phase::Thinking,
        error: None,
        origin: None,
    });
    shell.chat_settle(Instant::now());
    assert_eq!(
        answer(&mut shell, &visit, 3, "21 to 25"),
        [(ThreadId(3), Submission::Refused(Text::TasksOneAtATime))]
    );
    assert_eq!(typed(&sent), []);
    assert_eq!(target(&shell), Target::Kumo);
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
