//! The Tasks tab's half of the pump. The overview reads `Attention`, which the Shell owns, beside
//! Browse and `Runs`, so the pump projects it once per change and posts an owned copy.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
use kumochi_protocol::message::{
    ControlToBrain, Deleted, Phase, RunId, RunOrigin, TaskCounts, TaskRunOutcome, ThreadId,
    ThreadOp, ThreadRow,
};
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::presence::typing::{self, Admission, Decision, Submission};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::runs::{Target, TaskReplacement};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::{self, Group, Line, List, Open, Overview, Pending, Sleeping};

use super::super::{Next, Owed, Shell};
use super::Visit;
use super::compose::{Asking, Told};

/// How long typing rests before a search is read.
pub(crate) const SEARCH_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, Default)]
pub(crate) struct Draft(Arc<AtomicBool>);

impl Draft {
    pub(crate) fn available(&self) -> bool {
        !self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn retire(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl PartialEq for Draft {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Draft {}

struct Question {
    visit: Visit,
    offer: TaskReplacement,
    draft: Draft,
}

struct CardTurn {
    generation: u64,
    turn: u32,
    thread: ThreadId,
    draft: Draft,
}

/// What the Tasks tab shows, as the pump last projected it. Its Debug prints no task's words.
#[derive(Clone, PartialEq)]
pub(crate) struct Cards {
    pub(crate) groups: Vec<(Group, Vec<Card>)>,
    /// The brain's counts: the tab's number and "Show sleeping"; none before they arrive.
    pub(crate) counts: Option<TaskCounts>,
    pub(crate) list: List,
    /// The words the list was searched for, trimmed: what a no-match quotes while the field changes.
    pub(crate) searched: Option<String>,
    /// The search can't be sent, so no list comes.
    pub(crate) too_long: bool,
    pub(crate) sleeping: Sleeping,
    /// The sleeping tasks this page holds and Sleeping hides: what "Show sleeping" brings in.
    pub(crate) hidden: u32,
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
    pub(crate) asking: Option<(ThreadId, Asking)>,
    /// The pump's stamp for `open`, new each time it changes, so a detail entry names the pane
    /// it saw: Task A, the overview, then Task A again is another pane.
    pub(crate) pane: u64,
}

impl Default for Cards {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            counts: None,
            list: List::Offline,
            searched: None,
            too_long: false,
            sleeping: Sleeping::Hidden,
            hidden: 0,
            shown_ms: 0,
            open: Opened::Overview,
            named: false,
            deletes_full: false,
            assistant: DEFAULT_ASSISTANT_NAME.to_owned(),
            asking: None,
            pane: 0,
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
            .field("searched_len", &self.searched.as_ref().map(String::len))
            .field("too_long", &self.too_long)
            .field("sleeping", &self.sleeping)
            .field("hidden", &self.hidden)
            .field("shown_ms", &self.shown_ms)
            .field("open", &self.open)
            .field("named", &self.named)
            .field("deletes_full", &self.deletes_full)
            .field("assistant_len", &self.assistant.len())
            .field("asking", &self.asking)
            .field("pane", &self.pane)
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
    },
}

/// A stopped task's line: the run, and what was sent when this session's replacement stopped it.
#[derive(Clone, PartialEq)]
pub(crate) struct Stopped {
    pub(crate) run: RunId,
    pub(crate) by: StoppedBy,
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
            } => f
                .debug_struct("Task")
                .field("id", id)
                .field("title_len", &title.len())
                .field("group", group)
                .field("stopped", &stopped.as_ref().map(|s| s.run))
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
    card_turn: Option<CardTurn>,
    /// The Tasks tab's intent; input's target is Runs' alone. Set it with [`Self::show`].
    open: Open,
    /// Advances with each change of `open`: the pane a detail entry must name.
    pane: u64,
    /// The Tasks and box visits whose view last entered a pane, and that pane.
    entry: Option<(Visit, Visit, u64)>,
    /// The intent was applied on the Tasks tab, so an open Done task is acknowledged.
    pub(super) acknowledge: bool,
    /// Each task's latest run acknowledged. Run ids only grow, so an older row is stale and each
    /// completed run is acknowledged once.
    acknowledged: HashMap<ThreadId, RunId>,
    /// The pump moved the open between New and its task, until the intent is applied again.
    pub(super) named: bool,
    /// The task whose delete the brain refused, until the next confirmed delete.
    pub(super) failed: Option<ThreadId>,
    /// The connection whose scenes were heard, so its held deletes may go.
    pub(super) described: Option<u64>,
    /// When deletes the control queue had no room for are tried again.
    pub(super) delete_at: Option<Instant>,
}

impl Pump {
    pub(super) fn disconnected(&mut self) {
        self.card_turn = None;
    }

    pub(super) fn refused(
        &mut self,
        generation: u64,
        turn: u32,
        thread: ThreadId,
    ) -> Option<Draft> {
        self.card_turn
            .take_if(|card| (card.generation, card.turn, card.thread) == (generation, turn, thread))
            .map(|card| card.draft)
    }

    fn sent(&mut self, session: &Session, turn: u32, thread: ThreadId, draft: &Draft) {
        draft.retire();
        self.card_turn = Some(CardTurn {
            generation: session.generation(),
            turn,
            thread,
            draft: draft.clone(),
        });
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

    /// The current pane, while `tasks`' view last entered it with the box `composer`.
    pub(super) fn entered_pane(&self, tasks: &Visit, composer: &Visit) -> Option<u64> {
        let (entered, boxed, pane) = self.entry.as_ref()?;
        (entered == tasks && boxed == composer && *pane == self.pane).then_some(*pane)
    }

    /// The tab's intent is `open` now; a change is a new pane.
    pub(super) fn show(&mut self, open: Open) {
        if self.open != open {
            self.open = open;
            self.pane = self.pane.wrapping_add(1);
        }
    }

    /// A visit shows the overview again, so its times are read now even if nothing else changed.
    pub(super) fn entered(&mut self) {
        self.told = Cards::default();
        self.dirty = true;
    }
}

impl Shell {
    /// Reads a search whose typing rested, and posts the overview when what it shows changed.
    /// Only a link event other than streamed data, a list reply or a Tasks input projects again.
    pub(super) fn tasks_settle(&mut self, now: Instant) {
        self.deletes_due(now);
        let done = self.retarget(super::Model::follow_intent);
        if let Some(row) = done {
            self.acknowledge(&row);
        }
        let mut m = self.chat.0.borrow_mut();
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
        let overview = tasks::overview(
            &m.browse,
            &self.attention,
            &m.runs,
            m.overview.failed,
            (generation, SystemTime::now()),
            m.overview.sleeping,
        );
        let cards = Cards {
            searched: m.browse.query().map(str::to_owned),
            too_long: m.browse.search_error.is_some(),
            sleeping: m.overview.sleeping,
            shown_ms: super::now_ms(),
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
                },
            },
            named: m.overview.named,
            deletes_full: !m.runs.can_delete(),
            asking: m.asking(),
            pane: m.overview.pane,
            assistant: m.threads.settings.as_ref().map_or_else(
                || DEFAULT_ASSISTANT_NAME.to_owned(),
                |settings| settings.assistant_name.as_str().to_owned(),
            ),
            ..project(&overview)
        };
        // A later time alone posts nothing: the times are read again only with a change or visit.
        let told = &m.overview.told;
        if *told
            != (Cards {
                shown_ms: told.shown_ms,
                ..cards.clone()
            })
        {
            m.overview.told = cards.clone();
            self.owed.push(Owed::Next(Next::Tasks(cards)));
        }
    }
}

impl super::Model {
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
        Some(Stopped { run, by })
    }

    /// The card whose reply asks the one-task question, with the working task it would stop.
    fn asking(&self) -> Option<(ThreadId, Asking)> {
        let (asked, thread) = self.overview.asked.as_ref().zip(self.lent)?;
        let task = self.working_name(asked.offer.working()).map(str::to_owned);
        Some((thread, Asking { task }))
    }

    /// The reply's question still shows on its visit, its draft is unspent, and Runs would send it.
    fn question_stands(&self) -> bool {
        self.overview.asked.as_ref().is_some_and(|asked| {
            self.tasks.as_ref() == Some(&asked.visit)
                && asked.draft.available()
                && self.runs.replacement_stands(&asked.offer)
        })
    }

    /// Named, refused, unsent or dropped with the pair: input follows the tab's intent again,
    /// which compares the target first, so a move made meanwhile stays. Returns the open task's
    /// row while a completion it shows may still need acknowledging.
    fn follow_intent(&mut self) -> Option<ThreadRow> {
        let stands = self.question_stands();
        if !stands && self.overview.asked.take().is_some() {
            self.overview.dirty = true;
        }
        if self.lent.is_some() && !stands && !self.asks_carry_on() && !self.runs.turn_owed() {
            self.lent = None;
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
            // completion the cached row predates; `acknowledged` sends each run once.
            Open::Task(thread) if self.overview.acknowledge && self.overview.dirty => {
                self.browse.row(thread).cloned()
            }
            _ => None,
        }
    }

    /// Closes the reply's question unanswered: nothing was sent, so input follows the tab again.
    fn not_now(&mut self) {
        self.overview.asked = None;
        self.lent = None;
        self.intend(Tab::Tasks);
    }
}

impl Shell {
    /// What a link event changes in the Tasks tab: a completion of the task it shows is
    /// acknowledged (M5), and a task deleted while the tab is away won't open on return.
    pub(in crate::platform::shell) fn tasks_heard(&mut self, event: &LinkEvent) {
        let done = {
            let mut m = self.chat.0.borrow_mut();
            let _ = m.overview.card_turn.take_if(|card| match event {
                LinkEvent::RunState {
                    generation,
                    thread,
                    origin: Some(RunOrigin::Typed { turn }),
                    ..
                } => (card.generation, card.turn, card.thread) == (*generation, *turn, *thread),
                LinkEvent::ThreadDeleted {
                    generation,
                    thread,
                    outcome: Deleted::Hidden | Deleted::Removed,
                    ..
                } => (card.generation, card.thread) == (*generation, *thread),
                _ => false,
            });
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

    /// Acknowledges an open task's completion, when the row is Done and current.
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
        let acknowledged = self
            .chat
            .0
            .borrow()
            .overview
            .acknowledged
            .get(&thread)
            .copied();
        if acknowledged.is_some_and(|last| last >= run) {
            return;
        }
        if self
            .link
            .send_control(&session, ControlToBrain::ThreadOp(op))
        {
            self.chat
                .0
                .borrow_mut()
                .overview
                .acknowledged
                .insert(thread, run);
        } else {
            tracing::warn!("couldn't acknowledge an open task's completion");
        }
    }
}

impl Shell {
    /// Sends a Needs you card's reply to its task without opening it, lending input's target to
    /// the task until the brain answers it.
    pub(super) fn answer_in_place(
        &mut self,
        visit: &Visit,
        thread: ThreadId,
        draft: Draft,
        words: String,
    ) {
        let session = self.open_session();
        let admission = typing::admit(&self.link, session.as_ref());
        let Some(busy) = self.retarget(|m| {
            if m.tasks.as_ref() != Some(visit)
                || m.overview.open != Open::Overview
                || !m.overview.told.needs_you(thread)
                || !draft.available()
            {
                return None;
            }
            if m.overview.asked.is_some() {
                if m.lent == Some(thread) {
                    return None;
                }
                // Another card's question outlived its field: it closes before this reply goes.
                m.not_now();
            }
            Some(m.lent.is_some())
        }) else {
            return;
        };
        let submission = if busy {
            Submission::Refused(Text::TurnBusy)
        } else if let Some(early) = answered_early(admission, &words) {
            early
        } else if session
            .as_ref()
            .is_some_and(|pair| self.lend_task(thread, pair))
        {
            let mut m = self.chat.0.borrow_mut();
            let m = &mut *m;
            let submission = match typing::decide(&m.runs, admission, &words) {
                Decision::Now => typing::submit(&mut m.runs, &self.link, session.as_ref(), &words),
                Decision::Refused(text) => Submission::Refused(text),
                Decision::Ask(offer) => {
                    m.overview.asked = Some(Question {
                        visit: visit.clone(),
                        offer,
                        draft,
                    });
                    m.overview.dirty = true;
                    return;
                }
                Decision::Wait => Submission::Refused(Text::TurnBusy),
                Decision::Ignore => Submission::Blank,
            };
            if submission == Submission::Sent
                && let Some(session) = &session
            {
                m.overview
                    .sent(session, m.runs.newest_submission(), thread, &draft);
            }
            submission
        } else {
            Submission::Refused(Text::TurnBusy)
        };
        self.owed.push(Owed::Next(Next::Answered(
            thread,
            draft,
            Told::Answered {
                sent: words,
                submission,
                to: Target::Task(thread),
            },
        )));
    }
}

impl Shell {
    /// A card's Not now, or its field closing on the question: the question closes, the reply keeps
    /// its words, and input returns to Kumo. Another card's question stays.
    pub(super) fn answer_not_now(&mut self, visit: &Visit, thread: ThreadId) {
        self.retarget(|m| {
            if m.lent == Some(thread)
                && m.overview
                    .asked
                    .as_ref()
                    .is_some_and(|asked| &asked.visit == visit)
            {
                m.not_now();
            }
        });
    }

    /// The detail's message box shows pane `pane` on `visit`'s host, so the box's sends go there
    /// from now on. A card question still unanswered on that visit closes as Not now does, so
    /// input follows the detail. A late entry, for another pane or visit, changes nothing; an
    /// accepted reply keeps its turn.
    pub(super) fn detail_entered(&mut self, visit: &Visit, composer: &Visit, pane: u64) {
        self.retarget(|m| {
            if m.tasks.as_ref() != Some(visit)
                || m.visit.as_ref() != Some(composer)
                || composer.host() != visit.host()
                || m.overview.pane != pane
                || m.overview.open == Open::Overview
            {
                return;
            }
            m.overview.entry = Some((visit.clone(), composer.clone(), pane));
            if m.overview
                .asked
                .as_ref()
                .is_some_and(|asked| &asked.visit == visit)
            {
                m.not_now();
            }
        });
    }

    /// A card's Send and stop it: spends its question once, with the reply's words now.
    pub(super) fn answer_replacing(&mut self, visit: &Visit, thread: ThreadId, words: String) {
        let session = self.open_session();
        let audio = self.link.audio_session();
        let (draft, submission) = {
            let mut m = self.chat.0.borrow_mut();
            let m = &mut *m;
            if m.lent != Some(thread) {
                return;
            }
            let Some(Question { offer, draft, .. }) =
                m.overview.asked.take_if(|asked| &asked.visit == visit)
            else {
                return;
            };
            m.overview.dirty = true;
            if !draft.available() {
                return;
            }
            let submission =
                Submission::from(
                    m.runs
                        .confirm_task_replacement(offer, &words, audio, |turn| {
                            session
                                .as_ref()
                                .is_some_and(|session| self.link.send_data(session, turn))
                        }),
                );
            if submission == Submission::Sent
                && let Some(session) = &session
            {
                m.overview
                    .sent(session, m.runs.newest_submission(), thread, &draft);
            }
            (draft, submission)
        };
        self.owed.push(Owed::Next(Next::Answered(
            thread,
            draft,
            Told::Answered {
                sent: words,
                submission,
                to: Target::Task(thread),
            },
        )));
    }
}

/// A reply's answer when it is known before its task is selected: each switch of the target
/// cancels a hold and forgets held texts, so a reply that can't go moves nothing.
pub(crate) fn answered_early(admission: Admission, words: &str) -> Option<Submission> {
    match admission {
        _ if words.trim().is_empty() => Some(Submission::Blank),
        Admission::Proceed => None,
        Admission::Ignore => Some(Submission::Blank),
        Admission::Wait => Some(Submission::Refused(Text::TurnBusy)),
        Admission::Refused(text) => Some(Submission::Refused(text)),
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
