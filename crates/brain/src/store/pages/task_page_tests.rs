//! A task page's rows, edges and totals against a real store.

use std::time::Instant;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    DataToShell, MAX_APP_NAME_CHARS, MAX_LAST_LINE_BYTES, MAX_PAGE_BYTES, MAX_PAGE_ROWS,
    MAX_TITLE_CHARS, PageOf, RunId, TaskEdge, TaskFact, TaskResult, TaskSeek, TaskState,
    TaskTotals, TaskWorking, ThreadCursor, ThreadId, ThreadRow, WorkingTask,
};
use rusqlite::params;

use super::task_page::{SEARCH_HITS, TaskRead};
use crate::store::{Failure, RunEnd, Store};
use crate::test_support::Scratch;

fn opened(scratch: &Scratch) -> Store {
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("main thread");
    store
}

/// Late enough that a task last active at 1 ms sleeps.
const NOW: i64 = TaskFact::QUIET_MS + 1_000;

/// The state a seeded task gets from its id: Earlier, Done, Needs you, then asleep.
fn seeded_state(id: u64) -> TaskState {
    match id % 4 {
        0 => TaskState::Earlier,
        1 => TaskState::Done,
        2 => TaskState::NeedsYou,
        _ => TaskState::Sleeping,
    }
}

/// A store with Kumo's chat and `count` tasks after it: awake ones all changed at [`NOW`] and
/// asleep ones at 1 ms, so each group is one timestamp tie. Returns the task ids, oldest first.
fn seeded(name: &str, count: u32) -> (Scratch, Store, Vec<u64>) {
    let scratch = Scratch::new(name);
    let store = opened(&scratch);
    store.main_thread().expect("main");
    store
        .conn
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO threads (title, created_ms, updated_ms) SELECT 'task', 1, 0 FROM n WHERE i <= ?1",
            [count],
        )
        .expect("tasks");
    store
        .conn
        .execute_batch(&format!(
            "UPDATE threads SET updated_ms = CASE id % 4 WHEN 3 THEN 1 ELSE {NOW} END
             WHERE kind = 'thread';
             INSERT INTO runs (thread, state, started_ms, ended_ms)
             SELECT id, CASE id % 4 WHEN 1 THEN 'done' ELSE 'failed' END, updated_ms, updated_ms
             FROM threads WHERE kind = 'thread' AND id % 4 IN (1, 2);"
        ))
        .expect("states");
    let ids = store
        .conn
        .prepare("SELECT id FROM threads WHERE kind = 'thread' ORDER BY id")
        .and_then(|mut query| {
            query
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .expect("ids")
        .into_iter()
        .map(|id| u64::try_from(id).expect("positive"))
        .collect();
    (scratch, store, ids)
}

/// The list order the seeded tasks must come in: awake newest-first by id, then asleep.
fn listed(ids: &[u64]) -> Vec<u64> {
    let awake = ids.iter().rev().filter(|id| *id % 4 != 3);
    let asleep = ids.iter().rev().filter(|id| *id % 4 == 3);
    awake.chain(asleep).copied().collect()
}

fn totals_of(ids: &[u64]) -> TaskTotals {
    let count = |state| {
        u32::try_from(ids.iter().filter(|id| seeded_state(**id) == state).count()).expect("few")
    };
    TaskTotals {
        needs_you: count(TaskState::NeedsYou),
        done: count(TaskState::Done),
        earlier: count(TaskState::Earlier),
        sleeping: count(TaskState::Sleeping),
        working: None,
        as_of_ms: NOW,
    }
}

struct Page {
    tasks: Vec<ThreadRow>,
    previous: Option<TaskEdge>,
    next: Option<TaskEdge>,
    totals: TaskTotals,
}

fn result(store: &Store, search: Option<&str>, seek: TaskSeek) -> TaskResult {
    result_with(store, search, seek, None)
}

fn result_with(
    store: &Store,
    search: Option<&str>,
    seek: TaskSeek,
    working: Option<WorkingTask>,
) -> TaskResult {
    let read = PageOf::Tasks {
        search: search.map(str::to_owned),
        seek,
    };
    let reply = store
        .pages()
        .read_page_with_clock(9, read, working, || NOW)
        .expect("page");
    assert!(frame::encode(&reply, Pipe::Data).expect("frame").len() <= MAX_PAGE_BYTES);
    let DataToShell::TaskPage { request: 9, result } = reply else {
        panic!("a task page");
    };
    result
}

fn page(store: &Store, search: Option<&str>, seek: TaskSeek) -> Page {
    let TaskResult::Window {
        tasks,
        previous,
        next,
        totals,
    } = result(store, search, seek)
    else {
        panic!("a window");
    };
    Page {
        tasks,
        previous,
        next,
        totals,
    }
}

fn row_ids(rows: &[ThreadRow]) -> Vec<u64> {
    rows.iter().map(|row| row.id.0).collect()
}

/// Every page from First to the end, then from the end back to First, each list in list order.
fn walk(store: &Store, search: Option<&str>) -> (Vec<Vec<u64>>, Vec<Vec<u64>>, Vec<TaskTotals>) {
    let (mut forward, mut back, mut totals) = (Vec::new(), Vec::new(), Vec::new());
    let mut seek = TaskSeek::First;
    let mut last = loop {
        let read = page(store, search, seek);
        assert_eq!(
            read.previous.is_some(),
            !forward.is_empty(),
            "only the first page has nothing before it"
        );
        forward.push(row_ids(&read.tasks));
        totals.push(read.totals);
        match read.next {
            Some(edge) => {
                assert_eq!(Some(edge.key.id), read.tasks.last().map(|row| row.id));
                seek = TaskSeek::After(edge);
            }
            None => break read,
        }
    };
    while let Some(edge) = last.previous {
        assert_eq!(Some(edge.key.id), last.tasks.first().map(|row| row.id));
        last = page(store, search, TaskSeek::Before(edge));
        assert!(last.next.is_some(), "a page read back has a page after it");
        back.insert(0, row_ids(&last.tasks));
        totals.push(last.totals);
    }
    (forward, back, totals)
}

/// The longest rows fill a page to its row limit without a name, so the names are what end it early.
#[test]
fn a_page_of_the_longest_app_names_ends_early_and_the_walk_still_reads_every_task() {
    let (_scratch, store, ids) = seeded("task-page-long", 60);
    store
        .conn
        .execute(
            "INSERT INTO events (thread, kind, text, created_ms)
             SELECT id, 'user', ?1, 1 FROM threads WHERE kind = 'thread'",
            ["🌥".repeat(MAX_LAST_LINE_BYTES / 4)],
        )
        .expect("long last lines");
    let sizes = |app: Option<String>| {
        store
            .conn
            .execute(
                "UPDATE threads SET title = ?1, app = ?2 WHERE kind = 'thread'",
                params!["🌥".repeat(MAX_TITLE_CHARS), app],
            )
            .expect("long names");
        let (forward, _, _) = walk(&store, None);
        assert_eq!(forward.concat(), listed(&ids));
        forward.iter().map(Vec::len).collect::<Vec<_>>()
    };
    assert_eq!(sizes(None), [50, 10]);
    assert_eq!(sizes(Some("𝕒".repeat(MAX_APP_NAME_CHARS))), [40, 20]);
}

#[test]
fn a_task_list_walks_every_task_once_each_way_with_one_set_of_totals() {
    let (_scratch, store, ids) = seeded("task-page-walk", 101);
    assert_eq!(ids[0], 2, "Kumo's chat is thread 1");
    let (forward, back, totals) = walk(&store, None);
    let expected = listed(&ids);
    assert_eq!(
        forward.concat(),
        expected,
        "Kumo's chat never takes a place"
    );
    assert_eq!(
        forward.iter().map(Vec::len).collect::<Vec<_>>(),
        [50, 50, 1]
    );
    assert_eq!(back.concat(), expected[..100]);
    assert_eq!(back.iter().map(Vec::len).collect::<Vec<_>>(), [50, 50]);
    assert!(totals.iter().all(|read| *read == totals_of(&ids)));
    assert_eq!(
        totals_of(&ids),
        TaskTotals {
            needs_you: 26,
            done: 25,
            earlier: 25,
            sleeping: 25,
            working: None,
            as_of_ms: NOW,
        }
    );
    let first = page(&store, None, TaskSeek::First);
    for row in &first.tasks {
        assert_eq!(
            row.task.map(|fact| fact.state),
            Some(seeded_state(row.id.0))
        );
    }
}

#[test]
fn a_full_task_page_ends_the_list_only_when_nothing_follows() {
    for (count, sizes) in [
        (49, &[49][..]),
        (50, &[50]),
        (51, &[50, 1]),
        (100, &[50, 50]),
    ] {
        let (_scratch, store, ids) = seeded("task-page-boundary", count);
        let (forward, _, _) = walk(&store, None);
        assert_eq!(forward.concat(), listed(&ids), "{count}");
        assert_eq!(
            forward.iter().map(Vec::len).collect::<Vec<_>>(),
            sizes,
            "{count}"
        );
    }
    let (_scratch, store, _) = seeded("task-page-empty", 0);
    let empty = page(&store, None, TaskSeek::First);
    assert_eq!(
        (row_ids(&empty.tasks), empty.previous, empty.next),
        (Vec::new(), None, None)
    );
    assert_eq!(
        empty.totals,
        TaskTotals {
            as_of_ms: NOW,
            ..TaskTotals::default()
        }
    );
}

/// Adds a task whose one turn says `text` and whose run ends as `end`.
fn said(store: &mut Store, text: &str, end: RunEnd) -> ThreadId {
    let (thread, run) = store.high_water().expect("ids");
    let thread = ThreadId(thread.0 + 1);
    let run = RunId(run.0 + 1);
    store
        .begin_turn(thread, Some("task"), run, text)
        .expect("turn");
    store.end_run(thread, run, &[], end).expect("end");
    thread
}

#[test]
fn a_search_lists_and_counts_only_its_matching_tasks() {
    let scratch = Scratch::new("task-page-search");
    let mut store = opened(&scratch);
    let main = store.main_thread().expect("main");
    store
        .begin_turn(main, None, RunId(1), "needle")
        .expect("main turn");
    store
        .end_run(main, RunId(1), &[], RunEnd::Done)
        .expect("main end");
    let mut matching = Vec::new();
    for n in 0..55 {
        let end = if n % 5 == 0 {
            RunEnd::Failed(Failure::Engine)
        } else {
            RunEnd::Done
        };
        matching.push(said(&mut store, "needle", end).0);
        said(&mut store, "other words", RunEnd::Done);
    }
    let unshown = said(&mut store, "other words", RunEnd::Done);
    store
        .conn
        .execute(
            "INSERT INTO events (thread, kind, text, created_ms)
             VALUES (?1, 'note', 'needle', 1), (?1, 'tool_call', 'needle', 1)",
            params![i64::try_from(unshown.0).expect("id")],
        )
        .expect("unshown matches");
    let gone = said(&mut store, "needle", RunEnd::Done);
    store
        .conn
        .execute(
            "UPDATE threads SET state = 'deleting' WHERE id = ?1",
            params![i64::try_from(gone.0).expect("id")],
        )
        .expect("hidden");
    let (forward, back, totals) = walk(&store, Some("needle"));
    matching.reverse();
    assert_eq!(
        forward.concat(),
        matching,
        "equal ranks list by descending id"
    );
    assert_eq!(forward.iter().map(Vec::len).collect::<Vec<_>>(), [50, 5]);
    assert_eq!(back, [matching[..50].to_vec()]);
    let expected = TaskTotals {
        needs_you: 11,
        done: 44,
        earlier: 0,
        sleeping: 0,
        working: None,
        as_of_ms: NOW,
    };
    assert!(totals.iter().all(|read| *read == expected), "{totals:?}");
    let edge = page(&store, Some("needle"), TaskSeek::First).next;
    said(&mut store, "needle", RunEnd::Done);
    assert_eq!(
        result(&store, Some("needle"), TaskSeek::After(edge.expect("more"))),
        TaskResult::Changed,
        "a new match changes the ranked list"
    );
    let none = page(&store, Some("nowhere"), TaskSeek::First);
    assert_eq!(row_ids(&none.tasks), Vec::<u64>::new());
    assert_eq!(
        none.totals,
        TaskTotals {
            as_of_ms: NOW,
            ..TaskTotals::default()
        }
    );
}

/// Starts an active run of `thread`, and names it as the working task.
fn start_working(store: &Store, thread: u64, started_ms: i64) -> WorkingTask {
    let run = store.high_water().expect("ids").1.0 + 1;
    store
        .conn
        .execute(
            "INSERT INTO runs (id, thread, state, started_ms) VALUES (?1, ?2, 'active', ?3)",
            params![
                i64::try_from(run).expect("id"),
                i64::try_from(thread).expect("id"),
                started_ms
            ],
        )
        .expect("an active run");
    WorkingTask {
        thread: ThreadId(thread),
        run: RunId(run),
    }
}

fn working_page(store: &Store, search: Option<&str>, seek: TaskSeek, working: WorkingTask) -> Page {
    let TaskResult::Window {
        tasks,
        previous,
        next,
        totals,
    } = result_with(store, search, seek, Some(working))
    else {
        panic!("a window");
    };
    Page {
        tasks,
        previous,
        next,
        totals,
    }
}

/// Mutation: report the working task without the bucket it's saved in.
#[test]
fn a_working_task_is_named_with_its_saved_bucket_in_the_same_read() {
    let (_scratch, store, ids) = seeded("task-page-working", 8);
    let id = *ids
        .iter()
        .find(|id| **id % 4 == 0)
        .expect("an Earlier task");
    assert_eq!(id, 4);
    let working = start_working(&store, id, NOW);
    assert_eq!(
        working_page(&store, None, TaskSeek::First, working).totals,
        TaskTotals {
            needs_you: 2,
            done: 2,
            earlier: 2,
            sleeping: 2,
            working: Some(TaskWorking {
                task: working,
                saved: TaskState::Earlier,
            }),
            as_of_ms: NOW,
        }
    );
}

/// Mutation: report the working task only when its card is on this page.
#[test]
fn a_working_task_beyond_the_page_still_reports_its_bucket() {
    let (_scratch, store, ids) = seeded("task-page-working-far", 101);
    let awake = *ids.iter().filter(|id| **id % 4 != 3).min().expect("a task");
    assert_eq!(awake, 2);
    let working = start_working(&store, awake, NOW);
    let read = working_page(&store, None, TaskSeek::First, working);
    assert!(!read.tasks.iter().any(|row| row.id.0 == awake));
    assert_eq!(
        read.totals,
        TaskTotals {
            needs_you: 25,
            done: 25,
            earlier: 26,
            sleeping: 25,
            working: Some(TaskWorking {
                task: working,
                saved: TaskState::Earlier,
            }),
            as_of_ms: NOW,
        }
    );

    let asleep = *ids
        .iter()
        .find(|id| **id % 4 == 3)
        .expect("a sleeping task");
    assert_eq!(asleep, 3);
    // Started long ago, so its saved activity still puts it to sleep.
    let working = start_working(&store, asleep, 1);
    assert_eq!(
        working_page(&store, None, TaskSeek::First, working).totals,
        TaskTotals {
            needs_you: 25,
            done: 25,
            earlier: 26,
            sleeping: 25,
            working: Some(TaskWorking {
                task: working,
                saved: TaskState::Sleeping,
            }),
            as_of_ms: NOW,
        }
    );
}

/// Mutation: swap the ranked probe's two placeholders.
#[test]
fn a_search_reports_a_matching_working_task_and_ignores_an_unmatched_one() {
    let scratch = Scratch::new("task-page-working-search");
    let mut store = opened(&scratch);
    store.main_thread().expect("main");
    let mut matching = Vec::new();
    for _ in 0..3 {
        matching.push(said(&mut store, "needle", RunEnd::Done).0);
    }
    let other = said(&mut store, "other words", RunEnd::Done).0;
    let working = start_working(&store, matching[1], NOW);
    assert_eq!(
        working_page(&store, Some("needle"), TaskSeek::First, working).totals,
        TaskTotals {
            needs_you: 0,
            done: 2,
            earlier: 1,
            sleeping: 0,
            working: Some(TaskWorking {
                task: working,
                saved: TaskState::Earlier,
            }),
            as_of_ms: NOW,
        }
    );
    let outside = start_working(&store, other, NOW);
    assert_eq!(
        working_page(&store, Some("needle"), TaskSeek::First, outside).totals,
        TaskTotals {
            needs_you: 0,
            done: 2,
            earlier: 1,
            sleeping: 0,
            working: None,
            as_of_ms: NOW,
        }
    );
}

/// Mutation: bind the claimed run without its claimed thread.
#[test]
fn a_working_claim_crossed_with_another_tasks_run_reports_nothing() {
    let (_scratch, store, ids) = seeded("task-page-working-crossed", 8);
    let id = *ids.iter().find(|id| **id % 4 == 0).expect("a task");
    let real = start_working(&store, id, NOW);
    let crossed = WorkingTask {
        thread: ThreadId(8),
        run: real.run,
    };
    assert_eq!(
        working_page(&store, None, TaskSeek::First, crossed).totals,
        TaskTotals {
            needs_you: 2,
            done: 2,
            earlier: 2,
            sleeping: 2,
            working: None,
            as_of_ms: NOW,
        }
    );
}

/// Mutation: trust the announced run without the snapshot's latest run.
#[test]
fn a_working_claim_that_is_not_the_latest_active_run_reports_nothing() {
    let (_scratch, store, ids) = seeded("task-page-working-superseded", 8);
    let id = *ids.iter().find(|id| **id % 4 == 0).expect("a task");
    let first = start_working(&store, id, NOW);
    let second = start_working(&store, id, NOW);
    let saved = TaskTotals {
        needs_you: 2,
        done: 2,
        earlier: 2,
        sleeping: 2,
        working: None,
        as_of_ms: NOW,
    };
    assert_eq!(
        working_page(&store, None, TaskSeek::First, first).totals,
        saved
    );
    assert_eq!(
        working_page(&store, None, TaskSeek::First, second).totals,
        TaskTotals {
            working: Some(TaskWorking {
                task: second,
                saved: TaskState::Earlier,
            }),
            ..saved
        }
    );
}

/// Mutation: name a run the store has already ended.
#[test]
fn an_ended_working_run_reports_nothing() {
    let (_scratch, mut store, ids) = seeded("task-page-working-ended", 8);
    let id = *ids.iter().find(|id| **id % 4 == 0).expect("a task");
    let working = start_working(&store, id, NOW);
    store
        .end_run(ThreadId(id), working.run, &[], RunEnd::Done)
        .expect("end");
    assert_eq!(
        working_page(&store, None, TaskSeek::First, working).totals,
        TaskTotals {
            needs_you: 2,
            done: 3,
            earlier: 1,
            sleeping: 2,
            working: None,
            as_of_ms: NOW,
        }
    );
}

/// Mutation: swap the Needs you and Done saved codes.
#[test]
fn a_working_task_with_a_filing_review_reports_needs_you() {
    let (_scratch, store, ids) = seeded("task-page-working-review", 8);
    let id = *ids.iter().find(|id| **id % 4 == 0).expect("a task");
    let working = start_working(&store, id, NOW);
    store
        .conn
        .execute(
            "INSERT INTO actions (thread, version, stage, title, body, approval, created_ms)
             VALUES (?1, 1, '{\"kind\":\"draft\"}', 'draft', 'body', 1, ?2)",
            params![i64::try_from(id).expect("id"), NOW],
        )
        .expect("a filing review");
    assert_eq!(
        working_page(&store, None, TaskSeek::First, working).totals,
        TaskTotals {
            needs_you: 3,
            done: 2,
            earlier: 1,
            sleeping: 2,
            working: Some(TaskWorking {
                task: working,
                saved: TaskState::NeedsYou,
            }),
            as_of_ms: NOW,
        }
    );
}

/// Mutation: count Kumo's chat as a task.
#[test]
fn kumos_chat_is_never_working() {
    let (_scratch, store, _) = seeded("task-page-working-main", 8);
    let main = store.main_thread().expect("main");
    let working = start_working(&store, main.0, NOW);
    assert_eq!(
        working_page(&store, None, TaskSeek::First, working).totals,
        TaskTotals {
            needs_you: 2,
            done: 2,
            earlier: 2,
            sleeping: 2,
            working: None,
            as_of_ms: NOW,
        }
    );
}

/// 51 tasks changed at the same time, so the list is by descending id: 52 down to 2.
/// What a search read within `hits` index hits found: its tasks' ids, Changed or Narrow.
fn within(store: &Store, seek: TaskSeek, hits: usize) -> Result<Vec<u64>, &'static str> {
    match (store.pages())
        .task_rows(Some("needle"), seek, NOW, hits, None)
        .expect("read")
    {
        TaskRead::Page(page) => Ok(page.rows.iter().map(|(row, _)| row.id.0).collect()),
        TaskRead::Changed => Err("changed"),
        TaskRead::Narrow => Err("narrow"),
    }
}

fn hit_count(store: &Store) -> i64 {
    store
        .conn
        .query_row(
            "SELECT count(*) FROM events_fts WHERE events_fts MATCH '\"needle\"'",
            [],
            |row| row.get(0),
        )
        .expect("hits")
}

/// Mutations: let the budget's own last hit narrow the search; count only shown hits; check a
/// continuation's revision before the budget.
#[test]
fn a_search_past_its_hit_budget_is_narrowed_instead_of_listed() {
    let scratch = Scratch::new("task-page-narrow");
    let mut store = opened(&scratch);
    store.main_thread().expect("main");
    let mut matching: Vec<u64> = (0..3)
        .map(|_| said(&mut store, "needle", RunEnd::Done).0)
        .collect();
    matching.reverse();
    assert_eq!(hit_count(&store), 3);
    assert_eq!(within(&store, TaskSeek::First, 3), Ok(matching.clone()));
    assert_eq!(within(&store, TaskSeek::First, 2), Err("narrow"));
    let unshown = said(&mut store, "other words", RunEnd::Done);
    store
        .conn
        .execute(
            "INSERT INTO events (thread, kind, text, created_ms) VALUES (?1, 'note', 'needle', 1)",
            params![i64::try_from(unshown.0).expect("id")],
        )
        .expect("an unshown hit");
    assert_eq!(hit_count(&store), 4);
    assert_eq!(
        within(&store, TaskSeek::First, 3),
        Err("narrow"),
        "a hit the list doesn't show still costs the read"
    );
    assert_eq!(within(&store, TaskSeek::First, 4), Ok(matching.clone()));
    let TaskRead::Page(first) = (store.pages())
        .task_rows(Some("needle"), TaskSeek::First, NOW, 4, None)
        .expect("read")
    else {
        panic!("a page");
    };
    let edge = TaskEdge {
        key: first.rows[0].1,
        revision: first.revision,
    };
    assert_eq!(
        within(&store, TaskSeek::After(edge), 4),
        Ok(matching[1..].to_vec())
    );
    said(&mut store, "needle", RunEnd::Done);
    assert_eq!(
        within(&store, TaskSeek::After(edge), 4),
        Err("narrow"),
        "past the budget the list has no result to have changed from"
    );
}

/// Mutation: answer a narrowed search as a changed list.
#[test]
fn a_search_one_hit_past_the_budget_answers_narrow() {
    let scratch = Scratch::new("task-page-narrow-wire");
    let mut store = opened(&scratch);
    store.main_thread().expect("main");
    let task = said(&mut store, "needle", RunEnd::Done);
    store
        .conn
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i + 1 FROM n WHERE i < ?2)
             INSERT INTO events (thread, kind, text, created_ms) SELECT ?1, 'user', 'needle', 1 FROM n",
            params![i64::try_from(task.0).expect("id"), i64::try_from(SEARCH_HITS).expect("cap")],
        )
        .expect("hits up to the budget");
    assert_eq!(hit_count(&store), i64::try_from(SEARCH_HITS).expect("cap"));
    assert_eq!(
        row_ids(&page(&store, Some("needle"), TaskSeek::First).tasks),
        [task.0]
    );
    said(&mut store, "needle", RunEnd::Done);
    assert_eq!(
        result(&store, Some("needle"), TaskSeek::First),
        TaskResult::Narrow
    );
}

fn tied(name: &str) -> (Scratch, Store) {
    let (scratch, store, _) = seeded(name, 51);
    store
        .conn
        .execute(
            "UPDATE threads SET updated_ms = ?1 WHERE kind = 'thread'",
            [NOW],
        )
        .expect("tied");
    (scratch, store)
}

fn touch(store: &Store, id: u64) {
    store
        .conn
        .execute(
            "UPDATE threads SET updated_ms = ?1 WHERE id = ?2",
            params![NOW + 1, i64::try_from(id).expect("id")],
        )
        .expect("touched");
}

#[test]
fn a_task_that_crosses_an_edge_changes_the_list_instead_of_ending_it() {
    let (_scratch, store) = tied("task-page-cross-after");
    let first = page(&store, None, TaskSeek::First);
    assert_eq!(row_ids(&first.tasks), (3..=52).rev().collect::<Vec<_>>());
    touch(&store, 2);
    assert_eq!(
        result(&store, None, TaskSeek::After(first.next.expect("more"))),
        TaskResult::Changed,
        "task 2 moved above the edge, so nothing after it is the list's rest"
    );
}

#[test]
fn a_task_that_crosses_back_over_an_edge_changes_the_list_instead_of_repeating() {
    let (_scratch, store) = tied("task-page-cross-before");
    let first = page(&store, None, TaskSeek::First);
    let last = page(&store, None, TaskSeek::After(first.next.expect("more")));
    assert_eq!(row_ids(&last.tasks), [2]);
    touch(&store, 2);
    assert_eq!(
        result(
            &store,
            None,
            TaskSeek::Before(last.previous.expect("before"))
        ),
        TaskResult::Changed,
        "task 2 moved to the top, so the page before it would show it again"
    );
    let fresh = page(&store, None, TaskSeek::First);
    assert_eq!(
        row_ids(&fresh.tasks)[..2],
        [2, 52],
        "starting again shows it once"
    );
}

#[test]
fn a_task_is_awake_exactly_until_its_quiet_time_has_passed() {
    let (_scratch, store, _) = seeded("task-page-quiet", 0);
    store
        .conn
        .execute(
            "INSERT INTO threads (title, created_ms, updated_ms) VALUES ('task', 1, ?1), ('task', 1, ?2)",
            [NOW - TaskFact::QUIET_MS, NOW - TaskFact::QUIET_MS - 1],
        )
        .expect("tasks");
    assert_eq!(
        page(&store, None, TaskSeek::First).totals,
        TaskTotals {
            earlier: 1,
            sleeping: 1,
            as_of_ms: NOW,
            ..TaskTotals::default()
        }
    );
}

#[test]
fn a_cut_task_page_keeps_its_far_edge_in_either_direction() {
    let (_scratch, store, ids) = seeded("task-page-cut", 100);
    store
        .conn
        .execute(
            "UPDATE threads SET title = ?1 WHERE kind = 'thread'",
            ["é".repeat(500)],
        )
        .expect("long titles");
    let expected = listed(&ids);
    let first = page(&store, None, TaskSeek::First);
    let sent = first.tasks.len();
    assert!(sent > 1 && sent < MAX_PAGE_ROWS, "{sent}");
    assert_eq!(row_ids(&first.tasks), expected[..sent]);
    assert_eq!(
        first.next.map(|edge| edge.key.id),
        first.tasks.last().map(|row| row.id)
    );
    let next = first.next.expect("more");
    let second = page(&store, None, TaskSeek::After(next));
    assert_eq!(
        row_ids(&second.tasks),
        expected[sent..sent + second.tasks.len()]
    );
    let end = second.tasks.last().expect("rows").id;
    let back = page(&store, None, TaskSeek::Before(second.next.expect("more")));
    let at = expected.iter().position(|id| *id == end.0).expect("listed");
    assert_eq!(
        row_ids(&back.tasks),
        expected[at - back.tasks.len()..at],
        "the cut drops the farthest tasks, so the page still reaches its pivot"
    );
    assert_eq!(
        back.previous.map(|edge| edge.key.id),
        back.tasks.first().map(|row| row.id)
    );
    assert_eq!(back.next.map(|edge| edge.key.id.0), Some(expected[at - 1]));
}

#[test]
fn twenty_thousand_tasks_page_and_count_in_one_read() {
    let (_scratch, store, ids) = seeded("task-page-large", 20_000);
    let expected = listed(&ids);
    let first = page(&store, None, TaskSeek::First);
    assert_eq!(row_ids(&first.tasks), expected[..50]);
    assert_eq!(first.totals, totals_of(&ids));
    let pivot = &expected[12_345];
    let key = TaskEdge {
        key: ThreadCursor {
            updated_ms: if pivot % 4 == 3 { 1 } else { NOW },
            id: ThreadId(*pivot),
            rank_bits: 0,
        },
        revision: first.next.expect("more").revision,
    };
    let deep = page(&store, None, TaskSeek::After(key));
    assert_eq!(row_ids(&deep.tasks), expected[12_346..12_396]);
    let back = page(&store, None, TaskSeek::Before(key));
    assert_eq!(row_ids(&back.tasks), expected[12_295..12_345]);
    assert_eq!(deep.totals, totals_of(&ids));
}

/// Prints the plain list's query plan, then how long a First and a deep After take at growing
/// store sizes, then how long a search's First takes at growing hit counts and fan-out, with each
/// search's wall-clock window so a sampler can attribute memory to it.
#[test]
#[ignore = "a measurement, run by hand: cargo test -p kumochi-brain --lib measure_task_pages -- --ignored --nocapture"]
fn measure_task_pages() {
    measure_plain_pages();
    // Hits, the tasks they spread over, and the budgets each is read under.
    let cases: [(u32, u32, &[usize]); 8] = [
        (10_000, 1_000, &[10_000, 9_999]),
        (50_000, 5_000, &[50_000, 49_999]),
        (100_000, 10_000, &[100_000, 99_999]),
        (200_000, 20_000, &[200_000, 199_999]),
        (500_000, 50_000, &[SEARCH_HITS]),
        (1_000_000, 100_000, &[SEARCH_HITS]),
        (200_000, 200_000, &[SEARCH_HITS]),
        (1_000_000, 1_000_000, &[SEARCH_HITS]),
    ];
    let wall = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_millis()
    };
    for (hits, tasks, budgets) in cases {
        let (_scratch, store, ids) = seeded("task-page-measure-search", tasks);
        store
            .conn
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < ?1)
                 INSERT INTO events (thread, kind, text, created_ms)
                 SELECT ?2 + i % ?3, 'user', 'needle in the report', 1 FROM n",
                params![
                    hits,
                    i64::try_from(ids[0]).expect("id"),
                    i64::try_from(ids.len()).expect("tasks")
                ],
            )
            .expect("hits");
        for &budget in budgets {
            let (from, start) = (wall(), Instant::now());
            let mut narrowed = false;
            for _ in 0..10 {
                let read = (store.pages())
                    .task_rows(Some("needle"), TaskSeek::First, NOW, budget, None)
                    .expect("read");
                narrowed = matches!(read, TaskRead::Narrow);
            }
            let each = start.elapsed() / 10;
            let to = wall();
            let what = if narrowed { "narrowed" } else { "listed" };
            println!(
                "{hits} hits over {tasks} tasks, budget {budget}: {what} in {each:?} per read, from {from} to {to} ms"
            );
        }
    }
}

fn measure_plain_pages() {
    for count in [1_000, 10_000, 50_000] {
        let (_scratch, store, ids) = seeded("task-page-measure", count);
        if count == 1_000 {
            let plan = format!(
                "EXPLAIN QUERY PLAN {}",
                super::task_page::statement(None, TaskSeek::First)
            );
            let mut query = store.conn.prepare(&plan).expect("plan");
            let mut rows = query
                .query(params![
                    0,
                    NOW,
                    1,
                    51,
                    Option::<i64>::None,
                    Option::<i64>::None
                ])
                .expect("plan rows");
            while let Some(row) = rows.next().expect("plan row") {
                println!("{}", row.get::<_, String>(3).expect("detail"));
            }
        }
        let middle = listed(&ids)[ids.len() / 2];
        let key = TaskEdge {
            key: ThreadCursor {
                updated_ms: if middle % 4 == 3 { 1 } else { NOW },
                id: ThreadId(middle),
                rank_bits: 0,
            },
            revision: page(&store, None, TaskSeek::First)
                .next
                .expect("more")
                .revision,
        };
        for (name, seek) in [("first", TaskSeek::First), ("after", TaskSeek::After(key))] {
            let start = Instant::now();
            for _ in 0..10 {
                page(&store, None, seek);
            }
            println!("{count} tasks, {name}: {:?} per page", start.elapsed() / 10);
        }
    }
}
