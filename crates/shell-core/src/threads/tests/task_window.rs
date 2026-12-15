//! Browse's Tasks list a page at a time: seeks, totals, a changed list and a lost connection.

use super::*;
use kumochi_protocol::message::{TaskEdge, TaskResult, TaskTotals};

fn task(id: u64) -> ThreadRow {
    ThreadRow {
        id: ThreadId(id),
        title: format!("task {id}"),
        updated_ms: 5,
        kind: ThreadKind::Thread,
        choice: None,
        task: None,
        last_line: String::new(),
    }
}

fn edge(id: u64) -> TaskEdge {
    TaskEdge {
        key: ThreadCursor {
            updated_ms: 5,
            id: ThreadId(id),
            rank_bits: 0,
        },
        revision: 77,
    }
}

const TOTALS: TaskTotals = TaskTotals {
    needs_you: 120,
    done: 2,
    earlier: 3,
    sleeping: 4,
    as_of_ms: 9,
};

fn window(request: u32, ids: &[u64], next: Option<TaskEdge>) -> DataToShell {
    page(request, ids, None, next)
}

fn page(
    request: u32,
    ids: &[u64],
    previous: Option<TaskEdge>,
    next: Option<TaskEdge>,
) -> DataToShell {
    DataToShell::TaskPage {
        request,
        result: TaskResult::Window {
            tasks: ids.iter().copied().map(task).collect(),
            previous,
            next,
            totals: TOTALS,
        },
    }
}

/// Turns the page Browse offers now, as a press on its control would.
fn turn(browse: &mut Threads, turn: Turn) -> bool {
    let Some(paging) = browse.task_paging() else {
        return false;
    };
    browse.turn_tasks(paging, turn)
}

/// The turns offered, as (previous, next, retry).
fn offered(browse: &Threads) -> Option<(bool, bool, bool)> {
    browse
        .task_paging()
        .map(|paging| (paging.previous, paging.next, paging.retry))
}

/// Each request as its id, words and seek; anything but a task page fails the test.
fn seeks(browse: &mut Threads) -> Vec<(u32, Option<String>, TaskSeek)> {
    browse
        .requests()
        .into_iter()
        .map(|request| match request {
            DataToBrain::PageRequest {
                request,
                page: PageOf::Tasks { search, seek },
            } => (request, search, seek),
            other => panic!("not a task page: {other:?}"),
        })
        .collect()
}

fn rows(browse: &Threads) -> Vec<u64> {
    browse.rows.iter().map(|row| row.id.0).collect()
}

fn browsing() -> Threads {
    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    browse
}

#[test]
fn browse_shows_one_task_page_at_a_time_with_the_whole_lists_totals() {
    let mut browse = browsing();
    assert_eq!(seeks(&mut browse), [(1, None, TaskSeek::First)]);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert_eq!(rows(&browse), [9, 8]);
    assert_eq!(browse.task_totals(), Some(TOTALS));
    assert!(turn(&mut browse, Turn::More));
    assert_eq!(seeks(&mut browse), [(2, None, TaskSeek::After(edge(8)))]);
    browse.apply(window(2, &[7], None));
    assert_eq!(rows(&browse), [7], "the next page replaces the shown one");
    assert!(!turn(&mut browse, Turn::More));
    assert_eq!(
        seeks(&mut browse),
        Vec::new(),
        "nothing lies past the last page"
    );
    for request in 3..8 {
        browse.run_state(ThreadId(3));
        assert_eq!(
            seeks(&mut browse),
            [(request, None, TaskSeek::After(edge(8)))],
            "a change reads the shown page again from where it started, each reply freeing its slot"
        );
        browse.apply(window(request, &[7], None));
    }
}

#[test]
fn a_changed_task_list_keeps_its_page_until_the_first_page_replaces_it() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert!(turn(&mut browse, Turn::More));
    seeks(&mut browse);
    browse.apply(window(2, &[7], None));
    browse.run_state(ThreadId(3));
    assert_eq!(seeks(&mut browse), [(3, None, TaskSeek::After(edge(8)))]);
    browse.apply(DataToShell::TaskPage {
        request: 3,
        result: TaskResult::Changed,
    });
    assert_eq!(rows(&browse), [7]);
    assert!(!browse.failed);
    assert_eq!(
        seeks(&mut browse),
        [(4, None, TaskSeek::First)],
        "the shown page's edge is stale, so reading it again would only answer Changed"
    );
    browse.apply(window(4, &[6], None));
    assert_eq!(rows(&browse), [6]);
    browse.changed();
    assert_eq!(seeks(&mut browse), [(5, None, TaskSeek::First)]);
}

#[test]
fn a_task_search_reads_its_first_page_and_checks_the_widest_seek_it_could_send() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    browse.search("  needle ");
    assert_eq!(browse.task_totals(), None, "the old list's totals went");
    assert_eq!(
        seeks(&mut browse),
        [(2, Some("needle".to_owned()), TaskSeek::First)]
    );
    let widest = TaskEdge {
        key: ThreadCursor {
            updated_ms: i64::MAX,
            id: ThreadId(u64::MAX),
            rank_bits: u64::MAX,
        },
        revision: u64::MAX,
    };
    let sendable = |words: &str| {
        let page = DataToBrain::PageRequest {
            request: u32::MAX,
            page: PageOf::Tasks {
                search: Some(words.to_owned()),
                seek: TaskSeek::After(widest),
            },
        };
        frame::encode(&page, Pipe::Data).is_ok()
    };
    let (mut fits, mut over) = (1, 1 << 20);
    assert!(sendable("a") && !sendable(&"a".repeat(over)));
    while over - fits > 1 {
        let mid = usize::midpoint(fits, over);
        if sendable(&"a".repeat(mid)) {
            fits = mid;
        } else {
            over = mid;
        }
    }
    let longest = "a".repeat(fits);
    browse.search(&longest);
    assert!(browse.search_error.is_none());
    browse.search(&format!("{longest}a"));
    assert!(browse.search_error.is_some());
    let (mut threads, _) = Threads::bounded_pair();
    threads.search(&format!("{longest}a"));
    assert!(
        threads.search_error.is_none(),
        "the plain list's shorter request still fits, so only Browse's seek decides"
    );
}

/// The brain's hard lease closes the link when a page read outlives it, with that page in flight.
#[test]
fn a_lost_connection_drops_the_page_in_flight_and_reads_the_first_page_again() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert!(turn(&mut browse, Turn::More));
    assert_eq!(seeks(&mut browse), [(2, None, TaskSeek::After(edge(8)))]);
    browse.disconnected();
    assert_eq!(browse.task_totals(), None);
    for request in 3..7 {
        browse.connected();
        assert_eq!(
            seeks(&mut browse),
            [(request, None, TaskSeek::First)],
            "no lost page keeps a read slot"
        );
        browse.disconnected();
    }
    browse.connected();
    assert_eq!(seeks(&mut browse), [(7, None, TaskSeek::First)]);
    browse.apply(window(2, &[7], None));
    assert_eq!(
        rows(&browse),
        [9, 8],
        "the lost page's late reply is ignored"
    );
    assert_eq!(browse.task_totals(), None);
    browse.apply(window(7, &[5], None));
    assert_eq!(rows(&browse), [5]);
    assert_eq!(browse.task_totals(), Some(TOTALS));
}

#[test]
fn a_failed_task_page_keeps_the_shown_one() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert!(turn(&mut browse, Turn::More));
    seeks(&mut browse);
    browse.apply(DataToShell::PageFailed { request: 2 });
    assert!(browse.failed);
    assert_eq!(rows(&browse), [9, 8]);
    assert_eq!(browse.task_totals(), Some(TOTALS));
    assert_eq!(offered(&browse), Some((false, true, true)));
    assert!(turn(&mut browse, Turn::Retry));
    assert_eq!(
        seeks(&mut browse),
        [(3, None, TaskSeek::After(edge(8)))],
        "Retry sends the failed turn again with a new request"
    );
    browse.apply(window(3, &[7], None));
    assert_eq!(rows(&browse), [7]);
    assert_eq!(offered(&browse), None, "a single last page offers no turn");
}

#[test]
fn a_turn_is_taken_once_and_only_from_the_page_it_was_offered_on() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert_eq!(offered(&browse), Some((false, true, false)));
    let first = browse.task_paging().expect("the first page's turns");
    assert!(browse.turn_tasks(first, Turn::More));
    assert!(
        !browse.turn_tasks(first, Turn::More),
        "a second press waits"
    );
    assert_eq!(seeks(&mut browse), [(2, None, TaskSeek::After(edge(8)))]);
    browse.apply(page(2, &[7, 6], Some(edge(7)), Some(edge(6))));
    assert_eq!(offered(&browse), Some((true, true, false)));
    assert!(
        !browse.turn_tasks(first, Turn::Previous),
        "the first page's control can't turn the second"
    );
    assert_eq!(seeks(&mut browse), Vec::new());
    assert!(turn(&mut browse, Turn::Previous));
    assert_eq!(seeks(&mut browse), [(3, None, TaskSeek::Before(edge(7)))]);
    browse.apply(window(3, &[9, 8], Some(edge(8))));
    assert_eq!(rows(&browse), [9, 8]);
    browse.run_state(ThreadId(3));
    assert_eq!(seeks(&mut browse), [(4, None, TaskSeek::Before(edge(7)))]);
    browse.apply(DataToShell::TaskPage {
        request: 4,
        result: TaskResult::Changed,
    });
    assert_eq!(offered(&browse), None, "a changed list's edges are stale");
    browse.hide();
    assert_eq!(offered(&browse), None);
}
