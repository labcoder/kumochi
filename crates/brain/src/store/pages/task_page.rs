//! A task-only page and its list's totals, read by one statement so they agree.

use std::hash::{DefaultHasher, Hash, Hasher};

use kumochi_protocol::message::{
    MAX_PAGE_ROWS, TaskSeek, TaskState, TaskTotals, TaskWorking, ThreadCursor, ThreadRow,
    WorkingTask,
};
use rusqlite::functions::{Aggregate, Context, FunctionFlags};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, params};

use super::{Pages, bounded_id, phrase, task_awake_since, thread_row};
use crate::store::StoreError;

/// Every live task, never Kumo's chat, with its list key and saved state.
const EVERY_TASK: &str = "SELECT thread AS id, title, updated_ms, kind, model, effort, connection,
        0.0 AS score, activity_ms, priority, run, outcome FROM task_facts";

/// The largest raw match count eligible for a page. One more materialized hit yields
/// [`TaskResult::Narrow`](kumochi_protocol::message::TaskResult::Narrow); this does not bound
/// FTS5's internal ranking work.
pub(super) const SEARCH_HITS: usize = 200_000;

/// The search's index hits, at most one past the read's budget. Every hit counts, shown or not,
/// so the budget bounds the rows joined and grouped. It doesn't bound the whole read: FTS5's
/// `rank` (bm25) counts every row matching each phrase once per read for its weights.
const HITS: &str = "SELECT rowid, rank FROM events_fts WHERE events_fts MATCH ?5 LIMIT ?6";

/// The live tasks with a matching shown event, each at its best rank, as the threads search
/// scores them.
const MATCHING_TASKS: &str = "SELECT f.thread AS id, f.title, f.updated_ms, f.kind, f.model,
        f.effort, f.connection, m.score, f.activity_ms, f.priority, f.run, f.outcome
    FROM (SELECT e.thread, min(x.rank) AS score FROM hits x JOIN events e ON e.id = x.rowid
          WHERE e.kind NOT IN ('note', 'tool_call') GROUP BY e.thread) m
    JOIN task_facts f ON f.thread = m.thread";

/// What one task read found.
pub(super) enum TaskRead {
    Page(TaskRows),
    /// The list no longer reads as the result the seek's edge came from.
    Changed,
    /// The search has more hits than the read's budget.
    Narrow,
}

/// A page of tasks in list order with their keys, the list's totals, the page's edges, and the
/// result they came from.
pub(super) struct TaskRows {
    pub(super) rows: Vec<(ThreadRow, ThreadCursor)>,
    pub(super) totals: TaskTotals,
    pub(super) previous: Option<ThreadCursor>,
    pub(super) next: Option<ThreadCursor>,
    pub(super) revision: u64,
}

/// `task_digest(id, key)`: a wrapping sum of each row's hash, so a list's revision is the same
/// exactly when it holds the same tasks at the same order keys, whatever order SQLite feeds them.
struct Digest;

impl Aggregate<u64, i64> for Digest {
    fn init(&self, _: &mut Context<'_>) -> rusqlite::Result<u64> {
        Ok(0)
    }

    fn step(&self, row: &mut Context<'_>, sum: &mut u64) -> rusqlite::Result<()> {
        let mut hasher = DefaultHasher::new();
        for at in 0..row.len() {
            match row.get_raw(at) {
                ValueRef::Integer(value) => value.hash(&mut hasher),
                ValueRef::Real(value) => value.to_bits().hash(&mut hasher),
                _ => {
                    return Err(rusqlite::Error::InvalidFunctionParameterType(
                        at,
                        row.get_raw(at).data_type(),
                    ));
                }
            }
        }
        *sum = sum.wrapping_add(hasher.finish());
        Ok(())
    }

    fn finalize(&self, _: &mut Context<'_>, sum: Option<u64>) -> rusqlite::Result<i64> {
        Ok(sum.unwrap_or(0).cast_signed())
    }
}

/// Lets `conn` read task pages.
///
/// # Errors
/// Fails when SQLite refuses the function.
pub(crate) fn register(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_aggregate_function(
        "task_digest",
        2,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        Digest,
    )
}

/// The statement for a plain or ranked list, read forward or back from its pivot. The list is
/// read once: its totals and revision, whether any task stands on the pivot's other side, the
/// page's nearest rows plus one more, and for a search whether its hits passed the budget.
pub(super) fn statement(search: Option<&str>, seek: TaskSeek) -> String {
    let ranked = search.is_some();
    let backward = matches!(seek, TaskSeek::Before(_));
    let (hits, over) = if ranked {
        (
            format!("hits AS MATERIALIZED ({HITS}),"),
            "(SELECT count(*) FROM hits) >= ?6",
        )
    } else {
        (String::new(), "0")
    };
    let (tasks, key, after, before, order) = if ranked {
        (
            MATCHING_TASKS,
            "score",
            "t.score > p.k OR (t.score = p.k AND t.id < p.id)",
            "t.score < p.k OR (t.score = p.k AND t.id > p.id)",
            ["score", "id DESC"],
        )
    } else {
        (
            EVERY_TASK,
            "updated_ms",
            "(t.updated_ms, t.id) < (p.k, p.id)",
            "(t.updated_ms, t.id) > (p.k, p.id)",
            ["updated_ms DESC", "id DESC"],
        )
    };
    let (beyond, order) = if backward {
        (before, order.map(reversed))
    } else {
        (after, order.map(String::from))
    };
    let [first, second] = order;
    let (probe_thread, probe_run) = if ranked { ("?7", "?8") } else { ("?5", "?6") };
    format!(
        "WITH {hits} tasks AS MATERIALIZED ({tasks}),
         pivot AS (SELECT ?2 AS k, ?3 AS id),
         page AS (SELECT t.id, t.title, t.updated_ms, t.kind, t.model, t.effort, t.connection,
                  t.score FROM tasks t, pivot p WHERE p.id IS NULL OR {beyond}
                  ORDER BY t.{first}, t.{second} LIMIT ?4),
         probe AS MATERIALIZED (
             SELECT CASE WHEN t.activity_ms < ?1 THEN 3 ELSE t.priority END AS saved
             FROM tasks t
             WHERE t.id = {probe_thread} AND t.run = {probe_run} AND t.outcome = 'active'),
         totals AS (SELECT count(*) FILTER (WHERE activity_ms >= ?1 AND priority = 2) AS needs_you,
                    count(*) FILTER (WHERE activity_ms >= ?1 AND priority = 1) AS done,
                    count(*) FILTER (WHERE activity_ms >= ?1 AND priority = 0) AS earlier,
                    count(*) FILTER (WHERE activity_ms < ?1) AS sleeping,
                    (SELECT saved FROM probe) AS working,
                    task_digest(id, {key}) AS revision, {over} AS over FROM tasks),
         near AS (SELECT p.id IS NOT NULL AND EXISTS (
                      SELECT 1 FROM tasks t WHERE NOT ({beyond})) AS near FROM pivot p)
         SELECT page.id, page.title, page.updated_ms, page.kind, page.model, page.effort,
                page.connection, page.score, totals.needs_you, totals.done, totals.earlier,
                totals.sleeping, totals.working, near.near, totals.revision, totals.over
         FROM totals, near LEFT JOIN page ON 1 ORDER BY page.{first}, page.{second}"
    )
}

/// Reads one row of a task page into `page`, and says whether a task lies beyond each edge and
/// whether the search passed its budget.
fn read_task_row(
    row: &rusqlite::Row<'_>,
    working: Option<WorkingTask>,
    page: &mut TaskRows,
) -> Result<(bool, bool), StoreError> {
    let count = |at| {
        row.get::<_, i64>(at)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
            .map_err(|_| StoreError::Read)
    };
    page.totals.needs_you = count(8)?;
    page.totals.done = count(9)?;
    page.totals.earlier = count(10)?;
    page.totals.sleeping = count(11)?;
    page.totals.working = working_fact(working, row.get(12).map_err(|_| StoreError::Read)?)?;
    let near = row.get(13).map_err(|_| StoreError::Read)?;
    let over = row.get(15).map_err(|_| StoreError::Read)?;
    page.revision = row
        .get::<_, i64>(14)
        .map_err(|_| StoreError::Read)?
        .cast_unsigned();
    if row
        .get::<_, Option<i64>>(0)
        .map_err(|_| StoreError::Read)?
        .is_some()
    {
        let task = thread_row(row).map_err(|_| StoreError::Read)?;
        let rank: f64 = row.get(7).map_err(|_| StoreError::Read)?;
        if !rank.is_finite() {
            return Err(StoreError::Read);
        }
        let cursor = ThreadCursor {
            updated_ms: task.updated_ms,
            id: task.id,
            rank_bits: rank.to_bits(),
        };
        page.rows.push((task, cursor));
    }
    Ok((near, over))
}

/// The working task with its saved bucket, when the read's probe named it.
fn working_fact(
    working: Option<WorkingTask>,
    saved: Option<i64>,
) -> Result<Option<TaskWorking>, StoreError> {
    match (working, saved) {
        (Some(task), Some(saved)) => Ok(Some(TaskWorking {
            task,
            saved: saved_state(saved)?,
        })),
        _ => Ok(None),
    }
}

/// The saved bucket a probe's code names: its priority, or 3 for a sleeping task.
fn saved_state(saved: i64) -> Result<TaskState, StoreError> {
    Ok(match saved {
        0 => TaskState::Earlier,
        1 => TaskState::Done,
        2 => TaskState::NeedsYou,
        3 => TaskState::Sleeping,
        _ => return Err(StoreError::Read),
    })
}

/// The opposite direction of one `ORDER BY` term.
fn reversed(term: &str) -> String {
    match term.strip_suffix(" DESC") {
        Some(column) => format!("{column} ASC"),
        None => format!("{term} DESC"),
    }
}

impl Pages<'_> {
    /// Up to [`MAX_PAGE_ROWS`] live tasks from `seek`, in list order, with the totals over every
    /// task the list holds at `now` and the edges to the tasks on either side. A search can return
    /// a page with at most `hits` raw matches. It materializes up to `hits + 1` for grouping,
    /// without bounding FTS5's internal ranking work.
    ///
    /// # Errors
    /// Fails with a content-free error when SQLite fails or a rank isn't finite.
    pub(super) fn task_rows(
        &self,
        search: Option<&str>,
        seek: TaskSeek,
        now: i64,
        hits: usize,
        working: Option<WorkingTask>,
    ) -> Result<TaskRead, StoreError> {
        let (edge, backward) = match seek {
            TaskSeek::First => (None, false),
            TaskSeek::After(key) => (Some(key), false),
            TaskSeek::Before(key) => (Some(key), true),
        };
        let mut page = TaskRows {
            rows: Vec::new(),
            totals: TaskTotals {
                as_of_ms: now,
                ..TaskTotals::default()
            },
            previous: None,
            next: None,
            revision: 0,
        };
        if search.is_some_and(|words| words.contains('\0')) {
            return Ok(TaskRead::Page(page));
        }
        let ranked = search.is_some();
        let pivot = edge.map(|edge| edge.key);
        let key = match pivot {
            Some(key) if ranked => {
                let rank = f64::from_bits(key.rank_bits);
                if !rank.is_finite() {
                    return Err(StoreError::Read);
                }
                Value::Real(rank)
            }
            Some(key) => Value::Integer(key.updated_ms),
            None => Value::Null,
        };
        let id = pivot.map(|key| bounded_id(key.id.0));
        let limit = i64::try_from(MAX_PAGE_ROWS + 1).map_err(|_| StoreError::Read)?;
        let hits = i64::try_from(hits.saturating_add(1)).map_err(|_| StoreError::Read)?;
        let awake = task_awake_since(now);
        let mut query = self
            .0
            .prepare(&statement(search, seek))
            .map_err(|_| StoreError::Read)?;
        let probe = working.and_then(|task| {
            Some((
                i64::try_from(task.thread.0).ok()?,
                i64::try_from(task.run.0).ok()?,
            ))
        });
        let mut rows = match search {
            Some(words) => query.query(params![
                awake,
                key,
                id,
                limit,
                phrase(words),
                hits,
                probe.map(|probe| probe.0),
                probe.map(|probe| probe.1)
            ]),
            None => query.query(params![
                awake,
                key,
                id,
                limit,
                probe.map(|probe| probe.0),
                probe.map(|probe| probe.1)
            ]),
        }
        .map_err(|_| StoreError::Read)?;
        let (mut near, mut over) = (false, false);
        while let Some(row) = rows.next().map_err(|_| StoreError::Read)? {
            let (row_near, row_over) = read_task_row(row, working, &mut page)?;
            near |= row_near;
            over |= row_over;
        }
        if over {
            return Ok(TaskRead::Narrow);
        }
        if edge.is_some_and(|edge| edge.revision != page.revision) {
            return Ok(TaskRead::Changed);
        }
        let more = page.rows.len() > MAX_PAGE_ROWS;
        page.rows.truncate(MAX_PAGE_ROWS);
        if backward {
            page.rows.reverse();
        }
        let first = page.rows.first().map(|(_, key)| *key);
        let last = page.rows.last().map(|(_, key)| *key);
        let (before, after) = if backward { (more, near) } else { (near, more) };
        page.previous = first.filter(|_| before);
        page.next = last.filter(|_| after);
        Ok(TaskRead::Page(page))
    }
}
