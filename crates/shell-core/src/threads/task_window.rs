//! Browse's Tasks list read as one replaceable page of `PageOf::Tasks`, with its edges and the
//! list's totals from the same read.

use kumochi_protocol::message::{
    PageOf, TaskEdge, TaskResult, TaskSeek, TaskTotals, ThreadCursor, ThreadId, ThreadRow,
};

use super::{Pending, Read, Threads};

/// The page Browse shows: the seek that read it, which a refresh reads again, the edge after it
/// and the list's totals. A changed list or a new search starts it again from the first page.
#[derive(Debug)]
pub(super) struct TaskWindow {
    shown: TaskSeek,
    next: Option<TaskEdge>,
    totals: Option<TaskTotals>,
}

impl Default for TaskWindow {
    fn default() -> Self {
        Self {
            shown: TaskSeek::First,
            next: None,
            totals: None,
        }
    }
}

impl TaskWindow {
    /// Where `read` starts: More past the next edge, any refresh where the shown page did.
    fn seek(&self, read: Read) -> TaskSeek {
        match read {
            Read::More => self.next.map_or(TaskSeek::First, TaskSeek::After),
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
            // shortcut: no Previous yet, so the edge before the page goes unused; its control
            // comes with the page controls.
            TaskResult::Window {
                tasks,
                next,
                totals,
                ..
            } => {
                *window = TaskWindow {
                    shown: pending.seek.unwrap_or(TaskSeek::First),
                    next,
                    totals: Some(totals),
                };
                self.took(request, &pending, &tasks);
                self.rows = tasks;
            }
            // The shown page stays until the first page replaces it.
            TaskResult::Changed => {
                window.shown = TaskSeek::First;
                self.list_needed = Some(Read::First);
            }
        }
        self.listed = true;
        self.failed = false;
    }

    /// Whether a page lies past the shown one.
    pub fn more_tasks(&self) -> bool {
        self.tasks
            .as_ref()
            .is_some_and(|window| window.next.is_some())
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
