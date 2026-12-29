//! The panel borrows history and live text on the engine thread; only the pump talks to the pair.

use std::cell::{Ref, RefCell, RefMut};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::message::{
    ConnectionKind, DataToShell, DraftId, EventId, GestureId, HistoryFailureCause, ModelInfo,
    ModelName, PageEventKind, Phase, RepeatHow, RunId, SceneId, ScreenRecipient, SettingsView,
    TaskRun, TaskRunOutcome, ThreadId, ThreadRow, WorkingTask,
};
use kumochi_shell_core::custody::{Heard, Veto};
use kumochi_shell_core::link::{LinkEvent, PageSend, Session, policy};
use kumochi_shell_core::presence::wanted::{Generation, Landing, Tab};
use kumochi_shell_core::runs::{Applied, Runs, ScreenNotice, ScreenTarget, Shown, Target};
use kumochi_shell_core::settings::Settings;
use kumochi_shell_core::speaker::SEGMENT_WORDS;
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::tasks::{self as task_intent, Open, Sleeping};
use kumochi_shell_core::threads::chat::{
    Answer, AnswerHandoff, Card, CardFacts, ChatRows, Connected, Day, Edges, LiveAnswer, Mapping,
    MineFacts, Reading, RowKey, RunPreview, Tail, Wants,
};
use kumochi_shell_core::threads::{HistoryEdge, MainHistoryInvalidation, Threads, Turn};

use super::{Next, Owed, Page, Scenes, Shell};

#[path = "chat/attach.rs"]
pub(crate) mod attach;
#[path = "chat/boxed.rs"]
pub(crate) mod boxed;
#[path = "chat/canned.rs"]
pub(crate) mod canned;
#[path = "chat/compose.rs"]
pub(crate) mod compose;
#[path = "chat/edits.rs"]
mod edits;
#[path = "chat/issues.rs"]
pub(crate) mod issues;
#[path = "chat/model.rs"]
mod model;
#[path = "chat/pick.rs"]
pub(crate) mod pick;
#[path = "chat/preview.rs"]
mod preview;
pub(crate) use preview::{PreviewShown, previewable};
#[path = "chat/screen_send.rs"]
pub(crate) mod screen_send;
#[path = "chat/stored_drawing.rs"]
mod stored_drawing;
#[path = "chat/tasks.rs"]
pub(crate) mod tasks;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Host {
    Panel(u64),
    Window(Generation),
}

#[derive(Clone)]
pub(crate) struct Visit {
    host: Host,
    id: usize,
}

impl Visit {
    pub(crate) fn new(host: Host) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        Self {
            host,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub(crate) fn host(&self) -> Host {
        self.host
    }

    /// What tells two visits apart: one per Visit value.
    pub(crate) fn id(&self) -> usize {
        self.id
    }
}

impl PartialEq for Visit {
    fn eq(&self, other: &Self) -> bool {
        self.host == other.host && self.id == other.id
    }
}

impl Eq for Visit {}

#[derive(Clone)]
pub(crate) enum Input {
    Enter,
    Leave,
    /// The reader moved toward an edge of the history: a scroll, a key, or a wheel notch that
    /// could move nothing at the clamp.
    Heading(HistoryEdge),
    /// Where the reader is, and the edges of the list a settled look found in view.
    Scrolled(Mapping, Reading, Edges),
    /// The reader has just come near these edges, soon enough for a page to land before they get
    /// there.
    Nearing(Mapping, Reading, Edges),
    Latest,
    Retry,
    /// Pick another model, on the card or a failed message: open the box's picker.
    PickModel,
    /// A message's Try again or Ask again, as its row offered it, under the line that asked
    /// whether its words may go to this cloud model, if it showed one.
    Repeat(
        kumochi_protocol::message::EventId,
        kumochi_protocol::message::RepeatHow,
        Option<kumochi_protocol::message::ScreenRecipient>,
    ),
    /// Carry on, on Kumo's note that the user's turn stopped a task.
    CarryOn(EventId),
    /// A work row's Show drawing, for a stored drawing its work made.
    ShowDrawing(SceneId),
    /// A row's Cancel or Hide drawing, naming the ask it showed.
    HideDrawing(u32),
    /// A saved issue's Dismiss.
    IssueDismiss(DraftId),
    /// A saved issue's Check again, for an outcome it couldn't confirm.
    IssueCheckAgain(DraftId),
    /// A saved issue's Review to file…, which asks the brain for a fresh review.
    IssueReview(DraftId),
    /// Cancel while that review is being saved.
    IssueCancelReview(DraftId),
    /// The File issue question's File issue.
    IssueFile(issues::Ticket),
    /// The File issue question's Cancel or Esc.
    IssueCancel(issues::Ticket),
    /// The link context menu's Load preview, for `url` in the answer under `key`.
    LoadPreview {
        key: RowKey,
        url: String,
    },
}

/// How often the conversation was forgotten, and the thread read.
pub(crate) type Stretch = (u64, Option<ThreadId>);

/// The Tasks tab's visit: Browse lists tasks only while a tab shows it. Its Debug prints no
/// searched words.
#[derive(PartialEq, Eq)]
pub(crate) enum TasksInput {
    /// A tab shows the overview, with the search field's words as they stand.
    Enter(String),
    Leave,
    /// The search field's words, as typed.
    Search(String),
    /// Show sleeping or Hide.
    Sleeping(Sleeping),
    /// Previous, More tasks or Retry, pressed on the turns offered.
    Page(Box<tasks::Pager>, Turn),
    /// The same turn, sent by the reader's scroll to an edge: the page that lands is revealed.
    Scrolled(Box<tasks::Pager>, Turn),
    /// What a Needs you card's reply field tells the pump, as a custody editor on its task.
    Card(ThreadId, boxed::BoxInput),
    /// A card, a reply's Open the task, All tasks, Next or New task.
    Open(Open),
    /// The answer to a task's Delete… question.
    Delete(ThreadId),
    /// The open task's new name, as typed.
    Rename {
        thread: ThreadId,
        title: String,
    },
    /// The open task's rename editor opened, for the thread it edits.
    RenameStarted {
        thread: ThreadId,
    },
    /// That editor closed without an answer.
    RenameEnded {
        thread: ThreadId,
    },
    /// The open task's Carry on.
    CarryOn,
    /// The host shows projected pane `pane`, a task or a new one, with `composer` its message
    /// box: the detail is entered, so a card's unanswered question gives input back to it.
    DetailEntered {
        composer: Visit,
        pane: u64,
    },
}

impl fmt::Debug for TasksInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Enter(words) => f.debug_struct("Enter").field("len", &words.len()).finish(),
            Self::Leave => f.write_str("Leave"),
            Self::Search(words) => f.debug_struct("Search").field("len", &words.len()).finish(),
            Self::Sleeping(sleeping) => f.debug_tuple("Sleeping").field(sleeping).finish(),
            Self::Page(pager, turn) => f.debug_tuple("Page").field(pager).field(turn).finish(),
            Self::Scrolled(pager, turn) => {
                f.debug_tuple("Scrolled").field(pager).field(turn).finish()
            }
            Self::Card(thread, input) => f.debug_tuple("Card").field(thread).field(input).finish(),
            Self::Open(open) => f.debug_tuple("Open").field(open).finish(),
            Self::Delete(thread) => f.debug_tuple("Delete").field(thread).finish(),
            Self::Rename { thread, title } => f
                .debug_struct("Rename")
                .field("thread", thread)
                .field("len", &title.len())
                .finish(),
            Self::RenameStarted { thread } => f.debug_tuple("RenameStarted").field(thread).finish(),
            Self::RenameEnded { thread } => f.debug_tuple("RenameEnded").field(thread).finish(),
            Self::CarryOn => f.write_str("CarryOn"),
            Self::DetailEntered { pane, .. } => f
                .debug_struct("DetailEntered")
                .field("pane", pane)
                .finish_non_exhaustive(),
        }
    }
}

pub(crate) fn cause_fix(cause: HistoryFailureCause) -> Option<Text> {
    use HistoryFailureCause as Cause;
    match cause {
        Cause::ChatGptSignIn | Cause::ClaudeCodeSignedOut => Some(Text::AccountSignInAgain),
        Cause::AnthropicKeyRejected | Cause::ClaudeCodeAuth => Some(Text::ChatOpenConnections),
        Cause::AnthropicRetention
        | Cause::ChatGptUnsupported
        | Cause::ChatGptInvalid
        | Cause::AnthropicInvalid
        | Cause::ClaudeCodeInvalid => Some(Text::ChatPickAnotherModel),
        _ => None,
    }
}

#[derive(Clone)]
pub(crate) struct Chat(Rc<RefCell<Model>>);

impl Chat {
    /// The visit that shows something expanded over the conversation, or none.
    pub(crate) fn expand(&self, visit: Option<u64>) {
        let mut m = self.0.borrow_mut();
        m.expanded = visit.map(|visit| (visit, m.visit.clone(), m.sent));
    }

    pub(crate) fn expanded(&self) -> Option<u64> {
        self.0.borrow().expanded.as_ref().map(|(visit, ..)| *visit)
    }

    /// Whether Esc is for what is expanded: the host's visit goes on and nothing was sent since. The
    /// view can still have to hear of either.
    pub(crate) fn expanded_takes_escape(&self) -> bool {
        let m = self.0.borrow();
        let now =
            |(_, visit, sent): &(u64, Option<Visit>, u64)| *visit == m.visit && *sent == m.sent;
        m.expanded.as_ref().is_some_and(now)
    }

    /// Esc closes what is expanded, which the view hears as a new version.
    pub(crate) fn close_expanded(&self) {
        let mut m = self.0.borrow_mut();
        m.expanded = None;
        m.version = m.version.wrapping_add(1);
        m.changed = true;
    }
}

impl fmt::Debug for Chat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Chat")
    }
}

struct Model {
    threads: Threads,
    /// The task list and the open task's history, sharing the read slots with `threads`.
    browse: Threads,
    tasks: Option<Visit>,
    runs: Runs,
    phase: Option<LiveAnswer>,
    /// The run the brain last said still waits for the model on this computer.
    slow: Option<RunId>,
    day_at: fn(i64) -> Day,
    rows: ChatRows,
    /// Browse's rows, while the conversation shows a task.
    task_rows: ChatRows,
    handoff: Option<AnswerHandoff>,
    visit: Option<Visit>,
    /// The page of history the visit's reader is owed, and the conversation it was owed on.
    wants: (Option<(u64, ThreadId)>, Wants),
    version: u64,
    sent: u64,
    retired_at: u64,
    /// Counts the clears, lost connections and erases, which nothing drawn from the conversation
    /// outlives.
    forgotten: u64,
    project: bool,
    changed: bool,
    requests: bool,
    retry_at: Option<Instant>,
    /// The pacing deadline the pump was last asked to wake for.
    pace_at: Option<Instant>,
    /// What ends the chat's Thinking, as of the last settle: its moving run, and whether that
    /// shows nothing yet.
    thinking: (Option<RunId>, bool),
    /// The model choice's deadline the pump was last asked to wake for.
    choice_at: Option<Instant>,
    /// The screen request epoch the pump last asked under.
    screen_asked: u64,
    /// The live reply's rows and reveal as last published, so a reveal by any path shows.
    published: Option<Paced>,
    compose: compose::Compose,
    overview: tasks::Pump,
    /// The models on offer, so a model change's line can name its model.
    models: Vec<(ConnectionKind, ModelInfo)>,
    /// Nothing connected could answer.
    connected: Connected,
    issues: issues::Issues,
    /// The task a card's reply or Kumo's chat's Carry on lends input's target to, until the brain
    /// names the turn's run or refuses it, so the turn keeps its thread and a hold meanwhile goes
    /// to the task; [`Shell::tasks_settle`] then returns input to the tab's intent.
    lent: Option<ThreadId>,
    /// The host that showed a tab last, and that tab.
    tab: Option<(Host, Tab)>,
    /// The conversation visit whose history asked for a stored drawing, which alone may show it.
    drawing: Option<Visit>,
    /// The view's visit that shows something expanded over the conversation, which Esc closes first,
    /// with the host's visit and the sends it was expanded in.
    expanded: Option<(u64, Option<Visit>, u64)>,
    /// The link previews asked for, and what each shows.
    previews: preview::Previews,
    /// Preview requests to cancel: their cards were retired.
    retiring: preview::Retirement,
}

/// Kumo's note that the user's turn stopped a task, as it reads now. It holds the task's title,
/// so it has no Debug.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct StoppedRow {
    /// The task's title now, or the unnamed line once no row lists it.
    pub(crate) line: String,
    /// Carry on's name, with the task's title when a row names it.
    pub(crate) label: String,
    /// The task still waits on that stop, so "It's waiting in Tasks." and Carry on show.
    pub(crate) waiting: bool,
    /// Why its last Carry on wasn't sent.
    pub(crate) refused: Option<String>,
}

impl Model {
    /// The rows that name `thread`: Kumo's own list, then Browse's.
    fn task_rows(&self, thread: ThreadId) -> impl Iterator<Item = &ThreadRow> {
        [self.threads.row(thread), self.browse.row(thread)]
            .into_iter()
            .flatten()
    }

    /// The working task's title while a listed row names its exact run; none when unnamed.
    fn working_name(&self, working: WorkingTask) -> Option<&str> {
        self.task_rows(working.thread)
            .find_map(|row| kumochi_shell_core::presence::kumo::task::working_title(working, row))
    }

    /// The task and run Kumo's note `event` says the user's turn stopped.
    fn stopped_task(&self, event: EventId) -> Option<(ThreadId, RunId)> {
        self.threads
            .events
            .iter()
            .find(|e| e.id == event)
            .and_then(|e| match e.kind {
                PageEventKind::TaskStopped { thread, run } => Some((thread, run)),
                _ => None,
            })
    }

    /// Whether `task` still waits on the stop of `run`: Kumo's current row of it, never one a run
    /// state or a change may have moved, still has that run as its latest, interrupted.
    fn waiting(&self, task: ThreadId, run: RunId) -> bool {
        self.threads
            .current_row(task)
            .and_then(|row| row.task?.latest_run)
            == Some(TaskRun {
                id: run,
                outcome: TaskRunOutcome::Interrupted,
            })
    }

    /// The row a Carry on of `thread` is checked against: Kumo's current row while Kumo's chat
    /// lent the target to it, and Browse's for the open task.
    fn carry_on_row(&self, thread: ThreadId) -> Option<&ThreadRow> {
        if self.lent == Some(thread) {
            self.threads.current_row(thread)
        } else {
            self.browse.row(thread)
        }
    }

    fn follow_sent(&mut self, target: Option<ThreadId>) {
        if target.is_some() && self.member().0.open == target {
            let history = self.conversation();
            if history.chat_tail() != Tail::Unknown || !history.reading() {
                history.latest_chat();
                self.wants = (None, Wants::Fitting);
            }
            self.sent = self.sent.wrapping_add(1);
            self.refresh();
            self.changed = true;
        }
    }

    fn refresh(&mut self) {
        self.published = self.runs.shown().map(paced);
        self.version = self.version.wrapping_add(1);
        self.project = true;
        self.changed |= self.visit.is_some();
        self.requests = true;
        // A conversation opened since its answer ended reads its page after that end, so the page
        // holds the saved answer.
        if let Some(live) = self.answer().filter(|live| live.answer == Answer::Done) {
            self.threads.settled(live.thread, live.run);
            self.browse.settled(live.thread, live.run);
        }
        // Every change retires previews of a reading it replaced, whichever event moved it.
        let reading = self.reading();
        let cancels = self.previews.sync(reading);
        self.retiring.waiting.extend(cancels);
    }

    /// Marks everything drawn from the conversation until now as gone, and tells the view even
    /// while no host shows it: a cleared chat keeps its thread, so nothing else says so.
    fn forget(&mut self) {
        self.forgotten = self.forgotten.wrapping_add(1);
        self.changed = true;
    }

    fn answer(&self) -> Option<LiveAnswer> {
        let shown = self.runs.shown()?;
        self.phase.filter(|answer| {
            answer.run == shown.run && shown.thread == Some(answer.thread) && !shown.is_empty()
        })
    }

    /// Whether the conversation shows Browse: a new task, or the task Browse has open while input
    /// is its own, not lent to it.
    fn on_task(&self) -> bool {
        match self.runs.target() {
            Target::Kumo => false,
            Target::New => true,
            Target::Task(thread) => self.lent.is_none() && self.browse.open == Some(thread),
        }
    }

    /// The member the conversation shows, and its rows.
    fn member(&self) -> (&Threads, &ChatRows) {
        if self.on_task() {
            (&self.browse, &self.task_rows)
        } else {
            (&self.threads, &self.rows)
        }
    }

    fn conversation(&mut self) -> &mut Threads {
        if self.on_task() {
            &mut self.browse
        } else {
            &mut self.threads
        }
    }

    /// Makes input's target follow `tab` and the Tasks tab's intent, unless a card's reply holds
    /// the target; its release applies the intent then.
    // shortcut: a new task a hold started isn't owed to `apply`, so leaving it before it is
    // named shows an empty New on return; count the hold there if that is seen.
    fn intend(&mut self, tab: Tab) {
        if self.lent.is_some() {
            return;
        }
        let open = task_intent::apply(tab, self.overview.open(), &mut self.runs, &mut self.browse);
        self.overview.show(open);
        self.overview.acknowledge = tab == Tab::Tasks;
        self.overview.named = false;
        self.overview.dirty = true;
        self.refresh();
    }

    /// Applies a run's `Focus` and says where a host shows it. A card's reply keeps the target.
    fn move_input(
        &mut self,
        current: Option<u64>,
        focus: (u64, RunId, ThreadId),
    ) -> Option<Landing> {
        if self.lent.is_some() || !policy::focus(&mut self.runs, current, focus) {
            return None;
        }
        let open = task_intent::reconcile(&self.runs, &mut self.browse);
        self.overview.show(open);
        self.overview.named = false;
        self.overview.dirty = true;
        self.refresh();
        Some(match open {
            Open::Task(_) => Landing::Task,
            Open::Overview | Open::New => Landing::Tab(Tab::Chat),
        })
    }

    /// Input was moved to a task no Tasks tab has shown yet.
    pub(super) fn moved_unseen(&self) -> bool {
        self.tasks.is_none() && self.lent.is_none() && matches!(self.runs.target(), Target::Task(_))
    }

    fn project(&mut self) {
        if !std::mem::take(&mut self.project) {
            return;
        }
        let answer = self.answer();
        let preview = RunPreview {
            answer,
            clearing: self.runs.unconfirmed_main_chat_clear(),
            shown: answer.and(self.runs.shown()),
        };
        let (threads, rows) = if self.on_task() {
            (&self.browse, &mut self.task_rows)
        } else {
            (&self.threads, &mut self.rows)
        };
        let runs = &self.runs;
        let handoff = rows.update(threads, preview, self.day_at, |event| MineFacts {
            asking: runs.asking(event),
        });
        self.handoff = handoff.or_else(|| {
            self.handoff.take().filter(|old| {
                rows.rows()
                    .iter()
                    .any(|(key, _)| old.keys.iter().any(|(_, stored)| stored == key))
            })
        });
    }

    fn disconnected(&mut self, surviving_pair: Option<&Session>) {
        let had_history = self.threads.open.is_some()
            || self.browse.open.is_some()
            || self.threads.settings.is_some()
            || !self.threads.events.is_empty()
            || self.runs.shown().is_some();
        let credit = self.runs.retire_preview();
        if credit != 0
            && let Some(pair) = surviving_pair
        {
            pair.grant(credit);
        }
        self.threads.disconnected();
        self.browse.disconnected();
        self.threads.select(None);
        self.threads.settings = None;
        self.phase = None;
        self.slow = None;
        self.handoff = None;
        self.retry_at = None;
        self.previews.disconnected();
        if had_history {
            self.refresh();
            self.retired_at = self.version;
            self.forget();
            self.project();
        }
    }

    fn leave_tasks(&mut self) {
        self.tasks = None;
        // A turn still out is not the next visit's to reveal.
        self.overview.left();
        // The intent outlives the visit, so an open task's history waits for the return.
        self.browse.pause();
        self.intend(Tab::Chat);
    }
}

impl Chat {
    pub(super) fn moved_unseen(&self) -> bool {
        self.0.borrow().moved_unseen()
    }

    /// The task whose open rename editor Esc reaches: only while the Tasks visit is the one
    /// showing, since a hidden editor is not a layer of the press.
    pub(super) fn renaming(&self) -> Option<ThreadId> {
        let m = self.0.borrow();
        m.tasks.is_some().then(|| m.overview.renaming())?
    }

    /// Takes that editor, for Esc's cancel of it.
    pub(super) fn rename_cancelled(&mut self) -> Option<ThreadId> {
        self.0.borrow_mut().overview.rename_cancelled()
    }

    pub(crate) fn new(day_at: fn(i64) -> Day) -> Self {
        let (browse, mut threads) = Threads::task_pair();
        threads.show();
        Self(Rc::new(RefCell::new(Model {
            threads,
            browse,
            tasks: None,
            drawing: None,
            expanded: None,
            runs: Runs::for_chat_history(),
            phase: None,
            slow: None,
            day_at,
            rows: ChatRows::default(),
            task_rows: ChatRows::default(),
            handoff: None,
            visit: None,
            wants: (None, Wants::Nothing),
            version: 0,
            sent: 0,
            retired_at: 0,
            forgotten: 0,
            project: true,
            changed: false,
            requests: false,
            retry_at: None,
            pace_at: None,
            thinking: (None, false),
            choice_at: None,
            screen_asked: 0,
            published: None,
            compose: compose::Compose::default(),
            overview: tasks::Pump::default(),
            models: Vec::new(),
            connected: Connected::Something,
            issues: issues::Issues::default(),
            lent: None,
            tab: None,
            previews: preview::Previews::default(),
            retiring: preview::Retirement::default(),
        })))
    }

    /// Kumo's note `event` that the user's turn stopped a task: named while a row lists the
    /// task, and waiting while Kumo's current row still has the stopped run as its latest.
    pub(crate) fn stopped_row(&self, event: EventId, strings: &Strings) -> StoppedRow {
        let m = self.0.borrow();
        let Some((task, run)) = m.stopped_task(event) else {
            return StoppedRow::default();
        };
        let title = m.task_rows(task).next().map(|row| row.title.as_str());
        let (line, label) = match title.filter(|title| !title.is_empty()) {
            Some(title) => (
                strings.with_task(Text::ChatTaskStopped, title),
                strings.with_task(Text::ChatTaskStoppedCarryOn, title),
            ),
            None => (
                strings.get(Text::ChatTaskStoppedUnnamed),
                strings.get(Text::TaskCarryOn),
            ),
        };
        let waiting = m.waiting(task, run);
        // A refusal goes with the Carry on that it refused.
        let refused = waiting
            .then(|| m.carried(canned::Issuer::Note(event)))
            .flatten();
        StoppedRow {
            line,
            label,
            waiting,
            refused: refused.map(|text| strings.get(text)),
        }
    }

    /// What `event`'s repeat was last held back to ask: its line, and the model it names.
    pub(crate) fn repeat_line(
        &self,
        event: EventId,
        strings: &Strings,
    ) -> Option<(String, ScreenRecipient)> {
        let m = self.0.borrow();
        let asked = (m.compose.repeat_line.as_ref()).filter(|asked| asked.event == event)?;
        let line = match (asked.how, m.member().0.fell_back(event)) {
            (RepeatHow::TryAgain, false) => Text::ChatTryAgainWrittenForLocal,
            (RepeatHow::AskAgain, false) => Text::ChatAskAgainWrittenForLocal,
            (RepeatHow::TryAgain, true) => Text::ChatTryAgainFellBack,
            (RepeatHow::AskAgain, true) => Text::ChatAskAgainFellBack,
        };
        Some((strings.with_model(line, &asked.model), asked.to.clone()))
    }

    /// Test fixture: what `key`'s answer shows for `url`, as if the brain had answered.
    #[cfg(test)]
    pub(crate) fn fixture_preview(&self, key: RowKey, url: &str, shown: preview::PreviewShown) {
        let mut m = self.0.borrow_mut();
        let reading = m.reading();
        let key = m.owner_key(key);
        m.previews.fixture(reading, key, url, shown);
        m.refresh();
    }

    /// The previews `key`'s answer shows, by URL.
    pub(crate) fn previews(&self, key: RowKey) -> Vec<(String, PreviewShown)> {
        self.0.borrow().preview_of(key)
    }

    /// The catalogs changed: model-change lines name what they now offer.
    pub(crate) fn set_models<'a>(
        &self,
        models: impl Iterator<Item = (ConnectionKind, &'a ModelInfo)>,
    ) {
        let mut m = self.0.borrow_mut();
        m.models = models
            .map(|(connection, model)| (connection, model.clone()))
            .collect();
        m.refresh();
    }

    /// Whether anything connected could answer, for the card above the box.
    pub(crate) fn set_connected(&self, connected: Connected) {
        let mut m = self.0.borrow_mut();
        if m.connected != connected {
            m.connected = connected;
            m.refresh();
        }
    }

    /// The card above the box, from the shown conversation's page and whether anything could
    /// answer.
    pub(crate) fn card(&self) -> Option<Card> {
        let m = self.0.borrow();
        kumochi_shell_core::threads::chat::card(
            m.member().0,
            CardFacts {
                connected: m.connected,
                live: m.answer().is_some(),
                picks: !m.on_task(),
            },
        )
    }

    fn offers_model_picker(&self) -> bool {
        self.0.borrow().member().0.events.iter().any(|event| {
            matches!(
                event.kind,
                PageEventKind::ConnectionFailed { failure, .. }
                    | PageEventKind::FailedLocal { failure: Some(failure) }
                    | PageEventKind::Repeated { failure: Some(failure), .. }
                    if cause_fix(failure.cause) == Some(Text::ChatPickAnotherModel)
            )
        })
    }

    pub(crate) fn models<T>(&self, f: impl FnOnce(&[(ConnectionKind, ModelInfo)]) -> T) -> T {
        f(&self.0.borrow().models)
    }

    pub(crate) fn read<T>(&self, f: impl FnOnce(&Threads, &ChatRows, Option<&Shown>) -> T) -> T {
        if self.0.borrow().project {
            self.0.borrow_mut().project();
        }
        let model = self.0.borrow();
        let (threads, rows) = model.member();
        let shown = model
            .runs
            .shown()
            .filter(|s| threads.online() && s.thread.is_some() && s.thread == threads.open);
        f(threads, rows, shown)
    }

    pub(crate) fn day(&self, ms: i64) -> Day {
        (self.0.borrow().day_at)(ms)
    }

    pub(crate) fn version(&self) -> u64 {
        self.0.borrow().version
    }

    pub(crate) fn sent(&self) -> u64 {
        self.0.borrow().sent
    }

    /// Which stretch of a conversation this is: another thread or connection is a new one, and so is
    /// the same thread after a clear or an erase.
    pub(crate) fn stretch(&self) -> Stretch {
        let model = self.0.borrow();
        (model.forgotten, model.reading().map(|(_, thread)| thread))
    }

    /// The answer `key`'s row is part of, whichever of its rows or forms that is.
    pub(crate) fn answer_of(&self, key: RowKey) -> RowKey {
        self.0.borrow().owner_key(key)
    }

    pub(crate) fn reading_life(&self) -> Option<(u64, ThreadId)> {
        self.0.borrow().reading()
    }

    /// Borrows the history preview without projecting the list or copying the body.
    pub(crate) fn answer_text<T>(
        &self,
        (epoch, thread): (u64, ThreadId),
        run: RunId,
        read: impl FnOnce(Option<&Shown>) -> T,
    ) -> T {
        let model = self.0.borrow();
        let (threads, _) = model.member();
        read(model.runs.shown().filter(|shown| {
            model.retired_at == epoch
                && threads.online()
                && threads.open == Some(thread)
                && shown.thread == Some(thread)
                && shown.run == run
        }))
    }

    pub(crate) fn writing(&self) -> bool {
        let model = self.0.borrow();
        model
            .answer()
            .is_some_and(|a| a.answer == Answer::Writing && Some(a.thread) == model.member().0.open)
    }

    /// Whether the conversation's newest turn still waits for the model on this computer, past the
    /// brain's `SLOW`.
    pub(crate) fn slow(&self) -> bool {
        let model = self.0.borrow();
        model.answer().is_none()
            && model.phase.is_some_and(|live| {
                live.answer == Answer::Writing
                    && !model.runs.main_run_cleared(live.run, live.thread)
                    && model.member().0.open == Some(live.thread)
                    && model.slow == Some(live.run)
            })
    }

    pub(crate) fn handoff(&self) -> Option<AnswerHandoff> {
        self.read(|_, _, _| self.0.borrow().handoff.clone())
    }

    pub(super) fn runs(&self) -> Ref<'_, Runs> {
        Ref::map(self.0.borrow(), |m| &m.runs)
    }

    /// A loan changes input routing without changing the visible conversation.
    pub(super) fn screen_runs(&self) -> Option<Ref<'_, Runs>> {
        Ref::filter_map(self.0.borrow(), |m| m.lent.is_none().then_some(&m.runs)).ok()
    }

    pub(super) fn screen_request_target<'a>(&self, settings: &'a Settings) -> ScreenTarget<'a> {
        self.0.borrow().screen_request_target(settings)
    }

    /// Says once in the conversation shown when the default model starts or stops taking a hold's
    /// picture; `target` is what a hold runs on, unsettled while none can show the screen. A chat's
    /// own model has no say: moving between chats isn't a change of the default.
    pub(super) fn default_sees(&self, target: ScreenTarget<'_>, default: Option<&ModelName>) {
        let mut m = self.0.borrow_mut();
        let m = &mut *m;
        let now = match (target, m.runs.screen_notice(target)) {
            (ScreenTarget::Model { own: true, .. }, _) => None,
            (_, ScreenNotice::On(model)) => Some((Text::ScreenNoteCan, model)),
            (_, ScreenNotice::ModelCantSee(model)) => Some((Text::ScreenNoteCant, model)),
            _ => None,
        };
        let thread = m.runs.thread();
        // Both hear it, so neither later takes an answer the other had for a change.
        let kumo = m.threads.screen_default(thread, now, default);
        if m.browse.screen_default(thread, now, default) || kumo {
            m.refresh();
        }
    }

    /// The working task a hold stops once its words are sent, by name; empty when unnamed.
    pub(super) fn hold_stops(&self) -> Option<String> {
        let m = self.0.borrow();
        let working = m
            .runs
            .hold_replacement()
            .filter(|working| m.runs.hold_warning() == Some(*working))?;
        Some(m.working_name(working).unwrap_or_default().to_owned())
    }

    pub(super) fn runs_mut(&self) -> RefMut<'_, Runs> {
        RefMut::map(self.0.borrow_mut(), |m| &mut m.runs)
    }

    pub(super) fn peek_thread(&self) -> Option<ThreadId> {
        let m = self.0.borrow();
        if m.lent.is_some() {
            m.member().0.open
        } else {
            m.runs.thread()
        }
    }

    pub(super) fn settings(&self, view: &SettingsView, pair: &Session) {
        let mut m = self.0.borrow_mut();
        if m.threads
            .settings
            .as_ref()
            .is_some_and(|old| old.main_thread != view.main_thread)
        {
            m.disconnected(Some(pair));
            m.threads.connected();
            m.browse.connected();
        }
        m.runs.settings(view.main_thread);
        m.threads.follow(Some(view.main_thread));
        m.threads.set_settings(view.clone());
        m.refresh();
    }

    pub(super) fn veto(&self, veto: Veto) {
        self.0.borrow_mut().veto(veto);
    }

    /// A press waiting for its pair never resumes: a box's or a card's, whichever slot.
    pub(super) fn withdraw(&self) {
        self.0.borrow_mut().compose.boxes.custody.withdraw();
    }

    pub(crate) fn take_change(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().changed)
    }

    pub(crate) fn disconnected(&self) {
        let mut m = self.0.borrow_mut();
        m.runs.disconnected();
        m.disconnected(None);
    }

    fn input(&self, visit: Visit, input: &Input) {
        let mut m = self.0.borrow_mut();
        match input {
            Input::Leave => {
                if m.visit.as_ref() == Some(&visit) {
                    m.visit = None;
                }
                return;
            }
            Input::Enter => {
                m.visit = Some(visit);
                m.wants = (None, Wants::Fitting);
            }
            _ if m.visit.as_ref() != Some(&visit) => return,
            Input::Heading(edge) => {
                m.wants = (m.reading(), Wants::Toward(*edge));
                return;
            }
            // The one place a page of history is asked for: a look at the current rows.
            Input::Scrolled(mapping, reading, at) | Input::Nearing(mapping, reading, at) => {
                m.project();
                // Another conversation in the same visit is opened, not headed for.
                if m.wants.0 != m.reading() {
                    m.wants = (m.reading(), Wants::Fitting);
                }
                let (threads, rows) = m.member();
                if *mapping != rows.mapping() {
                    return;
                }
                let more = Edges {
                    older: threads.before.is_some(),
                    newer: threads.has_newer_events(),
                };
                let (more, mut wants) = ((!threads.reading()).then_some(more), m.wants.1);
                let admitted = wants.look(*at, more, |edge| {
                    let edge = edge.unwrap_or(HistoryEdge::Inside);
                    m.conversation().chat_scrolled(*reading, edge)
                });
                m.wants.1 = wants;
                if !admitted {
                    return;
                }
            }
            // A jump to the newest is owed what an opened list is: a page only if it fits.
            Input::Latest => {
                m.conversation().latest_chat();
                m.wants = (None, Wants::Fitting);
            }
            Input::Retry => m.conversation().retry_chat_history(),
            Input::Repeat(..)
            | Input::CarryOn(_)
            | Input::ShowDrawing(_)
            | Input::HideDrawing(_)
            | Input::LoadPreview { .. }
            | Input::PickModel
            | Input::IssueDismiss(_)
            | Input::IssueCheckAgain(_)
            | Input::IssueReview(_)
            | Input::IssueCancelReview(_)
            | Input::IssueFile(_)
            | Input::IssueCancel(_) => return,
        }
        m.refresh();
    }

    /// Returns when a typed search is due to be read.
    fn tasks_input(&self, visit: Visit, input: TasksInput, now: Instant) -> Option<Instant> {
        let mut m = self.0.borrow_mut();
        let mut due = None;
        match input {
            TasksInput::Enter(words) => {
                m.tasks = Some(visit);
                // Enter carries the field's words: read them now, dropping a search still waiting
                // from typing, so the list read below is this one and not the one it replaces.
                m.overview.search_at = None;
                m.browse.search(&words);
                m.browse.show();
                m.requests = true;
                m.overview.entered();
                m.intend(Tab::Tasks);
            }
            _ if m.tasks.as_ref() != Some(&visit) => return None,
            TasksInput::Leave => m.leave_tasks(),
            TasksInput::Search(words) => due = Some(m.overview.search_later(words, now)),
            TasksInput::Sleeping(sleeping) => m.overview.sleeping = sleeping,
            // Browse turns only the page this was offered on, and none while a read is out; none
            // either while typed words wait, since that page is going.
            TasksInput::Page(pager, turn) => {
                if m.overview.search_at.is_some()
                    || m.browse.turn_tasks(pager.paging, turn).is_none()
                {
                    return None;
                }
                m.requests = true;
            }
            // The reader's turn: the page that lands is revealed from the edge it continued.
            TasksInput::Scrolled(pager, turn) => {
                if m.overview.search_at.is_some() {
                    return None;
                }
                let seek = m.browse.turn_tasks(pager.paging, turn)?;
                m.overview.turning(turn, pager.paging, seek, pager.open);
                m.requests = true;
            }
            TasksInput::Open(open) => {
                m.overview.show(open);
                m.intend(Tab::Tasks);
            }
            // The Shell answers these, since they send on the pair.
            TasksInput::Card(..)
            | TasksInput::Delete(_)
            | TasksInput::Rename { .. }
            | TasksInput::RenameStarted { .. }
            | TasksInput::RenameEnded { .. }
            | TasksInput::CarryOn
            | TasksInput::DetailEntered { .. } => {
                return None;
            }
        }
        m.overview.dirty = true;
        due
    }

    /// The brain cleared Kumo's chat: both history views drop it and read it again, and its
    /// previews are retired.
    pub(super) fn main_cleared(&self, main: ThreadId) {
        let mut m = self.0.borrow_mut();
        m.veto(Veto::ClearMain);
        m.threads
            .invalidate_main_history(main, MainHistoryInvalidation::CommittedClear);
        m.browse
            .invalidate_main_history(main, MainHistoryInvalidation::CommittedClear);
        m.refresh();
        let cancels = m.previews.clear();
        m.retiring.waiting.extend(cancels);
        m.forget();
    }

    /// Something the overview reads may have changed.
    pub(super) fn tasks_changed(&self) {
        self.0.borrow_mut().overview.dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn fixture_input(&self, input: &Input) {
        let visit = self.0.borrow().visit.clone();
        if let Some(visit) =
            visit.or_else(|| matches!(input, Input::Enter).then(|| Visit::new(Host::Panel(1))))
        {
            self.input(visit, input);
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_update(&self, f: impl FnOnce(&mut Threads, &mut Runs)) {
        let mut m = self.0.borrow_mut();
        let Model { threads, runs, .. } = &mut *m;
        f(threads, runs);
        m.phase = runs.shown().and_then(|s| {
            Some(LiveAnswer {
                thread: s.thread?,
                run: s.run,
                created_ms: 0,
                answer: if s.done {
                    Answer::Done
                } else {
                    Answer::Writing
                },
            })
        });
        m.refresh();
    }

    /// What a typed or spoken message that went does to the open conversation.
    #[cfg(test)]
    pub(crate) fn fixture_sent(&self, thread: ThreadId) {
        self.0.borrow_mut().follow_sent(Some(thread));
    }

    /// Replaces Browse's rows as a reply would, without marking the overview changed.
    #[cfg(test)]
    pub(crate) fn fixture_list(&self, rows: Vec<kumochi_protocol::message::ThreadRow>) {
        let mut m = self.0.borrow_mut();
        m.browse.rows = rows;
        m.browse.listed = true;
    }

    /// Shows `thread`'s conversation with `events` read, as opening it from Tasks does.
    #[cfg(test)]
    pub(crate) fn fixture_task(
        &self,
        thread: ThreadId,
        events: Vec<kumochi_protocol::message::PageEvent>,
    ) {
        let mut m = self.0.borrow_mut();
        m.browse.open = Some(thread);
        m.browse.events = events;
    }

    #[cfg(test)]
    pub(crate) fn box_pane_for_tests(&self) -> kumochi_shell_core::custody::Pane {
        self.0.borrow().compose.boxes.custody.pane()
    }

    /// Leaves `words` in `slot`'s draft, as a box that typed them and closed does.
    #[cfg(test)]
    pub(crate) fn park_for_tests(&self, slot: kumochi_shell_core::custody::SlotKey, words: &str) {
        use kumochi_shell_core::custody::{Answer, EditorId, Entered, Field, Host, Shown, Source};
        let mut m = self.0.borrow_mut();
        let custody = &mut m.compose.boxes.custody;
        let shows = match slot {
            kumochi_shell_core::custody::SlotKey::Kumo => Shown::Chat,
            slot => Shown::Detail(slot),
        };
        let _ = custody.intent(shows);
        let (editor, pane) = (EditorId(u64::MAX), custody.pane());
        let Entered::Took { write, .. } = custody.enter(editor, Host(0), Field::Box, slot, pane)
        else {
            panic!("an idle slot takes a box");
        };
        let at = Source {
            editor,
            basis: write.generation,
            edits: 0,
        };
        assert_eq!(custody.answered(write.id, Answer::Applied(at)), None);
        assert_eq!(custody.leave(Source { edits: 1, ..at }, words.into()), None);
        let projected = m.box_shown();
        let _ = m.compose.boxes.custody.intent(projected);
    }

    #[cfg(test)]
    pub(crate) fn screen_checked_for_tests(&self) -> bool {
        self.0.borrow().compose.screen.is_some()
    }

    /// Ticks the screen check as `check`, or unticks it, whatever is offered.
    #[cfg(test)]
    pub(crate) fn check_screen_for_tests(
        &self,
        check: Option<kumochi_shell_core::presence::typing::ScreenCheck>,
    ) {
        self.0.borrow_mut().compose.screen = check;
    }

    #[cfg(test)]
    pub(crate) fn listed_for_tests(&self) -> Vec<ThreadId> {
        self.0
            .borrow()
            .browse
            .rows
            .iter()
            .map(|row| row.id)
            .collect()
    }

    /// `run` of `thread` waits for the model on this computer, past the brain's `SLOW`.
    #[cfg(test)]
    pub(crate) fn fixture_slow(&self, thread: ThreadId, run: RunId) {
        let mut m = self.0.borrow_mut();
        m.phase = Some(LiveAnswer {
            thread,
            run,
            created_ms: 0,
            answer: Answer::Writing,
        });
        m.slow = Some(run);
        m.refresh();
    }

    /// Ends the live answer as the brain's terminal phase would.
    #[cfg(test)]
    pub(crate) fn fixture_ended(&self, answer: Answer) {
        let mut m = self.0.borrow_mut();
        if let Some(live) = &mut m.phase {
            live.answer = answer;
        }
        m.refresh();
    }
}

#[cfg(test)]
impl Default for Chat {
    fn default() -> Self {
        Self::new(|ms| Day(ms.div_euclid(86_400_000)))
    }
}

pub(super) fn takes(message: &DataToShell) -> bool {
    matches!(
        message,
        DataToShell::AssistantText { .. }
            | DataToShell::Work { .. }
            | DataToShell::RunEnd { .. }
            | DataToShell::ReplyMood { .. }
            | DataToShell::ReplySpeech { .. }
            | DataToShell::ReplySegment { .. }
            | DataToShell::ReplyUnsegmented { .. }
            | DataToShell::ReplyWritten { .. }
            | DataToShell::ThreadList { .. }
            | DataToShell::TaskPage { .. }
            | DataToShell::Page { .. }
            | DataToShell::PageFailed { .. }
            | DataToShell::IssueCardRead { .. }
            | DataToShell::IssueCardsDone { .. }
            | DataToShell::IssueReview { .. }
            | DataToShell::EventsChanged { .. }
            | DataToShell::ScenePreview { .. }
    )
}

impl Shell {
    /// Ends a fenced answer, shows the reply as far as playback has reached and asks to be woken at
    /// the run's pacing deadline. The output owner's changes wake the pump with a `Tick`.
    fn settle_answer(&mut self, now: Instant) {
        let level = self.session.as_ref().and_then(Session::frontier);
        let mut m = self.chat.0.borrow_mut();
        if let Some(level) = level {
            m.runs.frontier(level, now);
        }
        m.runs.pace(now);
        if let Some(mut live) = m.phase
            && live.answer == Answer::Writing
            && m.runs.output_fenced(live.run)
        {
            live.answer = Answer::Stopped;
            m.phase = Some(live);
            m.refresh();
        }
        let current = m.runs.shown().map(paced);
        let published = std::mem::replace(&mut m.published, current);
        if current.map(|paced| paced.rows) != published.map(|paced| paced.rows) {
            m.refresh();
        } else if current != published {
            m.changed |= m.visit.is_some();
        }
        let at = m.runs.pace_deadline();
        if std::mem::replace(&mut m.pace_at, at) != at
            && let Some(at) = at
        {
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
        let thinking = (m.runs.moving_chat(), m.runs.wordless());
        let moved = std::mem::replace(&mut m.thinking, thinking) != thinking;
        drop(m);
        // Playback, the deadline or a stop can end Thinking with no link event to tell Kumo.
        if moved {
            self.tell_kumo(now);
        }
    }

    /// Lets the histories name the stored steps whose drawing is on screen now.
    fn follow_drawn(&mut self) {
        let Scenes::Drawn(drawings) = &self.scenes else {
            return;
        };
        let drawn = drawings.presenter().on_screen();
        let mut m = self.chat.0.borrow_mut();
        let followed = [m.threads.follow_drawn(drawn), m.browse.follow_drawn(drawn)];
        if followed.contains(&true) {
            m.version = m.version.wrapping_add(1);
            m.project = true;
            m.changed |= m.visit.is_some();
        }
    }

    fn admits_chat(&self, host: Host) -> bool {
        !self.quit
            && !self.inert()
            && !matches!(self.page, Page::Welcome(_))
            && match host {
                Host::Panel(opening) => self
                    .panel()
                    .is_some_and(|p| p.activated && p.opening.id() == opening),
                Host::Window(generation) => self.window_admitted(generation),
            }
    }

    pub(super) fn chat_input(&mut self, visit: Visit, input: Input) {
        if self.issue_input(&visit, &input) {
            return;
        }
        if matches!(input, Input::Leave) {
            // Leaving the view retires its previews, fetches included.
            let cancels = self.chat.0.borrow_mut().previews.leave(visit.id());
            self.chat.0.borrow_mut().retiring.waiting.extend(cancels);
            self.send_preview_cancels();
        }
        if let Input::Repeat(event, how, under) = input {
            self.repeat(visit, event, how, under.as_ref());
        } else if let Input::CarryOn(event) = input {
            self.carry_on_from_chat(&visit, event);
        } else if let Input::ShowDrawing(scene) = input {
            self.show_drawing(&visit, scene);
        } else if let Input::HideDrawing(ask) = input {
            self.hide_drawing(Some((&visit, ask)));
        } else if let Input::PickModel = input {
            if self.chat.card() == Some(Card::PlanUsedUp { pick: true })
                || self.chat.offers_model_picker()
            {
                let pick = compose::Input::Pick(pick::PickInput::Open);
                self.compose(&visit, pick, Instant::now());
            }
        } else if let Input::LoadPreview { key, url } = input {
            self.load_preview(&visit, key, url);
        } else if matches!(input, Input::Leave) || self.admits_chat(visit.host()) {
            self.chat.input(visit, &input);
        }
    }

    /// Runs `edit` on the chat's model, then finishes a hold the edit's selection newly owed a
    /// cancel for: Voice ends and its one cancel is drained before the event can send.
    fn retarget<T>(&mut self, edit: impl FnOnce(&mut Model) -> T) -> T {
        let (result, owed) = {
            let mut model = self.chat.0.borrow_mut();
            let before = model.runs.pending_hold_cancel();
            let result = edit(&mut model);
            (
                result,
                match (before, model.runs.pending_hold_cancel()) {
                    (None, Some(gesture)) => Some(gesture),
                    _ => None,
                },
            )
        };
        if let Some(gesture) = owed {
            self.retire_selected_hold(gesture);
        }
        result
    }

    /// A run asked to move input, as the person asked it: input moves, and the host that is open
    /// shows where, only while the runs agree. With none open, the next opening lands there.
    pub(super) fn move_input(&mut self, focus: (u64, RunId, ThreadId)) {
        let current = self.session.as_ref().map(Session::generation);
        if let Some(landing) = self.retarget(|m| m.move_input(current, focus)) {
            self.owed.push(Owed::Next(Next::Land(landing)));
        }
    }

    /// `host` shows `tab`. A change there outdates what was asked before it, and a tab other than
    /// Tasks addresses Kumo, also when input was moved to a task with no host open.
    pub(super) fn tab_shown(&mut self, host: Host, tab: Tab) {
        if !self.admits_chat(host) {
            return;
        }
        self.retarget(|m| {
            let before = m.tab.replace((host, tab));
            if before.is_some_and(|(was, from)| was == host && from != tab) {
                m.runs.tab_changed();
            }
            if tab != Tab::Tasks && m.moved_unseen() {
                m.intend(tab);
            }
        });
    }

    /// Finishes a hold a selection newly owed a cancel for, before anything else runs.
    fn retire_new(&mut self, before: Option<GestureId>) {
        let after = self.chat.0.borrow().runs.pending_hold_cancel();
        if let (None, Some(gesture)) = (before, after) {
            self.retire_selected_hold(gesture);
        }
    }

    /// Lends input's target to `thread` for a card's reply or a Carry on, finishing the hold that
    /// switch retired before anything sends. False, changing nothing, when another loan holds it,
    /// `thread` is already the target, or the selection is refused; also false when the pair
    /// closed while that hold retired.
    fn lend_task(&mut self, thread: ThreadId, session: &Session) -> bool {
        if !session.open() {
            return false;
        }
        let lent = self.retarget(|m| {
            if m.lent.is_some()
                || m.runs.target() == Target::Task(thread)
                || !m.runs.select_thread(Some(thread))
            {
                return false;
            }
            m.lent = Some(thread);
            true
        });
        lent && self
            .session
            .as_ref()
            .is_some_and(|current| current.generation() == session.generation() && current.open())
    }

    pub(super) fn tasks_input(&mut self, visit: Visit, input: TasksInput, now: Instant) {
        // A card's field is a custody editor: its leave and write answers count whatever the
        // host, as the box's do, and `box_input` admits the rest itself.
        if let TasksInput::Card(thread, input) = input {
            return self.box_input(&visit, input, boxed::Route::Card(thread), now);
        }
        if !matches!(input, TasksInput::Leave) && !self.admits_chat(visit.host()) {
            return;
        }
        match input {
            TasksInput::Card(..) => {}
            TasksInput::Delete(thread) => self.task_delete(&visit, thread, now),
            TasksInput::Rename { thread, title } => self.task_rename(&visit, thread, &title),
            TasksInput::RenameStarted { thread } => {
                let mut m = self.chat.0.borrow_mut();
                if m.tasks.as_ref() == Some(&visit) {
                    m.overview.rename_started(thread);
                }
            }
            TasksInput::RenameEnded { thread } => {
                self.chat.0.borrow_mut().overview.rename_ended(thread);
            }
            TasksInput::DetailEntered { composer, pane } => {
                self.detail_entered(&visit, &composer, pane);
            }
            TasksInput::CarryOn => {
                if self.chat.0.borrow().tasks.as_ref() == Some(&visit) {
                    self.carry_on();
                }
            }
            input => {
                let before = self.chat.0.borrow().runs.pending_hold_cancel();
                let at = self.chat.tasks_input(visit, input, now);
                self.retire_new(before);
                if let Some(at) = at {
                    self.owed.push(Owed::Next(Next::Wake(at)));
                }
            }
        }
    }

    pub(super) fn chat_settle(&mut self, now: Instant) {
        self.send_preview_cancels();
        self.follow_drawn();
        self.settle_answer(now);
        // A host lost this turn moves the target first, so custody follows where input is now.
        let hosts = {
            let m = self.chat.0.borrow();
            [&m.visit, &m.tasks].map(|visit| visit.as_ref().map(Visit::host))
        };
        let [chat, tasks] = hosts.map(|host| host.map(|host| self.admits_chat(host)));
        {
            let mut model = self.chat.0.borrow_mut();
            if chat == Some(false)
                && let Some(visit) = model.visit.take()
            {
                let cancels = model.previews.leave(visit.id());
                model.retiring.waiting.extend(cancels);
            }
        }
        if tasks == Some(false) {
            self.retarget(Model::leave_tasks);
        }
        // Taken down after the host checks, the host follows at once rather than at the next event.
        if self.follow_preview() {
            self.owed.push(Owed::Next(Next::Wake(now)));
        }
        self.send_preview_cancels();
        self.settle_compose_input();
        self.follow_task_intent(now);
        self.compose_settle(now);
        self.tasks_settle(now);
        self.issues_settle();
        // Last, once every retarget above has moved the selection: the request is scheduled
        // from the target as it now stands, not the one the settle opened on.
        self.model_settle(now);
        let mut model = self.chat.0.borrow_mut();
        let chat = chat == Some(true) && model.threads.open.is_some();
        let tasks = tasks == Some(true);
        let Some(session) = self.session.as_ref().filter(|s| s.open()) else {
            return;
        };
        if !(chat || tasks) || model.retry_at.is_some_and(|at| now < at) || !model.requests {
            return;
        }
        model.retry_at = None;
        let m = &mut *model;
        let mut sent = PageSend::Queued;
        if chat {
            sent = self.link.try_send_pages(session, &mut m.threads);
        }
        if tasks && sent == PageSend::Queued {
            sent = self.link.try_send_pages(session, &mut m.browse);
        }
        match sent {
            PageSend::Queued => m.requests = false,
            PageSend::Busy => {
                let at = now + Duration::from_millis(16);
                m.retry_at = Some(at);
                self.owed.push(Owed::Next(Next::Wake(at)));
            }
            PageSend::Refused => {
                drop(model);
                if let Some(end) = self.end_session() {
                    self.owed.push(Owed::Act(end));
                }
            }
        }
    }

    /// Follows `event` into the chat; a run state returns what the runs applied.
    #[expect(clippy::too_many_lines, reason = "one arm per link event")]
    pub(super) fn chat_heard(&mut self, event: &LinkEvent) -> Option<Applied> {
        self.model_heard(event);
        if matches!(event, LinkEvent::Connected(_) | LinkEvent::State(_)) {
            self.issue_heard(event);
        }
        let mut m = self.chat.0.borrow_mut();
        let mut ran = None;
        match event {
            LinkEvent::Connected(session) if session.open() => {
                if m.threads.online() {
                    m.disconnected(None);
                }
                // A new connection never answers the old one's requests: their cancels are moot.
                m.retiring = preview::Retirement::default();
                m.threads.connected();
                m.browse.connected();
            }
            LinkEvent::State(_) | LinkEvent::Connected(_) => {
                m.disconnected(None);
                return None;
            }
            LinkEvent::ProfileErase { generation, .. } if m.runs.maintenance_connection() => {
                if let Some(pair) = self
                    .session
                    .as_ref()
                    .filter(|s| s.generation() == *generation)
                {
                    m.disconnected(Some(pair));
                }
                return None;
            }
            _ if m.runs.maintenance_connection() => return None,
            // Read while its pair is held, open or not: the turn is stored whatever closed since.
            &LinkEvent::TurnKept {
                generation,
                run,
                kept,
            } => {
                if self.holds_pair(generation) {
                    let pair = generation;
                    let heard = if kept {
                        m.runs.turn_kept(run);
                        Heard::Kept { pair, run }
                    } else {
                        m.runs.turn_unkept(run);
                        Heard::Unkept { pair, run }
                    };
                    m.box_heard(Some(heard), None);
                }
                return None;
            }
            _ if self.session.as_ref().is_none_or(|s| !s.open()) => return None,
            LinkEvent::ActionState { .. }
            | LinkEvent::IssueRefused { .. }
            | LinkEvent::IssueUnavailable { .. } => {
                drop(m);
                self.issue_heard(event);
                return None;
            }
            LinkEvent::ThreadsChanged => {
                m.threads.changed();
                m.browse.changed();
            }
            LinkEvent::MovedToLocal { run, model, .. } => {
                m.runs.moved_to_local(*run, model.clone());
            }
            &LinkEvent::LocalSlow { run, .. } => m.slow = Some(run),
            LinkEvent::LinkPreview {
                generation,
                request,
                result,
            } => {
                self.session
                    .as_ref()
                    .filter(|s| s.generation() == *generation)?;
                let reading = m.reading();
                m.previews.settle(reading, *request, result.clone());
            }
            &LinkEvent::RunState {
                generation,
                run,
                thread,
                phase,
                ref error,
                origin,
            } => {
                let session = self
                    .session
                    .as_ref()
                    .filter(|s| s.generation() == generation)?;
                let (mut applied, _) =
                    m.runs
                        .apply_run_state(run, thread, phase, error.clone(), origin);
                if applied.credit != 0 {
                    session.grant(applied.credit);
                }
                // Every turn sent here is claimed, so custody brings an unkept one's words home.
                drop(applied.restore.take());
                if policy::settles(&m.runs, run, phase, &applied) {
                    m.threads.settled(thread, run);
                    m.browse.settled(thread, run);
                }
                if applied.visible && m.phase.is_none_or(|a| a.run <= run) {
                    m.slow = m.slow.filter(|_| phase == Phase::Thinking);
                    let answer = match phase {
                        Phase::Done => Answer::Done,
                        Phase::Interrupted => Answer::Stopped,
                        Phase::Failed => Answer::BrokeOff,
                        _ => Answer::Writing,
                    };
                    let prior = m.phase.filter(|a| a.run == run);
                    if prior.is_none_or(|a| a.answer == Answer::Writing) {
                        m.phase = Some(LiveAnswer {
                            run,
                            thread,
                            answer,
                            created_ms: prior.map_or_else(now_ms, |a| a.created_ms),
                        });
                    }
                }
                m.threads.run_state(thread);
                m.browse.run_state(thread);
                ran = Some(applied);
            }
            _ => return None,
        }
        m.refresh();
        drop(m);
        self.send_preview_cancels();
        ran
    }

    pub(super) fn chat_data(&self, generation: u64, message: DataToShell, bytes: u32) {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|s| s.open() && s.generation() == generation)
        else {
            return;
        };
        let mut m = self.chat.0.borrow_mut();
        if m.runs.maintenance_connection() {
            session.grant(bytes);
            return;
        }
        let credit = match message {
            DataToShell::AssistantText { .. }
            | DataToShell::Work { .. }
            | DataToShell::RunEnd { .. }
            | DataToShell::ReplyMood { .. }
            | DataToShell::ReplySpeech { .. }
            | DataToShell::ReplySegment { .. }
            | DataToShell::ReplyUnsegmented { .. }
            | DataToShell::ReplyWritten { .. } => {
                let before = m.answer();
                let prefix = |s: &Shown| (s.text.len().min(s.pacing.revealed()), s.cut);
                let old_prefix = m.runs.shown().map(prefix);
                let old_rows = m.runs.shown().map(rows);
                let note = matches!(message, DataToShell::Work { .. });
                let credit = m.runs.apply_data(message, bytes);
                if before == m.answer() && old_rows == m.runs.shown().map(rows) {
                    m.changed |= m.visit.is_some()
                        && before.is_some_and(|a| Some(a.thread) == m.member().0.open)
                        && (note || old_prefix != m.runs.shown().map(prefix));
                } else {
                    m.refresh();
                }
                credit
            }
            DataToShell::EventsChanged { thread } => {
                m.threads.events_changed(thread);
                m.browse.events_changed(thread);
                m.runs.events_changed(thread);
                m.refresh();
                bytes
            }
            DataToShell::Page { request, .. }
            | DataToShell::ThreadList { request, .. }
            | DataToShell::PageFailed { request }
            | DataToShell::IssueCardRead { request, .. }
            | DataToShell::IssueCardsDone { request, .. }
            | DataToShell::ScenePreview { request, .. }
                if m.threads.owns_request(request) =>
            {
                let credit = m.threads.receive(message, bytes);
                m.refresh();
                credit
            }
            DataToShell::Page { request, .. }
            | DataToShell::ThreadList { request, .. }
            | DataToShell::TaskPage { request, .. }
            | DataToShell::PageFailed { request }
            | DataToShell::IssueCardRead { request, .. }
            | DataToShell::IssueCardsDone { request, .. }
            | DataToShell::ScenePreview { request, .. }
                if m.browse.owns_request(request) =>
            {
                m.requests = true;
                m.overview.dirty = true;
                let credit = m.browse.receive(message, bytes);
                if m.on_task() {
                    m.refresh();
                }
                credit
            }
            DataToShell::IssueReview { request, card } => {
                drop(m);
                self.issue_review_data(request, card);
                bytes
            }
            _ => bytes,
        };
        if credit != 0 {
            session.grant(credit);
        }
    }
}

/// The live reply's rows, how far it is revealed, and what its accessible name depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Paced {
    rows: (u32, Option<usize>),
    revealed: usize,
    /// The unspoken bits and the announced segment ends, so a skip-only change refreshes the
    /// name even when the visible text does not move.
    name: ([u64; SEGMENT_WORDS], usize),
}

fn paced(shown: &Shown) -> Paced {
    Paced {
        rows: rows(shown),
        revealed: shown.pacing.revealed(),
        name: shown.pacing.name_state(),
    }
}

/// What the turn's rows show: its work, and while paced, how many of its parts show text or the
/// cut caption, since a part's row appears only once one of them does.
fn rows(shown: &Shown) -> (u32, Option<usize>) {
    (
        shown.turn.rows(),
        shown.pacing.paced().then(|| {
            (0..=shown.turn.groups().len())
                .filter(|&part| {
                    let (text, cut) = shown.part(part);
                    cut || !text.is_empty()
                })
                .count()
        }),
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
#[path = "chat/tests.rs"]
mod tests;
