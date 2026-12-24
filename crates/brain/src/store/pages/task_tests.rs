use kumochi_protocol::message::{
    AppName, DataToShell, FailReason, PageOf, RunId, TaskCounts, TaskFact, TaskResult,
    TaskRunOutcome, TaskSeek, TaskState, ThreadId, ThreadTitle,
};
use rusqlite::params;

use super::tests::task_rows;
use super::{TASK_ATTENTION_ROW, ThreadRow, bounded_id, first_line};
use crate::issues::Stage;
use crate::store::actions_tests::{body, opened, title};
use crate::store::{EventKind, Interruption, NewEvent, RunEnd, Store, TitleSource, schema};
use crate::test_support::Scratch;

fn candidate(store: &Store, now: i64) -> Option<ThreadRow> {
    store.task_attention_at(now).unwrap()
}

#[test]
fn only_the_live_tasks_latest_done_run_can_be_acknowledged() {
    let scratch = Scratch::new("acknowledge-done");
    let mut store = opened(&scratch);
    let main = store.main_thread().unwrap();
    let task = ThreadId(main.0 + 1);
    let other = ThreadId(main.0 + 2);
    let first = RunId(2);
    let latest = RunId(3);
    store.begin_turn(main, None, RunId(1), "chat").unwrap();
    store.end_run(main, RunId(1), &[], RunEnd::Done).unwrap();
    store.begin_turn(task, Some("task"), first, "one").unwrap();
    store.end_run(task, first, &[], RunEnd::Done).unwrap();
    store.begin_turn(task, None, latest, "two").unwrap();
    assert!(!store.acknowledge_task_done(task, latest).unwrap());
    store.end_run(task, latest, &[], RunEnd::Done).unwrap();
    assert!(!store.acknowledge_task_done(task, first).unwrap());
    assert!(!store.acknowledge_task_done(other, latest).unwrap());
    assert!(!store.acknowledge_task_done(main, RunId(1)).unwrap());
    assert!(!store.acknowledge_task_done(task, RunId(u64::MAX)).unwrap());
    let row = store.task_attention().unwrap().unwrap();
    assert_eq!(row.id, task);
    assert_eq!(row.task.unwrap().latest_run.unwrap().id, latest);

    assert!(store.acknowledge_task_done(task, latest).unwrap());
    assert!(!store.acknowledge_task_done(task, latest).unwrap());
    drop(store);
    let mut store = opened(&scratch);
    assert_eq!(store.task_attention().unwrap(), None);
    let page = super::tests::task_rows(&store, None, row.task.unwrap().last_activity_ms);
    let fact = page[1].task.unwrap();
    assert_eq!(fact.state, TaskState::Earlier);
    assert_eq!(fact.latest_run.unwrap().outcome, TaskRunOutcome::Done);
    assert_eq!(fact.last_activity_ms, row.task.unwrap().last_activity_ms);

    let next = RunId(4);
    store.begin_turn(task, None, next, "three").unwrap();
    store.end_run(task, next, &[], RunEnd::Done).unwrap();
    assert!(!store.acknowledge_task_done(task, latest).unwrap());
    let newer = store.task_attention().unwrap().unwrap().task.unwrap();
    assert_eq!(newer.latest_run.unwrap().id, next);
    store.begin_delete(task).unwrap();
    assert!(!store.acknowledge_task_done(task, next).unwrap());
    assert_eq!(store.task_attention().unwrap(), None);
    store.finish_delete(task).unwrap();
    assert!(!store.acknowledge_task_done(task, next).unwrap());
}

#[test]
fn a_fresh_completion_can_take_the_bar_only_for_the_exact_current_done_run() {
    let scratch = Scratch::new("attention-exact-completion");
    let mut store = opened(&scratch);
    let waiting = ThreadId(2);
    let task = ThreadId(3);
    let older = RunId(2);
    let latest = RunId(3);
    store
        .begin_turn(waiting, Some("waiting"), RunId(1), "work")
        .unwrap();
    store
        .end_run(
            waiting,
            RunId(1),
            &[],
            RunEnd::Interrupted(Interruption::Stop),
        )
        .unwrap();
    store.begin_turn(task, Some("task"), older, "one").unwrap();
    store.end_run(task, older, &[], RunEnd::Done).unwrap();
    store.begin_turn(task, None, latest, "two").unwrap();
    assert_eq!(store.completed_task(task, older).unwrap(), None);
    assert_eq!(store.completed_task(task, latest).unwrap(), None);
    assert_eq!(store.completed_task(waiting, RunId(1)).unwrap(), None);

    store.end_run(task, latest, &[], RunEnd::Done).unwrap();
    let renamed = ThreadTitle::try_from("new title".to_owned()).unwrap();
    assert!(store.set_title(task, &renamed, TitleSource::User).unwrap());
    assert_eq!(store.task_attention().unwrap().unwrap().id, waiting);
    assert_eq!(store.completed_task(waiting, latest).unwrap(), None);
    let done = store.completed_task(task, latest).unwrap().unwrap();
    assert_eq!((done.id, done.title.as_str()), (task, "new title"));
    let fact = done.task.unwrap();
    assert_eq!(
        (fact.state, fact.latest_run.unwrap().id),
        (TaskState::Done, latest)
    );
    let cutoff = fact.last_activity_ms + TaskFact::QUIET_MS;
    let exact = Some((task, latest));
    assert_eq!(store.task_attention_row(cutoff, exact).unwrap(), Some(done));
    assert_eq!(store.task_attention_row(cutoff + 1, exact).unwrap(), None);

    let draft = store
        .create_draft(task, &title("review"), &body("body"), None, None)
        .unwrap();
    assert_eq!(store.completed_task(task, latest).unwrap(), None);
    store.discard_draft(draft.draft).unwrap();
    assert!(store.acknowledge_task_done(task, latest).unwrap());
    assert_eq!(store.completed_task(task, latest).unwrap(), None);

    let newest = RunId(4);
    store.begin_turn(task, None, newest, "three").unwrap();
    store.end_run(task, newest, &[], RunEnd::Done).unwrap();
    store.begin_delete(task).unwrap();
    assert_eq!(store.completed_task(task, newest).unwrap(), None);
}

#[test]
fn saved_attention_seeks_awake_marks_in_priority_order_and_reads_the_current_title() {
    let scratch = Scratch::new("saved-attention");
    let mut store = opened(&scratch);
    let done = ThreadId(2);
    let needs_you = ThreadId(4);
    for (thread, end, activity) in [
        (done, RunEnd::Done, 101),
        (ThreadId(3), RunEnd::Interrupted(Interruption::Stop), 100),
        (needs_you, RunEnd::Interrupted(Interruption::Stop), 100),
        (ThreadId(5), RunEnd::Interrupted(Interruption::Stop), 99),
    ] {
        let run = RunId(thread.0);
        store
            .begin_turn(thread, Some("original"), run, "work")
            .unwrap();
        store.end_run(thread, run, &[], end).unwrap();
        store
            .conn
            .execute(
                "UPDATE threads SET updated_ms = ?2 WHERE id = ?1",
                params![bounded_id(thread.0), activity],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET started_ms = ?2, ended_ms = ?2 WHERE id = ?1",
                params![bounded_id(run.0), activity],
            )
            .unwrap();
    }
    let now = 100 + TaskFact::QUIET_MS;
    assert_eq!(candidate(&store, now - 1).unwrap().id, needs_you);
    let row = candidate(&store, now).unwrap();
    assert_eq!(
        (row.id, row.task.unwrap().state),
        (needs_you, TaskState::NeedsYou)
    );
    assert!(!store.acknowledge_task_done(needs_you, RunId(4)).unwrap());
    let renamed = ThreadTitle::try_from("renamed".to_owned()).unwrap();
    assert!(
        store
            .set_title(needs_you, &renamed, TitleSource::User)
            .unwrap()
    );
    assert_eq!(candidate(&store, now).unwrap().title, "renamed");
    let row = candidate(&store, now + 1).unwrap();
    assert_eq!((row.id, row.task.unwrap().state), (done, TaskState::Done));
    assert_eq!(candidate(&store, now + 2), None);

    let exact_title = "界".repeat(80);
    store
        .conn
        .execute("UPDATE threads SET title = ?1 WHERE id = 2", [&exact_title])
        .unwrap();
    assert_eq!(candidate(&store, now + 1).unwrap().title, exact_title);
    store
        .conn
        .execute("UPDATE threads SET title = title || '界' WHERE id = 2", [])
        .unwrap();
    assert_eq!(candidate(&store, now + 1).unwrap().title, exact_title);
}

#[test]
fn migration_and_action_changes_project_only_approval_bearing_filing_reviews() {
    let scratch = Scratch::new("filing-review-attention");
    std::fs::create_dir_all(scratch.dir()).unwrap();
    let mut conn = rusqlite::Connection::open(scratch.db()).unwrap();
    schema::migrate_to(&mut conn, 16).unwrap();
    conn.execute_batch(
        "INSERT INTO threads (id, title, created_ms, updated_ms) VALUES (2, 'task', 100, 100);
         INSERT INTO runs (id, thread, state, started_ms, ended_ms) VALUES (1, 2, 'done', 100, 110);
         INSERT INTO actions (thread, version, stage, title, body, approval, created_ms)
         VALUES (2, 1, '{\"kind\":\"draft\"}', 'draft', 'body', 1, 200);
         UPDATE approval_mark SET last = 1;",
    )
    .unwrap();
    drop(conn);
    let mut store = opened(&scratch);
    let task = ThreadId(2);
    let now = 110 + TaskFact::QUIET_MS;
    let row = candidate(&store, now).unwrap();
    let fact = row.task.unwrap();
    assert_eq!(
        (row.id, fact.state, fact.last_activity_ms),
        (task, TaskState::NeedsYou, 110)
    );
    assert_eq!(candidate(&store, now + 1), None);
    assert!(store.acknowledge_task_done(task, RunId(1)).unwrap());
    let state = |store: &Store| candidate(store, now).map(|row| row.task.unwrap().state);
    assert_eq!(state(&store), Some(TaskState::NeedsYou));

    let second = store
        .create_draft(task, &title("draft"), &body("body"), None, None)
        .unwrap();
    store
        .conn
        .execute("UPDATE actions SET approval = NULL WHERE id = 1", [])
        .unwrap();
    assert_eq!(state(&store), Some(TaskState::NeedsYou));
    let failed = serde_json::to_string(&Stage::Failed {
        reason: FailReason::Interrupted,
    })
    .unwrap();
    store
        .conn
        .execute(
            "UPDATE actions SET stage = ?2 WHERE id = ?1",
            params![bounded_id(second.draft.0), failed],
        )
        .unwrap();
    assert_eq!(state(&store), Some(TaskState::NeedsYou));
    store.discard_draft(second.draft).unwrap();
    assert_eq!(state(&store), None);
    let page = super::tests::task_rows(&store, None, now);
    assert_eq!(page[1].task.unwrap().state, TaskState::Earlier);
}

#[test]
fn a_filing_review_can_need_attention_before_the_tasks_first_run() {
    let scratch = Scratch::new("filing-without-run");
    let mut store = opened(&scratch);
    let task = ThreadId(2);
    store
        .conn
        .execute(
            "INSERT INTO threads (id, title, created_ms, updated_ms) VALUES (2, 'task', 100, 100)",
            [],
        )
        .unwrap();
    assert_eq!(candidate(&store, 100), None);
    store
        .create_draft(task, &title("review me"), &body("body"), None, None)
        .unwrap();
    let row = candidate(&store, 100).unwrap();
    let fact = row.task.unwrap();
    assert_eq!(
        (row.id, fact.state, fact.latest_run),
        (task, TaskState::NeedsYou, None)
    );
}

#[test]
fn saved_attention_uses_two_activity_range_seeks_and_one_latest_run_lookup() {
    let scratch = Scratch::new("attention-terminal-review-history");
    let store = opened(&scratch);
    store
        .conn
        .execute_batch(
            "PRAGMA trusted_schema = OFF;
             INSERT INTO threads (id, title, created_ms, updated_ms) VALUES
                 (2, 'remaining', 100, 100), (3, 'opened', 120, 120);
             INSERT INTO runs (id, thread, state, started_ms, ended_ms) VALUES
                 (1, 2, 'done', 100, 110), (2, 3, 'done', 120, 130);
             WITH RECURSIVE history(n) AS (
                 VALUES (1) UNION ALL SELECT n + 1 FROM history WHERE n < 1024
             )
             INSERT INTO actions (thread, version, stage, repo, account_id, account_login,
                                  title, body, created_ms)
             SELECT 2, 1, CASE n % 2 WHEN 0 THEN '{\"kind\":\"filed\",\"number\":1,\"confirmed\":false}'
                          ELSE '{\"kind\":\"discarded\"}' END,
                    'octo/repo', '1', 'octo', 'issue', 'body', 105 FROM history;
             INSERT INTO actions (id, thread, version, stage, approval, title, body, created_ms)
             VALUES (1025, 2, 1, '{\"kind\":\"draft\"}', 1, 'review', 'body', 105);",
        )
        .unwrap();
    assert!(store.acknowledge_task_done(ThreadId(3), RunId(2)).unwrap());

    let now = 140;
    let row = candidate(&store, now).unwrap();
    assert_eq!(
        (row.id, row.task.unwrap().state),
        (ThreadId(2), TaskState::NeedsYou)
    );
    store
        .conn
        .execute(
            "UPDATE actions SET stage = '{\"kind\":\"discarded\"}', approval = NULL WHERE id = 1025",
            [],
        )
        .unwrap();
    let page = super::tests::task_rows(&store, None, now);
    let row = candidate(&store, now).unwrap();
    assert_eq!(row.id, ThreadId(2));
    assert_eq!(row.task.unwrap().state, TaskState::Done);
    assert_eq!(row, page[2]);
    assert_eq!(page[1].task.unwrap().state, TaskState::Earlier);

    let plan: Vec<String> = store
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {TASK_ATTENTION_ROW}"))
        .unwrap()
        .query_map(params![0, 80, None::<i64>, None::<i64>], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        plan.iter()
            .filter(|step| step.contains("task_attention_order (priority=? AND activity_ms>?)"))
            .count(),
        2,
        "{plan:?}"
    );
    assert!(
        plan.iter()
            .any(|step| step.contains("runs_thread (thread=?)")),
        "{plan:?}"
    );
    assert!(
        plan.iter()
            .any(|step| step.contains("actions_filing_review (thread=?)")),
        "{plan:?}"
    );
    assert!(
        !plan
            .iter()
            .any(|step| step.contains("SCAN ") || step.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

#[test]
fn task_counts_split_live_tasks_at_the_quiet_boundary_and_name_the_next_to_fall_asleep() {
    let scratch = Scratch::new("task-counts");
    let mut store = opened(&scratch);
    let main = store.main_thread().unwrap();
    let task = |n: u64| ThreadId(main.0 + n);
    let stop = || RunEnd::Interrupted(Interruption::Stop);
    for (thread, end, activity) in [
        (main, stop(), 100),
        (task(1), stop(), 100),
        (task(2), RunEnd::Done, 101),
        (task(3), stop(), 50),
        (task(4), stop(), 100),
    ] {
        let run = RunId(thread.0);
        let title = (thread != main).then_some("task");
        store.begin_turn(thread, title, run, "work").unwrap();
        store.end_run(thread, run, &[], end).unwrap();
        store
            .conn
            .execute(
                "UPDATE threads SET updated_ms = ?2 WHERE id = ?1",
                params![bounded_id(thread.0), activity],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET started_ms = ?2, ended_ms = ?2 WHERE id = ?1",
                params![bounded_id(run.0), activity],
            )
            .unwrap();
    }
    store.begin_delete(task(4)).unwrap();
    let counts = |needs_you, sleeping| TaskCounts {
        needs_you,
        sleeping,
    };
    let now = 100 + TaskFact::QUIET_MS;
    assert_eq!(
        store.task_counts_at(now).unwrap(),
        (counts(1, 1), Some(now + 1))
    );
    assert_eq!(
        store.task_counts_at(now + 1).unwrap(),
        (counts(0, 2), Some(now + 2))
    );
    assert_eq!(store.task_counts_at(now + 2).unwrap(), (counts(0, 3), None));
}

#[test]
fn first_line_skips_blank_lines_and_cuts_at_a_character_boundary() {
    assert_eq!(first_line(b"\n \r\n\t  the ask  \nmore"), "the ask");
    assert_eq!(first_line(b""), "");
    assert_eq!(first_line(&[b'x'; 200]), "x".repeat(200));
    assert_eq!(first_line(&[b'x'; 201]), "x".repeat(200));
    assert_eq!(first_line(b" \n\t\r\n"), "");
    let wide = format!("a{}", "\u{e9}".repeat(150));
    assert_eq!(
        first_line(wide.as_bytes()),
        format!("a{}", "\u{e9}".repeat(99))
    );
    let spaced = format!("{} tail", "x".repeat(199));
    assert_eq!(first_line(spaced.as_bytes()), "x".repeat(199));
    assert_eq!(first_line(b"kept\xff\xfelost"), "kept");
    assert_eq!(first_line(&"\u{e9}".as_bytes()[..1]), "");
}

#[test]
fn first_line_reads_markdown_as_plain_text() {
    for (said, line) in [
        ("## Sky notes\nThe sky is blue", "Sky notes"),
        ("Sky notes\n===\nbody", "Sky notes"),
        ("**Done**: the _sky_ is `blue`", "Done: the sky is blue"),
        ("- first item\n- second item", "first item"),
        ("3. third step", "third step"),
        ("- [x] checked off", "checked off"),
        ("```rust\nfn main() {}\n```\nAfter", "fn main() {}"),
        ("\n\n> a *quoted* line", "a quoted line"),
        ("---\n\nAfter the rule", "After the rule"),
        (
            "See [the docs](https://example.com) now",
            "See the docs now",
        ),
        ("| a | b |\n|---|---|\n| 1 | 2 |", "a b"),
        ("<details>\n\nInside", "<details>"),
        ("Returns Option<String> now", "Returns Option<String> now"),
        ("![Sky diagram](sky.png)\nbelow", "Sky diagram"),
        ("![Sky][s]\n\n[s]: sky.png", "Sky"),
        ("first  \nsecond", "first"),
        ("2 \\* 3 and snake_case_name", "2 * 3 and snake_case_name"),
    ] {
        assert_eq!(first_line(said.as_bytes()), line, "{said:?}");
    }
}

#[test]
fn a_listed_task_carries_the_app_it_was_started_from_and_the_notice_does_not() {
    let scratch = Scratch::new("task-app-row");
    let mut store = opened(&scratch);
    let main = store.main_thread().unwrap();
    let (linked, plain) = (ThreadId(main.0 + 1), ThreadId(main.0 + 2));
    let app = AppName::new("Notes").unwrap();
    for (task, run, app) in [(linked, 1, Some(&app)), (plain, 2, None)] {
        store
            .begin_linked_turn(
                (task, Some("task"), app),
                RunId(run),
                ("ask", true),
                None,
                None,
                crate::store::Claim::Cloud,
            )
            .unwrap();
    }
    for search in [None, Some("ask")] {
        let page = PageOf::Tasks {
            search: search.map(str::to_owned),
            seek: TaskSeek::First,
        };
        let DataToShell::TaskPage {
            result: TaskResult::Window { mut tasks, .. },
            ..
        } = store.pages().read_page(1, page, None).unwrap()
        else {
            panic!("a task page");
        };
        tasks.sort_by_key(|row| row.id.0);
        let apps: Vec<_> = tasks.into_iter().map(|row| (row.id, row.app)).collect();
        assert_eq!(apps, [(linked, Some(app.clone())), (plain, None)]);
    }
    store.end_run(linked, RunId(1), &[], RunEnd::Done).unwrap();
    let notice = store.task_attention().unwrap().unwrap();
    assert_eq!((notice.id, notice.app), (linked, None));
}

#[test]
fn a_listed_task_carries_the_first_line_of_its_last_message() {
    let scratch = Scratch::new("task-last-line");
    let mut store = opened(&scratch);
    let main = store.main_thread().unwrap();
    let (task, quiet) = (ThreadId(main.0 + 1), ThreadId(main.0 + 2));
    store.begin_turn(main, None, RunId(1), "chat").unwrap();
    store
        .begin_turn(task, Some("task"), RunId(2), "\n  first ask  \nmore")
        .unwrap();
    store
        .begin_turn(quiet, Some("quiet"), RunId(3), "quiet ask")
        .unwrap();
    let lines = |store: &Store| {
        task_rows(store, None, 0)
            .into_iter()
            .map(|row| (row.id, row.last_line))
            .collect::<Vec<_>>()
    };
    let event = |kind, text| NewEvent {
        kind,
        text: Some(text),
        body: None,
    };
    assert!(lines(&store).contains(&(task, "first ask".to_owned())));
    let late = |blank| format!("{}abc", "\n".repeat(blank));
    store.end_run(quiet, RunId(3), &[], RunEnd::Done).unwrap();
    store.begin_turn(quiet, None, RunId(4), &late(799)).unwrap();
    assert!(lines(&store).contains(&(quiet, "a".to_owned())));
    store.end_run(quiet, RunId(4), &[], RunEnd::Done).unwrap();
    store.begin_turn(quiet, None, RunId(5), &late(800)).unwrap();
    assert!(lines(&store).contains(&(quiet, String::new())));
    store
        .end_run(
            task,
            RunId(2),
            &[
                event(EventKind::AssistantText, "\n\nThe answer\nsecond"),
                event(EventKind::AssistantText, ""),
                event(EventKind::Note, "a note"),
            ],
            RunEnd::Done,
        )
        .unwrap();
    let lines = lines(&store);
    assert!(lines.contains(&(task, "The answer".to_owned())));
    assert!(lines.contains(&(quiet, String::new())));
    assert!(lines.contains(&(main, String::new())));
    assert_eq!(lines.len(), 3);
}

/// The reader opens 32 quotes and list items in one another and reads the marks past them as
/// words, however many come. Mutations: open one more; open them all; drop the marks past them.
#[test]
fn markers_past_the_nesting_limit_are_words() {
    use markdown::mdast::{Node, Text};

    for (marker, opens) in [("> ", 32), ("1. ", 32), ("- ", 32), ("> - ", 16)] {
        for count in [opens, opens + 1, 8_000, 32_000] {
            let source = format!("{}deep", marker.repeat(count));
            let root = markdown::to_mdast(&source, &markdown::ParseOptions::gfm()).expect("GFM");
            let (mut depth, mut node) = (0, &root);
            while let Some([child, ..]) = node.children().map(Vec::as_slice) {
                depth += usize::from(matches!(child, Node::Blockquote(_) | Node::ListItem(_)));
                node = child;
            }
            assert_eq!(depth, 32, "{count} of {marker}");
            let Node::Text(Text { value, .. }) = node else {
                panic!("words after {count} of {marker}");
            };
            assert_eq!(
                *value,
                source[marker.len() * opens..],
                "{count} of {marker}"
            );
        }
    }
}
