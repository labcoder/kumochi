//! Browse's Tasks list read as one replaceable page of `PageOf::Tasks`, with its edges and the
//! list's totals from the same read.

use kumochi_protocol::message::{
    PageOf, TaskEdge, TaskResult, TaskSeek, TaskTotals, ThreadCursor, ThreadId, ThreadRow,
};

use super::{Pending, Read, Threads};

/// The page Browse shows: the seek that read it, which a refresh reads again, its edges and the
/// list's totals. A changed list or a new search starts it again from the first page.
#[derive(Debug)]
pub(super) struct TaskWindow {
    shown: TaskSeek,
    /// The read that installed the shown page: the page a turn was offered on.
    request: Option<u32>,
    previous: Option<TaskEdge>,
    next: Option<TaskEdge>,
    totals: Option<TaskTotals>,
    /// Where the accepted page turn reads.
    turn: TaskSeek,
    /// The read that failed while the shown page was current, for Retry.
    failed: Option<Read>,
}

impl Default for TaskWindow {
    fn default() -> Self {
        Self {
            shown: TaskSeek::First,
            request: None,
            previous: None,
            next: None,
            totals: None,
            turn: TaskSeek::First,
            failed: None,
        }
    }
}

/// The page turns Browse offers on the page it shows, which `shown` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Paging {
    shown: u32,
    pub previous: bool,
    pub next: bool,
    pub retry: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Previous,
    More,
    Retry,
}

impl TaskWindow {
    /// Where `read` starts: a page turn where it was asked, any refresh where the shown page did.
    fn seek(&self, read: Read) -> TaskSeek {
        match read {
            Read::More => self.turn,
            Read::Repair | Read::Refresh | Read::Renamed(_) => self.shown,
            Read::First | Read::Newer | Read::NoteAnchor | Read::WindowRefresh(_) => {
                TaskSeek::First
            }
        }
    }
}

/// The longest seek a task search can send, for checking a search's frame before it's typed out.
pub(super) fn widest(search: Option<String>) -> PageOf {
    PageOf::Tasks {
        search,
        seek: TaskSeek::After(TaskEdge {
            key: ThreadCursor {
                updated_ms: i64::MAX,
                id: ThreadId(u64::MAX),
                rank_bits: u64::MAX,
            },
            revision: u64::MAX,
        }),
    }
}

impl Threads {
    /// The list's totals from the page Browse shows; none before one lands or after it went.
    pub fn task_totals(&self) -> Option<TaskTotals> {
        self.tasks.as_ref().and_then(|window| window.totals)
    }

    /// Browse's Tasks list starts again from the first page; its edges and totals go with it.
    pub(super) fn restart_tasks(&mut self) {
        if let Some(window) = &mut self.tasks {
            *window = TaskWindow::default();
        }
    }

    /// The request for `read`, and the seek it sends, when Browse reads tasks.
    pub(super) fn task_page(&self, read: Read) -> Option<(PageOf, TaskSeek)> {
        let seek = self.tasks.as_ref()?.seek(read);
        let page = PageOf::Tasks {
            search: self.search.clone(),
            seek,
        };
        Some((page, seek))
    }

    pub(super) fn apply_tasks(&mut self, request: u32, result: TaskResult) {
        let Some(pending) = self.list_reply(request) else {
            return;
        };
        let Some(window) = &mut self.tasks else {
            return;
        };
        match result {
            TaskResult::Window {
                tasks,
                previous,
                next,
                totals,
            } => {
                *window = TaskWindow {
                    shown: pending.seek.unwrap_or(TaskSeek::First),
                    request: Some(request),
                    previous,
                    next,
                    totals: Some(totals),
                    ..TaskWindow::default()
                };
                self.took(request, &pending, &tasks);
                self.rows = tasks;
            }
            // The shown page stays until the first page replaces it.
            TaskResult::Changed => {
                window.shown = TaskSeek::First;
                window.previous = None;
                window.next = None;
                self.list_needed = Some(Read::First);
            }
        }
        self.listed = true;
        self.failed = false;
    }

    /// The turns offered on the shown page; none while hidden, offline or before a page lands.
    pub fn task_paging(&self) -> Option<Paging> {
        let window = self
            .tasks
            .as_ref()
            .filter(|_| self.shown && self.connected)?;
        let paging = Paging {
            shown: window.request?,
            previous: window.previous.is_some(),
            next: window.next.is_some(),
            retry: window.failed.is_some(),
        };
        (paging.previous || paging.next || paging.retry).then_some(paging)
    }

    /// Turns the page `paging` was offered on; refused once another page or read replaced it.
    pub fn turn_tasks(&mut self, paging: Paging, turn: Turn) -> bool {
        if self.listing() || self.task_paging() != Some(paging) {
            return false;
        }
        let Some(window) = &mut self.tasks else {
            return false;
        };
        let read = match turn {
            Turn::Previous => window.previous.map(|edge| {
                window.turn = TaskSeek::Before(edge);
                Read::More
            }),
            Turn::More => window.next.map(|edge| {
                window.turn = TaskSeek::After(edge);
                Read::More
            }),
            Turn::Retry => window.failed,
        };
        let Some(read) = read else {
            return false;
        };
        window.failed = None;
        self.list_needed = Some(read);
        true
    }

    /// A list read failed while the shown page was current: Retry sends it again.
    pub(super) fn task_read_failed(&mut self, read: Read) {
        if let Some(window) = &mut self.tasks {
            window.failed = Some(read);
        }
    }

    /// Records one landed page's rows, as every list reply does.
    pub(super) fn took(&mut self, request: u32, pending: &Pending, rows: &[ThreadRow]) {
        for row in rows {
            if !pending.stale
                && let Some(Some(rename)) = self.unconfirmed.get(&row.id)
                && rename.prior_request != Some(request)
                && rename.single_target.as_ref() == Some(&row.title)
            {
                self.unconfirmed.remove(&row.id);
            }
            self.cached.insert(row.id, row.clone());
            self.fresh.insert(row.id);
            if self
                .moved
                .get(&row.id)
                .is_some_and(|&moved| moved <= pending.heard)
            {
                self.moved.remove(&row.id);
            }
            self.pages.insert(row.id, pending.after);
        }
    }
}
