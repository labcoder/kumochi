//! The Tasks tab's half of the pump. The overview reads `Attention`, which the Shell owns, beside
//! Browse and `Runs`, so the pump projects it once per change and posts an owned copy.

use std::fmt;
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
use kumochi_protocol::message::{
    AppName, ControlToBrain, Deleted, Phase, RunId, TaskCounts, TaskRunOutcome, TaskSeek, ThreadId,
    ThreadOp, ThreadRow,
};
use kumochi_shell_core::custody::{EditorId, Offer, Pane, Source};
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::runs::{Target, TaskReplacement};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::{
    self, Group, Line, List, Open, Overview, Pending, Sleeping, Tally,
};
use kumochi_shell_core::threads::{Paging, Turn};

use super::super::{Next, Owed, Shell};
use super::Visit;

/// How long typing rests before a search is read.
pub(crate) const SEARCH_DELAY: Duration = Duration::from_millis(150);

/// How long Browse's list waits on a sent delete's answer before it is read again; the brain
/// refuses a delete its send lease holds by 15 s [guess].
pub(crate) const DELETE_HOLD: Duration = Duration::from_secs(20);

/// A card's one-task question: custody's offer to the press made at `source`, and the
/// replacement Send and stop it confirms.
pub(super) struct Question {
    visit: Visit,
    source: Source,
    offer: Offer,
    replacement: TaskReplacement,
}

/// What the card shows. The pump keeps the offer and matches answers by visit and editor.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CardQuestion {
    pub(crate) thread: ThreadId,
    pub(crate) working: Option<String>,
}

impl fmt::Debug for CardQuestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CardQuestion")
            .field("thread", &self.thread)
            .field("working_len", &self.working.as_ref().map(String::len))
            .finish()
    }
}

/// The page turns the tab offers, for the placement they were offered in: a press carries them
/// back, so it turns only the page they were offered on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pager {
    pub(crate) open: Open,
    pub(crate) paging: Paging,
    /// A read is queued or in flight, so every turn waits.
    pub(crate) loading: bool,
    /// The reader's turn this page was sent for, until its read lands or ends.
    pub(crate) turned: Option<Turned>,
}

/// A reader's turn as the view reads it: the page that lands is revealed from the edge it
/// continued, once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Turned {
    pub(crate) turn: Turn,
    /// Whether the turn's own read landed: the reveal waits for it, never for another page.
    pub(crate) landed: bool,
    /// The placement the turn was offered in, so only that list reveals it.
    pub(crate) open: Open,
}

/// The reader's turn whose read is out: what it turns, where it was offered, and the seek its
/// read takes.
#[derive(Clone, Copy)]
struct Sent {
    turn: Turn,
    offered: Paging,
    seek: TaskSeek,
    open: Open,
}

/// What the Tasks tab shows, as the pump last projected it. Its Debug prints no task's words.
#[derive(Clone, PartialEq)]
pub(crate) struct Cards {
    pub(crate) groups: Vec<(Group, Vec<Card>)>,
    /// The brain's counts: the tab's number and "Show sleeping"; none before they arrive.
    pub(crate) counts: Option<TaskCounts>,
    pub(crate) list: List,
    pub(crate) pager: Option<Box<Pager>>,
    /// The words the list was searched for, trimmed: what a no-match quotes while the field changes.
    pub(crate) searched: Option<String>,
    /// The search can't be sent, so no list comes.
    pub(crate) too_long: bool,
    pub(crate) sleeping: Sleeping,
    /// The sleeping tasks Sleeping hides: what "Show sleeping" brings in.
    pub(crate) hidden: u32,
    /// Every listed task by the group it shows in: the tiles and group headers.
    pub(crate) tally: Tally,
    /// When this was projected, in Unix milliseconds: the cards' times are read against it.
    pub(crate) shown_ms: i64,
    /// The overview, a new task, or the task the tab shows.
    pub(crate) open: Opened,
    /// The pump moved `open` between New and its task, named or refused back, so the box keeps
    /// its words.
    pub(crate) named: bool,
    /// Every delete slot is held, so Delete… waits.
    pub(crate) deletes_full: bool,
    /// The assistant's name, for the Delete… question's note.
    pub(crate) assistant: String,
    /// The Needs you card whose reply asks first because another task works, and that task.
    pub(crate) asking: Option<CardQuestion>,
    /// The pump's stamp for `open`, new each time it changes, so a detail entry names the pane
    /// it saw: Task A, the overview, then Task A again is another pane.
    pub(crate) pane: u64,
    /// Custody's projection a card's reply field enters its task's slot under.
    pub(crate) reply_pane: Option<Pane>,
}

impl Default for Cards {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            counts: None,
            list: List::Offline,
            pager: None,
            searched: None,
            too_long: false,
            sleeping: Sleeping::Hidden,
            hidden: 0,
            tally: Tally::default(),
            shown_ms: 0,
            open: Opened::Overview,
            named: false,
            deletes_full: false,
            assistant: DEFAULT_ASSISTANT_NAME.to_owned(),
            asking: None,
            pane: 0,
            reply_pane: None,
        }
    }
}

impl fmt::Debug for Cards {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let groups: Vec<_> = self.groups.iter().map(|(g, c)| (g, c.len())).collect();
        f.debug_struct("Cards")
            .field("groups", &groups)
            .field("counts", &self.counts)
            .field("list", &self.list)
            .field("pager", &self.pager)
            .field("searched_len", &self.searched.as_ref().map(String::len))
            .field("too_long", &self.too_long)
            .field("sleeping", &self.sleeping)
            .field("hidden", &self.hidden)
            .field("tally", &self.tally)
            .field("shown_ms", &self.shown_ms)
            .field("open", &self.open)
            .field("named", &self.named)
            .field("deletes_full", &self.deletes_full)
            .field("assistant_len", &self.assistant.len())
            .field("asking", &self.asking)
            .field("pane", &self.pane)
            .field("reply_pane", &self.reply_pane)
            .finish()
    }
}

impl Cards {
    /// `thread`'s delete as its card shows it.
    pub(crate) fn pending(&self, thread: ThreadId) -> Pending {
        self.groups
            .iter()
            .flat_map(|(_, cards)| cards)
            .find(|card| card.id == thread)
            .map_or(Pending::None, |card| card.pending)
    }

    /// Whether `thread` shows under Needs you, the one group whose cards answer in place.
    fn needs_you(&self, thread: ThreadId) -> bool {
        self.groups.iter().any(|(group, cards)| {
            *group == Group::NeedsYou && cards.iter().any(|card| card.id == thread)
        })
    }

    /// "Next": the first Needs you card other than the open task.
    pub(crate) fn next(&self) -> Option<&Card> {
        let open = self.open.task();
        self.groups
            .iter()
            .filter(|(group, _)| *group == Group::NeedsYou)
            .flat_map(|(_, cards)| cards)
            .find(|card| Some(card.id) != open)
    }
}

/// What the Tasks tab shows, as the pump last applied its intent. Its Debug prints no title.
#[derive(Clone, PartialEq)]
pub(crate) enum Opened {
    Overview,
    New,
    Task {
        id: ThreadId,
        /// Empty until Browse lists it, as for a task just named.
        title: String,
        /// The group its card shows under, while the overview shows it.
        group: Option<Group>,
        /// Its latest run was stopped, so it can carry on.
        stopped: Option<Stopped>,
        /// The app it was started from, boxed to keep the posted message small.
        app: Option<Box<AppName>>,
    },
}

/// A stopped task's line: the run, and what was sent when this session's replacement stopped it.
#[derive(Clone, PartialEq)]
pub(crate) struct Stopped {
    pub(crate) run: RunId,
    pub(crate) by: StoppedBy,
    /// Why its last Carry on wasn't sent.
    pub(crate) refused: Option<Text>,
}

#[derive(Clone, PartialEq)]
pub(crate) enum StoppedBy {
    /// Nothing this session knows of: Stop, Esc, a quit or a crash.
    Unknown,
    Chat,
    /// Another task, by its title.
    Task(String),
}

impl Opened {
    pub(crate) fn task(&self) -> Option<ThreadId> {
        match self {
            Self::Task { id, .. } => Some(*id),
            Self::Overview | Self::New => None,
        }
    }
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overview => f.write_str("Overview"),
            Self::New => f.write_str("New"),
            Self::Task {
                id,
                title,
                group,
                stopped,
                app,
            } => f
                .debug_struct("Task")
                .field("id", id)
                .field("title_len", &title.len())
                .field("group", group)
                .field("stopped", &stopped.as_ref().map(|s| s.run))
                .field("app", app)
                .finish(),
        }
    }
}

/// One task's card. User content, so it has no Debug.
#[derive(Clone, PartialEq)]
pub(crate) struct Card {
    pub(crate) id: ThreadId,
    pub(crate) title: String,
    pub(crate) line: Option<CardLine>,
    /// When the task last moved, in Unix milliseconds.
    pub(crate) moved_ms: i64,
    /// Its delete, while unanswered or refused.
    pub(crate) pending: Pending,
}

#[derive(Clone, PartialEq)]
pub(crate) enum CardLine {
    Phase(Phase),
    Said(String),
}

/// One queued Done acknowledgment, remembered only to suppress its own repeats. The store
/// matches thread and run exactly and idempotently, so trying again after a loss is harmless.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Acknowledged {
    /// The session it was sent on.
    session: u64,
    /// The open pane it was for; each change of the open makes a new one.
    pane: u64,
    thread: ThreadId,
    run: RunId,
}

impl Acknowledged {
    /// Whether `next` repeats this one, or names an older run of it: a refresh, not a retry.
    fn covers(self, next: Self) -> bool {
        self.session == next.session
            && self.pane == next.pane
            && self.thread == next.thread
            && self.run >= next.run
    }
}

/// The pump's state for the Tasks tab.
#[derive(Default)]
pub(super) struct Pump {
    /// Whether Sleeping shows; the choice lasts the session, in the panel and the window.
    pub(super) sleeping: Sleeping,
    /// Something the overview reads may have changed since it was last projected.
    pub(super) dirty: bool,
    /// What the view was last told; it starts with the default the view starts with.
    told: Cards,
    /// When a typed search is read, and its words; the list stays until then.
    pub(super) search_at: Option<(Instant, String)>,
    /// A card reply's one-use question while another task works, as the card asks it; the reply
    /// lends input's target to the card's task meanwhile.
    asked: Option<Question>,
    /// The Tasks tab's intent; input's target is Runs' alone. Set it with [`Self::show`].
    open: Open,
    /// Advances with each change of `open`: the pane a detail entry must name.
    pane: u64,
    /// The intent was applied on the Tasks tab, so an open Done task is acknowledged.
    pub(super) acknowledge: bool,
    /// The Done acknowledgment last queued, and what it was for. A refresh of the same visit,
    /// pane and pair sends nothing; a new visit, a reopened task or a reconnected pair may try
    /// again, since a queued write can be lost before the store applies it.
    acknowledged: Option<Acknowledged>,
    /// The pump moved the open between New and its task, until the intent is applied again.
    pub(super) named: bool,
    /// The task whose delete the brain refused, until the next confirmed delete.
    pub(super) failed: Option<ThreadId>,
    /// The connection whose scenes were heard, so its held deletes may go.
    pub(super) described: Option<u64>,
    /// When deletes the control queue had no room for are tried again.
    pub(super) delete_at: Option<Instant>,
    /// The connection the unanswered deletes were last sent on, and when Browse's list stops
    /// waiting for their answers; none until a confirmed delete is sent.
    pub(super) held_until: Option<(u64, Instant)>,
    /// The reader's turn whose read is out, until it lands or ends.
    turned: Option<Sent>,
    /// The task whose rename editor is open, as the view reported it: Esc reaches that edit
    /// while it is the task shown, whether or not its field has the focus.
    renaming: Option<ThreadId>,
}

impl Pump {
    /// A refused Carry on can be pressed again once the view is told, so it is told even if the
    /// refusal changed nothing the open task shows.
    pub(super) fn offer_again(&mut self) {
        self.told.open = Opened::Overview;
        self.dirty = true;
    }

    /// `thread`'s rename editor opened.
    pub(super) fn rename_started(&mut self, thread: ThreadId) {
        self.renaming = Some(thread);
    }

    /// `thread`'s editor closed without an answer; another task's leaves this one.
    pub(super) fn rename_ended(&mut self, thread: ThreadId) {
        if self.renaming == Some(thread) {
            self.renaming = None;
        }
    }

    /// The thread whose open rename editor Esc reaches, and clears: only while it is the task
    /// shown, since a task change hides the editor.
    pub(super) fn renaming(&self) -> Option<ThreadId> {
        let thread = self.renaming?;
        matches!(self.open, Open::Task(id) if id == thread).then_some(thread)
    }

    /// Takes the open rename, for Esc's cancel of it.
    pub(super) fn rename_cancelled(&mut self) -> Option<ThreadId> {
        let thread = self.renaming()?;
        self.renaming = None;
        Some(thread)
    }

    /// Whether `thread`'s card shows under Needs you, where its reply answers in place.
    pub(super) fn needs_you(&self, thread: ThreadId) -> bool {
        self.told.needs_you(thread)
    }

    /// The card press made at `source` asks before stopping another task's run.
    pub(super) fn ask(
        &mut self,
        visit: Visit,
        source: Source,
        offer: Offer,
        replacement: TaskReplacement,
    ) {
        self.asked = Some(Question {
            visit,
            source,
            offer,
            replacement,
        });
        self.dirty = true;
    }

    /// Takes the question `editor` asked on `visit`, for its answer.
    pub(super) fn answer(
        &mut self,
        visit: &Visit,
        editor: EditorId,
    ) -> Option<(Offer, TaskReplacement)> {
        let asked =
            (self.asked).take_if(|asked| &asked.visit == visit && asked.source.editor == editor)?;
        self.dirty = true;
        Some((asked.offer, asked.replacement))
    }

    /// Reads `words` once typing rests, keeping the list until then; returns when.
    pub(super) fn search_later(&mut self, words: String, now: Instant) -> Instant {
        let at = now + SEARCH_DELAY;
        self.search_at = Some((at, words));
        at
    }

    pub(super) fn open(&self) -> Open {
        self.open
    }

    /// The tab's intent is `open` now; a change is a new pane.
    pub(super) fn show(&mut self, open: Open) {
        if self.open != open {
            self.open = open;
            self.pane = self.pane.wrapping_add(1);
        }
    }

    /// The tab is left: a turn still out is dropped, so a return never reveals it.
    pub(super) fn left(&mut self) {
        self.turned = None;
    }

    /// The reader turned to `seek` from `offered`: the page that lands is revealed, once.
    pub(super) fn turning(&mut self, turn: Turn, offered: Paging, seek: TaskSeek, open: Open) {
        self.turned = Some(Sent {
            turn,
            offered,
            seek,
            open,
        });
    }

    /// A visit shows the overview again, so its times are read now even if nothing else changed.
    /// A new visit may try a Done acknowledgment again, since the last one may have been lost.
    pub(super) fn entered(&mut self) {
        self.told = Cards::default();
        self.acknowledged = None;
        self.dirty = true;
    }
}

impl Shell {
    /// The Tasks tab goes to New for the app Kumo was dropped on, linked to it if its name was found
    /// and to nothing if not.
    pub(in crate::platform::shell) fn start_linked(&mut self) {
        match self.pulls.take_dropped() {
            Some(app) => self.chat.link_new(app),
            None => self.chat.unlink_new(),
        }
        self.retarget(|m| {
            m.overview.show(Open::New);
            m.overview.dirty = true;
            if m.tasks.is_some() {
                m.intend(Tab::Tasks);
            }
        });
    }

    /// Settles the task intent before either view projects its input.
    pub(super) fn follow_task_intent(&mut self, now: Instant) {
        self.deletes_due(now);
        if let Some(row) = self.retarget(super::Model::follow_intent) {
            self.acknowledge(&row);
        }
    }

    /// Reads a search whose typing rested, and posts the overview when what it shows changed.
    /// Only a link event other than streamed data, a list reply or a Tasks input projects again.
    pub(super) fn tasks_settle(&mut self, now: Instant) {
        let mut m = self.chat.0.borrow_mut();
        if m.overview.held_until.is_some_and(|(_, at)| now >= at) && m.browse.tasks_held() {
            m.hold_list(now);
            m.requests = true;
        }
        if let Some((_, words)) = m.overview.search_at.take_if(|(at, _)| now >= *at) {
            m.browse.search(&words);
            m.requests = true;
            m.overview.dirty = true;
        }
        if !std::mem::take(&mut m.overview.dirty) {
            return;
        }
        let generation = self.session.as_ref().map_or(0, Session::generation);
        let m = &mut *m;
        // A head's Carry on refusal goes with the head's task.
        if let Some((super::canned::Issuer::Head(thread, _), _)) = m.compose.carried
            && m.overview.open != Open::Task(thread)
        {
            m.compose.carried = None;
        }
        let pager = m.pager();
        let overview = tasks::overview(
            &m.browse,
            &self.attention,
            &m.runs,
            m.overview.failed,
            (generation, SystemTime::now()),
            m.overview.sleeping,
        );
        // The candidate carries the time last told, so an unchanged page compares equal without a
        // copy; only a change or a visit stamps the current time.
        let mut cards = Cards {
            pager,
            searched: m.browse.query().map(str::to_owned),
            too_long: m.browse.search_error.is_some(),
            sleeping: m.overview.sleeping,
            shown_ms: m.overview.told.shown_ms,
            open: match m.overview.open {
                Open::Overview => Opened::Overview,
                Open::New => Opened::New,
                Open::Task(id) => Opened::Task {
                    id,
                    title: m.browse.row(id).map_or_default(|row| row.title.clone()),
                    group: overview
                        .groups
                        .iter()
                        .find(|(_, cards)| cards.iter().any(|card| card.row.id == id))
                        .map(|(group, _)| *group),
                    stopped: m.stopped(id),
                    app: m
                        .browse
                        .row(id)
                        .and_then(|row| row.app.clone())
                        .map(Box::new),
                },
            },
            named: m.overview.named,
            deletes_full: !m.runs.can_delete(),
            asking: m.asking(),
            pane: m.overview.pane,
            // Custody's pane changes only as what it shows does, so away from the overview the
            // cards keep the one they had and leaving posts nothing new.
            reply_pane: if m.tasks.is_some() && m.overview.open() == Open::Overview {
                Some(m.compose.boxes.custody.pane())
            } else {
                m.overview.told.reply_pane
            },
            assistant: m.threads.settings.as_ref().map_or_else(
                || DEFAULT_ASSISTANT_NAME.to_owned(),
                |settings| settings.assistant_name.as_str().to_owned(),
            ),
            ..project(&overview)
        };
        // A later time alone posts nothing: the times are read again only with a change or visit.
        if m.overview.told != cards {
            cards.shown_ms = super::now_ms();
            m.overview.told = cards.clone();
            self.owed.push(Owed::Next(Next::Tasks(cards)));
        }
    }
}

impl super::Model {
    /// Browse's list waits for the unanswered deletes' answers, until their hold ends; their
    /// cards stay either way.
    pub(super) fn hold_list(&mut self, now: Instant) {
        let waits = self.overview.held_until.is_none_or(|(_, at)| now < at);
        self.browse
            .hold_tasks(if waits { self.runs.deleting() } else { &[] });
    }

    /// No turn while a typed search waits to be read: the page it would turn is going.
    pub(super) fn pager(&mut self) -> Option<Box<Pager>> {
        if self.overview.search_at.is_some() {
            return None;
        }
        let paging = self.browse.task_paging()?;
        let turned = self.turned();
        Some(Box::new(Pager {
            paging,
            open: self.overview.open,
            loading: self.browse.listing() || self.browse.tasks_held(),
            turned,
        }))
    }

    /// The reader's turn as the view reads it: out until its own read lands, then revealed once;
    /// dropped when it fails, another page lands, or its page goes.
    fn turned(&mut self) -> Option<Turned> {
        let sent = self.overview.turned?;
        let now = self.browse.task_paging();
        if self.browse.task_shown() == Some(sent.seek) {
            self.overview.turned = None;
            return Some(Turned {
                turn: sent.turn,
                landed: true,
                open: sent.open,
            });
        }
        if now.is_none_or(|now| now.landed_since(sent.offered) || now.retry) {
            self.overview.turned = None;
            return None;
        }
        Some(Turned {
            turn: sent.turn,
            landed: false,
            open: sent.open,
        })
    }

    /// The open task's stopped line, from Browse's row and the replacement `Runs` recorded.
    fn stopped(&self, id: ThreadId) -> Option<Stopped> {
        let run = self
            .browse
            .row(id)?
            .task?
            .latest_run
            .filter(|run| run.outcome == TaskRunOutcome::Interrupted)?
            .id;
        let by = match self.runs.stopped_by(run) {
            Some(Target::Kumo) => StoppedBy::Chat,
            Some(Target::Task(to)) => self
                .browse
                .row(to)
                .map_or(StoppedBy::Unknown, |row| StoppedBy::Task(row.title.clone())),
            Some(Target::New) | None => StoppedBy::Unknown,
        };
        let refused = self.carried(super::canned::Issuer::Head(id, run));
        Some(Stopped { run, by, refused })
    }

    /// The card whose reply asks the one-task question, with the working task it would stop.
    fn asking(&self) -> Option<CardQuestion> {
        let (asked, thread) = self.overview.asked.as_ref().zip(self.lent)?;
        let working = self
            .working_name(asked.replacement.working())
            .map(str::to_owned);
        Some(CardQuestion { thread, working })
    }

    /// The reply's question still shows on its visit, its draft is unspent, and Runs would send it.
    fn question_stands(&self) -> bool {
        self.overview.asked.as_ref().is_some_and(|asked| {
            self.tasks.as_ref() == Some(&asked.visit)
                && self.runs.replacement_stands(&asked.replacement)
        })
    }

    /// Custody took back the name a run gave New's task, since no brain kept its turn: the tab that
    /// has it open shows New, where its words went. A tab that shows moves input's target with it.
    pub(super) fn task_unmade(&mut self, thread: ThreadId) {
        if self.overview.open != Open::Task(thread) {
            return;
        }
        self.overview.show(Open::New);
        if self.tasks.is_some() && self.runs.target() == Target::Task(thread) {
            self.intend(Tab::Tasks);
        }
        self.overview.named = true;
        self.overview.dirty = true;
    }

    /// Named, refused, unsent or dropped with the pair: input follows the tab's intent again,
    /// which compares the target first, so a move made meanwhile stays. Returns the open task's
    /// row while a completion it shows may still need acknowledging.
    pub(super) fn follow_intent(&mut self) -> Option<ThreadRow> {
        let stands = self.question_stands();
        if !stands && self.overview.asked.take().is_some() {
            self.overview.dirty = true;
        }
        if self.lent.is_some() && !stands && !self.holds_carry_on() && !self.runs.turn_owed() {
            self.lent = None;
            self.runs.screen_recheck();
            let tab = if self.tasks.is_some() {
                Tab::Tasks
            } else {
                Tab::Chat
            };
            self.intend(tab);
        }
        // A link event can move the target: a new task named, a reply refused back to New.
        if self.tasks.is_some() && self.lent.is_none() {
            let before = (self.overview.open, self.browse.open);
            let open = tasks::reconcile(&self.runs, &mut self.browse);
            self.overview.show(open);
            if matches!(
                (before.0, self.overview.open),
                (Open::New, Open::Task(_)) | (Open::Task(_), Open::New)
            ) {
                self.overview.named = true;
            }
            if (self.overview.open, self.browse.open) != before {
                self.overview.dirty = true;
                self.refresh();
            }
        }
        match self.overview.open {
            // Kept while the task shows, so a list read after a return can still acknowledge a
            // completion the cached row predates; `Acknowledged` suppresses only a repeat on
            // the same pane and pair.
            Open::Task(thread) if self.overview.acknowledge && self.overview.dirty => {
                self.browse.row(thread).cloned()
            }
            _ => None,
        }
    }

    /// Closes the reply's question unanswered: nothing was sent, so input follows the tab again.
    fn not_now(&mut self) {
        if let Some(asked) = self.overview.asked.take() {
            self.compose
                .boxes
                .custody
                .decline(asked.source, &asked.offer);
        }
        if self.lent.take().is_some() {
            self.runs.screen_recheck();
        }
        self.intend(Tab::Tasks);
    }

    /// A card's reply asks its one-task question, which Esc closes before it stops anything.
    pub(super) fn card_asks(&self) -> bool {
        self.overview.asked.is_some()
    }

    /// Where the card's open question was asked.
    pub(super) fn card_question(&self) -> Option<Source> {
        self.overview.asked.as_ref().map(|asked| asked.source)
    }

    /// Esc on a card's question: it closes as its Not now does. False when none was open.
    pub(super) fn close_card_question(&mut self) -> bool {
        let asks = self.card_asks();
        if asks {
            self.not_now();
        }
        asks
    }

    /// A card's Not now, its field closing on the question, or its editor leaving: the question
    /// closes, the reply keeps its words, and input returns to Kumo.
    pub(super) fn card_not_now(&mut self, visit: &Visit, editor: EditorId) {
        let asks = (self.overview.asked.as_ref())
            .is_some_and(|asked| &asked.visit == visit && asked.source.editor == editor);
        if asks {
            self.not_now();
        }
    }
}

impl Shell {
    /// What a link event changes in the Tasks tab: a completion of the task it shows is
    /// acknowledged (M5), and a task deleted while the tab is away won't open on return.
    pub(in crate::platform::shell) fn tasks_heard(&mut self, event: &LinkEvent) {
        let done = {
            let mut m = self.chat.0.borrow_mut();
            match event {
                LinkEvent::ThreadDeleted {
                    thread,
                    outcome: Deleted::Hidden | Deleted::Removed,
                    ..
                } if m.tasks.is_none() && m.overview.open == Open::Task(*thread) => {
                    m.overview.show(Open::Overview);
                    m.overview.dirty = true;
                    None
                }
                LinkEvent::TaskAttention {
                    completed: Some(row),
                    ..
                } if m.tasks.is_some() && m.overview.open == Open::Task(row.id) => {
                    Some(row.clone())
                }
                _ => None,
            }
        };
        if let Some(row) = done {
            self.acknowledge(&row);
        }
    }

    /// Acknowledges an open task's completion, when the row is Done and current. Only the same
    /// pane and session suppress a repeat: a reopened task or a reconnected pair tries again,
    /// because the earlier write may never have reached the store.
    fn acknowledge(&mut self, row: &ThreadRow) {
        let Some(session) = self.open_session() else {
            return;
        };
        let Some(op) =
            self.attention
                .acknowledge_open(session.generation(), row, SystemTime::now())
        else {
            return;
        };
        let ThreadOp::AcknowledgeDone { thread, run } = op else {
            return;
        };
        let next = Acknowledged {
            session: session.generation(),
            pane: self.chat.0.borrow().overview.pane,
            thread,
            run,
        };
        if self
            .chat
            .0
            .borrow()
            .overview
            .acknowledged
            .is_some_and(|last| last.covers(next))
        {
            return;
        }
        if self
            .link
            .send_control(&session, ControlToBrain::ThreadOp(op))
        {
            self.chat.0.borrow_mut().overview.acknowledged = Some(next);
        } else {
            tracing::warn!("couldn't acknowledge an open task's completion");
        }
    }
}

impl super::Model {
    /// Whether a card's press goes on to custody: only from a Needs you card on the overview
    /// `visit` shows, with words. Otherwise why it goes nothing further: busy while another
    /// reply holds input's target, and nothing to say while its own question waits. It moves
    /// nothing; the shell lends the target once custody lets it go.
    pub(super) fn card_ready(
        &mut self,
        visit: &Visit,
        thread: ThreadId,
        words: &str,
    ) -> Result<(), Option<Text>> {
        let shown = self.tasks.as_ref() == Some(visit)
            && self.overview.open == Open::Overview
            && self.overview.needs_you(thread);
        if !shown || words.trim().is_empty() {
            return Err(None);
        }
        if self.overview.asked.is_some() {
            if self.lent == Some(thread) {
                return Err(None);
            }
            // Another card's question outlived its field: it closes before this reply goes.
            self.not_now();
        }
        if self.lent.is_some_and(|lent| lent != thread) {
            return Err(Some(Text::TurnBusy));
        }
        Ok(())
    }
}

impl Shell {
    /// The detail's message box shows pane `pane` on `visit`'s host. A card question still
    /// unanswered on that visit closes as Not now does, so input follows the detail. A late
    /// entry, for another pane or visit, changes nothing; an accepted reply keeps its turn.
    pub(super) fn detail_entered(&mut self, visit: &Visit, composer: &Visit, pane: u64) {
        let mut m = self.chat.0.borrow_mut();
        if m.tasks.as_ref() != Some(visit)
            || m.visit.as_ref() != Some(composer)
            || composer.host() != visit.host()
            || m.overview.pane != pane
            || m.overview.open == Open::Overview
        {
            return;
        }
        if m.overview
            .asked
            .as_ref()
            .is_some_and(|asked| &asked.visit == visit)
        {
            m.not_now();
        }
    }
}

fn project(overview: &Overview<'_>) -> Cards {
    let card = |card: &tasks::Card<'_>| Card {
        id: card.row.id,
        title: card.row.title.clone(),
        line: card.line.map(|line| match line {
            Line::Phase(phase) => CardLine::Phase(phase),
            Line::Said(said) => CardLine::Said(said.to_owned()),
        }),
        moved_ms: card
            .row
            .task
            .map_or(card.row.updated_ms, |fact| fact.last_activity_ms),
        pending: card.pending,
    };
    Cards {
        groups: overview
            .groups
            .iter()
            .map(|(group, cards)| (*group, cards.iter().map(card).collect()))
            .collect(),
        counts: overview.counts,
        list: overview.list,
        hidden: overview.hidden,
        tally: overview.tally,
        ..Cards::default()
    }
}

#[cfg(test)]
impl Shell {
    /// The box's view entering the pane the pump shows now, as its entry tells the pump once the
    /// pane's projection mounts.
    pub(crate) fn enter_shown_pane(&mut self, composer: &Visit) {
        let shown = {
            let m = self.chat.0.borrow();
            m.tasks.clone().map(|tasks| (tasks, m.overview.pane))
        };
        if let Some((tasks, pane)) = shown {
            let composer = composer.clone();
            let entered = super::TasksInput::DetailEntered { composer, pane };
            self.tasks_input(tasks, entered, Instant::now());
        }
    }
}
