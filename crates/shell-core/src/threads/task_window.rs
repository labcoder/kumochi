//! Browse's Tasks list read as one replaceable page of `PageOf::Tasks`, with its edges and the
//! list's totals from the same read.

use kumochi_protocol::message::{
    PageOf, TaskEdge, TaskResult, TaskSeek, TaskState, TaskTotals, ThreadCursor, ThreadId,
    ThreadRow,
};

use super::{PageAt, Pending, Read, Threads};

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
    /// A delete is unanswered: no page replaces the one that holds its card until it is.
    held: bool,
    /// The search has too many hits to list, so no page shows.
    narrow: bool,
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
            held: false,
            narrow: false,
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

impl Paging {
    /// Whether a read landed since `earlier`: the shown page is another than it named. A
    /// failed read keeps its page and offers Retry from it, so it is no landing.
    pub fn landed_since(self, earlier: Self) -> bool {
        self.shown != earlier.shown
    }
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
            Read::Renamed(PageAt::Tasks(seek)) => seek,
            Read::Repair | Read::Refresh | Read::Renamed(PageAt::Threads(_)) => self.shown,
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

    /// Browse starts again from the first page. The current query keeps its Narrow result or
    /// totals until a page replaces them. A query edit clears `listed` before restarting.
    pub(super) fn restart_tasks(&mut self) {
        if let Some(window) = &mut self.tasks {
            *window = TaskWindow {
                totals: window.totals,
                held: window.held,
                narrow: self.listed && window.narrow,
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

    /// While the pump holds Browse for unanswered deletes no new page is read or installed; a
    /// read owed meanwhile waits for it. The hold's end reads the shown page once, so an idle
    /// page learns what the deletes changed.
    pub fn hold_tasks(&mut self, deleting: &[ThreadId]) {
        let Some(window) = &mut self.tasks else {
            return;
        };
        let released = window.held && deleting.is_empty();
        window.held = !deleting.is_empty();
        if released && self.list_pending.is_none() {
            self.list_needed.get_or_insert(Read::Repair);
        }
    }

    /// The search has too many hits to list: Browse shows no page, turn or totals, and asks for
    /// more words.
    pub fn task_narrow(&self) -> bool {
        self.tasks.as_ref().is_some_and(|window| window.narrow)
    }

    /// A delete is unanswered, so the page waits and no turn is taken.
    pub fn tasks_held(&self) -> bool {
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
        if let Some(totals) = &mut window.totals
            && totals
                .working
                .is_some_and(|working| Some(working.task.thread) == row.map(|row| row.id))
        {
            // It left the list with the task, so its bucket isn't moved to Working again.
            totals.working = None;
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
        // A rename's page that isn't the shown one only refreshes the rows it holds, and answers
        // its own failed read.
        let elsewhere = match pending.read {
            Read::Renamed(PageAt::Tasks(seek)) => (seek != window.shown).then_some(seek),
            _ => None,
        };
        if elsewhere.is_some() && window.failed == Some(pending.read) {
            window.failed = None;
        }
        match (result, elsewhere) {
            (TaskResult::Narrow, _) => {
                *window = TaskWindow {
                    request: Some(request),
                    narrow: true,
                    ..TaskWindow::default()
                };
                self.rows = Vec::new();
                self.list_needed = None;
                self.reread.clear();
                self.forget_task_pages(|_| true);
            }
            (TaskResult::Window { tasks, .. }, Some(_)) => self.took(request, &pending, &tasks),
            (TaskResult::Changed, Some(seek)) => {
                self.forget_task_pages(|at| *at == seek);
                self.list_needed.get_or_insert(Read::Repair);
            }
            (
                TaskResult::Window {
                    tasks,
                    previous,
                    next,
                    totals,
                },
                None,
            ) => {
                let shown = pending.seek.unwrap_or(TaskSeek::First);
                // Another page's failed rename read keeps its Retry: this page can't answer it.
                let failed = window.failed.filter(
                    |read| matches!(read, Read::Renamed(PageAt::Tasks(seek)) if *seek != shown),
                );
                *window = TaskWindow {
                    shown,
                    request: Some(request),
                    previous,
                    next,
                    totals: Some(totals),
                    failed,
                    ..TaskWindow::default()
                };
                self.took(request, &pending, &tasks);
                self.rows = tasks;
            }
            // The shown page stays until the first page replaces it.
            (TaskResult::Changed, None) => {
                window.shown = TaskSeek::First;
                window.previous = None;
                window.next = None;
                self.list_needed = Some(Read::First);
            }
        }
        self.listed = true;
        self.failed = false;
    }

    /// Task pages that no longer read as they were read, so their rows' renames read the shown
    /// page, on later notices too.
    fn forget_task_pages(&mut self, gone: impl Fn(&TaskSeek) -> bool) {
        let gone = |at: &PageAt| matches!(at, PageAt::Tasks(seek) if gone(seek));
        self.pages.retain(|_, at| !gone(at));
        self.reread.retain(|at| !gone(at));
        for rename in self.unconfirmed.values_mut().flatten() {
            if gone(&rename.after) {
                rename.after = PageAt::Threads(None);
            }
        }
    }

    /// The seek of the page Browse shows; none before it reads tasks or after it went.
    pub fn task_shown(&self) -> Option<TaskSeek> {
        self.tasks.as_ref().map(|window| window.shown)
    }

    /// The turns offered on the shown page; none while hidden, offline, narrowed or before a page
    /// lands.
    pub fn task_paging(&self) -> Option<Paging> {
        let window = self
            .tasks
            .as_ref()
            .filter(|window| self.shown && self.connected && !window.narrow)?;
        let paging = Paging {
            shown: window.request?,
            previous: window.previous.is_some(),
            next: window.next.is_some(),
            retry: window.failed.is_some(),
        };
        (paging.previous || paging.next || paging.retry).then_some(paging)
    }

    /// Turns the page `paging` was offered on; refused once another page or read replaced it.
    /// Returns the seek the turn (or Retry) reads, the token of its own read.
    pub fn turn_tasks(&mut self, paging: Paging, turn: Turn) -> Option<TaskSeek> {
        if self.listing() || self.tasks_held() || self.task_paging() != Some(paging) {
            return None;
        }
        let window = self.tasks.as_mut()?;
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
        }?;
        let seek = window.seek(read);
        window.failed = None;
        self.list_needed = Some(read);
        Some(seek)
    }

    /// A list read failed while the shown page was current: Retry sends it again. Rows kept from
    /// before a restart have no read of their own, so the failed one names them.
    pub(super) fn task_read_failed(&mut self, request: u32, read: Read) {
        let listed = self.listed;
        if let Some(window) = &mut self.tasks {
            window.failed = Some(read);
            if listed {
                window.request.get_or_insert(request);
            }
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
            let at = pending
                .seek
                .map_or(PageAt::Threads(pending.after), PageAt::Tasks);
            self.pages.insert(row.id, at);
        }
    }
}
