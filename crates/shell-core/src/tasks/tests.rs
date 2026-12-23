use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kumochi_protocol::message::{
    DataToBrain, DataToShell, PageOf, Phase, RunId, RunOrigin, TaskCounts, TaskFact, TaskResult,
    TaskRun, TaskRunOutcome, TaskSeek, TaskState, ThreadId, ThreadKind, ThreadRow,
};

use super::{
    Ago, Card, Column, Group, Line, List, Open, Pending, Sleeping, Tally, ago, apply, columns,
    overview, reconcile, wide,
};
use crate::link::LinkEvent;
use crate::presence::kumo::task::Attention;
use crate::presence::wanted::Tab;
use crate::runs::{Runs, Target};
use crate::threads::Threads;

const GENERATION: u64 = 3;
const MAIN: ThreadId = ThreadId(1);
const AT: i64 = 1_000_000_000;

fn wall() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(AT).expect("positive"))
}

fn row(id: u64, state: TaskState, activity: i64, said: &str) -> ThreadRow {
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
        last_line: said.to_owned(),
        app: None,
    }
}

fn kumo() -> ThreadRow {
    ThreadRow {
        kind: ThreadKind::Main,
        task: None,
        ..row(MAIN.0, TaskState::NeedsYou, AT, "")
    }
}

fn listed(rows: Vec<ThreadRow>) -> Threads {
    let mut browse = Threads::default();
    browse.connected();
    browse.rows = rows;
    browse.listed = true;
    browse
}

fn connected_runs() -> Runs {
    let mut runs = Runs::default();
    runs.connected(GENERATION);
    runs.settings(MAIN);
    runs.apply_scenes(&[]).expect("valid");
    runs
}

fn ids(groups: &[(Group, Vec<Card<'_>>)]) -> Vec<(Group, Vec<u64>)> {
    groups
        .iter()
        .map(|(group, cards)| (*group, cards.iter().map(|card| card.row.id.0).collect()))
        .collect()
}

#[test]
fn the_overview_groups_live_tasks_in_spec_order_newest_activity_first() {
    let browse = listed(vec![
        kumo(),
        row(2, TaskState::NeedsYou, AT - 30, "Which folder?"),
        row(3, TaskState::Done, AT - 10, "The report is ready."),
        row(4, TaskState::NeedsYou, AT - 5, ""),
        row(5, TaskState::Earlier, AT - 20, "Old words"),
        row(6, TaskState::Sleeping, AT - 40, ""),
        row(7, TaskState::Done, AT - 50, ""),
        row(8, TaskState::Done, AT - 1, "Stale answer"),
        row(9, TaskState::NeedsYou, AT - 5, ""),
        row(10, TaskState::Done, AT - TaskFact::QUIET_MS - 1, ""),
    ]);
    let mut attention = Attention::paired_for_tests(GENERATION, MAIN);
    for phase in [Phase::Thinking, Phase::Answering] {
        attention.apply(
            &LinkEvent::RunState {
                generation: GENERATION,
                thread: ThreadId(8),
                run: RunId(80),
                phase,
                origin: None,
                error: None,
            },
            || panic!("run phases read no clock"),
        );
    }
    let mut runs = connected_runs();
    assert!(runs.confirm_delete(ThreadId(7)));
    let now = (GENERATION, wall());

    let shown = overview(
        &browse,
        &attention,
        &runs,
        Some(ThreadId(5)),
        now,
        Sleeping::Hidden,
    );
    assert_eq!(
        ids(&shown.groups),
        [
            (Group::NeedsYou, vec![9, 4, 2]),
            (Group::Working, vec![8]),
            (Group::Done, vec![3, 7]),
            (Group::Earlier, vec![5]),
        ]
    );
    let card = |group: usize, at: usize| shown.groups[group].1[at];
    assert_eq!(card(0, 1).line, None);
    assert_eq!(card(0, 2).line, Some(Line::Said("Which folder?")));
    assert_eq!(card(1, 0).line, Some(Line::Phase(Phase::Answering)));
    assert_eq!(
        [card(2, 0).pending, card(2, 1).pending, card(3, 0).pending],
        [Pending::None, Pending::Deleting, Pending::DeleteFailed]
    );
    assert_eq!((shown.list, shown.counts), (List::Ready, None));

    let all = overview(&browse, &attention, &runs, None, now, Sleeping::Shown);
    assert_eq!(
        all.groups.last().map(|(group, _)| *group),
        Some(Group::Sleeping)
    );
    assert_eq!(ids(&all.groups[4..]), [(Group::Sleeping, vec![6, 10])]);
    assert_eq!(
        overview(
            &browse,
            &attention,
            &runs,
            None,
            (GENERATION + 1, wall()),
            Sleeping::Shown
        )
        .groups
        .len(),
        0
    );
}

#[test]
fn a_search_shows_sleeping_hits_and_the_list_reports_why_it_is_empty() {
    let mut browse = Threads::default();
    let attention = Attention::paired_for_tests(GENERATION, MAIN);
    let runs = connected_runs();
    let now = (GENERATION, wall());
    let list =
        |browse: &Threads| overview(browse, &attention, &runs, None, now, Sleeping::Hidden).list;
    assert_eq!(list(&browse), List::Offline);
    browse.connected();
    assert_eq!(list(&browse), List::Loading);
    browse.failed = true;
    assert_eq!(list(&browse), List::Failed);
    browse.listed = true;
    assert_eq!(
        list(&browse),
        List::Ready,
        "a failed history read never hides a listed page"
    );
    browse.failed = false;
    browse.search("report");
    browse.rows = vec![row(6, TaskState::Sleeping, AT - 40, "")];
    browse.listed = true;
    let found = overview(&browse, &attention, &runs, None, now, Sleeping::Hidden);
    assert_eq!(found.list, List::Ready);
    assert_eq!(ids(&found.groups), [(Group::Sleeping, vec![6])]);
}

/// Mutation: list a narrowed search as Ready, so it reads as one that matched nothing.
#[test]
fn a_narrowed_search_lists_nothing_and_says_why() {
    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    browse.requests();
    browse.apply(super::task_page_for_tests(
        1,
        vec![row(4, TaskState::Done, AT - 10, "")],
    ));
    browse.search("the");
    browse.requests();
    browse.apply(kumochi_protocol::message::DataToShell::TaskPage {
        request: 2,
        result: kumochi_protocol::message::TaskResult::Narrow,
    });
    let attention = Attention::paired_for_tests(GENERATION, MAIN);
    let runs = connected_runs();
    let shown = overview(
        &browse,
        &attention,
        &runs,
        None,
        (GENERATION, wall()),
        Sleeping::Hidden,
    );
    assert_eq!(shown.list, List::Narrow);
    assert!(shown.groups.is_empty());
    assert_eq!((shown.tally, shown.hidden), (Tally::default(), 0));
}

fn narrow_survives_restart(restart: impl Fn(&mut Threads)) {
    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    browse.search("the");
    let first = |request, words: &str| {
        [DataToBrain::PageRequest {
            request,
            page: PageOf::Tasks {
                search: Some(words.to_owned()),
                seek: TaskSeek::First,
            },
        }]
    };
    let attention = Attention::paired_for_tests(GENERATION, MAIN);
    let runs = connected_runs();
    let shown = |browse: &Threads| {
        let overview = overview(
            browse,
            &attention,
            &runs,
            None,
            (GENERATION, wall()),
            Sleeping::Hidden,
        );
        (overview.list, ids(&overview.groups))
    };

    assert_eq!(browse.requests(), first(1, "the"));
    browse.apply(DataToShell::TaskPage {
        request: 1,
        result: TaskResult::Narrow,
    });
    restart(&mut browse);
    assert_eq!(browse.requests(), first(2, "the"));
    assert_eq!(shown(&browse), (List::Narrow, vec![]));
    browse.apply(super::task_page_for_tests(
        2,
        vec![row(4, TaskState::Done, AT - 10, "")],
    ));
    assert_eq!(shown(&browse), (List::Ready, vec![(Group::Done, vec![4])]));

    restart(&mut browse);
    assert_eq!(browse.requests(), first(3, "the"));
    assert_eq!(shown(&browse), (List::Ready, vec![(Group::Done, vec![4])]));
    browse.apply(DataToShell::TaskPage {
        request: 3,
        result: TaskResult::Narrow,
    });
    browse.search("the clouds");
    assert_eq!(browse.requests(), first(4, "the clouds"));
    assert_eq!(shown(&browse), (List::Loading, vec![]));
}

#[test]
fn returning_to_the_same_narrowed_search_keeps_its_result_until_first_answers() {
    narrow_survives_restart(|browse| {
        browse.hide();
        browse.show();
    });
}

#[test]
fn reconnecting_to_the_same_narrowed_search_keeps_its_result_until_first_answers() {
    narrow_survives_restart(|browse| {
        browse.disconnected();
        browse.connected();
    });
}

#[test]
fn the_overview_carries_the_current_pairs_counts() {
    let browse = listed(Vec::new());
    let mut attention = Attention::paired_for_tests(GENERATION, MAIN);
    let counts = TaskCounts {
        needs_you: 2,
        sleeping: 7,
    };
    attention.apply(
        &LinkEvent::TaskCounts {
            generation: GENERATION,
            counts,
        },
        || panic!("counts read no clock"),
    );
    let shown = overview(
        &browse,
        &attention,
        &connected_runs(),
        None,
        (GENERATION, wall()),
        Sleeping::Hidden,
    );
    assert_eq!(shown.counts, Some(counts));
}

#[test]
fn the_tasks_tab_addresses_its_open_task_and_every_other_view_addresses_kumo() {
    let mut runs = connected_runs();
    let mut browse = listed(vec![row(5, TaskState::Done, AT, "")]);
    let task = Open::Task(ThreadId(5));

    assert_eq!(apply(Tab::Tasks, task, &mut runs, &mut browse), task);
    assert_eq!(
        (runs.target(), browse.open),
        (Target::Task(ThreadId(5)), Some(ThreadId(5)))
    );
    let revision = runs.revision();
    assert_eq!(apply(Tab::Tasks, task, &mut runs, &mut browse), task);
    assert_eq!(
        runs.revision(),
        revision,
        "an unchanged intent selects nothing again"
    );

    assert_eq!(apply(Tab::Chat, task, &mut runs, &mut browse), task);
    assert_eq!(
        (runs.target(), browse.open),
        (Target::Kumo, Some(ThreadId(5)))
    );
    assert_eq!(apply(Tab::Tasks, task, &mut runs, &mut browse), task);
    assert_eq!(runs.target(), Target::Task(ThreadId(5)));

    assert_eq!(
        apply(Tab::Tasks, Open::Overview, &mut runs, &mut browse),
        Open::Overview
    );
    assert_eq!((runs.target(), browse.open), (Target::Kumo, None));
    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    assert_eq!((runs.target(), browse.open), (Target::New, None));
}

#[test]
fn a_refused_open_and_a_confirmed_delete_hold_as_the_overview() {
    let mut runs = connected_runs();
    let mut browse = listed(Vec::new());
    assert!(runs.confirm_delete(ThreadId(6)));
    assert_eq!(
        apply(Tab::Tasks, Open::Task(ThreadId(6)), &mut runs, &mut browse),
        Open::Overview
    );
    assert_eq!((runs.target(), browse.open), (Target::Kumo, None));

    let task = Open::Task(ThreadId(5));
    assert_eq!(apply(Tab::Tasks, task, &mut runs, &mut browse), task);
    assert!(runs.confirm_delete(ThreadId(5)));
    assert_eq!(reconcile(&runs, &mut browse), Open::Overview);
    assert_eq!(browse.open, None);
}

#[test]
fn a_new_task_follows_its_naming_and_a_sent_one_left_behind_returns_as_its_card() {
    let mut runs = connected_runs();
    let mut browse = listed(Vec::new());
    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    runs.submit("start a task", |_| true).expect("sent");
    let revision = runs.revision();
    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    assert_eq!(
        runs.revision(),
        revision,
        "an unchanged New selects nothing again"
    );
    let _named = runs.apply_run_state(
        RunId(11),
        ThreadId(22),
        Phase::Thinking,
        None,
        Some(RunOrigin::Typed { turn: 1 }),
    );
    assert_eq!(reconcile(&runs, &mut browse), Open::Task(ThreadId(22)));
    assert_eq!(browse.open, Some(ThreadId(22)));

    let mut runs = connected_runs();
    let mut browse = listed(Vec::new());
    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    assert_eq!(
        apply(Tab::Chat, Open::New, &mut runs, &mut browse),
        Open::New,
        "nothing sent"
    );
    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    runs.submit("start another", |_| true).expect("sent");
    assert_eq!(
        apply(Tab::Chat, Open::New, &mut runs, &mut browse),
        Open::Overview
    );
    assert_eq!(runs.target(), Target::Kumo);
    let _named = runs.apply_run_state(
        RunId(12),
        ThreadId(23),
        Phase::Thinking,
        None,
        Some(RunOrigin::Typed { turn: 1 }),
    );
    assert_eq!(
        runs.target(),
        Target::Kumo,
        "a selection left behind is never promoted"
    );
    assert_eq!(
        apply(Tab::Tasks, Open::Overview, &mut runs, &mut browse),
        Open::Overview
    );
}

#[test]
fn turns_owed_elsewhere_never_hold_back_a_new_task() {
    let mut runs = connected_runs();
    let mut browse = listed(Vec::new());
    runs.submit("ask Kumo", |_| true).expect("sent");
    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    assert_eq!(
        apply(Tab::Chat, Open::New, &mut runs, &mut browse),
        Open::New
    );

    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    runs.submit("an older new task", |_| true).expect("sent");
    assert_eq!(
        apply(Tab::Tasks, Open::Overview, &mut runs, &mut browse),
        Open::Overview
    );
    assert_eq!(
        apply(Tab::Tasks, Open::New, &mut runs, &mut browse),
        Open::New
    );
    assert_eq!(runs.target(), Target::New);
    assert_eq!(
        apply(Tab::Chat, Open::New, &mut runs, &mut browse),
        Open::New
    );
}

#[test]
fn overview_debug_never_contains_what_a_task_said() {
    let marker = "zqx private last line";
    let browse = listed(vec![row(2, TaskState::Done, AT - 1, marker)]);
    let attention = Attention::paired_for_tests(GENERATION, MAIN);
    let runs = connected_runs();
    let shown = overview(
        &browse,
        &attention,
        &runs,
        None,
        (GENERATION, wall()),
        Sleeping::Hidden,
    );
    assert_eq!(shown.groups[0].1[0].line, Some(Line::Said(marker)));
    let debug = format!("{shown:?}");
    assert!(!debug.contains(marker), "{debug}");
    assert!(!debug.contains(&format!("{:?}", marker.as_bytes())));
    assert!(debug.contains("Said(21 bytes)"), "{debug}");
}

#[test]
fn a_working_card_shows_thinking_until_its_answer_streams() {
    let browse = listed(vec![row(8, TaskState::Done, AT - 1, "Old answer")]);
    let mut attention = Attention::paired_for_tests(GENERATION, MAIN);
    attention.apply(
        &LinkEvent::RunState {
            generation: GENERATION,
            thread: ThreadId(8),
            run: RunId(80),
            phase: Phase::Thinking,
            origin: None,
            error: None,
        },
        || panic!("run phases read no clock"),
    );
    let runs = connected_runs();
    let shown = overview(
        &browse,
        &attention,
        &runs,
        None,
        (GENERATION, wall()),
        Sleeping::Hidden,
    );
    assert_eq!(ids(&shown.groups), [(Group::Working, vec![8])]);
    assert_eq!(
        shown.groups[0].1[0].line,
        Some(Line::Phase(Phase::Thinking))
    );
}

#[test]
fn a_cards_time_counts_whole_units_and_a_time_ahead_is_now() {
    const MINUTE: i64 = 60_000;
    let at = |minutes: i64| ago(AT - minutes * MINUTE, AT);
    assert_eq!(ago(AT - MINUTE + 1, AT), Ago::Now);
    assert_eq!(ago(AT + 5 * MINUTE, AT), Ago::Now, "a clock ahead of ours");
    assert_eq!(at(1), Ago::Minutes(1));
    assert_eq!(at(59), Ago::Minutes(59));
    assert_eq!(at(60), Ago::Hours(1));
    assert_eq!(at(24 * 60 - 1), Ago::Hours(23));
    assert_eq!(at(24 * 60), Ago::Days(1));
    assert_eq!(at(7 * 24 * 60 - 1), Ago::Days(6));
    assert_eq!(at(7 * 24 * 60), Ago::Weeks(1));
    assert_eq!(at(22 * 24 * 60), Ago::Weeks(3));
    assert_eq!(ago(i64::MIN, i64::MAX), Ago::Weeks(u32::MAX), "no overflow");
}

#[test]
fn the_window_lays_out_wide_from_720_so_920_is_wide_and_520_is_the_panels_list() {
    assert!(wide(920.0));
    assert!(wide(720.0), "the boundary is wide");
    assert!(!wide(719.99));
    assert!(!wide(520.0), "the window's minimum is the panel's width");
    assert!(!wide(0.0), "a window not yet laid out");
}

#[test]
fn the_three_columns_always_stand_and_sleeping_joins_last_only_while_carried() {
    let three = [Column::NeedsYou, Column::Working, Column::Done];
    assert_eq!(columns([]), three, "no group still keeps the three");
    assert_eq!(columns([Group::Done, Group::Earlier]), three);
    assert_eq!(
        columns([Group::NeedsYou, Group::Sleeping]),
        [
            Column::NeedsYou,
            Column::Working,
            Column::Done,
            Column::Sleeping
        ]
    );
    assert_eq!(Column::NeedsYou.groups(), [Group::NeedsYou]);
    assert_eq!(Column::Working.groups(), [Group::Working]);
    assert_eq!(
        Column::Done.groups(),
        [Group::Done, Group::Earlier],
        "Earlier sits under Done"
    );
    assert_eq!(Column::Sleeping.groups(), [Group::Sleeping]);
}

/// Mutations: count only a column's first group, or count a group in two columns.
#[test]
fn a_column_counts_the_cards_it_shows_so_the_tiles_add_up_to_the_visible_tasks() {
    let held = [
        (Group::NeedsYou, 2),
        (Group::Working, 1),
        (Group::Done, 1),
        (Group::Earlier, 1),
        (Group::Sleeping, 2),
    ];
    let counts = |groups: &[(Group, usize)]| {
        columns(groups.iter().map(|(group, _)| *group))
            .iter()
            .map(|column| column.count(groups.iter().copied()))
            .collect::<Vec<_>>()
    };
    assert_eq!(counts(&held), [2, 1, 2, 2], "Done holds Earlier's card too");
    assert_eq!(counts(&held).iter().sum::<usize>(), 7, "every task, once");
    assert_eq!(
        counts(&held[..4]),
        [2, 1, 2],
        "Sleeping hidden: its tasks are not in the tiles"
    );
    assert_eq!(counts(&[(Group::Earlier, 1)]), [0, 0, 1]);
    assert_eq!(counts(&[]), [0, 0, 0], "no cards, every tile 0");
    assert_eq!(Column::Working.count([(Group::Done, 3)]), 0);
}

fn shown<'a>(
    browse: &'a Threads,
    (attention, runs): (&'a Attention, &'a Runs),
    sleeping: Sleeping,
) -> super::Overview<'a> {
    overview(
        browse,
        attention,
        runs,
        None,
        (GENERATION, wall()),
        sleeping,
    )
}

#[test]
fn the_tally_counts_every_listed_task_moving_only_the_cards_shown_elsewhere() {
    use kumochi_protocol::message::{DataToBrain, DataToShell, TaskResult, TaskTotals};

    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    let [DataToBrain::PageRequest { request, .. }] = browse.requests()[..] else {
        panic!("one task page read");
    };
    browse.apply(DataToShell::TaskPage {
        request,
        result: TaskResult::Window {
            tasks: vec![
                row(2, TaskState::NeedsYou, AT - 30, "Which folder?"),
                row(8, TaskState::Done, AT - 20, "Old answer"),
                row(6, TaskState::Sleeping, AT - 10, ""),
            ],
            previous: None,
            next: None,
            totals: TaskTotals {
                needs_you: 40,
                done: 10,
                earlier: 5,
                sleeping: 7,
                working: Some(kumochi_protocol::message::TaskWorking {
                    task: kumochi_protocol::message::WorkingTask {
                        thread: ThreadId(8),
                        run: RunId(80),
                    },
                    saved: TaskState::Done,
                }),
                as_of_ms: AT,
            },
        },
    });
    let mut attention = Attention::paired_for_tests(GENERATION, MAIN);
    attention.apply(
        &LinkEvent::RunState {
            generation: GENERATION,
            thread: ThreadId(8),
            run: RunId(80),
            phase: Phase::Thinking,
            origin: None,
            error: None,
        },
        || panic!("run phases read no clock"),
    );
    let runs = connected_runs();
    let hidden = shown(&browse, (&attention, &runs), Sleeping::Hidden);
    assert_eq!(
        ids(&hidden.groups),
        [(Group::NeedsYou, vec![2]), (Group::Working, vec![8])]
    );
    assert_eq!(
        hidden.tally,
        Tally {
            needs_you: 40,
            working: 1,
            done: 9,
            earlier: 5,
            sleeping: 7,
        },
        "the working task left Done; every other task counts where it was read"
    );
    assert_eq!(
        hidden.hidden, 7,
        "Show sleeping brings in every sleeping task"
    );
    assert_eq!(Column::Done.count(hidden.tally.held()), 14);
    let all = shown(&browse, (&attention, &runs), Sleeping::Shown);
    assert_eq!((all.hidden, all.tally), (0, hidden.tally));
    browse.search("folder");
    let [DataToBrain::PageRequest { request, .. }] = browse.requests()[..] else {
        panic!("one search page read");
    };
    browse.apply(DataToShell::TaskPage {
        request,
        result: TaskResult::Window {
            tasks: vec![row(6, TaskState::Sleeping, AT - 10, "")],
            previous: None,
            next: None,
            totals: TaskTotals {
                sleeping: 3,
                ..TaskTotals::default()
            },
        },
    });
    let searched = shown(&browse, (&attention, &runs), Sleeping::Hidden);
    assert_eq!(
        (ids(&searched.groups), searched.hidden),
        (vec![(Group::Sleeping, vec![6])], 0),
        "a search shows its sleeping hits, so nothing is hidden behind Show sleeping"
    );
}

#[test]
fn the_tally_counts_the_working_task_even_off_this_page() {
    use kumochi_protocol::message::{
        DataToBrain, DataToShell, TaskResult, TaskTotals, TaskWorking, WorkingTask,
    };

    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    let [DataToBrain::PageRequest { request, .. }] = browse.requests()[..] else {
        panic!("one task page read");
    };
    browse.apply(DataToShell::TaskPage {
        request,
        result: TaskResult::Window {
            tasks: vec![row(2, TaskState::NeedsYou, AT - 30, "Which folder?")],
            previous: None,
            next: None,
            totals: TaskTotals {
                needs_you: 1,
                done: 10,
                working: Some(TaskWorking {
                    task: WorkingTask {
                        thread: ThreadId(9),
                        run: RunId(90),
                    },
                    saved: TaskState::Done,
                }),
                as_of_ms: AT,
                ..TaskTotals::default()
            },
        },
    });
    let mut attention = Attention::paired_for_tests(GENERATION, MAIN);
    let run_state = |phase| LinkEvent::RunState {
        generation: GENERATION,
        thread: ThreadId(9),
        run: RunId(90),
        phase,
        origin: None,
        error: None,
    };
    attention.apply(&run_state(Phase::Thinking), || {
        panic!("run phases read no clock")
    });
    let runs = connected_runs();
    let hidden = shown(&browse, (&attention, &runs), Sleeping::Hidden);
    assert_eq!(
        hidden.tally,
        Tally {
            needs_you: 1,
            working: 1,
            done: 9,
            earlier: 0,
            sleeping: 0,
        },
        "the working task counts under Working even when its card is on another page"
    );
    assert_eq!(ids(&hidden.groups), [(Group::NeedsYou, vec![2])]);
    attention.apply(&run_state(Phase::Done), || {
        panic!("run phases read no clock")
    });
    let ended = shown(&browse, (&attention, &runs), Sleeping::Hidden);
    assert_eq!(
        ended.tally,
        Tally {
            needs_you: 1,
            working: 0,
            done: 10,
            earlier: 0,
            sleeping: 0,
        },
        "once Attention says the run ended, the task counts back in its saved bucket"
    );
}

#[test]
fn the_tally_counts_a_working_task_only_while_attention_names_it_live() {
    use kumochi_protocol::message::{
        DataToBrain, DataToShell, TaskResult, TaskTotals, TaskWorking, WorkingTask,
    };

    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    let [DataToBrain::PageRequest { request, .. }] = browse.requests()[..] else {
        panic!("one task page read");
    };
    browse.apply(DataToShell::TaskPage {
        request,
        result: TaskResult::Window {
            tasks: vec![row(8, TaskState::Done, AT - 20, "Old answer")],
            previous: None,
            next: None,
            totals: TaskTotals {
                done: 10,
                working: Some(TaskWorking {
                    task: WorkingTask {
                        thread: ThreadId(8),
                        run: RunId(80),
                    },
                    saved: TaskState::Done,
                }),
                as_of_ms: AT,
                ..TaskTotals::default()
            },
        },
    });
    let attention = Attention::paired_for_tests(GENERATION, MAIN);
    let runs = connected_runs();
    let page = shown(&browse, (&attention, &runs), Sleeping::Hidden);
    assert_eq!(
        ids(&page.groups),
        [(Group::Done, vec![8])],
        "with no live run its card shows in its saved group"
    );
    assert_eq!(
        page.tally,
        Tally {
            needs_you: 0,
            working: 0,
            done: 10,
            earlier: 0,
            sleeping: 0,
        },
        "the totals' working task moves only while Attention names it live"
    );
}
