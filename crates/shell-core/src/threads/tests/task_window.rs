//! Browse's Tasks list a page at a time: seeks, totals, a changed list and a lost connection.

use super::*;
use kumochi_protocol::message::{TaskEdge, TaskFact, TaskResult, TaskState, TaskTotals};

fn task(id: u64) -> ThreadRow {
    ThreadRow {
        id: ThreadId(id),
        title: format!("task {id}"),
        updated_ms: 5,
        kind: ThreadKind::Thread,
        choice: None,
        task: None,
        last_line: String::new(),
        app: None,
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
    working: None,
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
    browse.turn_tasks(paging, turn).is_some()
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

/// Mutations: keep the shown page's rows, edges or totals under a narrow answer; read a narrowed
/// search again from the turn that narrowed it; keep it narrowed under new words.
#[test]
fn a_narrowed_search_shows_no_page_turn_or_totals_until_its_words_change() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    browse.search("the");
    let the = || Some("the".to_owned());
    assert_eq!(seeks(&mut browse), [(2, the(), TaskSeek::First)]);
    browse.apply(window(2, &[5, 4], Some(edge(4))));
    assert!(turn(&mut browse, Turn::More));
    assert_eq!(seeks(&mut browse), [(3, the(), TaskSeek::After(edge(4)))]);
    browse.apply(DataToShell::TaskPage {
        request: 3,
        result: TaskResult::Narrow,
    });
    assert!(browse.task_narrow());
    assert_eq!(rows(&browse), Vec::<u64>::new());
    assert_eq!(browse.task_totals(), None);
    assert_eq!(offered(&browse), None, "no edge, total or Retry to offer");
    browse.hold_tasks(&[ThreadId(4)]);
    browse.hold_tasks(&[]);
    assert_eq!(
        seeks(&mut browse),
        [(4, the(), TaskSeek::First)],
        "a narrowed search has no page to read again"
    );
    browse.apply(DataToShell::TaskPage {
        request: 4,
        result: TaskResult::Narrow,
    });
    browse.search("the clouds");
    assert!(!browse.task_narrow());
    assert_eq!(
        seeks(&mut browse),
        [(5, Some("the clouds".to_owned()), TaskSeek::First)]
    );
}

/// Mutations: narrow only the page that answered; keep a renamed row's cached page; read again
/// after Narrow.
#[test]
fn a_renamed_tasks_page_answering_narrow_narrows_the_search_and_its_renames_read_first() {
    let mut browse = browsing();
    browse.search("the");
    let the = || Some("the".to_owned());
    assert_eq!(seeks(&mut browse), [(1, the(), TaskSeek::First)]);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert!(turn(&mut browse, Turn::More));
    assert_eq!(seeks(&mut browse), [(2, the(), TaskSeek::After(edge(8)))]);
    browse.apply(page(2, &[7], Some(edge(7)), None));
    assert!(turn(&mut browse, Turn::Previous));
    assert_eq!(seeks(&mut browse), [(3, the(), TaskSeek::Before(edge(7)))]);
    browse.apply(page(3, &[9, 8], None, Some(edge(8))));
    browse.renamed(ThreadId(7), "flight");
    assert_eq!(
        seeks(&mut browse),
        [(4, the(), TaskSeek::After(edge(8)))],
        "the renamed task's own page is read"
    );
    browse.apply(DataToShell::TaskPage {
        request: 4,
        result: TaskResult::Narrow,
    });
    assert!(browse.task_narrow());
    assert_eq!(
        (rows(&browse), browse.task_totals(), offered(&browse)),
        (Vec::new(), None, None),
        "nothing the shown page listed stands"
    );
    assert_eq!(
        seeks(&mut browse),
        Vec::new(),
        "a narrowed search reads nothing"
    );
    browse.changed();
    assert_eq!(
        seeks(&mut browse),
        [(5, the(), TaskSeek::First)],
        "the rename's notice reads First, not its old page"
    );
}

/// Mutation: offer Retry for a narrowed search's failed read.
#[test]
fn a_narrowed_search_never_offers_retry() {
    let mut browse = browsing();
    browse.search("the");
    seeks(&mut browse);
    browse.apply(DataToShell::TaskPage {
        request: 1,
        result: TaskResult::Narrow,
    });
    browse.hold_tasks(&[ThreadId(4)]);
    browse.hold_tasks(&[]);
    assert_eq!(
        seeks(&mut browse),
        [(2, Some("the".to_owned()), TaskSeek::First)]
    );
    browse.apply(DataToShell::PageFailed { request: 2 });
    assert!(browse.task_narrow());
    assert_eq!(offered(&browse), None);
}

#[test]
fn a_narrowed_rename_read_retires_the_retry_its_notice_overtook() {
    let mut browse = browsing();
    browse.search("the");
    let words = || Some("the".to_owned());
    assert_eq!(seeks(&mut browse), [(1, words(), TaskSeek::First)]);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert!(turn(&mut browse, Turn::More));
    let old = TaskSeek::After(edge(8));
    assert_eq!(seeks(&mut browse), [(2, words(), old)]);
    browse.apply(page(2, &[7], Some(edge(7)), None));
    assert!(turn(&mut browse, Turn::Previous));
    assert_eq!(
        seeks(&mut browse),
        [(3, words(), TaskSeek::Before(edge(7)))]
    );
    browse.apply(window(3, &[9, 8], Some(edge(8))));

    browse.renamed(ThreadId(7), "flight");
    assert_eq!(seeks(&mut browse), [(4, words(), old)]);
    browse.apply(DataToShell::PageFailed { request: 4 });
    assert!(turn(&mut browse, Turn::Retry));
    browse.changed();
    assert_eq!(seeks(&mut browse), [(5, words(), old)]);
    browse.apply(DataToShell::TaskPage {
        request: 5,
        result: TaskResult::Narrow,
    });
    assert_eq!(offered(&browse), None);
    assert_eq!(
        browse.row(ThreadId(7)).map(|row| row.title.as_str()),
        Some("task 7")
    );
    assert_eq!(seeks(&mut browse), [], "Narrow retires the unclaimed Retry");

    browse.changed();
    assert_eq!(seeks(&mut browse), [(6, words(), TaskSeek::First)]);
    browse.changed();
    browse.apply(DataToShell::TaskPage {
        request: 6,
        result: TaskResult::Narrow,
    });
    assert_eq!(seeks(&mut browse), [], "Narrow also retires an owed First");
    browse.changed();
    assert_eq!(seeks(&mut browse), [(7, words(), TaskSeek::First)]);
    let mut renamed = task(7);
    renamed.title = "flight".into();
    browse.apply(crate::tasks::task_page_for_tests(7, vec![renamed]));
    assert_eq!(
        browse.row(ThreadId(7)).map(|row| row.title.as_str()),
        Some("flight")
    );
    browse.changed();
    assert_eq!(seeks(&mut browse), [], "the rename is now confirmed");
}

#[test]
fn a_failed_task_page_keeps_the_shown_one() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    let first = browse.task_paging().expect("the first page's turns");
    assert!(turn(&mut browse, Turn::More));
    seeks(&mut browse);
    browse.apply(DataToShell::PageFailed { request: 2 });
    assert!(browse.failed);
    assert_eq!(rows(&browse), [9, 8]);
    assert_eq!(browse.task_totals(), Some(TOTALS));
    assert_eq!(offered(&browse), Some((false, true, true)));
    let retry = browse.task_paging().expect("Retry");
    assert!(
        !retry.landed_since(first),
        "a failure offers Retry from the same shown page"
    );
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
    assert_eq!(
        browse.turn_tasks(first, Turn::More),
        Some(TaskSeek::After(edge(8))),
        "the turn reports the seek its read takes"
    );
    assert_eq!(
        browse.turn_tasks(first, Turn::More),
        None,
        "a second press waits"
    );
    assert_eq!(browse.task_shown(), Some(TaskSeek::First));
    assert_eq!(seeks(&mut browse), [(2, None, TaskSeek::After(edge(8)))]);
    browse.apply(page(2, &[7, 6], Some(edge(7)), Some(edge(6))));
    assert_eq!(offered(&browse), Some((true, true, false)));
    let second = browse.task_paging().expect("the second page's turns");
    assert!(
        second.landed_since(first),
        "a landed page is another than the one turned from"
    );
    assert!(
        browse.turn_tasks(first, Turn::Previous).is_none(),
        "the first page's control can't turn the second"
    );
    assert_eq!(seeks(&mut browse), Vec::new());
    browse.hold_tasks(&[ThreadId(6)]);
    assert!(
        !turn(&mut browse, Turn::Previous),
        "no turn while a delete waits"
    );
    browse.hold_tasks(&[]);
    assert_eq!(
        seeks(&mut browse),
        [(3, None, TaskSeek::After(edge(8)))],
        "the hold's end reads the shown page once"
    );
    browse.apply(page(3, &[7, 6], Some(edge(7)), Some(edge(6))));
    assert!(turn(&mut browse, Turn::Previous));
    assert_eq!(seeks(&mut browse), [(4, None, TaskSeek::Before(edge(7)))]);
    browse.apply(window(4, &[9, 8], Some(edge(8))));
    assert_eq!(rows(&browse), [9, 8]);
    browse.run_state(ThreadId(3));
    assert_eq!(seeks(&mut browse), [(5, None, TaskSeek::Before(edge(7)))]);
    browse.apply(DataToShell::TaskPage {
        request: 5,
        result: TaskResult::Changed,
    });
    assert_eq!(offered(&browse), None, "a changed list's edges are stale");
    assert_eq!(seeks(&mut browse), [(6, None, TaskSeek::First)]);
    browse.apply(window(6, &[9, 8], Some(edge(8))));
    assert_eq!(offered(&browse), Some((false, true, false)));
    browse.hide();
    assert_eq!(offered(&browse), None, "a hidden tab turns nothing");
}

fn saved(id: u64, state: TaskState) -> ThreadRow {
    ThreadRow {
        task: Some(TaskFact {
            latest_run: None,
            last_activity_ms: 5,
            state,
        }),
        ..task(id)
    }
}

/// Mutation: keep the old list's rule that a run on the first row needs no read.
#[test]
fn a_run_on_the_first_task_reads_the_shown_page_again() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], None));
    browse.run_state(ThreadId(9));
    assert_eq!(seeks(&mut browse), [(2, None, TaskSeek::First)]);
}

/// Mutations: subtract a deleted task the page no longer holds; install a page while a delete
/// is unanswered; owe no read once it is answered.
#[test]
fn a_deleted_task_leaves_the_totals_once_and_its_card_stays_until_the_answer() {
    let mut browse = browsing();
    seeks(&mut browse);
    let first = DataToShell::TaskPage {
        request: 1,
        result: TaskResult::Window {
            tasks: vec![saved(9, TaskState::NeedsYou), saved(8, TaskState::Done)],
            previous: None,
            next: None,
            totals: TOTALS,
        },
    };
    browse.apply(first);
    browse.run_state(ThreadId(3));
    assert_eq!(seeks(&mut browse), [(2, None, TaskSeek::First)]);
    browse.hold_tasks(&[ThreadId(8)]);
    browse.apply(window(2, &[7], None));
    assert_eq!(
        rows(&browse),
        [9, 8],
        "the delete's card stays for its answer"
    );
    browse.run_state(ThreadId(3));
    assert_eq!(
        seeks(&mut browse),
        Vec::new(),
        "nothing is read while it waits"
    );
    browse.deleted(ThreadId(8));
    browse.deleted(ThreadId(8));
    browse.deleted(ThreadId(5));
    assert_eq!(rows(&browse), [9]);
    assert_eq!(
        browse
            .task_totals()
            .map(|totals| (totals.needs_you, totals.done)),
        Some((120, 1)),
        "only the shown page's own Done task leaves the count, once"
    );
    browse.hold_tasks(&[]);
    assert_eq!(seeks(&mut browse), [(3, None, TaskSeek::First)]);
    browse.apply(window(3, &[9], None));
    assert_eq!(
        browse.task_totals(),
        Some(TOTALS),
        "the read's totals replace it"
    );
    browse.deleted(ThreadId(9));
    assert_eq!(
        seeks(&mut browse),
        [(4, None, TaskSeek::First)],
        "an idle delete reads the page again"
    );
}

/// Mutation: let a list read claim its slot while the search is too long to send.
#[test]
fn a_search_too_long_to_send_claims_no_slot_and_its_correction_reads() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], None));
    browse.hold_tasks(&[ThreadId(8)]);
    browse.search(&"a".repeat(1 << 20));
    assert!(browse.search_error.is_some());
    browse.deleted(ThreadId(8));
    browse.hold_tasks(&[]);
    browse.run_state(ThreadId(9));
    browse.more_threads();
    assert_eq!(
        browse.requests().len(),
        0,
        "a repair owed under that search can't be sent, so it claims nothing"
    );
    browse.search("needle");
    assert_eq!(
        seeks(&mut browse),
        [(2, Some("needle".to_owned()), TaskSeek::First)]
    );
}

/// Mutations: drop the totals on a plain refresh; offer no Retry for the rows a failed first page
/// leaves; offer the old page's edges with it.
#[test]
fn a_return_to_the_tab_keeps_the_totals_until_the_first_page_replaces_them() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    browse.hide();
    browse.show();
    assert_eq!(browse.task_totals(), Some(TOTALS));
    assert_eq!(seeks(&mut browse), [(2, None, TaskSeek::First)]);
    for request in [2, 4] {
        browse.apply(DataToShell::PageFailed { request });
        assert_eq!(
            (rows(&browse), offered(&browse)),
            (vec![9, 8], Some((false, false, true))),
            "the rows kept offer Retry alone"
        );
        assert!(turn(&mut browse, Turn::Retry));
        assert_eq!(seeks(&mut browse), [(request + 1, None, TaskSeek::First)]);
        browse.apply(window(request + 1, &[9, 8], Some(edge(8))));
        assert_eq!(offered(&browse), Some((false, true, false)));
        browse.disconnected();
        browse.connected();
        assert_eq!(seeks(&mut browse), [(request + 2, None, TaskSeek::First)]);
    }
}

/// Mutations: keep the shown seek or an edge after `Changed`; read a rename from the first page;
/// retry a rename's reread as one.
#[test]
fn a_changed_list_never_reads_its_stale_edges_again() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert!(turn(&mut browse, Turn::More));
    seeks(&mut browse);
    browse.apply(page(2, &[7], Some(edge(7)), Some(edge(7))));
    browse.renamed(ThreadId(7), "renamed");
    assert_eq!(
        seeks(&mut browse),
        [(3, None, TaskSeek::After(edge(8)))],
        "a rename reads the shown page again from where it started"
    );
    browse.apply(DataToShell::PageFailed { request: 3 });
    assert!(turn(&mut browse, Turn::Retry));
    assert_eq!(seeks(&mut browse), [(4, None, TaskSeek::After(edge(8)))]);
    browse.apply(page(4, &[7], Some(edge(7)), Some(edge(7))));
    assert_eq!(
        (seeks(&mut browse), browse.listing()),
        (Vec::new(), false),
        "a retried rename's reread is read once"
    );
    browse.run_state(ThreadId(3));
    assert_eq!(seeks(&mut browse), [(5, None, TaskSeek::After(edge(8)))]);
    browse.apply(DataToShell::TaskPage {
        request: 5,
        result: TaskResult::Changed,
    });
    assert_eq!(seeks(&mut browse), [(6, None, TaskSeek::First)]);
    browse.apply(DataToShell::PageFailed { request: 6 });
    assert!(!turn(&mut browse, Turn::More), "no More past a stale edge");
    assert!(!turn(&mut browse, Turn::Previous));
    browse.run_state(ThreadId(3));
    assert_eq!(
        seeks(&mut browse),
        [(7, None, TaskSeek::First)],
        "a change after the failed first page reads it, not the stale page"
    );
}

/// Mutations: read an off-page rename from the shown page; install its page over the shown one;
/// keep reading a page that changed for its renames; keep its read queued by a notice.
#[test]
fn a_rename_off_the_shown_page_reads_its_own_page_and_keeps_the_shown_one() {
    let mut browse = browsing();
    seeks(&mut browse);
    browse.apply(window(1, &[9, 8], Some(edge(8))));
    assert!(turn(&mut browse, Turn::More));
    seeks(&mut browse);
    browse.apply(page(2, &[7], Some(edge(7)), None));
    browse.renamed(ThreadId(9), "trip");
    assert_eq!(
        seeks(&mut browse),
        [(3, None, TaskSeek::First)],
        "the renamed task's own page is read"
    );
    let mut renamed = task(9);
    renamed.title = "trip".into();
    browse.apply(DataToShell::TaskPage {
        request: 3,
        result: TaskResult::Window {
            tasks: vec![renamed, task(8)],
            previous: None,
            next: Some(edge(8)),
            totals: TOTALS,
        },
    });
    assert_eq!(
        (
            rows(&browse),
            offered(&browse),
            browse.row(ThreadId(9)).map(|row| row.title.as_str()),
            browse.listing()
        ),
        (vec![7], Some((true, false, false)), Some("trip"), false),
        "the shown page stays and the new title is known"
    );
    assert!(turn(&mut browse, Turn::Previous));
    assert_eq!(seeks(&mut browse), [(4, None, TaskSeek::Before(edge(7)))]);
    browse.apply(page(4, &[9, 8], None, Some(edge(8))));
    browse.renamed(ThreadId(7), "flight");
    assert_eq!(seeks(&mut browse), [(5, None, TaskSeek::After(edge(8)))]);
    browse.changed();
    browse.apply(DataToShell::TaskPage {
        request: 5,
        result: TaskResult::Changed,
    });
    assert_eq!(
        (seeks(&mut browse), rows(&browse)),
        (vec![(6, None, TaskSeek::Before(edge(7)))], vec![9, 8]),
        "a renamed task's page that changed reads the shown page in its place"
    );
    browse.apply(page(6, &[9, 8], None, Some(edge(8))));
    browse.changed();
    assert_eq!(
        seeks(&mut browse),
        [(7, None, TaskSeek::Before(edge(7)))],
        "and so does its next notice"
    );
}

/// Page 1's tasks 9 and 8, task 9 titled `flight`.
fn renamed_first(request: u32) -> DataToShell {
    DataToShell::TaskPage {
        request,
        result: TaskResult::Window {
            tasks: vec![
                ThreadRow {
                    title: "flight".into(),
                    ..task(9)
                },
                task(8),
            ],
            previous: None,
            next: Some(edge(8)),
            totals: TOTALS,
        },
    }
}

/// Mutation: drop a ranked search's notice before its renames are read again.
#[test]
fn a_searched_rename_off_the_shown_page_is_read_again_on_its_notice_either_way_round() {
    let words = || Some("trip".to_owned());
    for notice_first in [false, true] {
        let mut browse = browsing();
        browse.search("trip");
        assert_eq!(seeks(&mut browse), [(1, words(), TaskSeek::First)]);
        browse.apply(window(1, &[9, 8], Some(edge(8))));
        assert!(turn(&mut browse, Turn::More));
        assert_eq!(seeks(&mut browse), [(2, words(), TaskSeek::After(edge(8)))]);
        browse.apply(page(2, &[7], Some(edge(7)), None));
        browse.renamed(ThreadId(9), "flight");
        assert_eq!(seeks(&mut browse), [(3, words(), TaskSeek::First)]);
        if notice_first {
            browse.changed();
        }
        browse.apply(window(3, &[9, 8], Some(edge(8))));
        if !notice_first {
            browse.changed();
        }
        assert_eq!(
            seeks(&mut browse),
            [(4, words(), TaskSeek::First)],
            "the commit's notice reads the renamed task's page again (notice first: {notice_first})"
        );
        browse.apply(renamed_first(4));
        let left = seeks(&mut browse);
        assert_eq!(
            (
                rows(&browse),
                browse.row(ThreadId(9)).map(|row| row.title.as_str()),
                left,
                browse.listing()
            ),
            (vec![7], Some("flight"), Vec::new(), false),
            "notice first: {notice_first}"
        );
    }
}

/// Mutations: let the shown page's repair clear another page's failed rename read; keep its Retry
/// once a notice read that page.
#[test]
fn another_page_s_failed_rename_read_keeps_its_retry_through_the_shown_page_s_repair() {
    // Page 1's rename read fails while page 2 shows, then Retry or the next notice reads page 1.
    for by_notice in [false, true] {
        let mut browse = browsing();
        seeks(&mut browse);
        browse.apply(window(1, &[9, 8], Some(edge(8))));
        assert!(turn(&mut browse, Turn::More));
        seeks(&mut browse);
        browse.apply(page(2, &[7], Some(edge(7)), None));
        browse.renamed(ThreadId(9), "flight");
        assert_eq!(seeks(&mut browse), [(3, None, TaskSeek::First)]);
        browse.apply(window(3, &[9, 8], Some(edge(8))));
        browse.changed();
        assert_eq!(seeks(&mut browse), [(4, None, TaskSeek::First)]);
        browse.apply(DataToShell::PageFailed { request: 4 });
        assert_eq!(
            seeks(&mut browse),
            [(5, None, TaskSeek::After(edge(8)))],
            "the notice's repair of the shown page"
        );
        browse.apply(page(5, &[7], Some(edge(7)), None));
        assert_eq!(
            (rows(&browse), offered(&browse), browse.listing()),
            (vec![7], Some((true, false, true)), false),
            "the failed read of page 1 keeps its Retry"
        );
        if by_notice {
            browse.changed();
        } else {
            assert!(turn(&mut browse, Turn::Retry));
        }
        assert_eq!(seeks(&mut browse), [(6, None, TaskSeek::First)]);
        browse.apply(renamed_first(6));
        if by_notice {
            assert_eq!(seeks(&mut browse), [(7, None, TaskSeek::After(edge(8)))]);
            browse.apply(page(7, &[7], Some(edge(7)), None));
        }
        let left = seeks(&mut browse);
        assert_eq!(
            (
                rows(&browse),
                offered(&browse),
                browse.row(ThreadId(9)).map(|row| row.title.as_str()),
                left,
                browse.listing()
            ),
            (
                vec![7],
                Some((true, false, false)),
                Some("flight"),
                Vec::new(),
                false
            ),
            "read by notice: {by_notice}"
        );
    }
}

#[test]
fn deleting_the_working_task_clears_it_from_the_totals_once() {
    use kumochi_protocol::message::{TaskWorking, WorkingTask};

    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    let [DataToBrain::PageRequest { request, .. }] = browse.requests()[..] else {
        panic!("one task page read");
    };
    let working = ThreadRow {
        task: Some(TaskFact {
            latest_run: None,
            last_activity_ms: 5,
            state: TaskState::Done,
        }),
        ..task(7)
    };
    browse.apply(DataToShell::TaskPage {
        request,
        result: TaskResult::Window {
            tasks: vec![working],
            previous: None,
            next: None,
            totals: TaskTotals {
                done: 2,
                working: Some(TaskWorking {
                    task: WorkingTask {
                        thread: ThreadId(7),
                        run: RunId(70),
                    },
                    saved: TaskState::Done,
                }),
                ..TOTALS
            },
        },
    });
    browse.deleted(ThreadId(7));
    let totals = browse.task_totals().expect("the page's totals");
    assert_eq!(
        (totals.done, totals.working),
        (1, None),
        "the task left Done once, and is no longer moved to Working"
    );
}
