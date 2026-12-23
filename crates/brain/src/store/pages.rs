use kumochi_protocol::frame::{self, FrameError, Pipe};
use kumochi_protocol::message::{
    DataToShell, DeliveryProof, EventId, HeldScreen, HistoryFailure, MAX_LAST_LINE_BYTES,
    MAX_PAGE_BYTES, MAX_PAGE_ROWS, MAX_TITLE_CHARS, PageEvent, PageEventKind, PageOf, RunId,
    SceneId, TaskCounts, TaskEdge, TaskFact, TaskResult, TaskRun, TaskRunOutcome, TaskSeek,
    TaskState, ThreadCursor, ThreadId, ThreadKind, ThreadRow, WorkingTask,
};
use markdown::mdast::{Code, Html, Image, ImageReference, InlineCode, Node, Text};
use rusqlite::{Connection, OptionalExtension as _, Row, params};

use super::choice::changed_choice;
use super::drawing::MAX_BODY_BYTES;
use super::threads::{choice_of, kind_of};
use super::{StoreError, now_ms, row_id};

const TASK_ATTENTION_ROW: &str = "
    SELECT thread, substr(title, 1, ?2), updated_ms, kind, model, effort, connection,
           run, outcome, activity_ms, priority
    FROM task_facts WHERE thread = coalesce(
        ?3,
        (SELECT thread FROM task_attention WHERE priority = 2 AND activity_ms >= ?1
         ORDER BY activity_ms DESC, thread DESC LIMIT 1),
        (SELECT thread FROM task_attention WHERE priority = 1 AND activity_ms >= ?1
         ORDER BY activity_ms DESC, thread DESC LIMIT 1)
    ) AND (?4 IS NULL OR (run = ?4 AND priority = 1 AND activity_ms >= ?1))";

const TASK_COUNTS: &str = "
    SELECT count(*) FILTER (WHERE priority = 2 AND activity_ms >= ?1),
           count(*) FILTER (WHERE activity_ms < ?1),
           min(activity_ms) FILTER (WHERE activity_ms >= ?1)
    FROM task_facts";

/// A message's leading bytes read for its first line: enough to pass a few blank lines.
const LAST_LINE_SCAN: usize = 4 * MAX_LAST_LINE_BYTES;

/// How a page reads one event row of a kind.
type ReadKind = fn(&Row<'_>) -> rusqlite::Result<PageEventKind>;

/// The stored event kinds a page shows and how each reads; a page selects only these, so a kind
/// a newer brain wrote is skipped, not fatal. A kind joins the page with one line here.
const PAGE_KINDS: &[(&str, ReadKind)] = &[
    ("user", user_event_kind),
    ("assistant_text", |_| Ok(PageEventKind::AssistantText)),
    ("note", |_| Ok(PageEventKind::Note)),
    ("tool_call", tool_call_kind),
    ("scene_step", scene_step_kind),
    ("task_deleted", |_| Ok(PageEventKind::TaskDeleted)),
    ("model_changed", model_changed_kind),
    ("task_stopped", task_stopped_kind),
    ("turns_left_out", |_| Ok(PageEventKind::TurnsLeftOut)),
    ("older_left_out", |_| Ok(PageEventKind::OlderLeftOut)),
    ("fell_back", fell_back_kind),
    ("draft", issue_kind),
    ("action", issue_kind),
];

fn issue_draft(body: Option<&[u8]>) -> Result<kumochi_protocol::message::DraftId, rusqlite::Error> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Metadata {
        draft: u64,
    }
    let body = body
        .filter(|body| body.len() <= 32)
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let metadata: Metadata =
        serde_json::from_slice(body).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if metadata.draft == 0 || i64::try_from(metadata.draft).is_err() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(kumochi_protocol::message::DraftId(metadata.draft))
}

mod task_page;
pub(super) use task_page::register;
use task_page::{SEARCH_HITS, TaskRead};
#[cfg(test)]
mod task_page_tests;
#[cfg(test)]
mod task_tests;
#[cfg(test)]
mod tests;

/// The page queries, on the store's own connection or on the page reader's.
pub(crate) struct Pages<'a>(pub(crate) &'a Connection);

#[derive(Clone, Copy)]
enum EventPage {
    Before(Option<EventId>),
    After(EventId),
}

impl EventPage {
    fn bounds(self) -> Option<(i64, i64, &'static str)> {
        match self {
            Self::Before(before) => {
                let upper = before
                    .and_then(|id| i64::try_from(id.0).ok())
                    .map_or(i64::MAX, |id| id - 1);
                Some((0, upper, "DESC"))
            }
            Self::After(after) => {
                let lower = i64::try_from(after.0).ok()?.checked_add(1)?;
                Some((lower, i64::MAX, "ASC"))
            }
        }
    }
}

impl super::context::Snapshot<'_> {
    pub(crate) fn page(
        &self,
        request: u32,
        page: PageOf,
        working: Option<WorkingTask>,
    ) -> Result<DataToShell, StoreError> {
        Pages(&self.0).read_page(request, page, working)
    }
}

impl super::Store {
    /// C7 authors a fixed mixed history in a fresh scratch database before starting the clock.
    ///
    /// # Errors
    /// Returns an error if the fixture cannot be inserted.
    pub fn seed_c7_for_tests(&mut self, thread: ThreadId) -> Result<(), StoreError> {
        let thread = super::sql_id(thread.0, StoreError::NoThread)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO threads(id, title, created_ms, updated_ms)
             VALUES (?1, 'Synthetic C7', 0, 172800000)",
            [thread],
        )?;
        tx.execute(
            "WITH RECURSIVE ids(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM ids WHERE id<5002)
             INSERT INTO runs(id, thread, state, started_ms, ended_ms)
             SELECT id, ?1, CASE WHEN id=200 THEN 'failed' ELSE 'done' END, 0, 0 FROM ids",
            [thread],
        )?;
        tx.execute(
            "WITH RECURSIVE ids(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM ids WHERE id<10004)
             INSERT INTO events(id, thread, run, kind, text, body, created_ms)
             SELECT id, ?1, CASE WHEN id NOT IN (2503,2504) THEN (id+1)/2 END,
               CASE WHEN id=2503 THEN 'task_deleted' WHEN id=2504 THEN 'draft'
                    WHEN id IN (2524,7525) THEN 'note'
                    WHEN id%2=0 THEN 'assistant_text' ELSE 'user' END,
               CASE WHEN id=2503 THEN NULL WHEN id=2504 THEN 'Page title'
                    WHEN id IN (2524,7525) THEN printf('History activity %05d',id)
                    ELSE printf('History message %05d',id) END,
               CASE WHEN id=2504 THEN '{\"draft\":7}' END,
               CASE WHEN id<5001 THEN 0 ELSE 172800000 END
             FROM ids",
            [thread],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Acknowledges only the exact latest Done run of a live task; stale and duplicate acks
    /// change nothing, including the task's quiet clock.
    ///
    /// # Errors
    /// Fails when SQLite fails.
    pub(crate) fn acknowledge_task_done(
        &self,
        thread: ThreadId,
        run: RunId,
    ) -> Result<bool, StoreError> {
        let (Ok(thread), Ok(run)) = (i64::try_from(thread.0), i64::try_from(run.0)) else {
            return Ok(false);
        };
        Ok(self.conn.execute(
            "UPDATE threads SET opened_done_run = ?2
             WHERE id = ?1 AND opened_done_run IS NOT ?2
             AND EXISTS (SELECT 1 FROM task_facts
                         WHERE thread = ?1 AND run = ?2 AND outcome = 'done')",
            params![thread, run],
        )? == 1)
    }

    /// Returns the highest-priority awake saved task, with a control-sized title, or no mark.
    ///
    /// # Errors
    /// Fails when SQLite cannot read or decode the saved facts.
    #[cfg(test)]
    pub(crate) fn task_attention(&self) -> Result<Option<ThreadRow>, StoreError> {
        self.task_attention_at(now_ms())
    }

    /// Reads the saved candidate at the same wall time used to age the previous mark.
    ///
    /// # Errors
    /// Fails when the saved facts cannot be read.
    pub(crate) fn task_attention_at(&self, now: i64) -> Result<Option<ThreadRow>, StoreError> {
        self.task_attention_row(now, None)
    }

    /// Counts every live task's saved state at `now`, with the wall time the next awake task
    /// falls asleep.
    ///
    /// # Errors
    /// Fails when the saved facts cannot be read.
    pub(crate) fn task_counts_at(&self, now: i64) -> Result<(TaskCounts, Option<i64>), StoreError> {
        self.conn
            .query_row(TASK_COUNTS, [task_awake_since(now)], |row| {
                let count = |at| {
                    row.get::<_, i64>(at)
                        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
                };
                let awake: Option<i64> = row.get(2)?;
                Ok((
                    TaskCounts {
                        needs_you: count(0)?,
                        sleeping: count(1)?,
                    },
                    awake.map(|activity| activity.saturating_add(TaskFact::QUIET_MS + 1)),
                ))
            })
            .map_err(|_| StoreError::Read)
    }

    /// Reads this exact completion, only while it is still the latest awake Done of a live task.
    ///
    /// # Errors
    /// Fails when the saved facts cannot be read.
    pub(crate) fn completed_task(
        &self,
        thread: ThreadId,
        run: RunId,
    ) -> Result<Option<ThreadRow>, StoreError> {
        self.task_attention_row(now_ms(), Some((thread, run)))
    }

    fn task_attention_row(
        &self,
        now: i64,
        exact: Option<(ThreadId, RunId)>,
    ) -> Result<Option<ThreadRow>, StoreError> {
        let exact = if let Some((thread, run)) = exact {
            let (Ok(thread), Ok(run)) = (i64::try_from(thread.0), i64::try_from(run.0)) else {
                return Ok(None);
            };
            Some((thread, run))
        } else {
            None
        };
        let (thread, run) = exact.unzip();
        self.conn
            .query_row(
                TASK_ATTENTION_ROW,
                params![
                    task_awake_since(now),
                    i64::try_from(MAX_TITLE_CHARS).expect("the title limit fits in SQLite"),
                    thread,
                    run,
                ],
                |row| {
                    let mut thread = thread_row(row)?;
                    thread.task = Some(task_fact(row, 7, now)?);
                    Ok(thread)
                },
            )
            .optional()
            .map_err(|_| StoreError::Read)
    }
}

#[cfg(test)]
impl super::Store {
    /// The page queries on the store's connection.
    pub(crate) fn pages(&self) -> Pages<'_> {
        Pages(&self.conn)
    }
}

#[cfg(feature = "test-support")]
impl super::Store {
    /// Adds deterministic history to a test thread without changing the machine clock.
    ///
    /// # Errors
    /// Returns an error if the test data cannot be written.
    pub fn append_history_for_tests(
        &mut self,
        thread: ThreadId,
        events: &[(i64, &str)],
    ) -> Result<(), StoreError> {
        let thread = super::sql_id(thread.0, StoreError::NoThread)?;
        let tx = self.conn.transaction()?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO events (thread, kind, created_ms, text)
                 VALUES (?1, 'assistant_text', ?2, ?3)",
            )?;
            for &(created_ms, text) in events {
                insert.execute(params![thread, created_ms, text])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads a real history response for an offline shell fixture.
    ///
    /// # Errors
    /// Returns a content-free failure when the page cannot be read or encoded.
    pub fn page_for_tests(&self, request: u32, page: PageOf) -> Result<DataToShell, StoreError> {
        Pages(&self.conn).read_page(request, page, None)
    }
}

impl Pages<'_> {
    /// Reads one page, including its continuation, within the full encoded-frame budget.
    /// A single oversized title or event is shortened at a character boundary to make progress;
    /// on the plain list's first page that's the task after the pinned main thread, so the page
    /// always reaches a task while one exists.
    ///
    /// # Errors
    /// Fails with a content-free error when reading or encoding fails.
    pub(crate) fn read_page(
        &self,
        request: u32,
        page: PageOf,
        working: Option<WorkingTask>,
    ) -> Result<DataToShell, StoreError> {
        self.read_page_with_clock(request, page, working, now_ms)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one dispatch over every page kind, each with its own read"
    )]
    fn read_page_with_clock(
        &self,
        request: u32,
        page: PageOf,
        working: Option<WorkingTask>,
        clock: impl FnOnce() -> i64,
    ) -> Result<DataToShell, StoreError> {
        let newer = matches!(page, PageOf::EventsAfter { .. });
        let backward = matches!(
            page,
            PageOf::Tasks {
                seek: TaskSeek::Before(_),
                ..
            }
        );
        let mut cursors = Vec::new();
        let mut revision = 0;
        let mut reply = match page {
            PageOf::Threads { search, after } => {
                let (mut threads, next);
                (threads, cursors, next) = match search {
                    Some(words) => paged(
                        self.search_rows(&words, after, MAX_PAGE_ROWS)?,
                        MAX_PAGE_ROWS,
                    ),
                    None => self.thread_rows(after, MAX_PAGE_ROWS)?,
                };
                self.attach_task_facts(&mut threads, clock())?;
                DataToShell::ThreadList {
                    request,
                    threads,
                    next,
                }
            }
            PageOf::Events { thread, before } => {
                self.event_reply(request, thread, EventPage::Before(before))?
            }
            PageOf::EventsAfter { thread, after } => {
                self.event_reply(request, thread, EventPage::After(after))?
            }
            PageOf::Tasks { search, seek } => {
                let now = clock();
                let result =
                    match self.task_rows(search.as_deref(), seek, now, SEARCH_HITS, working)? {
                        TaskRead::Page(page) => {
                            revision = page.revision;
                            let edge = |key| TaskEdge { key, revision };
                            let mut tasks: Vec<_>;
                            (tasks, cursors) = page.rows.into_iter().unzip();
                            self.attach_task_facts(&mut tasks, now)?;
                            TaskResult::Window {
                                tasks,
                                previous: page.previous.map(edge),
                                next: page.next.map(edge),
                                totals: page.totals,
                            }
                        }
                        TaskRead::Changed => TaskResult::Changed,
                        TaskRead::Narrow => TaskResult::Narrow,
                    };
                DataToShell::TaskPage { request, result }
            }
        };
        while !fits(&reply)? {
            match &mut reply {
                // A pinned main thread has no cursor, so it's never popped and one task stays.
                DataToShell::ThreadList { threads, next, .. } if cursors.len() > 1 => {
                    threads.pop();
                    cursors.pop();
                    *next = cursors.last().copied();
                }
                // The farthest task from where the page started goes, and its edge moves in.
                DataToShell::TaskPage {
                    result:
                        TaskResult::Window {
                            tasks,
                            previous,
                            next,
                            ..
                        },
                    ..
                } if cursors.len() > 1 => {
                    let edge = |key: &ThreadCursor| TaskEdge {
                        key: *key,
                        revision,
                    };
                    if backward {
                        tasks.remove(0);
                        cursors.remove(0);
                        *previous = cursors.first().map(edge);
                    } else {
                        tasks.pop();
                        cursors.pop();
                        *next = cursors.last().map(edge);
                    }
                }
                DataToShell::Page { events, next, .. } if events.len() > 1 => {
                    events.pop();
                    *next = events.last().map(|event| event.id);
                }
                _ => {
                    fit_single(&mut reply)?;
                    break;
                }
            }
        }
        if newer && let DataToShell::Page { events, .. } = &mut reply {
            events.reverse();
        }
        Ok(reply)
    }

    fn attach_task_facts(&self, threads: &mut [ThreadRow], now: i64) -> Result<(), StoreError> {
        let mut query = self
            .0
            .prepare("SELECT run, outcome, activity_ms, priority FROM task_facts WHERE thread = ?1")
            .map_err(|_| StoreError::Read)?;
        let mut said = self
            .0
            .prepare(
                "SELECT substr(CAST(text AS BLOB), 1, ?2) FROM events
                 WHERE thread = ?1 AND kind IN ('user', 'assistant_text') AND text <> ''
                 ORDER BY id DESC LIMIT 1",
            )
            .map_err(|_| StoreError::Read)?;
        for thread in threads
            .iter_mut()
            .filter(|row| row.kind == ThreadKind::Thread)
        {
            let fact = query
                .query_row([bounded_id(thread.id.0)], |row| task_fact(row, 0, now))
                .map_err(|_| StoreError::Read)?;
            thread.task = Some(fact);
            thread.last_line = said
                .query_row(
                    params![
                        bounded_id(thread.id.0),
                        i64::try_from(LAST_LINE_SCAN).map_err(|_| StoreError::Read)?
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(|_| StoreError::Read)?
                .map_or_else(String::new, |text| first_line(&text));
        }
        Ok(())
    }

    fn event_reply(
        &self,
        request: u32,
        thread: ThreadId,
        page: EventPage,
    ) -> Result<DataToShell, StoreError> {
        let (mut events, mut next) = self.event_rows(thread, page, MAX_PAGE_ROWS)?;
        let overhead = encoded_len(&DataToShell::Page {
            request,
            thread,
            events: Vec::new(),
            next: None,
        })? + frame::HEADER_LEN;
        let mut size = overhead;
        let mut take = 0;
        for event in &events {
            size += encoded_len(event)?;
            let more = take + 1 < events.len() || next.is_some();
            let cursor = if more { encoded_len(&event.id)? } else { 0 };
            if size + cursor > MAX_PAGE_BYTES {
                break;
            }
            take += 1;
        }
        let take = take.max(1);
        if take < events.len() {
            events.truncate(take);
            next = events.last().map(|event| event.id);
        }
        Ok(DataToShell::Page {
            request,
            thread,
            events,
            next,
        })
    }

    /// Live threads in descending `(updated_ms, id)` order, with a continuation key.
    /// Limits are clamped to `1..=MAX_PAGE_ROWS`; the statement finishes before returning.
    ///
    /// # Errors
    /// Fails with a content-free error when SQLite fails.
    #[cfg(test)]
    pub(crate) fn thread_page(
        &self,
        after: Option<ThreadCursor>,
        limit: usize,
    ) -> Result<(Vec<ThreadRow>, Option<ThreadCursor>), StoreError> {
        let (rows, _, next) = self.thread_rows(after, limit.clamp(1, MAX_PAGE_ROWS))?;
        Ok((rows, next))
    }

    /// Up to `limit` live threads after `after`, the keys of its tasks, and the continuation. The
    /// first page starts with the main thread, which counts toward `limit` but leaves room for a
    /// task; later pages leave it out, so it never repeats and its own updates never move a
    /// cursor. One statement reads them all.
    fn thread_rows(&self, after: Option<ThreadCursor>, limit: usize) -> Result<Listed, StoreError> {
        let mut query = self
            .0
            .prepare(
                "SELECT id, title, updated_ms, kind, model, effort, connection FROM threads
             WHERE state = 'live' AND CASE WHEN ?1 IS NULL THEN 1
                 ELSE kind = 'thread' AND (updated_ms, id) < (?1, ?2) END
             ORDER BY kind = 'main' DESC, updated_ms DESC, id DESC LIMIT ?3",
            )
            .map_err(|_| StoreError::Read)?;
        let rows = query
            .query_map(
                params![
                    after.map(|key| key.updated_ms),
                    after.map(|key| bounded_id(key.id.0)),
                    // The main thread's place, and one more task to tell whether more follow.
                    i64::try_from(limit + 2).map_err(|_| StoreError::Read)?
                ],
                |row| {
                    let thread = thread_row(row)?;
                    let cursor = ThreadCursor {
                        updated_ms: thread.updated_ms,
                        id: thread.id,
                        rank_bits: 0,
                    };
                    Ok((thread, cursor))
                },
            )
            .map_err(|_| StoreError::Read)?;
        let mut rows: Vec<_> = rows
            .collect::<Result<_, _>>()
            .map_err(|_| StoreError::Read)?;
        let main = rows
            .first()
            .is_some_and(|(row, _)| row.kind == ThreadKind::Main)
            .then(|| rows.remove(0).0);
        let tasks = if main.is_some() {
            limit.saturating_sub(1).max(1)
        } else {
            limit
        };
        let (mut threads, cursors, next) = paged(rows, tasks);
        if let Some(main) = main {
            threads.insert(0, main);
        }
        Ok((threads, cursors, next))
    }

    /// Phrase matches with titles, best rank first and descending id for equal ranks.
    /// Limits are clamped to `1..=MAX_PAGE_ROWS`.
    ///
    /// # Errors
    /// Fails with a content-free error when SQLite fails.
    #[cfg(test)]
    pub(crate) fn search_page(
        &self,
        words: &str,
        limit: usize,
    ) -> Result<(Vec<ThreadRow>, Option<ThreadCursor>), StoreError> {
        self.search_page_after(words, None, limit)
    }

    #[cfg(test)]
    fn search_page_after(
        &self,
        words: &str,
        after: Option<ThreadCursor>,
        limit: usize,
    ) -> Result<(Vec<ThreadRow>, Option<ThreadCursor>), StoreError> {
        let limit = limit.clamp(1, MAX_PAGE_ROWS);
        let (rows, _, next) = paged(self.search_rows(words, after, limit)?, limit);
        Ok((rows, next))
    }

    /// Up to `limit + 1` matches after `after`, each with its own continuation key. A
    /// continuation compares against its thread's rank as it is now, since any indexed write
    /// moves every rank; the key carries the rank it had, for when its events are gone. A rank
    /// that isn't finite, read or sent, fails the page.
    fn search_rows(
        &self,
        words: &str,
        after: Option<ThreadCursor>,
        limit: usize,
    ) -> Result<Vec<(ThreadRow, ThreadCursor)>, StoreError> {
        let rank = after.map(|key| f64::from_bits(key.rank_bits));
        if rank.is_some_and(|rank| !rank.is_finite()) {
            return Err(StoreError::Read);
        }
        // shortcut: once the cursor's thread is removed its old rank is compared with ranks
        // the removal moved, so rows can be skipped or repeated; snapshot a search's ranks when
        // continuations must survive deletions.
        if words.contains('\0') {
            return Ok(Vec::new());
        }
        // shortcut: every page scores every matching event before taking its rows, ahead of the
        // next write: about 65 ms at 20k matching events and 335 ms at 100k on the reference
        // machine; OSC-152 moves page reads to their own read-only connection.
        let phrase = phrase(words);
        let mut query = self
            .0
            .prepare(
                "WITH matches AS MATERIALIZED (
                 SELECT t.id, t.title, t.updated_ms, t.kind, t.model, t.effort, t.connection,
                 t.state = 'live' AS live, min(f.rank) AS score
                 FROM events_fts f JOIN events e ON e.id = f.rowid
                 JOIN threads t ON t.id = e.thread
                 WHERE events_fts MATCH ?1 AND e.kind NOT IN ('note', 'tool_call') GROUP BY t.id
             ),
             anchor AS (
                 SELECT coalesce((SELECT score FROM matches WHERE id = ?2), ?3) AS score
             )
             SELECT m.id, m.title, m.updated_ms, m.kind, m.model, m.effort, m.connection, m.score
             FROM matches m, anchor a
             WHERE m.live AND (?2 IS NULL OR m.score > a.score OR (m.score = a.score AND m.id < ?2))
             ORDER BY m.score, m.id DESC LIMIT ?4",
            )
            .map_err(|_| StoreError::Read)?;
        let rows = query
            .query_map(
                params![
                    phrase,
                    after.map(|key| bounded_id(key.id.0)),
                    rank,
                    i64::try_from(limit + 1).map_err(|_| StoreError::Read)?
                ],
                |row| {
                    let thread = thread_row(row)?;
                    let rank: f64 = row.get(7)?;
                    if !rank.is_finite() {
                        return Err(rusqlite::Error::InvalidQuery);
                    }
                    let cursor = ThreadCursor {
                        updated_ms: thread.updated_ms,
                        id: thread.id,
                        rank_bits: rank.to_bits(),
                    };
                    Ok((thread, cursor))
                },
            )
            .map_err(|_| StoreError::Read)?;
        rows.collect::<Result<_, _>>().map_err(|_| StoreError::Read)
    }

    /// A live thread's events, newest first, continuing before the oldest returned id.
    /// Missing and deleting threads return an empty page. Limits are clamped to `1..=MAX_PAGE_ROWS`.
    ///
    /// # Errors
    /// Fails with a content-free error when SQLite fails or a shown row is malformed. Kinds the
    /// page doesn't show, including ones a newer brain wrote, are skipped.
    #[cfg(test)]
    pub(crate) fn events_page(
        &self,
        thread: ThreadId,
        before: Option<EventId>,
        limit: usize,
    ) -> Result<(Vec<PageEvent>, Option<EventId>), StoreError> {
        self.event_rows(thread, EventPage::Before(before), limit)
    }

    fn event_rows(
        &self,
        thread: ThreadId,
        page: EventPage,
        limit: usize,
    ) -> Result<(Vec<PageEvent>, Option<EventId>), StoreError> {
        let Ok(thread) = i64::try_from(thread.0) else {
            return Ok((Vec::new(), None));
        };
        let Some((lower, upper, order)) = page.bounds() else {
            return Ok((Vec::new(), None));
        };
        let limit = limit.clamp(1, MAX_PAGE_ROWS);
        let shown = PAGE_KINDS
            .iter()
            .map(|(kind, _)| format!("'{kind}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut query = self
            .0
            .prepare(&format!(
                "SELECT e.id, e.run, e.kind,
                 CASE WHEN e.kind <> 'tool_call' THEN substr(CAST(e.text AS BLOB), 1, ?4) END,
                 CASE WHEN e.kind = 'scene_step' THEN
                     CASE WHEN octet_length(e.body) <= ?5 THEN CASE WHEN json_valid(e.body)
                         THEN CASE WHEN json_type(e.body, '$.scene') = 'integer'
                             AND typeof(json_extract(e.body, '$.scene')) = 'integer'
                         THEN (SELECT b.id FROM events b
                             WHERE b.id = json_extract(e.body, '$.scene')
                             AND b.id > 0 AND b.id < e.id AND b.thread = e.thread
                             AND b.kind = 'scene_begin' AND b.body IS NOT NULL)
                     END END END
                 END,
                 CASE
                   WHEN e.kind IN ('draft', 'action') THEN substr(CAST(e.body AS BLOB), 1, 33)
                   WHEN e.kind = 'task_stopped' THEN substr(CAST(e.body AS BLOB), 1, 65)
                   WHEN e.kind = 'tool_call' AND octet_length(e.body) <= 96 THEN CAST(e.body AS BLOB)
                   WHEN e.kind = 'model_changed' THEN CASE WHEN e.body IS NULL THEN NULL
                       WHEN octet_length(e.body) <= 160 THEN CAST(e.body AS BLOB) ELSE X'' END
                   WHEN e.kind = 'fell_back' AND octet_length(e.body) <= 512 THEN CAST(e.body AS BLOB)
                 END,
                 r.screen, r.state = 'active', {failed}, e.created_ms,
                 CASE WHEN octet_length(r.reason) <= ?7 THEN r.reason END,
                 (SELECT x.repeat FROM runs x WHERE e.kind = 'user' AND x.repeats = e.id),
                 r.sent_on IS NOT NULL OR {fell_back}
                 FROM events e
             JOIN threads t ON t.id = e.thread AND t.state = 'live'
             LEFT JOIN runs r ON e.kind = 'user' AND r.id = e.run AND r.thread = e.thread
             WHERE e.thread = ?1 AND e.id BETWEEN ?2 AND ?6
             AND e.kind IN ({shown})
             ORDER BY e.id {order} LIMIT ?3",
                failed = super::history_failure::shown_failed!(),
                fell_back = super::repeat::fell_back!(),
            ))
            .map_err(|_| StoreError::Read)?;
        let rows = query
            .query_map(
                params![
                    thread,
                    lower,
                    i64::try_from(limit + 1).map_err(|_| StoreError::Read)?,
                    i64::try_from(MAX_PAGE_BYTES).map_err(|_| StoreError::Read)?,
                    i64::try_from(MAX_BODY_BYTES).map_err(|_| StoreError::Read)?,
                    upper,
                    super::history_failure::MAX_REASON_BYTES,
                ],
                |row| {
                    let kind: String = row.get(2)?;
                    // No text reaches the page budget, so SQL stops there, in bytes, since its
                    // character functions stop at a NUL; such a row is cut later, or dropped.
                    let mut text = row
                        .get_ref(3)?
                        .as_bytes_or_null()?
                        .unwrap_or_default()
                        .to_vec();
                    if let Err(error) = std::str::from_utf8(&text) {
                        text.truncate(error.valid_up_to());
                    }
                    let (_, read) = PAGE_KINDS
                        .iter()
                        .find(|(shown, _)| *shown == kind)
                        .ok_or(rusqlite::Error::InvalidQuery)?;
                    let kind = read(row)?;
                    Ok(PageEvent {
                        id: EventId(row_id(row.get(0)?)),
                        created_ms: row.get(9)?,
                        run: row.get::<_, Option<i64>>(1)?.map(|id| RunId(row_id(id))),
                        kind,
                        text: String::from_utf8(text).map_err(|_| rusqlite::Error::InvalidQuery)?,
                        cut: false,
                    })
                },
            )
            .map_err(|_| StoreError::Read)?;
        let mut rows = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| StoreError::Read)?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = rows.last().filter(|_| more).map(|row| row.id);
        Ok((rows, next))
    }
}

fn scene_step_kind(row: &Row<'_>) -> rusqlite::Result<PageEventKind> {
    Ok(row
        .get::<_, Option<i64>>(4)?
        .map_or(PageEventKind::SceneStep, |scene| PageEventKind::NoVisual {
            scene: SceneId(row_id(scene)),
        }))
}

fn model_changed_kind(row: &Row<'_>) -> rusqlite::Result<PageEventKind> {
    Ok(PageEventKind::ModelChanged {
        choice: changed_choice(row.get_ref(5)?.as_bytes_or_null()?)?,
    })
}

fn task_stopped_kind(row: &Row<'_>) -> rusqlite::Result<PageEventKind> {
    stopped_task(row.get_ref(5)?.as_bytes_or_null()?)
}

/// A stopped task's note: its thread and run, each a positive SQLite id, in at most 64 bytes.
fn stopped_task(body: Option<&[u8]>) -> rusqlite::Result<PageEventKind> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Stopped {
        thread: u64,
        run: u64,
    }
    let body = body
        .filter(|body| body.len() <= 64)
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let Stopped { thread, run } =
        serde_json::from_slice(body).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if [thread, run]
        .iter()
        .any(|&id| id == 0 || i64::try_from(id).is_err())
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(PageEventKind::TaskStopped {
        thread: ThreadId(thread),
        run: RunId(run),
    })
}

fn fell_back_kind(row: &Row<'_>) -> rusqlite::Result<PageEventKind> {
    let super::FellBack { why, from, model } = serde_json::from_slice(row.get_ref(5)?.as_blob()?)
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(PageEventKind::FellBack { why, from, model })
}

fn issue_kind(row: &Row<'_>) -> rusqlite::Result<PageEventKind> {
    Ok(PageEventKind::Issue {
        draft: issue_draft(row.get_ref(5)?.as_bytes_or_null()?)?,
    })
}

fn tool_call_kind(row: &Row<'_>) -> rusqlite::Result<PageEventKind> {
    let bytes = row.get_ref(5)?.as_blob()?;
    let shape: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if !shape.is_object() || !shape["tool"].is_string() || !shape["outcome"].is_string() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let call: super::ToolCallEvent =
        serde_json::from_slice(bytes).map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(PageEventKind::ToolCall {
        call: call.call,
        tool: call.tool,
        outcome: call.outcome,
    })
}

/// A user turn's screen and recorded failure as a page shows them: a `NotSent` failure that a
/// sent picture contradicts is dropped.
pub(super) fn user_facts(
    screen: Option<&str>,
    active: Option<bool>,
    reason: Option<&[u8]>,
) -> (Option<HeldScreen>, Option<HistoryFailure>) {
    let screen = screen.and_then(|screen| super::held::shown(screen, active));
    let failure = reason
        .and_then(super::history_failure::decode)
        .filter(|failure| {
            failure.delivery != DeliveryProof::NotSent
                || !screen.is_some_and(HeldScreen::is_picture)
        });
    (screen, failure)
}

fn user_event_kind(row: &Row<'_>) -> rusqlite::Result<PageEventKind> {
    let failed = row.get::<_, Option<bool>>(8)? == Some(true);
    let reason = match row.get_ref(10)? {
        rusqlite::types::ValueRef::Text(reason) => Some(reason),
        _ => None,
    };
    let (screen, failure) = user_facts(row.get_ref(6)?.as_str_or_null()?, row.get(7)?, reason);
    let repeated = row
        .get_ref(11)?
        .as_str_or_null()?
        .and_then(super::repeat::how);
    if failed && let Some(how) = repeated {
        return Ok(PageEventKind::Repeated {
            how,
            failure,
            screen,
        });
    }
    if failed && row.get(12)? {
        return Ok(PageEventKind::FailedLocal { failure });
    }
    Ok(match (failed, failure, screen) {
        (false, _, None) => PageEventKind::User,
        (false, _, Some(screen)) => PageEventKind::HeldTurn { screen },
        (true, Some(failure), screen) => PageEventKind::ConnectionFailed { failure, screen },
        (true, None, None) => PageEventKind::FailedUser,
        (true, None, Some(screen)) => PageEventKind::FailedHeldTurn { screen },
    })
}

/// The first line with text once markdown is read as plain text, trimmed and cut to
/// [`MAX_LAST_LINE_BYTES`] at a character boundary.
fn first_line(text: &[u8]) -> String {
    let valid = match std::str::from_utf8(text) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&text[..error.valid_up_to()]).unwrap_or_default(),
    };
    let mut plain = String::new();
    // GFM parsing fails only on MDX, which these options leave off.
    match markdown::to_mdast(valid, &markdown::ParseOptions::gfm()) {
        Ok(root) => push_plain(&root, &mut plain),
        Err(_) => plain.push_str(valid),
    }
    let line = plain
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    line[..line.floor_char_boundary(MAX_LAST_LINE_BYTES)]
        .trim_end()
        .to_owned()
}

/// A markdown tree's text without its markers, each block on its own line. HTML stays as written,
/// since the reply view shows it literally, and an image reads as its alt text.
fn push_plain(node: &Node, plain: &mut String) {
    match node {
        Node::Text(Text { value, .. })
        | Node::InlineCode(InlineCode { value, .. })
        | Node::Code(Code { value, .. })
        | Node::Html(Html { value, .. }) => plain.push_str(value),
        Node::Image(Image { alt, .. }) | Node::ImageReference(ImageReference { alt, .. }) => {
            plain.push_str(alt);
        }
        Node::Break(_) => plain.push('\n'),
        _ => {
            let blocks = matches!(
                node,
                Node::Root(_)
                    | Node::Blockquote(_)
                    | Node::List(_)
                    | Node::ListItem(_)
                    | Node::FootnoteDefinition(_)
                    | Node::Table(_)
            );
            for child in node.children().into_iter().flatten() {
                push_plain(child, plain);
                if blocks {
                    plain.push('\n');
                }
            }
            if let Node::TableCell(_) = node {
                plain.push(' ');
            }
        }
    }
}

/// `words` as one literal FTS phrase.
fn phrase(words: &str) -> String {
    format!("\"{}\"", words.replace('"', "\"\""))
}

fn bounded_id(id: u64) -> i64 {
    i64::try_from(id).unwrap_or(i64::MAX)
}

fn task_awake_since(now: i64) -> i64 {
    now.saturating_sub(TaskFact::QUIET_MS)
}

fn task_state(now: i64, activity: i64, awake: TaskState) -> TaskState {
    if activity < task_awake_since(now) {
        TaskState::Sleeping
    } else {
        awake
    }
}

fn task_fact(row: &Row<'_>, start: usize, now: i64) -> rusqlite::Result<TaskFact> {
    let latest_run = if let Some(id) = row.get::<_, Option<i64>>(start)? {
        let outcome = match row.get_ref(start + 1)?.as_str()? {
            "active" => TaskRunOutcome::Active,
            "done" => TaskRunOutcome::Done,
            "interrupted" => TaskRunOutcome::Interrupted,
            "failed" => TaskRunOutcome::Failed,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        Some(TaskRun {
            id: RunId(row_id(id)),
            outcome,
        })
    } else {
        None
    };
    let last_activity_ms = row.get(start + 2)?;
    let awake = match row.get::<_, i64>(start + 3)? {
        0 => TaskState::Earlier,
        1 => TaskState::Done,
        2 => TaskState::NeedsYou,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(TaskFact {
        latest_run,
        last_activity_ms,
        state: task_state(now, last_activity_ms, awake),
    })
}

/// A row of `id, title, updated_ms, kind, model, effort`.
fn thread_row(row: &Row<'_>) -> rusqlite::Result<ThreadRow> {
    Ok(ThreadRow {
        id: ThreadId(row_id(row.get(0)?)),
        title: row.get(1)?,
        updated_ms: row.get(2)?,
        kind: kind_of(row.get_ref(3)?.as_str()?)?,
        choice: choice_of(
            row.get_ref(4)?.as_str_or_null()?,
            row.get_ref(5)?.as_str_or_null()?,
            row.get_ref(6)?.as_str_or_null()?,
        )?,
        task: None,
        last_line: String::new(),
    })
}

/// A list's rows in order, the keys of the rows a page may end on, and the continuation.
type Listed = (Vec<ThreadRow>, Vec<ThreadCursor>, Option<ThreadCursor>);

/// The first `limit` rows, their keys, and the continuation when more were read.
fn paged(mut rows: Vec<(ThreadRow, ThreadCursor)>, limit: usize) -> Listed {
    let more = rows.len() > limit;
    rows.truncate(limit);
    let (rows, cursors): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let next = if more { cursors.last().copied() } else { None };
    (rows, cursors, next)
}

#[cfg(test)]
impl Pages<'_> {
    /// The ids of the first page of live threads matching `words`.
    pub(crate) fn search_ids(&self, words: &str) -> Result<Vec<ThreadId>, StoreError> {
        let (rows, _) = self.search_page(words, MAX_PAGE_ROWS)?;
        Ok(rows.iter().map(|row| row.id).collect())
    }
}

/// `value`'s postcard encoding, the frame payload's, in bytes.
fn encoded_len(value: &impl serde::Serialize) -> Result<usize, StoreError> {
    match frame::encode(value, Pipe::Data) {
        Ok(frame) => Ok(frame.len() - frame::HEADER_LEN),
        Err(FrameError::TooLarge { len, .. }) => Ok(len),
        Err(_) => Err(StoreError::Read),
    }
}

fn fits(reply: &DataToShell) -> Result<bool, StoreError> {
    match frame::encode(reply, Pipe::Data) {
        Ok(frame) => Ok(frame.len() <= MAX_PAGE_BYTES),
        Err(FrameError::TooLarge { .. }) => Ok(false),
        Err(_) => Err(StoreError::Read),
    }
}

fn single_text(reply: &mut DataToShell) -> Result<&mut String, StoreError> {
    match reply {
        DataToShell::ThreadList { threads, .. }
        | DataToShell::TaskPage {
            result: TaskResult::Window { tasks: threads, .. },
            ..
        } => threads.last_mut().map(|row| &mut row.title),
        DataToShell::Page { events, .. } => events.first_mut().map(|event| {
            event.cut = true;
            &mut event.text
        }),
        _ => None,
    }
    .ok_or(StoreError::Read)
}

fn fit_single(reply: &mut DataToShell) -> Result<(), StoreError> {
    // shortcut: cut events need within-event paging before their full text can be read.
    let text = std::mem::take(single_text(reply)?);
    let mut low = 0;
    let mut high = text.len().min(MAX_PAGE_BYTES);
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let end = text.floor_char_boundary(mid);
        text[..end].clone_into(single_text(reply)?);
        if fits(reply)? {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    text[..text.floor_char_boundary(low)].clone_into(single_text(reply)?);
    if !fits(reply)? {
        return Err(StoreError::Read);
    }
    Ok(())
}
