//! Browse's Tasks list read as one replaceable page of `PageOf::Tasks`, with its edges and the
//! list's totals from the same read.

use kumochi_protocol::message::{
    PageOf, TaskEdge, TaskResult, TaskSeek, TaskState, TaskTotals, ThreadCursor, ThreadId,
    ThreadRow,
};

use super::{Pending, Read, Threads};

/// The page Browse shows: the seek that read it, which a refresh reads again, the edge after it
/// and the list's totals. A changed list or a new search starts it again from the first page.
#[derive(Debug)]
pub(super) struct TaskWindow {
    shown: TaskSeek,
    next: Option<TaskEdge>,
    totals: Option<TaskTotals>,
    /// A delete is unanswered: no page replaces the one that holds its card until it is.
    held: bool,
}

impl Default for TaskWindow {
    fn default() -> Self {
        Self {
            shown: TaskSeek::First,
            next: None,
            totals: None,
            held: false,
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

    /// Browse's Tasks list starts again from the first page. Its totals stay until that page
    /// replaces them, so the counts don't drop to the shown rows meanwhile.
    pub(super) fn restart_tasks(&mut self) {
        if let Some(window) = &mut self.tasks {
            *window = TaskWindow {
                totals: window.totals,
                held: window.held,
                ..TaskWindow::default()
            };
        }
    }

    /// Another list or connection: the old list's totals count nothing shown now.
    pub(super) fn forget_tasks(&mut self) {
        self.restart_tasks();
        if let Some(window) = &mut self.tasks {
            window.totals = None;
        }
    }

    /// While a delete is unanswered no new page is read or installed, so its card stays for
    /// its answer; a read owed meanwhile waits for it.
    pub fn hold_tasks(&mut self, deleting: &[ThreadId]) {
        if let Some(window) = &mut self.tasks {
            window.held = !deleting.is_empty();
        }
    }

    pub(super) fn tasks_held(&self) -> bool {
        self.tasks.as_ref().is_some_and(|window| window.held)
    }

    /// A deleted task leaves the totals once, when the shown page counted it; the shown page
    /// is read again either way.
    pub(super) fn task_deleted(&mut self, row: Option<&ThreadRow>) {
        let Some(window) = &mut self.tasks else {
            return;
        };
        if let (Some(totals), Some(fact)) = (&mut window.totals, row.and_then(|row| row.task)) {
            let count = match fact.state {
                TaskState::NeedsYou => &mut totals.needs_you,
                TaskState::Done => &mut totals.done,
                TaskState::Earlier => &mut totals.earlier,
                TaskState::Sleeping => &mut totals.sleeping,
            };
            *count = count.saturating_sub(1);
        }
        self.list_needed.get_or_insert(Read::Repair);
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
        // A delete's card stays for its answer; the page is read again once it comes.
        if window.held {
            self.list_needed.get_or_insert(Read::Repair);
            return;
        }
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
                    held: false,
                };
                self.took(request, &pending, &tasks);
                self.rows = tasks;
            }
            // The shown page stays until the first page replaces it.
            TaskResult::Changed => {
                window.shown = TaskSeek::First;
                window.next = None;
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
