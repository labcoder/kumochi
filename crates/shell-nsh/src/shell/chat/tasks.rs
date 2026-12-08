//! The Tasks tab's half of the pump. The overview reads `Attention`, which the Shell owns, beside
//! Browse and `Runs`, so the pump projects it once per change and posts an owned copy.

use std::fmt;
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::message::{Phase, TaskCounts, ThreadId};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::presence::typing::{self, Admission, Decision, Submission};
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::{self, Group, Line, List, Overview, Sleeping};

use super::super::{Next, Owed, Shell};
use super::Visit;
use super::compose::Told;

/// How long typing rests before a search is read.
pub(crate) const SEARCH_DELAY: Duration = Duration::from_millis(150);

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
            .finish()
    }
}

impl Cards {
    /// Whether `thread` shows under Needs you, the one group whose cards answer in place.
    fn needs_you(&self, thread: ThreadId) -> bool {
        self.groups.iter().any(|(group, cards)| {
            *group == Group::NeedsYou && cards.iter().any(|card| card.id == thread)
        })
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
    /// The Needs you card whose reply keeps its task the target until the brain answers it.
    pub(super) answering: Option<ThreadId>,
}

impl Pump {
    /// Reads `words` once typing rests, keeping the list until then; returns when.
    pub(super) fn search_later(&mut self, words: String, now: Instant) -> Instant {
        let at = now + SEARCH_DELAY;
        self.search_at = Some((at, words));
        at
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
        let mut m = self.chat.0.borrow_mut();
        // Named, refused, unsent or dropped with the pair: input returns to Kumo, unless
        // something else moved it meanwhile.
        // shortcut: a brain that refuses its run after naming it restores nothing, since the target is
        // Kumo's by then, so the reply's words are lost; keep them with the card if replies restore.
        if let Some(thread) = m.overview.answering.filter(|_| !m.runs.turn_owed()) {
            m.overview.answering = None;
            if m.runs.target() == Target::Task(thread) {
                m.runs.back_to_kumo();
            }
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
        let overview = tasks::overview(
            &m.browse,
            &self.attention,
            &m.runs,
            None,
            (generation, SystemTime::now()),
            m.overview.sleeping,
        );
        let cards = Cards {
            searched: m.browse.query().map(str::to_owned),
            too_long: m.browse.search_error.is_some(),
            sleeping: m.overview.sleeping,
            shown_ms: super::now_ms(),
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

impl Shell {
    /// Sends a Needs you card's reply to its task without opening it. The task stays the target
    /// until the brain names the turn's run or refuses it, so the turn keeps its thread and a hold
    /// meanwhile goes to the task; [`Shell::tasks_settle`] then returns input to Kumo.
    pub(super) fn answer_in_place(&mut self, visit: &Visit, thread: ThreadId, words: String) {
        let session = self.open_session();
        let admission = typing::admit(&self.link, session.as_ref());
        let submission = {
            let mut m = self.chat.0.borrow_mut();
            if m.tasks.as_ref() != Some(visit) || !m.overview.told.needs_you(thread) {
                return;
            }
            if m.overview.answering.is_some() {
                Submission::Refused(Text::TurnBusy)
            } else if let Some(early) = answered_early(admission, &words) {
                early
            } else if !m.runs.select_thread(Some(thread)) {
                Submission::Refused(Text::TurnBusy)
            } else {
                m.overview.answering = Some(thread);
                match typing::decide(&m.runs, admission, &words) {
                    Decision::Now => {
                        typing::submit(&mut m.runs, &self.link, session.as_ref(), &words)
                    }
                    Decision::Refused(text) => Submission::Refused(text),
                    // shortcut: a reply while another task works says so rather than asking to
                    // stop it; cards get the one-task question with OSC-945.
                    Decision::Ask(_) => Submission::Refused(Text::TasksOneAtATime),
                    Decision::Wait => Submission::Refused(Text::TurnBusy),
                    Decision::Ignore => Submission::Blank,
                }
            }
        };
        self.owed.push(Owed::Next(Next::Answered(
            thread,
            Told::Answered {
                sent: words,
                submission,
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
